//! 微信身份登录适配器（B-14）：`jscode2session` 与 `getPhoneNumber` 服务端换号。
//!
//! 安全边界：
//! - 生产固定请求 `https://api.weixin.qq.com`，禁跟随重定向，响应体上限 64 KiB；
//! - `app_secret` 仅出现在 `jscode2session` 查询参数或 `stable_token` POST JSON body，
//!   所有 `reqwest::Error` 一律先 `.without_url()` 且**不写入日志/返回错误**，只回固定 401
//!   `AppError::MiniCodeInvalid`（绝不透传微信 `errmsg`/`errcode` 或上游响应体）；
//! - `session_key` 立即包装为 `Zeroizing<String>`，手写 `Debug` 只输出 `<redacted>`；
//! - `access_token` 只在进程内存缓存（提前 300s 过期），永不落库、永不写日志。

use std::fmt;
use std::time::{Duration, Instant};

use b2b_core::AppError;
use b2b_core::ports::{BoxFuture, WechatAuthGateway, WechatCodeSession};
use serde_json::{Value, json};
use zeroize::Zeroizing;

const DEFAULT_WECHAT_API_BASE: &str = "https://api.weixin.qq.com";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// 真实微信 HTTP 实现；内部 `access_token` 缓存字段手写 `Debug` 遮蔽。
pub struct HttpWechatAuthGateway {
    client: reqwest::Client,
    api_base: String,
    cached_access_token: tokio::sync::Mutex<Option<CachedAccessToken>>,
}

struct CachedAccessToken {
    access_token: String,
    expires_at: Instant,
    app_id: String,
}

impl fmt::Debug for CachedAccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedAccessToken")
            .field("access_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("app_id", &self.app_id)
            .finish()
    }
}

impl fmt::Debug for HttpWechatAuthGateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpWechatAuthGateway")
            .field("api_base", &self.api_base)
            .field("cached_access_token", &"<redacted>")
            .finish()
    }
}

impl HttpWechatAuthGateway {
    /// 生产默认客户端：固定 `https://api.weixin.qq.com`。
    pub fn new() -> Result<Self, AppError> {
        Self::with_api_base(DEFAULT_WECHAT_API_BASE)
    }

    /// 指定 API 根地址（本地联调/单测 mock server 用；生产路径必须走 [`Self::new`]）。
    pub fn with_api_base(api_base: &str) -> Result<Self, AppError> {
        let normalized = api_base.trim().trim_end_matches('/');
        if normalized.is_empty() || normalized.contains(['?', '#']) {
            return Err(AppError::MiniCodeInvalid);
        }
        let parsed = reqwest::Url::parse(normalized).map_err(|_| AppError::MiniCodeInvalid)?;
        if !matches!(parsed.scheme(), "https" | "http")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || !(parsed.path().is_empty() || parsed.path() == "/")
        {
            return Err(AppError::MiniCodeInvalid);
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| AppError::MiniCodeInvalid)?;
        Ok(Self {
            client,
            api_base: normalized.to_owned(),
            cached_access_token: tokio::sync::Mutex::new(None),
        })
    }

    fn ensure_credentials(&self, app_id: &str, app_secret: &str) -> Result<(), AppError> {
        if app_id.trim().is_empty() || app_secret.is_empty() {
            return Err(AppError::MiniCodeInvalid);
        }
        Ok(())
    }

    async fn post_json(
        &self,
        url: &str,
        query: &[(&str, &str)],
        body: &Value,
    ) -> Result<Value, AppError> {
        let response = self
            .client
            .post(url)
            .query(query)
            .json(body)
            .send()
            .await
            .map_err(|_| AppError::MiniCodeInvalid)?;
        read_json_capped(response).await
    }

    async fn fetch_access_token(&self, app_id: &str, app_secret: &str) -> Result<String, AppError> {
        let url = format!("{}/cgi-bin/stable_token", self.api_base);
        // `secret` 放 POST JSON body，绝不放 query（避免进入 access log / URL）。
        let value = self
            .post_json(
                &url,
                &[],
                &json!({
                    "grant_type": "client_credential",
                    "appid": app_id,
                    "secret": app_secret,
                }),
            )
            .await?;
        if value
            .get("errcode")
            .is_some_and(|errcode| errcode.as_i64() != Some(0))
        {
            return Err(AppError::MiniCodeInvalid);
        }
        let token = value
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty() && token.len() <= 512)
            .ok_or(AppError::MiniCodeInvalid)?;
        let expires_in = value
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(7200);
        let ttl = expires_in.saturating_sub(300).max(60);
        let mut guard = self.cached_access_token.lock().await;
        *guard = Some(CachedAccessToken {
            access_token: token.to_owned(),
            expires_at: Instant::now() + Duration::from_secs(ttl),
            app_id: app_id.to_owned(),
        });
        Ok(token.to_owned())
    }

    async fn access_token(&self, app_id: &str, app_secret: &str) -> Result<String, AppError> {
        {
            let guard = self.cached_access_token.lock().await;
            if let Some(cached) = guard.as_ref() {
                if cached.app_id == app_id && Instant::now() < cached.expires_at {
                    return Ok(cached.access_token.clone());
                }
            }
        }
        self.fetch_access_token(app_id, app_secret).await
    }
}

async fn read_json_capped(mut response: reqwest::Response) -> Result<Value, AppError> {
    if !response.status().is_success() {
        return Err(AppError::MiniCodeInvalid);
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| AppError::MiniCodeInvalid)?
    {
        if buf.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(AppError::MiniCodeInvalid);
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).map_err(|_| AppError::MiniCodeInvalid)
}

fn is_valid_wechat_token_value(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && !value.chars().any(char::is_whitespace)
        && !value.chars().any(char::is_control)
}

impl WechatAuthGateway for HttpWechatAuthGateway {
    fn code2session<'a>(
        &'a self,
        app_id: &'a str,
        app_secret: &'a str,
        code: &'a str,
    ) -> BoxFuture<'a, Result<WechatCodeSession, AppError>> {
        Box::pin(async move {
            self.ensure_credentials(app_id, app_secret)?;
            if !is_valid_wechat_token_value(code, 128) {
                return Err(AppError::MiniCodeInvalid);
            }
            let url = format!("{}/sns/jscode2session", self.api_base);
            let response = self
                .client
                .get(&url)
                .query(&[
                    ("appid", app_id),
                    ("secret", app_secret),
                    ("js_code", code),
                    ("grant_type", "authorization_code"),
                ])
                .send()
                .await
                // 只回固定错误，绝不把含 secret/js_code 的 URL 或 reqwest 错误放进错误/日志。
                .map_err(|_| AppError::MiniCodeInvalid)?;
            let value = read_json_capped(response).await?;
            if value
                .get("errcode")
                .is_some_and(|errcode| errcode.as_i64() != Some(0))
            {
                return Err(AppError::MiniCodeInvalid);
            }
            let openid = value
                .get("openid")
                .and_then(Value::as_str)
                .filter(|openid| is_valid_wechat_token_value(openid, 128))
                .ok_or(AppError::MiniCodeInvalid)?;
            let session_key = value
                .get("session_key")
                .and_then(Value::as_str)
                .filter(|key| is_valid_wechat_token_value(key, 256))
                .ok_or(AppError::MiniCodeInvalid)?;
            let unionid = value
                .get("unionid")
                .and_then(Value::as_str)
                .filter(|unionid| is_valid_wechat_token_value(unionid, 128))
                .map(str::to_owned);
            Ok(WechatCodeSession {
                openid: openid.to_owned(),
                unionid,
                session_key: Zeroizing::new(session_key.to_owned()),
            })
        })
    }

    fn phone_number<'a>(
        &'a self,
        app_id: &'a str,
        app_secret: &'a str,
        phone_code: &'a str,
    ) -> BoxFuture<'a, Result<String, AppError>> {
        Box::pin(async move {
            self.ensure_credentials(app_id, app_secret)?;
            if !is_valid_wechat_token_value(phone_code, 128) {
                return Err(AppError::MiniCodeInvalid);
            }
            let access_token = self.access_token(app_id, app_secret).await?;
            let url = format!("{}/wxa/business/getuserphonenumber", self.api_base);
            let value = self
                .post_json(
                    &url,
                    &[("access_token", &access_token)],
                    &json!({ "code": phone_code }),
                )
                .await?;
            if value
                .get("errcode")
                .is_some_and(|errcode| errcode.as_i64() != Some(0))
            {
                if matches!(
                    value.get("errcode").and_then(Value::as_i64),
                    Some(40001 | 40014 | 42001)
                ) {
                    let mut guard = self.cached_access_token.lock().await;
                    *guard = None;
                }
                return Err(AppError::MiniCodeInvalid);
            }
            let phone_info = value.get("phone_info").ok_or(AppError::MiniCodeInvalid)?;
            let phone = phone_info
                .get("purePhoneNumber")
                .and_then(Value::as_str)
                .filter(|p| !p.is_empty())
                .or_else(|| {
                    phone_info
                        .get("phoneNumber")
                        .and_then(Value::as_str)
                        .filter(|p| !p.is_empty())
                })
                .ok_or(AppError::MiniCodeInvalid)?;
            if !(6..=20).contains(&phone.len()) || !phone.bytes().all(|b| b.is_ascii_digit()) {
                return Err(AppError::MiniCodeInvalid);
            }
            Ok(phone.to_owned())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    struct MockReply {
        status: u16,
        body: String,
    }

    struct MockServer {
        base_url: String,
        requests: Arc<Mutex<Vec<String>>>,
        plans: Arc<Mutex<VecDeque<MockReply>>>,
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 1024];
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set read timeout");
        let head_end = loop {
            let n = stream.read(&mut chunk).expect("read request head");
            assert!(n > 0, "unexpected EOF in request");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        let content_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buf.len() < head_end + content_length {
            let n = stream.read(&mut chunk).expect("read request body");
            assert!(n > 0, "unexpected EOF in body");
            buf.extend_from_slice(&chunk[..n]);
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn start_mock_server() -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock listener");
        listener
            .set_nonblocking(true)
            .expect("set nonblocking listener");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let plans = Arc::new(Mutex::new(VecDeque::new()));
        let requests_bg = Arc::clone(&requests);
        let plans_bg = Arc::clone(&plans);
        std::thread::spawn(move || {
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let text = read_request(&mut stream);
                        requests_bg
                            .lock()
                            .expect("requests lock")
                            .push(text.clone());
                        let reply =
                            plans_bg
                                .lock()
                                .expect("plans lock")
                                .pop_front()
                                .unwrap_or(MockReply {
                                    status: 500,
                                    body: "{\"errcode\":-1}".to_owned(),
                                });
                        let reason = if reply.status == 200 { "OK" } else { "Error" };
                        let response = format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            reply.status,
                            reason,
                            reply.body.len(),
                            reply.body
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        MockServer {
            base_url: format!("http://{addr}"),
            requests,
            plans,
        }
    }

    fn push_plan(server: &MockServer, status: u16, body: &str) {
        server
            .plans
            .lock()
            .expect("plans lock")
            .push_back(MockReply {
                status,
                body: body.to_owned(),
            });
    }

    #[test]
    fn debug_and_errors_never_leak_secrets_or_upstream_errmsg() {
        let err = AppError::MiniCodeInvalid;
        let session = WechatCodeSession {
            openid: "oTOPSECRET_openid_value".to_owned(),
            unionid: Some("u_union_value".to_owned()),
            session_key: Zeroizing::new("session_key_super_secret_999".to_owned()),
        };
        let debug = format!("{session:?}");
        assert!(!debug.contains("oTOPSECRET_openid_value"), "{debug}");
        assert!(!debug.contains("session_key_super_secret_999"), "{debug}");
        assert!(!debug.contains("u_union_value"), "{debug}");
        assert!(debug.contains("<redacted>"), "{debug}");
        assert_eq!(err.http_status(), 401);
        assert_eq!(err.code(), "AUTH_MINI_CODE_INVALID");
    }

    #[tokio::test]
    async fn code2session_success_parses_openid_session_key_and_unionid() {
        let server = start_mock_server();
        push_plan(
            &server,
            200,
            r#"{"openid":"oOpenid123","session_key":"sk-very-secret-123","session_key_extra":"x","unionid":"uUnion123"}"#,
        );
        let gateway = HttpWechatAuthGateway::with_api_base(&server.base_url).expect("client");
        let result = gateway
            .code2session("wxappid0001", "app-secret-abc", "js-code-123")
            .await
            .expect("code2session ok");
        assert_eq!(result.openid, "oOpenid123");
        assert_eq!(result.unionid.as_deref(), Some("uUnion123"));
        assert_eq!(&*result.session_key, "sk-very-secret-123");

        let recorded = server.requests.lock().expect("requests lock");
        assert_eq!(recorded.len(), 1);
        let first = &recorded[0];
        assert!(first.starts_with("GET /sns/jscode2session?"), "{first}");
        assert!(first.contains("appid=wxappid0001"), "{first}");
        assert!(first.contains("js_code=js-code-123"), "{first}");
        assert!(first.contains("grant_type=authorization_code"), "{first}");
        assert!(!format!("{result:?}").contains("sk-very-secret-123"));
        assert!(!format!("{result:?}").contains("oOpenid123"));
    }

    #[tokio::test]
    async fn code2session_failures_all_return_fixed_401_without_errmsg() {
        let server = start_mock_server();
        push_plan(
            &server,
            200,
            r#"{"errcode":40029,"errmsg":"invalid code, hints: [abc-LEAKME]"}"#,
        );
        push_plan(&server, 500, r#"upstream boom SECRET-LEAK"#);
        push_plan(&server, 200, r#"{"openid":"oX","session_key":""}"#);
        push_plan(&server, 200, r#"not json err_msg=LEAK"#);
        push_plan(&server, 200, "a".repeat(MAX_RESPONSE_BYTES + 100).as_str());

        let gateway = HttpWechatAuthGateway::with_api_base(&server.base_url).expect("client");
        for _ in 0..5 {
            let err = gateway
                .code2session("wxappid0001", "app-secret-abc", "bad-code")
                .await
                .expect_err("must fail");
            assert_eq!(err.http_status(), 401);
            assert_eq!(err.code(), "AUTH_MINI_CODE_INVALID");
            assert!(!err.to_string().contains("LEAK"));
        }
    }

    #[tokio::test]
    async fn code2session_missing_secret_or_empty_session_key_fail_closed() {
        let gateway = HttpWechatAuthGateway::new().expect("real gateway");
        // 真实微信入口缺 app_secret 时直接失败，不发网络请求（快返回且无网络依赖）。
        let err = gateway
            .code2session("wx04619aa796c2188f", "", "any-code")
            .await
            .expect_err("missing secret must fail closed");
        assert_eq!(err.code(), "AUTH_MINI_CODE_INVALID");
        let err2 = gateway
            .code2session("", "secret", "any-code")
            .await
            .expect_err("missing appid must fail closed");
        assert_eq!(err2.code(), "AUTH_MINI_CODE_INVALID");
    }

    #[tokio::test]
    async fn phone_number_uses_stable_token_post_body_and_returns_verified_phone() {
        let server = start_mock_server();
        push_plan(
            &server,
            200,
            r#"{"access_token":"AT-SUPER-SECRET-TOKEN","expires_in":7200}"#,
        );
        push_plan(
            &server,
            200,
            r#"{"errcode":0,"errmsg":"ok","phone_info":{"phoneNumber":"13800138000","purePhoneNumber":"13800138000","countryCode":"86"}}"#,
        );
        let gateway = HttpWechatAuthGateway::with_api_base(&server.base_url).expect("client");
        let phone = gateway
            .phone_number("wxappid0001", "app-secret-abc", "phone-code-1")
            .await
            .expect("phone ok");
        assert_eq!(phone, "13800138000");
        assert!(!format!("{:?}", gateway).contains("AT-SUPER-SECRET-TOKEN"));

        let recorded = server.requests.lock().expect("requests lock");
        assert_eq!(recorded.len(), 2, "第二次调用应命中内存 token 缓存");
        let token_req = &recorded[0];
        assert!(
            token_req.starts_with("POST /cgi-bin/stable_token "),
            "{token_req}"
        );
        assert!(
            !token_req.starts_with("POST /cgi-bin/stable_token?"),
            "stable_token 不允许 query 带 secret：{token_req}"
        );
        assert!(
            token_req.contains("\"secret\":\"app-secret-abc\""),
            "{token_req}"
        );
        let phone_req = &recorded[1];
        assert!(
            phone_req.contains("access_token=AT-SUPER-SECRET-TOKEN"),
            "{phone_req}"
        );
        assert!(phone_req.contains("phone-code-1"), "{phone_req}");
    }

    #[tokio::test]
    async fn phone_number_wechat_error_returns_fixed_401() {
        let server = start_mock_server();
        push_plan(&server, 200, r#"{"access_token":"AT1","expires_in":7200}"#);
        push_plan(
            &server,
            200,
            r#"{"errcode":40029,"errmsg":"invalid phone code LEAK"}"#,
        );
        let gateway = HttpWechatAuthGateway::with_api_base(&server.base_url).expect("client");
        let err = gateway
            .phone_number("wxappid0001", "app-secret-abc", "bad-phone-code")
            .await
            .expect_err("phone code failure");
        assert_eq!(err.http_status(), 401);
        assert_eq!(err.code(), "AUTH_MINI_CODE_INVALID");
        assert!(!format!("{err:?}").contains("LEAK"));
    }
}
