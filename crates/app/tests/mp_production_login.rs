//! B-14 生产微信登录真库集成测试（真实 PostgreSQL + 本地 mock 微信 HTTP 服务）。
//!
//! 运行方式（默认 `#[ignore]`，由 CI `sqlx` 专步 `--include-ignored` 执行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@localhost:5432/b2b_ci' \
//!   cargo test -p b2b-app --test mp_production_login -- --include-ignored --nocapture
//! ```

#![allow(dead_code, clippy::too_many_arguments)]

#[path = "m1_test_common/mod.rs"]
mod m1_test_common;

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, Method, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_adapters::wechat_auth::HttpWechatAuthGateway;
use b2b_app::AppState;
use b2b_app::config::Environment;
use b2b_core::ShopTimeZone;
use b2b_core::settings_config::WriteFenceMode;
use m1_test_common as m1c;
use serde_json::{Value, json};
use sqlx::PgPool;

struct MockReply {
    status: u16,
    body: String,
}

struct MockWechatServer {
    base_url: String,
    code_plans: Arc<Mutex<HashMap<String, VecDeque<MockReply>>>>,
    phone_plans: Arc<Mutex<HashMap<String, VecDeque<MockReply>>>>,
    token_requests: Arc<Mutex<Vec<String>>>,
}

impl MockWechatServer {
    fn push_code(&self, code: &str, status: u16, body: &str) {
        self.code_plans
            .lock()
            .expect("code plans lock")
            .entry(code.to_owned())
            .or_default()
            .push_back(MockReply {
                status,
                body: body.to_owned(),
            });
    }

    fn push_code_session(
        &self,
        code: &str,
        openid: &str,
        session_key: &str,
        unionid: Option<&str>,
    ) {
        let mut payload = serde_json::Map::new();
        payload.insert("openid".to_owned(), json!(openid));
        payload.insert("session_key".to_owned(), json!(session_key));
        if let Some(unionid) = unionid {
            payload.insert("unionid".to_owned(), json!(unionid));
        }
        self.push_code(code, 200, &Value::Object(payload).to_string());
    }

    fn push_code_err(&self, code: &str, errcode: i64, errmsg: &str) {
        self.push_code(
            code,
            200,
            &json!({ "errcode": errcode, "errmsg": errmsg }).to_string(),
        );
    }

    fn push_phone(&self, phone_code: &str, status: u16, body: &str) {
        self.phone_plans
            .lock()
            .expect("phone plans lock")
            .entry(phone_code.to_owned())
            .or_default()
            .push_back(MockReply {
                status,
                body: body.to_owned(),
            });
    }

    fn push_phone_ok(&self, phone_code: &str, verified_phone: &str) {
        self.push_phone(
            phone_code,
            200,
            &json!({
                "errcode": 0,
                "errmsg": "ok",
                "phone_info": {
                    "phoneNumber": verified_phone,
                    "purePhoneNumber": verified_phone,
                    "countryCode": "86",
                }
            })
            .to_string(),
        );
    }

    fn push_phone_err(&self, phone_code: &str, errcode: i64, errmsg: &str) {
        self.push_phone(
            phone_code,
            200,
            &json!({ "errcode": errcode, "errmsg": errmsg }).to_string(),
        );
    }
}

fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(url_decode(v));
            }
        }
    }
    None
}

fn read_http_request(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    let head_end = loop {
        let n = stream.read(&mut chunk).expect("read head");
        assert!(n > 0, "unexpected EOF in request head");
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
        let n = stream.read(&mut chunk).expect("read body");
        assert!(n > 0, "unexpected EOF in body");
        buf.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn handle_mock_connection(stream: &mut TcpStream, server: &MockWechatServer) {
    let raw = read_http_request(stream);
    let first_line = raw.lines().next().unwrap_or("").to_owned();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let reply = if method == "GET" && path == "/sns/jscode2session" {
        let js_code = query_param(query, "js_code").unwrap_or_default();
        server
            .code_plans
            .lock()
            .expect("code plans lock")
            .get_mut(&js_code)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| MockReply {
                status: 200,
                body: r#"{"errcode":40029,"errmsg":"invalid code default-LEAK-MSG"}"#.to_owned(),
            })
    } else if method == "POST" && path == "/cgi-bin/stable_token" {
        server
            .token_requests
            .lock()
            .expect("token requests lock")
            .push(raw.clone());
        MockReply {
            status: 200,
            body: r#"{"access_token":"mock-b14-access-token-0001","expires_in":7200}"#.to_owned(),
        }
    } else if method == "POST" && path == "/wxa/business/getuserphonenumber" {
        let body_text = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        let phone_code = serde_json::from_str::<Value>(body_text)
            .ok()
            .and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        server
            .phone_plans
            .lock()
            .expect("phone plans lock")
            .get_mut(&phone_code)
            .and_then(VecDeque::pop_front)
            .unwrap_or(MockReply {
                status: 200,
                body: r#"{"errcode":40029,"errmsg":"invalid phone code"}"#.to_owned(),
            })
    } else {
        MockReply {
            status: 404,
            body: r#"{"errcode":-1}"#.to_owned(),
        }
    };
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

fn mock_wechat_server() -> &'static MockWechatServer {
    static SERVER: OnceLock<MockWechatServer> = OnceLock::new();
    SERVER.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock wechat listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let addr = listener.local_addr().expect("local addr");
        let server = MockWechatServer {
            base_url: format!("http://{addr}"),
            code_plans: Arc::new(Mutex::new(HashMap::new())),
            phone_plans: Arc::new(Mutex::new(HashMap::new())),
            token_requests: Arc::new(Mutex::new(Vec::new())),
        };
        let code_plans_bg = Arc::clone(&server.code_plans);
        let phone_plans_bg = Arc::clone(&server.phone_plans);
        let token_reqs_bg = Arc::clone(&server.token_requests);
        let shared = Arc::new(SharedServerMaps {
            code_plans: code_plans_bg,
            phone_plans: phone_plans_bg,
            token_requests: token_reqs_bg,
        });
        std::thread::spawn(move || {
            loop {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let server_view = MockWechatServer {
                            base_url: String::new(),
                            code_plans: Arc::clone(&shared.code_plans),
                            phone_plans: Arc::clone(&shared.phone_plans),
                            token_requests: Arc::clone(&shared.token_requests),
                        };
                        handle_mock_connection(&mut stream, &server_view);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        let gateway =
            HttpWechatAuthGateway::with_api_base(&server.base_url).expect("mock wechat gateway");
        b2b_app::mini_wechat::shared_wechat_auth_gateway_for_tests(|| Arc::new(gateway));
        server
    })
}

struct SharedServerMaps {
    code_plans: Arc<Mutex<HashMap<String, VecDeque<MockReply>>>>,
    phone_plans: Arc<Mutex<HashMap<String, VecDeque<MockReply>>>>,
    token_requests: Arc<Mutex<Vec<String>>>,
}

struct Fixtures {
    prod: Router,
    dev: Router,
    app_id: String,
    admin: PgPool,
}

async fn fixtures() -> Fixtures {
    mock_wechat_server();
    // 每个测试函数独立 runtime 内新建池，严禁跨 #[tokio::test] runtime 共享 PgPool。
    let admin = m1c::admin_pool().await;
    let app_url = m1c::app_database_url();
    let mut env_defaults = m1c::test_env_defaults();
    env_defaults.miniprogram_app_id = "wxb14test0000001".to_owned();
    env_defaults.miniprogram_app_secret = Some("b14-test-miniprogram-app-secret".to_owned());
    let adapter = Arc::new(
        PgAdapter::connect(&app_url, 10)
            .await
            .expect("connect b2b_login pg adapter"),
    );

    let build = |env: Environment| {
        let adapter = Arc::clone(&adapter);
        let env_defaults = env_defaults.clone();
        async move {
            let state = AppState::new(
                Some(adapter),
                Duration::from_millis(500),
                ShopTimeZone::default_cn(),
                env,
            )
            .with_secret_cipher(Arc::new(m1c::test_cipher()))
            .with_config_center_settings(
                env_defaults,
                m1c::public_base(),
                WriteFenceMode::Off,
                false,
                m1c::hmac_keys(),
            );
            state
                .settings_config_workflow()
                .expect("settings workflow")
                .sync_now()
                .await
                .expect("sync snapshot");
            let app_id = state
                .settings_snapshot_holder()
                .current()
                .miniprogram
                .app_id
                .clone();
            (b2b_app::build_router(state), app_id)
        }
    };
    let (prod, prod_app_id) = build(Environment::Production).await;
    let (dev, dev_app_id) = build(Environment::Development).await;
    drop(adapter);
    assert_eq!(prod_app_id, dev_app_id);
    assert!(!prod_app_id.is_empty());
    Fixtures {
        prod,
        dev,
        app_id: prod_app_id,
        admin,
    }
}

impl Fixtures {
    async fn close(self, tr: Track) {
        tr.cleanup(&self.admin).await;
        drop(self.prod);
        drop(self.dev);
        self.admin.close().await;
    }
}

fn next_phone() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seed = (std::process::id() as u64 % 900) * 100_000;
    let n = (seed + SEQ.fetch_add(1, Ordering::Relaxed)) % 100_000_000;
    format!("139{n:08}")
}

fn unique_name(prefix: &str) -> String {
    format!("{prefix}_{}", m1c::run_tag())
}

struct Track {
    users: Vec<i64>,
    identities: Vec<i64>,
    groups: Vec<i64>,
    openids: Vec<String>,
}

impl Track {
    fn new() -> Self {
        Self {
            users: Vec::new(),
            identities: Vec::new(),
            groups: Vec::new(),
            openids: Vec::new(),
        }
    }

    fn openid(&mut self, label: &str) -> String {
        let openid = format!("b14open-{}-{}", unique_name(label), self.openids.len());
        self.openids.push(openid.clone());
        openid
    }

    async fn seed_user(
        &mut self,
        admin: &PgPool,
        kinds: &[(&str, &str)],
        phone: &str,
        with_group: bool,
        group_perms: &[&str],
        courier_archive_status: &str,
    ) -> (i64, Vec<i64>) {
        let synthetic_openid = unique_name("b14user");
        let user_id: i64 =
            sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
                .bind(&synthetic_openid)
                .bind(phone)
                .fetch_one(admin)
                .await
                .expect("seed user");
        self.users.push(user_id);
        let mut identity_ids = Vec::new();
        for (kind, status) in kinds {
            let identity_id: i64 = sqlx::query_scalar(
                "INSERT INTO identities (user_id, kind, status, code) VALUES ($1, $2, $3, $4) RETURNING id",
            )
            .bind(user_id)
            .bind(kind)
            .bind(status)
            .bind(unique_name("B14ID"))
            .fetch_one(admin)
            .await
            .expect("seed identity");
            self.identities.push(identity_id);
            identity_ids.push(identity_id);
            if *kind == "courier" {
                sqlx::query(
                    "INSERT INTO couriers (identity_id, name, phone, status) VALUES ($1, $2, $3, $4)",
                )
                .bind(identity_id)
                .bind("B14测试配送员")
                .bind(phone)
                .bind(courier_archive_status)
                .execute(admin)
                .await
                .expect("seed courier archive");
            }
            if with_group && *kind == "salesperson" {
                let group_id: i64 = sqlx::query_scalar(
                    "INSERT INTO permission_groups (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope, permissions, can_view_cost, months_limit) \
                     VALUES ($1, true, '{}', 'self', 'own', $2, false, NULL) RETURNING id",
                )
                .bind(unique_name("b14pg"))
                .bind(group_perms.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
                .fetch_one(admin)
                .await
                .expect("seed permission group");
                self.groups.push(group_id);
                sqlx::query(
                    "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)",
                )
                .bind(identity_id)
                .bind(unique_name("b14login"))
                .bind(b2b_core::auth::hash_password("B14-not-used-pw").expect("hash pw"))
                .bind(group_id)
                .execute(admin)
                .await
                .expect("seed group credential link");
            }
        }
        (user_id, identity_ids)
    }

    /// 只清理本次创建的会话与微信绑定行；合成 `users`/`identities` 因 append-only `audit_logs`
    /// 外键引用保留（openid 与手机号均为每次运行随机生成，不会与后续运行冲突）。
    async fn cleanup(self, admin: &PgPool) {
        if !self.openids.is_empty() {
            sqlx::query("DELETE FROM wechat_user_bindings WHERE openid = ANY($1)")
                .bind(&self.openids)
                .execute(admin)
                .await
                .expect("cleanup wechat bindings");
        }
        if !self.users.is_empty() {
            sqlx::query("DELETE FROM sessions WHERE user_id = ANY($1)")
                .bind(&self.users)
                .execute(admin)
                .await
                .expect("cleanup sessions");
        }
    }
}

async fn post_mini(router: &Router, body: Value) -> (StatusCode, HeaderMap, Value, String) {
    let raw = body.to_string();
    let (status, headers, value) = m1c::send_raw(
        router,
        Method::POST,
        "/api/v1/auth/mini/login",
        None,
        None,
        &[],
        Some(raw.into_bytes()),
    )
    .await;
    let rendered = value.to_string();
    (status, headers, value, rendered)
}

async fn assert_session_identity(
    router: &Router,
    token: &str,
    identity_id: i64,
    kind: &str,
) -> Value {
    let (status, _, me) = m1c::send_raw(
        router,
        Method::GET,
        "/api/v1/auth/me",
        Some(token),
        None,
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "会话调用 /auth/me 失败：{me}");
    assert_eq!(me["identity_id"], json!(identity_id));
    assert_eq!(me["identity_kind"], json!(kind));
    me
}

async fn binding_row(
    admin: &PgPool,
    app_id: &str,
    openid: &str,
) -> Option<(i64, i64, Option<String>)> {
    sqlx::query_as(
        "SELECT user_id, identity_id, unionid FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
    )
    .bind(app_id)
    .bind(openid)
    .fetch_optional(admin)
    .await
    .expect("query binding row")
}

async fn session_count(admin: &PgPool, user_id: i64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(admin)
        .await
        .expect("count sessions")
}

async fn recent_audit_blob(admin: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT COALESCE(string_agg(COALESCE(before_data::text, '') || ' ' || COALESCE(after_data::text, '') || ' ' || COALESCE(actor_identity, ''), ' '), '') \
         FROM audit_logs WHERE created_at > now() - interval '10 minutes' AND action = 'auth.mini_login'",
    )
    .fetch_one(admin)
    .await
    .expect("read audit blob")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn prod_phone_only_fail_closed_and_code2session_first_bind_relogin_session() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let phone = next_phone();
    let (user_id, identity_ids) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &phone,
            false,
            &[],
            "active",
        )
        .await;
    let customer_identity = identity_ids[0];
    let start_max_audit_id: i64 = sqlx::query_scalar("SELECT COALESCE(max(id), 0) FROM audit_logs")
        .fetch_one(&fx.admin)
        .await
        .expect("start max audit id");
    let synthetic_user_openid: String =
        sqlx::query_scalar("SELECT openid FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_one(&fx.admin)
            .await
            .expect("user openid");

    // 1) 生产手机号直登（含空 body、空 code）全部 403 fail-closed。
    for body in [
        json!({"phone": phone}),
        json!({}),
        json!({"code": "", "phone": phone}),
        json!({"code": "   ", "phone": phone}),
    ] {
        let (status, _, resp, _) = post_mini(&fx.prod, body).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "生产手机号直登必须 403：{resp}"
        );
        assert_eq!(resp["code"], "FORBIDDEN");
    }
    assert_eq!(session_count(&fx.admin, user_id).await, 0);

    let server = mock_wechat_server();

    // 2) 未绑定 openid 只传 code（不带手机号）-> 422 未绑定手机号，不写绑定、不发会话。
    let openid = tr.openid("bindflow");
    let sk1 = "sk-B14-SECRET-111111111111111111";
    let sk2 = "sk-B14-SECRET-222222222222222222";
    let sk3 = "sk-B14-SECRET-333333333333333333";
    server.push_code_session("code-b14-first-nophone", &openid, sk1, Some("union-1"));
    let (status, _, resp, raw) =
        post_mini(&fx.prod, json!({"code": "code-b14-first-nophone"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{resp}");
    assert_eq!(resp["code"], "WECHAT_PHONE_UNBOUND");
    assert!(resp.get("token").is_none());
    assert!(!raw.contains(&openid) && !raw.contains(sk1));
    assert!(binding_row(&fx.admin, &fx.app_id, &openid).await.is_none());
    assert_eq!(session_count(&fx.admin, user_id).await, 0);

    // 3) 未绑定 openid + 已验证手机号（getPhoneNumber 动态码）首次绑定 -> 200 写绑定并发会话。
    server.push_code_session("code-b14-bind-2", &openid, sk2, Some("union-bind"));
    server.push_phone_ok("pcode-b14-ok-1", &phone);
    let (status, _, resp, raw) = post_mini(
        &fx.prod,
        json!({"code": "code-b14-bind-2", "phone_code": "pcode-b14-ok-1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "首次绑定失败：{resp}");
    assert_eq!(resp["identity_kind"], "customer");
    assert_eq!(resp["identity_id"], json!(customer_identity));
    assert_eq!(resp["expires_in_seconds"], json!(43_200));
    let token1 = resp["token"].as_str().expect("token").to_owned();
    assert_session_identity(&fx.prod, &token1, customer_identity, "customer").await;
    assert!(!raw.contains(sk2), "响应不得泄露 session_key");

    let row = binding_row(&fx.admin, &fx.app_id, &openid)
        .await
        .expect("binding exists after first bind");
    assert_eq!(row.0, user_id);
    assert_eq!(row.1, customer_identity);
    assert_eq!(row.2.as_deref(), Some("union-bind"));

    // `users.openid` 合成值不被污染。
    let after_openid: String = sqlx::query_scalar("SELECT openid FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&fx.admin)
        .await
        .expect("user openid after");
    assert_eq!(after_openid, synthetic_user_openid);

    // 4) 再次 wx.login 只传 code 即可静默登录到已绑定身份，unionid 更新，不产生第二行绑定。
    server.push_code_session("code-b14-relogin-3", &openid, sk3, Some("union-updated"));
    let (status, _, resp3, raw3) = post_mini(&fx.prod, json!({"code": "code-b14-relogin-3"})).await;
    assert_eq!(status, StatusCode::OK, "{raw3}");
    assert_eq!(resp3["identity_id"], json!(customer_identity));
    assert_eq!(resp3["identity_kind"], "customer");
    let token3 = resp3["token"].as_str().expect("token3").to_owned();
    assert_ne!(token1, token3);
    assert_session_identity(&fx.prod, &token3, customer_identity, "customer").await;

    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
    )
    .bind(&fx.app_id)
    .bind(&openid)
    .fetch_one(&fx.admin)
    .await
    .expect("count binding");
    assert_eq!(count, 1);
    let updated_union: Option<String> = sqlx::query_scalar(
        "SELECT unionid FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
    )
    .bind(&fx.app_id)
    .bind(&openid)
    .fetch_one(&fx.admin)
    .await
    .expect("unionid");
    assert_eq!(updated_union.as_deref(), Some("union-updated"));

    // 5) 审计真实落库（含成功与未绑手机号失败），且严格符合 auth.mini_login 白名单 DTO，不泄露秘密。
    let audit_rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT result, after_data FROM audit_logs WHERE id > $1 AND action = 'auth.mini_login' ORDER BY id",
    )
    .bind(start_max_audit_id)
    .fetch_all(&fx.admin)
    .await
    .expect("fetch auth.mini_login audits");
    assert!(
        audit_rows.iter().any(|(r, _)| r == "ok") && audit_rows.iter().any(|(r, _)| r == "failed"),
        "应同时写入成功与失败审计：{audit_rows:?}"
    );
    for (result, after) in &audit_rows {
        let projected = b2b_modules::settings_audit::project_config_audit_payload(
            "auth.mini_login",
            result,
            &chrono::Utc::now(),
            None,
            Some(after),
        )
        .expect("auth.mini_login 属于闭集动作");
        assert_eq!(
            projected["kind"], "auth.mini_login",
            "审计 E8 投影不得落 legacy_unparsed：{projected}"
        );
    }
    let audit_blob = recent_audit_blob(&fx.admin).await;
    for secret in [
        sk1,
        sk2,
        sk3,
        "b14-test-miniprogram-app-secret",
        openid.as_str(),
        phone.as_str(),
    ] {
        assert!(
            !audit_blob.contains(secret),
            "审计泄露 {secret}：{audit_blob}"
        );
    }

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn prod_plaintext_phone_with_code_never_binds_or_takes_over() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let victim_phone = next_phone();
    let (victim_user, victim_ids) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active"), ("salesperson", "active")],
            &victim_phone,
            true,
            &["order.view", "sales.edit"],
            "active",
        )
        .await;
    let _victim_sales_id = victim_ids[1];
    let server = mock_wechat_server();

    // 攻击者用自己的有效微信 code + 受害者明文手机号 -> 一律不得绑号/登录。
    let mut attack_openids = Vec::new();
    for i in 0..2 {
        let openid = tr.openid(&format!("plainatk{i}"));
        attack_openids.push(openid.clone());
        for attempt in 0..2 {
            let code = format!("code-plain-attack-{i}-{attempt}");
            server.push_code_session(&code, &openid, &format!("sk-plain-{i}-{attempt}"), None);
            let (status, _, resp, _) =
                post_mini(&fx.prod, json!({"code": code, "phone": victim_phone})).await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "生产明文手机号不得直接绑号：{resp}"
            );
            assert_eq!(resp["code"], "WECHAT_PHONE_UNBOUND");
            assert!(resp.get("token").is_none());
        }
        assert!(binding_row(&fx.admin, &fx.app_id, &openid).await.is_none());
    }

    // 带 code 但 code2Session 失败：绝不回退按受害者手机号直登（生产与非生产都不回退）。
    for (i, router) in [&fx.prod, &fx.dev].into_iter().enumerate() {
        let openid = tr.openid(&format!("nofallback-{i}"));
        let code = format!("code-nofallback-{i}");
        server.push_code_err(&code, 40029, "invalid code SECRET-ERRMSG-FRAGMENT");
        let (status, _, resp, raw) =
            post_mini(router, json!({"code": code, "phone": victim_phone})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{raw}");
        assert_eq!(resp["code"], "AUTH_MINI_CODE_INVALID");
        assert!(resp.get("token").is_none());
        assert!(
            !raw.contains("SECRET-ERRMSG-FRAGMENT"),
            "不得透传微信 errmsg：{raw}"
        );
        assert!(!raw.contains("40029"), "不得透出微信 errcode：{raw}");
        assert!(binding_row(&fx.admin, &fx.app_id, &openid).await.is_none());
    }
    assert_eq!(session_count(&fx.admin, victim_user).await, 0);

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn code2session_transport_and_json_failures_return_fixed_401() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let server = mock_wechat_server();

    server.push_code("code-http-500", 500, "upstream internal failure sk-LEAK");
    server.push_code("code-bad-json", 200, "not-json sk-LEAK");
    server.push_code(
        "code-empty-sk",
        200,
        r#"{"openid":"o_empty","session_key":""}"#,
    );
    server.push_code("code-redirect", 302, r#"{"openid":"x","session_key":"y"}"#);

    for code in [
        "code-http-500",
        "code-bad-json",
        "code-empty-sk",
        "code-redirect",
    ] {
        let (status, _, resp, raw) = post_mini(&fx.prod, json!({"code": code})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{code}: {raw}");
        assert_eq!(resp["code"], "AUTH_MINI_CODE_INVALID");
        assert_eq!(resp["message"], "小程序登录凭证无效，请重新登录");
        assert!(!raw.contains("sk-LEAK"));
    }

    // phone_code（getPhoneNumber）换号失败同样固定 401，不写绑定。
    let openid = tr.openid("phoneerr");
    server.push_code_session("code-phone-err", &openid, "sk-phone-err", None);
    server.push_phone_err(
        "pcode-invalid",
        40029,
        "phone code invalid LEAK-PHONE-ERRMSG",
    );
    let (status, _, resp, raw) = post_mini(
        &fx.prod,
        json!({"code": "code-phone-err", "phone_code": "pcode-invalid"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(resp["code"], "AUTH_MINI_CODE_INVALID");
    assert!(!raw.contains("LEAK-PHONE-ERRMSG"));
    assert!(binding_row(&fx.admin, &fx.app_id, &openid).await.is_none());

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn unbound_phone_without_existing_identity_is_rejected_without_auto_provisioning() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let server = mock_wechat_server();

    // 1) 非生产未绑 openid 且不传任何手机号 -> 422 WECHAT_PHONE_UNBOUND。
    let o1 = tr.openid("unb1");
    server.push_code_session("code-unb-dev-1", &o1, "sk-unb-1", None);
    let (status, _, resp, _) = post_mini(&fx.dev, json!({"code": "code-unb-dev-1"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp["code"], "WECHAT_PHONE_UNBOUND");

    // 2) 未绑定手机号（库内没有任何 users/identities）-> 422，且绝不自动建客户账号。
    let fresh_phone = next_phone();
    let o2 = tr.openid("unb2");
    server.push_code_session("code-unb-dev-2", &o2, "sk-unb-2", None);
    let (status, _, resp, _) = post_mini(
        &fx.dev,
        json!({"code": "code-unb-dev-2", "phone": fresh_phone}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp["code"], "WECHAT_PHONE_UNBOUND");
    assert!(binding_row(&fx.admin, &fx.app_id, &o2).await.is_none());
    let user_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE phone = $1)")
            .bind(&fresh_phone)
            .fetch_one(&fx.admin)
            .await
            .expect("check user exists");
    assert!(!user_exists, "B-14 首次绑号不得为未开通手机号自动建号");

    // 3) 生产环境即使拿到微信服务端验证手机号，若该手机号未在系统开通身份也拒绝绑号。
    let prod_fresh_phone = next_phone();
    let o3 = tr.openid("unb3");
    server.push_code_session("code-unb-prod-3", &o3, "sk-unb-3", None);
    server.push_phone_ok("pcode-unb-prod-3", &prod_fresh_phone);
    let (status, _, resp, _) = post_mini(
        &fx.prod,
        json!({"code": "code-unb-prod-3", "phone_code": "pcode-unb-prod-3"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp["code"], "WECHAT_PHONE_UNBOUND");
    assert!(binding_row(&fx.admin, &fx.app_id, &o3).await.is_none());

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn binds_existing_customer_salesperson_and_courier_roles() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let server = mock_wechat_server();

    // 客户：纯 customer。
    let p_cust = next_phone();
    let (cust_uid, cust_ids) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &p_cust,
            false,
            &[],
            "active",
        )
        .await;
    // 业务员：salesperson + customer 双身份（允许组合）+ 权限组。
    let p_sales = next_phone();
    let (sales_uid, sales_ids) = tr
        .seed_user(
            &fx.admin,
            &[("salesperson", "active"), ("customer", "active")],
            &p_sales,
            true,
            &["order.view", "sales.edit"],
            "active",
        )
        .await;
    let sales_identity = sales_ids[0];
    // 配送员：纯 courier + 档案。
    let p_courier = next_phone();
    let (cour_uid, cour_ids) = tr
        .seed_user(
            &fx.admin,
            &[("courier", "active")],
            &p_courier,
            false,
            &[],
            "active",
        )
        .await;
    let cour_identity = cour_ids[0];

    // 非生产：code + 已有明文手机号首次绑定。
    let dev_cases = [
        (
            "code-bind-cust",
            p_cust.as_str(),
            "b14open-bind-cust",
            cust_ids[0],
            "customer",
            cust_uid,
        ),
        (
            "code-bind-sales",
            p_sales.as_str(),
            "b14open-bind-sales",
            sales_identity,
            "salesperson",
            sales_uid,
        ),
        (
            "code-bind-cour",
            p_courier.as_str(),
            "b14open-bind-cour",
            cour_identity,
            "courier",
            cour_uid,
        ),
    ];
    for (code, phone, oid_raw, expected_id, expected_kind, _) in dev_cases {
        let oid = format!("{oid_raw}-{}", m1c::run_tag());
        tr.openids.push(oid.clone());
        server.push_code_session(code, &oid, &format!("sk-{code}"), Some("u-shared"));
        let (status, _, resp, _) = post_mini(&fx.dev, json!({"code": code, "phone": phone})).await;
        assert_eq!(status, StatusCode::OK, "{expected_kind} 绑定失败：{resp}");
        assert_eq!(resp["identity_id"], json!(expected_id));
        assert_eq!(resp["identity_kind"], expected_kind);
        if expected_kind == "salesperson" {
            assert_eq!(resp["permissions"], json!(["order.view", "sales.edit"]));
            assert_eq!(resp["data_scope"]["salesperson_scope"], "self");
        }
        let token = resp["token"].as_str().expect("token").to_owned();
        assert_session_identity(&fx.dev, &token, expected_id, expected_kind).await;
        assert_eq!(resp["identity_kind"], expected_kind);
        // 同 code 换成生产路由重放：openid 已绑定时直接按 code 登录成功（不再依赖手机号直登）。
        let code_prod = format!("{code}-silent-prod");
        server.push_code_session(&code_prod, &oid, &format!("sk-{code_prod}"), None);
        let (status_p, _, resp_p, _) = post_mini(&fx.prod, json!({"code": code_prod})).await;
        assert_eq!(
            status_p,
            StatusCode::OK,
            "绑定后生产 code 静默登录失败：{resp_p}"
        );
        assert_eq!(resp_p["identity_id"], json!(expected_id));
        assert_eq!(resp_p["identity_kind"], expected_kind);
        assert_session_identity(
            &fx.prod,
            resp_p["token"].as_str().expect("prod token"),
            expected_id,
            expected_kind,
        )
        .await;
    }

    // 生产首次绑定业务员/配送员走 getPhoneNumber 动态码换号 -> 允许绑定对应三端身份。
    for (idx, (phone, oid_label, expected_kind)) in [
        (p_sales.clone(), "prod-sales", "salesperson"),
        (p_courier.clone(), "prod-cour", "courier"),
    ]
    .into_iter()
    .enumerate()
    {
        let oid = tr.openid(oid_label);
        let code = format!("code-prod-role-{idx}");
        let pc = format!("pcode-prod-role-{idx}");
        server.push_code_session(&code, &oid, "sk-prod-role-secret", None);
        server.push_phone_ok(&pc, &phone);
        let (status, _, resp, _) =
            post_mini(&fx.prod, json!({"code": code, "phone_code": pc})).await;
        assert_eq!(status, StatusCode::OK, "生产三端手机号换号绑定失败：{resp}");
        assert_eq!(resp["identity_kind"], expected_kind);
        let bound_uid: i64 = sqlx::query_scalar(
            "SELECT user_id FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
        )
        .bind(&fx.app_id)
        .bind(&oid)
        .fetch_one(&fx.admin)
        .await
        .expect("bound user");
        if idx == 0 {
            assert_eq!(bound_uid, sales_uid);
        } else {
            assert_eq!(bound_uid, cour_uid);
        }
    }

    assert!(session_count(&fx.admin, cust_uid).await >= 2);
    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn binding_conflicts_on_already_bound_openid_with_different_phone() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let server = mock_wechat_server();

    let p_a = next_phone();
    let (uid_a, ids_a) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &p_a,
            false,
            &[],
            "active",
        )
        .await;
    let p_b = next_phone();
    let (uid_b, _) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &p_b,
            false,
            &[],
            "active",
        )
        .await;

    let oid = tr.openid("conflict-open");
    server.push_code_session("code-c-bind-a", &oid, "sk-ca", None);
    let (status, _, resp, _) =
        post_mini(&fx.dev, json!({"code": "code-c-bind-a", "phone": p_a})).await;
    assert_eq!(status, StatusCode::OK, "预绑定失败：{resp}");

    // 同手机号携带重登：200 幂等成功。
    server.push_code_session("code-c-same-phone", &oid, "sk-c2", None);
    let (status, _, resp, _) =
        post_mini(&fx.prod, json!({"code": "code-c-same-phone", "phone": p_a})).await;
    assert_eq!(status, StatusCode::OK, "同手机号核对应通过：{resp}");
    assert_eq!(resp["identity_id"], json!(ids_a[0]));

    // 不同账号手机号：409 冲突，绑定归属不变、B 无会话。
    let mut codes = Vec::new();
    for (i, phone_val) in [json!(p_b), json!(next_phone())].into_iter().enumerate() {
        let code = format!("code-c-conflict-{i}");
        server.push_code_session(&code, &oid, &format!("sk-cc-{i}"), None);
        codes.push(code);
        let (status, _, resp, raw) =
            post_mini(&fx.prod, json!({"code": codes[i], "phone": phone_val})).await;
        assert_eq!(status, StatusCode::CONFLICT, "冲突场景应 409：{raw}");
        assert_eq!(resp["code"], "WECHAT_BINDING_CONFLICT");
        assert!(resp.get("token").is_none());
        assert!(
            resp.get("current_status").is_none(),
            "非状态冲突不返回 current_status"
        );
    }

    // 生产换号结果为 B 手机号：同样 409 冲突。
    server.push_code_session("code-c-conflict-pcode", &oid, "sk-cp", None);
    server.push_phone_ok("pcode-c-conflict", &p_b);
    let (status, _, resp, _) = post_mini(
        &fx.prod,
        json!({"code": "code-c-conflict-pcode", "phone_code": "pcode-c-conflict"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(resp["code"], "WECHAT_BINDING_CONFLICT");

    let after = binding_row(&fx.admin, &fx.app_id, &oid)
        .await
        .expect("binding");
    assert_eq!(after.0, uid_a);
    assert_eq!(after.1, ids_a[0]);
    assert_eq!(session_count(&fx.admin, uid_b).await, 0);

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn role_and_status_guards_roll_back_binding_and_deny_sessions() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let server = mock_wechat_server();

    // (标签, 身份组合, 是否带权限组, 配送员档案状态, 期望 HTTP, 期望 code)
    type GuardCase<'a> = (
        &'a str,
        Vec<(&'a str, &'a str)>,
        bool,
        &'a str,
        StatusCode,
        &'a str,
    );
    let cases: Vec<GuardCase<'_>> = vec![
        (
            "disabled-cust",
            vec![("customer", "disabled")],
            false,
            "active",
            StatusCode::FORBIDDEN,
            "IDENTITY_DISABLED",
        ),
        (
            "disabled-sales",
            vec![("salesperson", "disabled")],
            true,
            "active",
            StatusCode::FORBIDDEN,
            "IDENTITY_DISABLED",
        ),
        (
            "no-group-sales",
            vec![("salesperson", "active")],
            false,
            "active",
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
        ),
        (
            "disabled-cour-archive",
            vec![("courier", "active")],
            false,
            "disabled",
            StatusCode::FORBIDDEN,
            "IDENTITY_DISABLED",
        ),
        (
            "disabled-cour-identity",
            vec![("courier", "disabled")],
            false,
            "active",
            StatusCode::FORBIDDEN,
            "IDENTITY_DISABLED",
        ),
        (
            "staff-only",
            vec![("staff", "active")],
            false,
            "active",
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
        ),
        (
            "staff-customer-mix",
            vec![("staff", "active"), ("customer", "active")],
            false,
            "active",
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
        ),
        (
            "courier-cust-mix",
            vec![("courier", "active"), ("customer", "active")],
            false,
            "active",
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
        ),
    ];

    for (idx, (label, kinds, with_group, courier_status, want_status, want_code)) in
        cases.into_iter().enumerate()
    {
        let phone = next_phone();
        let (user_id, _) = tr
            .seed_user(
                &fx.admin,
                &kinds,
                &phone,
                with_group,
                &["order.view"],
                courier_status,
            )
            .await;
        let oid = tr.openid(label);
        let code = format!("code-guard-{idx}");
        server.push_code_session(&code, &oid, &format!("sk-guard-{idx}"), None);
        let (status, _, resp, _) = post_mini(&fx.dev, json!({"code": code, "phone": phone})).await;
        assert_eq!(status, want_status, "{label} 状态码不符：{resp}");
        assert_eq!(resp["code"], want_code, "{label} 错误码不符：{resp}");
        assert!(resp.get("token").is_none());
        assert!(
            binding_row(&fx.admin, &fx.app_id, &oid).await.is_none(),
            "{label} 失败时事务回滚，不得残留绑定行"
        );
        assert_eq!(
            session_count(&fx.admin, user_id).await,
            0,
            "{label} 不得签发会话"
        );
    }

    // 已绑定后身份被停用：后续微信静默登录同样 403 IDENTITY_DISABLED，不下发会话。
    let phone = next_phone();
    let (uid, _) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &phone,
            false,
            &[],
            "active",
        )
        .await;
    let oid = tr.openid("disabled-after-bind");
    server.push_code_session("code-before-disable", &oid, "sk-before-dis", None);
    let (status, _, resp, _) = post_mini(&fx.prod, json!({"code": "code-before-disable"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp["code"], "WECHAT_PHONE_UNBOUND");
    // 先用非生产绑上。
    server.push_code_session("code-before-disable-2", &oid, "sk-before-dis2", None);
    let (status, _, resp, _) = post_mini(
        &fx.dev,
        json!({"code": "code-before-disable-2", "phone": phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp}");
    let sessions_before = session_count(&fx.admin, uid).await;
    sqlx::query("UPDATE identities SET status = 'disabled' WHERE user_id = $1")
        .bind(uid)
        .execute(&fx.admin)
        .await
        .expect("disable identity");
    server.push_code_session("code-after-disable", &oid, "sk-after-dis", None);
    let (status, _, resp, _) = post_mini(&fx.prod, json!({"code": "code-after-disable"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(resp["code"], "IDENTITY_DISABLED");
    assert_eq!(session_count(&fx.admin, uid).await, sessions_before);

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn replayed_code_and_concurrent_first_bind_resolve_without_500_or_duplicate() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let server = mock_wechat_server();

    // 1) 同一 code 重放：第一次成功，第二次微信返回 40163（code been used）-> 401，绑定不重复。
    let phone_a = next_phone();
    let (uid_a, ids_a) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &phone_a,
            false,
            &[],
            "active",
        )
        .await;
    let oid_replay = tr.openid("replay");
    server.push_code_session("code-replay-clean", &oid_replay, "sk-rc1", None);
    server.push_phone_ok("pcode-replay-clean", &phone_a);
    let (status1, _, resp1, _) = post_mini(
        &fx.prod,
        json!({"code": "code-replay-clean", "phone_code": "pcode-replay-clean"}),
    )
    .await;
    assert_eq!(status1, StatusCode::OK, "{resp1}");
    // 第二次提交同一个 code（微信端已失效）。
    server.push_code_err("code-replay-clean", 40163, "code been used LEAK-40163");
    let (status2, _, resp2, raw2) = post_mini(
        &fx.prod,
        json!({"code": "code-replay-clean", "phone_code": "pcode-replay-clean2"}),
    )
    .await;
    assert_eq!(status2, StatusCode::UNAUTHORIZED, "{raw2}");
    assert_eq!(resp2["code"], "AUTH_MINI_CODE_INVALID");
    assert!(!raw2.contains("LEAK-40163"));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
    )
    .bind(&fx.app_id)
    .bind(&oid_replay)
    .fetch_one(&fx.admin)
    .await
    .expect("count bindings after replay");
    assert_eq!(count, 1);
    let row = binding_row(&fx.admin, &fx.app_id, &oid_replay)
        .await
        .expect("binding");
    assert_eq!((row.0, row.1), (uid_a, ids_a[0]));
    assert_eq!(
        session_count(&fx.admin, uid_a).await,
        1,
        "重放失败不得多签会话"
    );

    // 2) 两个不同 code（同 openid）并发绑到两个不同账号：一个 200 成功，另一个 409 冲突（绝不 500）。
    let phone_b = next_phone();
    let (uid_b, _) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &phone_b,
            false,
            &[],
            "active",
        )
        .await;
    let oid_race = tr.openid("race-diff");
    let code_r1 = format!("code-race-a-{}", m1c::run_tag());
    let code_r2 = format!("code-race-b-{}", m1c::run_tag());
    server.push_code_session(&code_r1, &oid_race, "sk-race-a", None);
    server.push_code_session(&code_r2, &oid_race, "sk-race-b", None);
    let ((st_a, _, _, _), (st_b, _, _, _)) = tokio::join!(
        post_mini(&fx.dev, json!({"code": code_r1, "phone": phone_a})),
        post_mini(&fx.dev, json!({"code": code_r2, "phone": phone_b})),
    );
    let statuses = [st_a, st_b];
    assert!(
        statuses.contains(&StatusCode::OK),
        "并发至少一方成功：{statuses:?}"
    );
    assert!(
        statuses.contains(&StatusCode::CONFLICT),
        "并发不同归属必须另一方 409 冲突：{statuses:?}"
    );
    let race_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
    )
    .bind(&fx.app_id)
    .bind(&oid_race)
    .fetch_one(&fx.admin)
    .await
    .expect("count race binding");
    assert_eq!(race_count, 1, "并发只能落一行绑定");
    let winner = binding_row(&fx.admin, &fx.app_id, &oid_race)
        .await
        .expect("winner binding");
    assert!(winner.0 == uid_a || winner.0 == uid_b);

    // 3) 同 openid 并发绑到同一账号同一手机号：双方 200，仍只有一行绑定。
    let oid_race_same = tr.openid("race-same");
    let code_s1 = format!("code-race-s1-{}", m1c::run_tag());
    let code_s2 = format!("code-race-s2-{}", m1c::run_tag());
    server.push_code_session(&code_s1, &oid_race_same, "sk-rs1", None);
    server.push_code_session(&code_s2, &oid_race_same, "sk-rs2", None);
    let ((st1, _, _, _), (st2, _, _, _)) = tokio::join!(
        post_mini(&fx.dev, json!({"code": code_s1, "phone": phone_a})),
        post_mini(&fx.dev, json!({"code": code_s2, "phone": phone_a})),
    );
    assert_eq!(st1, StatusCode::OK, "同账号并发 1 应成功");
    assert_eq!(st2, StatusCode::OK, "同账号并发 2 应成功");
    let same_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
    )
    .bind(&fx.app_id)
    .bind(&oid_race_same)
    .fetch_one(&fx.admin)
    .await
    .expect("count same race");
    assert_eq!(same_count, 1);

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn same_code_rate_limit_returns_429_and_traces_never_leak_secrets() {
    let fx = fixtures().await;
    let tr = Track::new();
    let server = mock_wechat_server();
    let unique_code = format!("code-rate-limit-{}", m1c::run_tag());
    // 只排 1 条微信失败响应（后续若真打到微信也会走默认 invalid code），前 10 次均 401，第 11 次 429。
    for _ in 0..12 {
        server.push_code_err(&unique_code, 40029, "rate-code-errmsg-should-not-leak");
    }

    let (buf, _guard) = m1c::capture_logs();
    for i in 1..=11 {
        let (status, headers, resp, raw) = post_mini(&fx.prod, json!({"code": unique_code})).await;
        if i <= 10 {
            assert_eq!(status, StatusCode::UNAUTHORIZED, "第 {i} 次应 401：{raw}");
            assert_eq!(resp["code"], "AUTH_MINI_CODE_INVALID");
        } else {
            assert_eq!(
                status,
                StatusCode::TOO_MANY_REQUESTS,
                "第 11 次应 429：{raw}"
            );
            assert_eq!(resp["code"], "RATE_LIMITED");
            assert!(
                headers.get("retry-after").is_some(),
                "429 应带 Retry-After 头"
            );
            assert!(resp["retry_after_seconds"].as_u64().unwrap_or(0) > 0);
        }
        assert!(!raw.contains("rate-code-errmsg-should-not-leak"));
    }
    drop(_guard);
    let logs = String::from_utf8_lossy(&buf.lock().expect("log buffer")).into_owned();
    assert!(!logs.contains(&unique_code), "日志不得含明文 code：{logs}");

    let plaintext_in_counters: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM rate_limit_counters WHERE subject LIKE '%' || $1 || '%')",
    )
    .bind(&unique_code)
    .fetch_one(&fx.admin)
    .await
    .expect("check rate limit subject plaintext");
    assert!(
        !plaintext_in_counters,
        "rate_limit_counters 不得存明文 code"
    );

    fx.close(tr).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "需要真库（CI sqlx 专步 --include-ignored 执行）"]
async fn non_prod_phone_only_login_unchanged_and_never_writes_binding() {
    let fx = fixtures().await;
    let mut tr = Track::new();
    let phone = next_phone();
    let (uid, ids) = tr
        .seed_user(
            &fx.admin,
            &[("customer", "active")],
            &phone,
            false,
            &[],
            "active",
        )
        .await;

    let (status, _, resp, _) = post_mini(&fx.dev, json!({"phone": phone})).await;
    assert_eq!(status, StatusCode::OK, "非生产手机号直登保持可用：{resp}");
    assert_eq!(resp["identity_id"], json!(ids[0]));
    assert_eq!(resp["identity_kind"], "customer");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM wechat_user_bindings WHERE user_id = $1")
            .bind(uid)
            .fetch_one(&fx.admin)
            .await
            .expect("count bindings");
    assert_eq!(count, 0, "纯手机号直登不写微信绑定表");

    let (status, _, resp, _) = post_mini(&fx.dev, json!({"phone": "abc"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp["code"], "VALIDATION_FAILED");

    fx.close(tr).await;
}
