//! 配置中心 M1 测试共享夹具（仅被 tests/ 下的测试二进制以 `mod` 引用，不是独立 test target）。
#![allow(dead_code, clippy::too_many_arguments)]

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::payment::{
    DynamicEnvGatewayKind, DynamicPaymentGateway, HttpRequest, HttpResponse, WechatGateway,
    WechatHttpTransport, WechatpayConfig,
};
use b2b_adapters::pg::PgAdapter;
use b2b_core::auth::{hash_password, session_token_hash};
use b2b_core::settings_config::{PlatformKeyRuntime, WriteFenceMode, far_future_retired_after};
use b2b_core::{AppError, BoxFuture, SecretCipher};
use b2b_modules::settings_config::EnvLeaseDefaults;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

pub const PASSWORD: &str = "B3-settings-pass";
pub const M1_CODE: &str = "settings.credentials.manage";
pub const APIV3_KEY: &str = "0123456789abcdef0123456789abcdef";
pub const APIV3_PREV_KEY: &str = "fedcba9876543210fedcba9876543210";
pub const TEST_MASTER_KEY: [u8; 32] = [7u8; 32];

pub static DB_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn app_database_url() -> String {
    std::env::var("B2B_TEST_DATABASE_URL").expect("必须设置 B2B_TEST_DATABASE_URL")
}

pub fn migrator_database_url() -> String {
    std::env::var("B2B_TEST_MIGRATOR_DATABASE_URL")
        .or_else(|_| std::env::var("B2B_TEST_OWNER_DATABASE_URL"))
        .unwrap_or_else(|_| admin_database_url())
}

pub fn admin_database_url() -> String {
    if let Ok(url) = std::env::var("B2B_TEST_ADMIN_DATABASE_URL") {
        if !url.trim().is_empty() {
            return url;
        }
    }
    let app = app_database_url();
    let db_part = app.rsplit('/').next().unwrap_or("b2b_ci");
    let db_name = db_part.split('?').next().unwrap_or("b2b_ci");
    format!("postgres://postgres:ci_only_not_a_secret@localhost:5432/{db_name}")
}

pub async fn admin_pool() -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(12)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&admin_database_url())
        .await
        .expect("连接管理库")
}

/// 内存 tracing WARN 日志捕获器（断言 readiness 结构化告警字段用）。
#[derive(Clone)]
pub struct CapturedLogWriter(pub std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("日志缓冲锁").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogWriter {
    type Writer = CapturedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

pub fn capture_logs() -> (
    std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    tracing::subscriber::DefaultGuard,
) {
    let buffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .with_writer(CapturedLogWriter(std::sync::Arc::clone(&buffer)))
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    (buffer, guard)
}

pub fn run_tag() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(SEQ.fetch_add(1, Ordering::Relaxed));
    let pid = u128::from(std::process::id());
    let mixed = nanos
        .wrapping_add(pid.wrapping_mul(1_000_003))
        .wrapping_add(seq.wrapping_mul(97_409));
    format!("{:012}", mixed % 1_000_000_000_000)
}

pub fn idem_key(prefix: &str) -> String {
    format!("m1-{prefix}-{}", run_tag())
}

pub async fn send_raw(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    idem: Option<&str>,
    extra_headers: &[(&str, &str)],
    raw: Option<Vec<u8>>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    if let Some(k) = idem {
        builder = builder.header("idempotency-key", k);
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = match raw {
        Some(bytes) => builder
            .header("content-type", "application/json")
            .body(Body::from(bytes))
            .expect("构造请求"),
        None => builder.body(Body::empty()).expect("构造请求"),
    };
    let resp = router.clone().oneshot(req).await.expect("oneshot 调用路由");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .expect("读响应体")
        .to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::String(text)),
    )
}

pub async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    idem: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (s, _, v) = send_raw(
        router,
        method,
        uri,
        token,
        idem,
        &[],
        body.map(|b| b.to_string().into_bytes()),
    )
    .await;
    (s, v)
}

pub async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, Some(token), None, None).await
}

pub fn assert_err_shape(body: &Value, expected_status_code: &str) {
    assert_eq!(
        body["code"].as_str(),
        Some(expected_status_code),
        "错误 code 不符：{body}"
    );
    assert!(
        body["request_id"].is_string() || body.get("request_id").is_some(),
        "错误响应应有 request_id：{body}"
    );
    assert!(
        body.get("reason_code").is_none(),
        "信封顶层不得有 reason_code：{body}"
    );
}

pub fn assert_two_key_details(details: &Value) {
    let arr = details.as_array().expect("details 为数组");
    assert!(!arr.is_empty(), "details 非空");
    for item in arr {
        let obj = item.as_object().expect("detail 为对象");
        assert!(
            obj.keys().all(|k| k == "field" || k == "reason") && obj.len() == 2,
            "非行级 detail 恰两键 field/reason（无 index）：{item}"
        );
        assert!(
            item.get("index").is_none(),
            "不得含 index 或 index:null：{item}"
        );
    }
}

/// E0-3 410 `details` 形状（R1.4/R4.0.1）：`clear` 行级条目恰 `{field:"clear",index,reason}` 三键，
/// 其余非行级条目（`group`/`query.group`/`values.<键>`）严格 `{field,reason}` 两键且无 `index`/`index:null`。
pub fn assert_legacy_shop_details(details: &Value) {
    let arr = details.as_array().expect("details 为数组");
    assert!(!arr.is_empty(), "details 非空");
    for item in arr {
        let obj = item.as_object().expect("detail 为对象");
        let field = obj
            .get("field")
            .and_then(Value::as_str)
            .expect("field 为字符串");
        assert_eq!(
            obj.get("reason").and_then(Value::as_str),
            Some("payment_fields_require_draft_publish_flow"),
            "E0-3 details reason 固定：{item}"
        );
        if field == "clear" {
            assert_eq!(obj.len(), 3, "clear 行级 detail 恰三键：{item}");
            assert!(
                obj.get("index").and_then(Value::as_u64).is_some(),
                "clear index 为整数：{item}"
            );
        } else {
            assert!(
                field == "group" || field == "query.group" || field.starts_with("values."),
                "非 clear 的 field 白名单：{item}"
            );
            assert_eq!(obj.len(), 2, "非行级 detail 恰两键（无 index）：{item}");
            assert!(
                obj.get("index").is_none(),
                "不得含 index 或 index:null：{item}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RSA 与回调报文工具（openssl CLI + libcrypto AES-256-GCM，不新增 crate）
// ---------------------------------------------------------------------------

struct RsaPair {
    dir: PathBuf,
    pub_pem: String,
}

fn rsa_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("b3-m1-rsa-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("建 RSA 临时目录");
        d
    })
    .clone()
}

pub fn rsa_priv_file(label: &str) -> PathBuf {
    rsa_dir().join(format!("{label}.pem"))
}

pub fn rsa_public_pem(label: &str) -> String {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(p) = map.lock().expect("锁").get(label) {
        return p.clone();
    }
    let file = rsa_priv_file(label);
    let status = Command::new("openssl")
        .args([
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
        ])
        .arg(&file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("执行 openssl genpkey");
    assert!(status.success(), "openssl genpkey 失败");
    let out = Command::new("openssl")
        .arg("pkey")
        .arg("-in")
        .arg(&file)
        .arg("-pubout")
        .output()
        .expect("执行 openssl pkey");
    assert!(out.status.success(), "openssl pkey 失败");
    let pem = String::from_utf8(out.stdout).expect("公钥 utf8");
    map.lock()
        .expect("锁")
        .insert(label.to_owned(), pem.clone());
    let _ = RsaPair {
        dir: rsa_dir(),
        pub_pem: String::new(),
    };
    pem
}

pub fn rsa_1024_public_pem() -> String {
    static PEM: OnceLock<String> = OnceLock::new();
    PEM.get_or_init(|| {
        let file = rsa_priv_file("weak1024");
        Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:1024",
                "-out",
            ])
            .arg(&file)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("openssl 1024 genpkey");
        let out = Command::new("openssl")
            .arg("pkey")
            .arg("-in")
            .arg(&file)
            .arg("-pubout")
            .output()
            .expect("openssl 1024 pkey");
        String::from_utf8(out.stdout).expect("1024 pub pem")
    })
    .clone()
}

pub fn rsa_pkcs1_public_pem(label: &str) -> String {
    let file = rsa_priv_file(label);
    let _ = rsa_public_pem(label);
    let out = Command::new("openssl")
        .arg("rsa")
        .arg("-in")
        .arg(&file)
        .arg("-RSAPublicKey_out")
        .output()
        .expect("openssl RSAPublicKey_out");
    assert!(out.status.success());
    String::from_utf8(out.stdout).expect("pkcs1 pem")
}

fn sign_bytes(priv_file: &Path, message: &[u8]) -> Vec<u8> {
    let mut child = Command::new("openssl")
        .arg("dgst")
        .arg("-sha256")
        .arg("-sign")
        .arg(priv_file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn openssl dgst");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(message)
        .expect("写签名原文");
    let out = child.wait_with_output().expect("wait openssl dgst");
    assert!(
        out.status.success(),
        "openssl 签名失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

const GCM_PY: &str = r#"
import sys, ctypes, ctypes.util, base64
lib = ctypes.CDLL(ctypes.util.find_library("crypto"))
lib.EVP_CIPHER_CTX_new.restype = ctypes.c_void_p
lib.EVP_aes_256_gcm.restype = ctypes.c_void_p
lib.EVP_EncryptInit_ex.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p]
lib.EVP_EncryptUpdate.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_int), ctypes.c_void_p, ctypes.c_int]
lib.EVP_EncryptFinal_ex.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_int)]
lib.EVP_CIPHER_CTX_ctrl.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_void_p]
lib.EVP_CIPHER_CTX_free.argtypes = [ctypes.c_void_p]
key, nonce, aad = sys.argv[1].encode(), sys.argv[2].encode(), sys.argv[3].encode()
pt = sys.stdin.buffer.read()
ctx = lib.EVP_CIPHER_CTX_new()
assert lib.EVP_EncryptInit_ex(ctx, lib.EVP_aes_256_gcm(), None, key, nonce) == 1
outlen = ctypes.c_int(0)
assert lib.EVP_EncryptUpdate(ctx, None, ctypes.byref(outlen), aad, len(aad)) == 1
buf = ctypes.create_string_buffer(len(pt) + 32)
assert lib.EVP_EncryptUpdate(ctx, buf, ctypes.byref(outlen), pt, len(pt)) == 1
n = outlen.value
assert lib.EVP_EncryptFinal_ex(ctx, ctypes.byref(buf, n), ctypes.byref(outlen)) == 1
n += outlen.value
tag = ctypes.create_string_buffer(16)
assert lib.EVP_CIPHER_CTX_ctrl(ctx, 0x10, 16, tag) == 1
lib.EVP_CIPHER_CTX_free(ctx)
sys.stdout.write(base64.b64encode(buf.raw[:n] + tag.raw).decode())
"#;

pub fn gcm_encrypt_b64(key: &str, nonce12: &str, aad: &str, plaintext: &str) -> String {
    assert_eq!(key.len(), 32);
    assert_eq!(nonce12.len(), 12);
    let mut child = Command::new("python3")
        .arg("-c")
        .arg(GCM_PY)
        .arg(key)
        .arg(nonce12)
        .arg(aad)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn python3 gcm");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(plaintext.as_bytes())
        .expect("写明文");
    let out = child.wait_with_output().expect("wait python3 gcm");
    assert!(
        out.status.success(),
        "python gcm 失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("b64 utf8")
        .trim()
        .to_owned()
}

/// 构造已加密且已签名的微信回调（lease 模式 RSA 签名消息与 `Wechatpay-Serial=key_id`）。
pub fn build_signed_callback(
    key_id: &str,
    key_label: &str,
    ts: i64,
    sign_nonce: &str,
    apiv3_key: &str,
    plaintext: &str,
    aad: &str,
    event_type: &str,
    envelope_id: &str,
) -> (Vec<u8>, Vec<(&'static str, String)>) {
    build_signed_callback_with_nonce12(
        key_id,
        key_label,
        ts,
        sign_nonce,
        "123456789012",
        apiv3_key,
        plaintext,
        aad,
        event_type,
        envelope_id,
    )
}

pub fn build_signed_callback_with_nonce12(
    key_id: &str,
    key_label: &str,
    ts: i64,
    sign_nonce: &str,
    resource_nonce12: &str,
    apiv3_key: &str,
    plaintext: &str,
    aad: &str,
    event_type: &str,
    envelope_id: &str,
) -> (Vec<u8>, Vec<(&'static str, String)>) {
    let _ = rsa_public_pem(key_label);
    let ct = gcm_encrypt_b64(apiv3_key, resource_nonce12, aad, plaintext);
    let envelope = json!({
        "id": envelope_id,
        "event_type": event_type,
        "resource": {
            "original_type": "transaction",
            "algorithm": "AEAD_AES_256_GCM",
            "ciphertext": ct,
            "nonce": resource_nonce12,
            "associated_data": aad,
        }
    })
    .to_string()
    .into_bytes();
    let body_str = std::str::from_utf8(&envelope).expect("utf8").to_owned();
    let msg = format!("{ts}\n{sign_nonce}\n{body_str}\n");
    let sig = sign_bytes(&rsa_priv_file(key_label), msg.as_bytes());
    let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig);
    let headers = vec![
        ("wechatpay-serial", key_id.to_owned()),
        ("wechatpay-signature", sig_b64),
        ("wechatpay-timestamp", ts.to_string()),
        ("wechatpay-nonce", sign_nonce.to_owned()),
    ];
    (envelope, headers)
}

pub async fn post_callback(
    router: &Router,
    path: &str,
    headers: &[(&'static str, String)],
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (s, _, v) = send_raw(router, Method::POST, path, None, None, &refs, Some(body)).await;
    (s, v)
}

// ---------------------------------------------------------------------------
// 内存 HTTP 传输 mock（供 DynamicPaymentGateway 不触网测试）
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct MockTransport {
    pub calls: Mutex<Vec<HttpRequest>>,
    pub prepay_responses: Mutex<Vec<(u16, String)>>,
    pub query_responses: Mutex<Vec<(u16, String)>>,
    pub refund_responses: Mutex<Vec<(u16, String)>>,
}

impl MockTransport {
    pub fn with_prepay(body: &str) -> Arc<Self> {
        let t = Self::default();
        t.prepay_responses
            .lock()
            .expect("锁")
            .push((200, body.to_owned()));
        Arc::new(t)
    }

    pub fn push_query(&self, status: u16, body: &str) {
        self.query_responses
            .lock()
            .expect("锁")
            .push((status, body.to_owned()));
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().expect("锁").len()
    }
}

impl WechatHttpTransport for MockTransport {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, AppError>> {
        Box::pin(async move {
            self.calls.lock().expect("锁").push(request.clone());
            let url = request.url.as_str();
            let (status, body) = if request.method == "POST"
                && url.contains("/refunds/out-refund-no")
            {
                // 退款查询
                let mut q = self.query_responses.lock().expect("锁");
                if q.is_empty() {
                    (200, r#"{"refund_status":"SUCCESS"}"#.to_owned())
                } else {
                    q.remove(0)
                }
            } else if request.method == "POST" && url.ends_with("/v3/refund/domestic/refunds") {
                let mut r = self.refund_responses.lock().expect("锁");
                if r.is_empty() {
                    (
                        200,
                        r#"{"refund_id":"5030000099","status":"PROCESSING"}"#.to_owned(),
                    )
                } else {
                    r.remove(0)
                }
            } else if request.method == "POST" {
                let mut p = self.prepay_responses.lock().expect("锁");
                if p.is_empty() {
                    (200, r#"{"prepay_id":"wx20261218m1"}"#.to_owned())
                } else {
                    p.remove(0)
                }
            } else {
                let mut q = self.query_responses.lock().expect("锁");
                if q.is_empty() {
                    (
                        200,
                        r#"{"trade_state":"SUCCESS","transaction_id":"420000000199","amount":{"total":1000}}"#
                            .to_owned(),
                    )
                } else {
                    q.remove(0)
                }
            };
            Ok(HttpResponse { status, body })
        })
    }
}

pub fn test_cipher() -> SecretCipher {
    SecretCipher::from_single_key(1, TEST_MASTER_KEY).expect("测试密钥环")
}

pub fn public_base() -> String {
    std::env::var("PUBLIC_BASE_URL").unwrap_or_else(|_| "https://mall.example.com".to_owned())
}

pub fn hmac_keys() -> Vec<String> {
    vec![
        std::env::var("IDEMPOTENCY_HMAC_KEY")
            .unwrap_or_else(|_| "test-idempotency-hmac-key-0001".to_owned()),
    ]
}

#[allow(clippy::too_many_arguments)]
pub async fn build_m1_router(
    url: &str,
    cipher: SecretCipher,
    fence: WriteFenceMode,
    breaker_on: bool,
    env_defaults: EnvLeaseDefaults,
    dynamic_gw: bool,
    mock_clock: Option<Arc<b2b_core::MockClock>>,
) -> (Router, b2b_app::AppState, Option<Arc<MockTransport>>) {
    let adapter = Arc::new(PgAdapter::connect(url, 12).await.expect("连接适配器"));
    let mut state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        b2b_core::ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    )
    .with_secret_cipher(Arc::new(cipher))
    .with_config_center_settings(
        env_defaults.clone(),
        public_base(),
        fence,
        breaker_on,
        hmac_keys(),
    );
    if let Some(mc) = &mock_clock {
        state = state.with_clock(mc.clone());
    }
    let mut transport_out = None;
    if dynamic_gw {
        let transport = MockTransport::with_prepay(r#"{"prepay_id":"wx20261218m1"}"#);
        let clock: Arc<dyn b2b_core::Clock> = match mock_clock {
            Some(mc) => mc,
            None => Arc::new(b2b_core::SystemClock),
        };
        let fallback_pk = env_platform_keys();
        let pk_slice: &[PlatformKeyRuntime] = if env_defaults.platform_keys.is_empty() {
            &fallback_pk
        } else {
            &env_defaults.platform_keys
        };
        let apiv3_env = env_defaults
            .apiv3_key
            .clone()
            .filter(|k| k.len() == 32)
            .unwrap_or_else(|| APIV3_KEY.to_owned());
        let env_cfg = WechatpayConfig {
            mchid: if env_defaults.mch_id.trim().is_empty() {
                "1900998877".to_owned()
            } else {
                env_defaults.mch_id.clone()
            },
            appid: if env_defaults.effective_appid.trim().is_empty() {
                "wxenv0000000001".to_owned()
            } else {
                env_defaults.effective_appid.clone()
            },
            serial_no: if env_defaults.mch_serial_no.trim().is_empty() {
                "ENVSERIAL0001".to_owned()
            } else {
                env_defaults.mch_serial_no.clone()
            },
            private_key_path: PathBuf::new(),
            apiv3_key: apiv3_env,
            platform_public_key_id: pk_slice
                .first()
                .map(|k| k.key_id.clone())
                .unwrap_or_default(),
            platform_public_key_path: PathBuf::new(),
            api_base: "https://api.mch.weixin.qq.com".to_owned(),
            callback_time_window_secs: b2b_adapters::payment::CALLBACK_TIME_WINDOW_SECS,
        };
        let priv_pem = env_defaults
            .mch_private_key_pem
            .clone()
            .unwrap_or_else(merchant_private_pem);
        let env_local: Arc<dyn b2b_core::ports::PaymentGateway> =
            match WechatGateway::from_lease_pem(
                env_cfg,
                &priv_pem,
                pk_slice,
                None,
                transport.clone(),
                clock.clone(),
            ) {
                Ok(g) => Arc::new(g),
                Err(e) => panic!("构造 env WechatGateway 失败：{e:?}"),
            };
        let gw = DynamicPaymentGateway::with_transport(
            state.settings_snapshot_holder(),
            env_local,
            DynamicEnvGatewayKind::Wechat,
            "https://api.mch.weixin.qq.com",
            transport.clone(),
            clock,
        );
        state = state.with_payment_gateway(Arc::new(gw));
        transport_out = Some(transport);
    }
    state
        .settings_config_workflow()
        .expect("配置工作流")
        .sync_now()
        .await
        .expect("初始快照同步");
    let router = b2b_app::build_router(state.clone());
    (router, state, transport_out)
}

// ---------------------------------------------------------------------------
// 账号、会话、订单与支付夹具
// ---------------------------------------------------------------------------

pub struct StaffFx {
    pub user_id: i64,
    pub identity_id: i64,
    pub group_id: i64,
    pub login_name: String,
}

pub async fn seed_staff(
    pool: &PgPool,
    tag: &str,
    role: &str,
    permissions: &[&str],
    password: &str,
) -> StaffFx {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope, permissions, can_view_cost, months_limit) \
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("m1-grp-{tag}-{role}"))
    .bind(permissions.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m1_su_{tag}_{role}"))
        .fetch_one(pool)
        .await
        .expect("种用户");
    let code = format!("M1S{tag}{role}");
    let code = if code.len() > 32 {
        code[..32].to_owned()
    } else {
        code
    };
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(&code)
    .fetch_one(pool)
    .await
    .expect("种身份");
    let login_name = format!("m1_{tag}_{role}");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)",
    )
    .bind(identity_id)
    .bind(&login_name)
    .bind(hash_password(password).expect("hash pw"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种员工凭据");
    StaffFx {
        user_id,
        identity_id,
        group_id,
        login_name,
    }
}

pub async fn login_staff(router: &Router, login_name: &str, password: &str) -> String {
    let (s, b) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "员工登录失败：{b}");
    b["token"].as_str().expect("token").to_owned()
}

pub async fn mint_session(pool: &PgPool, user_id: i64, identity_id: i64, channel: &str) -> String {
    let token = format!("m1tok-{}-{}", run_tag(), identity_id);
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id, auth_version, expires_at) \
         SELECT $1, $2, $3, $4, COALESCE((SELECT auth_version FROM principal_auth_version WHERE identity_id=$4), 1), now() + interval '1 day'",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(channel)
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种会话");
    token
}

pub struct CustomerFx {
    pub user_id: i64,
    pub identity_id: i64,
    pub customer_id: i64,
    pub token: String,
}

pub async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    status: &str,
    online_enabled: bool,
) -> CustomerFx {
    let phone = format!("138{}", &tag[tag.len().saturating_sub(8)..]);
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m1_c_{tag}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M1C{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, contact_name, phone, status, online_pay_enabled, approved_at) \
         VALUES ($1, $2, 'M1客户', $3, $4, $5, CASE WHEN $4 = 'approved' THEN now() ELSE NULL END) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("M1客户{tag}"))
    .bind(&phone)
    .bind(status)
    .bind(online_enabled)
    .fetch_one(pool)
    .await
    .expect("种客户档案");
    let token = mint_session(pool, user_id, identity_id, "mini").await;
    CustomerFx {
        user_id,
        identity_id,
        customer_id,
        token,
    }
}

pub async fn add_openid_binding(pool: &PgPool, customer: &CustomerFx, app_id: &str, openid: &str) {
    sqlx::query(
        "INSERT INTO wechat_user_bindings (app_id, openid, user_id, identity_id, last_login_at) \
         VALUES ($1, $2, $3, $4, now())",
    )
    .bind(app_id)
    .bind(openid)
    .bind(customer.user_id)
    .bind(customer.identity_id)
    .execute(pool)
    .await
    .expect("种微信 openid 绑定");
}

pub async fn seed_order(
    pool: &PgPool,
    customer: &CustomerFx,
    tag: &str,
    amount_cent: i64,
    status: &str,
    payment_method: &str,
    paid_cent: i64,
) -> (i64, String) {
    let warehouse_code = format!("M1WH{tag}");
    let warehouse_id: i64 =
        sqlx::query_scalar("INSERT INTO warehouses (code, name) VALUES ($1, 'M1仓') RETURNING id")
            .bind(&warehouse_code)
            .fetch_one(pool)
            .await
            .expect("种仓库");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at) \
         VALUES ($1, 'self', $2, $3, $3, now() + interval '1 day') RETURNING id",
    )
    .bind(customer.customer_id)
    .bind(warehouse_id)
    .bind(amount_cent)
    .fetch_one(pool)
    .await
    .expect("种报价");
    let order_no = format!("XS26M1{tag}");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders \
         (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id, payment_method, status, \
          goods_amount_cent, payable_cent, paid_cent, receiver, receiver_phone, receiver_address, pay_deadline_at, placed_at) \
         VALUES ($1, $2, $3, $4, 'self', $5, $6, $7, $8, $8, $9, '收货人', $10, '测试地址', now() + interval '30 minutes', now()) RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(customer.customer_id)
    .bind(customer.user_id)
    .bind(warehouse_id)
    .bind(payment_method)
    .bind(status)
    .bind(amount_cent)
    .bind(paid_cent)
    .bind(format!("138{}", &tag[tag.len().saturating_sub(8)..]))
    .fetch_one(pool)
    .await
    .expect("种订单");
    (order_id, order_no)
}

pub async fn seed_payment(
    pool: &PgPool,
    order_id: i64,
    out_trade_no: &str,
    status: &str,
    amount_cent: i64,
) -> String {
    let payment_no = format!("M1P{}", &run_tag()[..10]);
    sqlx::query(
        "INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no, paid_at) \
         VALUES ($1, $2, 'wechat', $3, $4, $5, CASE WHEN $4 = 'succeeded' THEN now() ELSE NULL END)",
    )
    .bind(&payment_no)
    .bind(order_id)
    .bind(amount_cent)
    .bind(status)
    .bind(out_trade_no)
    .execute(pool)
    .await
    .expect("种支付单");
    payment_no
}

pub async fn seed_refund(
    pool: &PgPool,
    order_id: i64,
    out_refund_no: &str,
    channel: &str,
    status: &str,
    amount_cent: i64,
) -> String {
    let refund_no = format!("M1RF{}", &run_tag()[..9]);
    sqlx::query(
        "INSERT INTO refunds (refund_no, order_id, amount_cent, channel, status, out_refund_no, refund_person, payee, finished_at) \
         VALUES ($1, $2, $3, $4, $5, $6, '经办人', '收款人', CASE WHEN $5 = 'succeeded' THEN now() ELSE NULL END)",
    )
    .bind(&refund_no)
    .bind(order_id)
    .bind(amount_cent)
    .bind(channel)
    .bind(status)
    .bind(out_refund_no)
    .execute(pool)
    .await
    .expect("种退款单");
    refund_no
}

// ---------------------------------------------------------------------------
// E2 API 便捷封装与 DB 状态复位
// ---------------------------------------------------------------------------

pub const ATTESTATION_ALL: [&str; 5] = [
    "external_checklist_confirmed",
    "trial_warning_confirmed",
    "merchant_identity_initial_bind_confirmed",
    "appid_namespace_warning_confirmed",
    "appsecret_corotation_confirmed",
];

pub fn all_attestations() -> Value {
    json!(ATTESTATION_ALL)
}

pub async fn e2d(router: &Router, token: &str, group: &str, body: Value) -> (StatusCode, Value) {
    call(
        router,
        Method::PUT,
        &format!("/api/v1/admin/settings/drafts/{group}"),
        Some(token),
        Some(&idem_key("e2d")),
        Some(body),
    )
    .await
}

pub async fn e2d_pass(
    router: &Router,
    token: &str,
    group: &str,
    expected_draft_revision: i64,
    values: Value,
    secrets: Value,
    clears: Value,
) -> (StatusCode, Value) {
    let mut b = json!({
        "expected_draft_revision": expected_draft_revision,
        "confirm": true,
        "values": values,
        "secrets": secrets,
        "clears": clears,
    });
    if group != "sun_code" {
        b["current_password"] = json!(PASSWORD);
    }
    e2d(router, token, group, b).await
}

pub async fn e2p(
    router: &Router,
    token: &str,
    groups: &[&str],
    draft_revisions: Value,
    expected_version: i64,
    extra: Value,
) -> (StatusCode, Value) {
    let mut body = json!({
        "groups": groups,
        "draft_revisions": draft_revisions,
        "expected_version": expected_version,
        "confirm": true,
        "current_password": PASSWORD,
        "attestations": all_attestations(),
    });
    if groups == ["sun_code"] {
        body.as_object_mut()
            .expect("obj")
            .remove("current_password");
    }
    if let (Some(dst), Some(src)) = (body.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    call(
        router,
        Method::POST,
        "/api/v1/admin/settings/publish",
        Some(token),
        Some(&idem_key("e2p")),
        Some(body),
    )
    .await
}

pub async fn e2v(router: &Router, token: &str, body: Value) -> (StatusCode, Value) {
    call(
        router,
        Method::POST,
        "/api/v1/admin/settings/shop/revert-env",
        Some(token),
        Some(&idem_key("e2v")),
        Some(body),
    )
    .await
}

pub async fn state_group(pool: &PgPool, group: &str) -> (i64, i64, bool) {
    sqlx::query_as(
        "SELECT active_revision, draft_revision, draft_dirty FROM settings_group_state WHERE \"group\" = $1",
    )
    .bind(group)
    .fetch_one(pool)
    .await
    .expect("查组状态")
}

pub async fn shop_version(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT version FROM shop_settings WHERE id = 1")
        .fetch_one(pool)
        .await
        .expect("查 shop version")
}

pub async fn e2d_pass_custom_pw(
    router: &Router,
    token: &str,
    group: &str,
    expected_draft_revision: i64,
    password: &str,
    seq: i32,
) -> (StatusCode, Value) {
    call(
        router,
        Method::PUT,
        &format!("/api/v1/admin/settings/drafts/{group}"),
        Some(token),
        Some(&idem_key(&format!("e2dcpw{seq}"))),
        Some(json!({
            "expected_draft_revision": expected_draft_revision,
            "values": {},
            "secrets": {},
            "clears": [],
            "confirm": true,
            "current_password": password,
        })),
    )
    .await
}

pub async fn get_state(router: &Router, token: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        "/api/v1/admin/settings/state",
        Some(token),
        None,
        None,
    )
    .await
}

/// 幂等复位配置中心相关运行态（不删历史 `settings_revisions`、不回退 `shop_settings.version`）。
pub async fn reset_m1_state(pool: &PgPool) {
    // 清理测试订单/支付/退款夹具（按我们专用前缀）
    sqlx::query(
        "DELETE FROM payment_notifications WHERE out_trade_no LIKE 'M1T%' OR out_trade_no LIKE 'B2B%' OR out_trade_no IN \
         (SELECT out_trade_no FROM payments WHERE order_id IN (SELECT id FROM orders WHERE order_no LIKE 'XS26M1%'))",
    )
    .execute(pool)
    .await
    .ok();
    sqlx::query(
        "DELETE FROM refund_notifications WHERE out_refund_no LIKE 'M1RF%' OR refund_id IN \
         (SELECT id FROM refunds WHERE order_id IN (SELECT id FROM orders WHERE order_no LIKE 'XS26M1%'))",
    )
    .execute(pool)
    .await
    .ok();
    let cust_order_subq = "SELECT id FROM orders WHERE order_no LIKE 'XS26M1%' OR customer_id IN (SELECT id FROM customers WHERE starts_with(company_name, 'M1客户'))";
    for sql in [
        format!("DELETE FROM cash_ledger_entries WHERE order_id IN ({cust_order_subq}) OR customer_id IN (SELECT id FROM customers WHERE starts_with(company_name, 'M1客户'))"),
        format!("DELETE FROM refunds WHERE out_refund_no LIKE 'M1R%' OR order_id IN ({cust_order_subq})"),
        format!("DELETE FROM payments WHERE out_trade_no LIKE 'M1T%' OR out_trade_no LIKE 'B2B%' OR order_id IN ({cust_order_subq})"),
        format!("DELETE FROM order_status_logs WHERE order_id IN ({cust_order_subq})"),
        format!("DELETE FROM order_items WHERE order_id IN ({cust_order_subq})"),
        format!("DELETE FROM reservations WHERE order_id IN ({cust_order_subq})"),
        format!("DELETE FROM notifications WHERE order_id IN ({cust_order_subq})"),
        format!("DELETE FROM orders WHERE id IN ({cust_order_subq})"),
        "DELETE FROM quote_items WHERE quote_id IN (SELECT id FROM quotes WHERE customer_id IN (SELECT id FROM customers WHERE starts_with(company_name, 'M1客户')))".to_owned(),
        "DELETE FROM quotes WHERE customer_id IN (SELECT id FROM customers WHERE starts_with(company_name, 'M1客户'))".to_owned(),
    ] {
        if let Err(e) = sqlx::query(&sql).execute(pool).await {
            eprintln!("reset_m1_state 前置清理跳过（{sql}）：{e}");
        }
    }
    // 清理测试账号与权限组前先恢复引用
    sqlx::query("UPDATE shop_settings SET locked_by = NULL WHERE id = 1")
        .execute(pool)
        .await
        .ok();
    sqlx::query("UPDATE app_secrets SET updated_by = NULL")
        .execute(pool)
        .await
        .ok();
    sqlx::query("DELETE FROM app_secret_drafts")
        .execute(pool)
        .await
        .expect("清草稿秘密");
    sqlx::query(
        "UPDATE settings_drafts SET payload = '{}'::jsonb, created_by = NULL, updated_by = NULL",
    )
    .execute(pool)
    .await
    .expect("清草稿值");
    // 恢复到迁移 0032 初始组指针基线：active_revision=0（不指向历史测试遗留 revision），
    // draft_revision 保留当前值单调递增，快照回退读取已复位的 shop_settings 与空 active 秘密。
    sqlx::query(
        "UPDATE settings_group_state SET \
           active_revision = 0, draft_dirty = false, last_published_config_version = NULL",
    )
    .execute(pool)
    .await
    .expect("对齐组状态");
    // 平台公钥：v31 专用测试库每用例自种自发布，清表避免跨用例残留 key_id 干扰差集与选 key。
    sqlx::query("DELETE FROM wechat_platform_keys")
        .execute(pool)
        .await
        .expect("清平台公钥表");
    // 严格按 FK 依赖顺序清理测试审计、会话、凭据、身份与客户。
    let user_ids_sql = "SELECT id FROM users WHERE starts_with(openid, 'm1_')";
    let ident_ids_sql = "SELECT id FROM identities WHERE user_id IN (SELECT id FROM users WHERE starts_with(openid, 'm1_')) OR starts_with(code, 'M1S') OR starts_with(code, 'M1C') OR starts_with(code, 'M1NC')";
    let statements = [
        format!(
            "DELETE FROM audit_logs WHERE actor_user_id IN ({user_ids_sql}) OR actor_identity LIKE 'staff:M1%' OR actor_identity LIKE 'customer:M1%'"
        ),
        "DELETE FROM rate_limit_counters WHERE starts_with(subject, 'settings.confirm:M1S')"
            .to_owned(),
        "DELETE FROM idempotency_keys WHERE starts_with(key, 'm1-')".to_owned(),
        format!("DELETE FROM idempotency_keys WHERE actor_identity_id IN ({ident_ids_sql})"),
        format!(
            "DELETE FROM wechat_user_bindings WHERE user_id IN ({user_ids_sql}) OR identity_id IN ({ident_ids_sql})"
        ),
        format!("DELETE FROM sessions WHERE user_id IN ({user_ids_sql})"),
        format!(
            "DELETE FROM staff_credentials WHERE group_id IN (SELECT id FROM permission_groups WHERE starts_with(name, 'm1-grp-')) OR starts_with(login_name, 'm1_') OR identity_id IN ({ident_ids_sql})"
        ),
        format!(
            "DELETE FROM customers WHERE identity_id IN ({ident_ids_sql}) OR starts_with(company_name, 'M1客户')"
        ),
        format!("DELETE FROM principal_auth_version WHERE identity_id IN ({ident_ids_sql})"),
        format!("DELETE FROM identities WHERE id IN ({ident_ids_sql})"),
        format!("DELETE FROM users WHERE id IN ({user_ids_sql})"),
        "DELETE FROM permission_groups WHERE starts_with(name, 'm1-grp-')".to_owned(),
    ];
    for sql in statements {
        if let Err(e) = sqlx::query(&sql).execute(pool).await {
            eprintln!("reset_m1_state 非致命清理跳过（{sql}）：{e}");
        }
    }
    // 最后确保没有任何权限组持有目标码，支付回 env 未锁态
    sqlx::query("UPDATE permission_groups SET permissions = array_remove(permissions, $1) WHERE permissions @> ARRAY[$1]::text[]")
        .bind(M1_CODE)
        .execute(pool)
        .await
        .expect("移除残留凭据码");
    sqlx::query(
        "UPDATE shop_settings SET \
           payment_source_mode = 'env', online_pay_enabled = false, \
           payment_identity_locked = false, locked_mch_id = '', locked_effective_appid = '', \
           locked_config_version = NULL, locked_at = NULL, locked_by = NULL, apiv3_previous_expires_at = NULL, \
           wechat_mch_id = '', wechat_pay_app_id = '', wechat_mch_serial_no = '', notify_url = '', refund_notify_url = '', \
           miniprogram_app_id = '', auto_confirm_days = 7, pay_timeout_minutes = 30 \
         WHERE id = 1",
    )
    .execute(pool)
    .await
    .expect("复位 shop 支付列");
    sqlx::query("DELETE FROM app_secrets")
        .execute(pool)
        .await
        .expect("清 active 秘密（测试自行种入）");
}

pub fn far_future_utc() -> DateTime<Utc> {
    far_future_retired_after()
}

pub async fn valid_platform_keys_json() -> Value {
    let _ = far_future_utc();
    let _ = rsa_public_pem("plat_default");
    json!([])
}

pub fn pk_item(key_id: &str, label: &str, not_before: Option<DateTime<Utc>>) -> Value {
    let pem = rsa_public_pem(label);
    match not_before {
        Some(nb) => json!({
            "key_id": key_id,
            "public_key_pem": pem,
            "not_before": nb.to_rfc3339(),
        }),
        None => json!({"key_id": key_id, "public_key_pem": pem}),
    }
}

/// 生成合法 payment 组 E2-D values（默认 7 非密键，可直接改字段）。
pub fn payment_values(mch_id: &str, appid: &str, online: bool, origin: &str) -> Value {
    json!({
        "wechat_mch_id": mch_id,
        "wechat_pay_app_id": appid,
        "wechat_mch_serial_no": "SERIAL20261228001",
        "notify_url": format!("{origin}/api/v1/callbacks/wechatpay/order"),
        "refund_notify_url": format!("{origin}/api/v1/callbacks/wechatpay/refund"),
        "online_pay_enabled": online,
    })
}

pub fn merchant_private_pem() -> String {
    let _ = rsa_public_pem("merchant");
    String::from_utf8(std::fs::read(rsa_priv_file("merchant")).expect("读商户私钥"))
        .expect("私钥 utf8")
}

pub fn payment_secrets() -> Value {
    json!({
        "api_v3_key": APIV3_KEY,
        "mch_private_key": merchant_private_pem(),
    })
}

/// env 模式默认平台公钥（key_id=`M1KEY-ENV`，签名私钥 label=`plat_env`）。
pub fn env_platform_keys() -> Vec<PlatformKeyRuntime> {
    vec![PlatformKeyRuntime {
        key_id: "M1KEY-ENV".to_owned(),
        public_key_pem: rsa_public_pem("plat_env"),
        not_before: DateTime::from_timestamp(Utc::now().timestamp() - 3600, 0).unwrap(),
        retired_after: far_future_retired_after(),
        status: "active".to_owned(),
    }]
}

/// 完整可用的 env lease 参数（`PAYMENT_GATEWAY=wechat` 且 `source_mode='env'` 时使用）。
pub fn test_env_defaults() -> EnvLeaseDefaults {
    let origin = public_base().trim_end_matches('/').to_owned();
    EnvLeaseDefaults {
        miniprogram_app_id: "wxmini000000001".to_owned(),
        miniprogram_app_secret: Some("env-mini-app-secret-0123456789abcdef".to_owned()),
        mch_id: "1900998877".to_owned(),
        effective_appid: "wxenv0000000001".to_owned(),
        mch_serial_no: "ENVSERIAL0001".to_owned(),
        notify_url: format!("{origin}/api/v1/callbacks/wechatpay/order"),
        refund_notify_url: format!("{origin}/api/v1/callbacks/wechatpay/refund"),
        mch_private_key_pem: Some(merchant_private_pem()),
        apiv3_key: Some(APIV3_KEY.to_owned()),
        platform_keys: env_platform_keys(),
    }
}
