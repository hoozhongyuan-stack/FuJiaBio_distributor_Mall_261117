//! B3/S6、S7 后台设置与加密凭据（真实数据库，迁移 0025）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_ci' \
//! B2B_TEST_MIGRATOR_DATABASE_URL='postgres://b2b_migrator:local_migrator@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test b3_settings_credentials -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//!
//! 覆盖：
//! 1) 设置三段（shop/trade/payment）真实 HTTP 写入 → 读回 → 直查库 → 审计落库；
//!    二次确认字段 confirm / 支付段 current_password 校验；幂等键重放与同键异参 409；
//!    非法值 422 字段级；改关单时长不影响既有 pending_payment 订单的 pay_deadline_at；
//! 2) 小程序/地图凭据写入后库里只有密文、接口只回掩码、审计无明文、内部解密路径可用、
//!    替换/清除生效、错误主密钥解密失败；
//! 3) 无 settings.manage 403 且写 access.denied；引导账号经权限组 PUT 向仅含 Staff 的目标组
//!    授予 settings.manage 后可访问（验证已纳入 BOOTSTRAP_GRANTABLE_PERMISSIONS）。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::auth::hash_password;
use b2b_core::{SecretCipher, ShopTimeZone};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "B3-settings-pass";
const SECRET_NAMES: [&str; 4] = [
    "miniprogram_app_secret",
    "amap_key",
    "amap_security_code",
    "wechatpay_api_v3_key",
];

static SETTINGS_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 测试用日志捕获器：把 tracing 输出写入内存缓冲，用于断言告警日志（如历史密钥版本缺失）。
#[derive(Clone)]
struct CapturedLogWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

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

fn capture_logs() -> (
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

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn cleanup_database_url() -> String {
    for key in [
        "B2B_TEST_MIGRATOR_DATABASE_URL",
        "B2B_TEST_OWNER_DATABASE_URL",
    ] {
        if let Ok(url) = std::env::var(key) {
            if !url.trim().is_empty() {
                return url;
            }
        }
    }
    panic!(
        "必须设置 B2B_TEST_MIGRATOR_DATABASE_URL（迁移器/owner 连接）用于清理：\
         b2b_login 无 audit_logs DELETE，清理会静默失败"
    );
}

/// 生成 12 位数字唯一 tag：纳秒 + 进程号 + 进程内原子序号混合，
/// 即使多个 test 二进制并行也不会因「末 8 位纳秒」周期（0.1s）碰撞而互删夹具。
fn run_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(SEQ.fetch_add(1, Ordering::Relaxed));
    let pid = u128::from(std::process::id());
    let mixed = nanos
        .wrapping_add(pid.wrapping_mul(1_000_003))
        .wrapping_add(seq.wrapping_mul(97_409));
    format!("{:012}", mixed % 1_000_000_000_000)
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.expect("路由可用");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    idempotency_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
    }
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("构造请求"),
        None => builder.body(Body::empty()).expect("构造请求"),
    };
    send(router, request).await
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, Some(token), None, None).await
}

async fn put_key(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    call(router, Method::PUT, uri, Some(token), Some(key), Some(body)).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    role: &str,
    permissions: &[&str],
) -> (i64, i64, String) {
    add_staff_with_password(pool, tag, role, permissions, PASSWORD).await
}

async fn add_staff_with_password(
    pool: &PgPool,
    tag: &str,
    role: &str,
    permissions: &[&str],
    password: &str,
) -> (i64, i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("B3-set-group-{tag}-{role}"))
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("b3_set_{tag}_{role}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b3_set_staff_{tag}_{role}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B3SET{tag}{role}"))
    .fetch_one(pool)
    .await
    .expect("种员工身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(identity_id)
    .bind(&login_name)
    .bind(hash_password(password).expect("口令摘要"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种员工凭据");
    (user_id, identity_id, login_name)
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let (status, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn staff_login_with_password(
    router: &Router,
    login_name: &str,
    password: &str,
) -> StatusCode {
    let (status, _) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await;
    status
}

async fn cleanup(tag: &str) {
    let url = cleanup_database_url();
    let pool = PgPool::connect(&url).await.expect("连接清理库");
    let like = format!("%{tag}%");
    for sql in [
        "DELETE FROM audit_logs WHERE actor_user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM order_status_logs WHERE order_id IN
           (SELECT id FROM orders WHERE order_no LIKE $1
               OR customer_id IN (SELECT id FROM customers
                                   WHERE phone LIKE $1 OR company_name LIKE $1))",
        "DELETE FROM order_items WHERE order_id IN
           (SELECT id FROM orders WHERE order_no LIKE $1
               OR customer_id IN (SELECT id FROM customers
                                   WHERE phone LIKE $1 OR company_name LIKE $1))",
        "DELETE FROM reservations WHERE order_id IN
           (SELECT id FROM orders WHERE order_no LIKE $1
               OR customer_id IN (SELECT id FROM customers
                                   WHERE phone LIKE $1 OR company_name LIKE $1))",
        "DELETE FROM orders WHERE order_no LIKE $1
            OR customer_id IN (SELECT id FROM customers
                                WHERE phone LIKE $1 OR company_name LIKE $1)",
        "DELETE FROM quotes WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1 OR company_name LIKE $1)",
        "DELETE FROM customer_addresses WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1 OR company_name LIKE $1)",
        "DELETE FROM customers WHERE phone LIKE $1 OR company_name LIKE $1",
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN
           (SELECT id FROM sku_units WHERE sku_id IN
              (SELECT id FROM skus WHERE code LIKE $1))",
        "DELETE FROM stock_movements WHERE sku_id IN
           (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM stock_balances WHERE sku_id IN
           (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM skus WHERE code LIKE $1",
        "DELETE FROM products WHERE code LIKE $1",
        "DELETE FROM categories WHERE name LIKE $1",
        "DELETE FROM warehouses WHERE code LIKE $1",
        "DELETE FROM files WHERE storage_key LIKE $1",
        "DELETE FROM rate_limit_counters WHERE subject LIKE $1",
        "DELETE FROM idempotency_keys WHERE key LIKE $1",
        "DELETE FROM sessions WHERE user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM principal_auth_version WHERE identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1 OR user_id IN
              (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1))",
        "DELETE FROM staff_credentials WHERE login_name LIKE $1",
        "DELETE FROM identities WHERE code LIKE $1 OR user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM users WHERE openid LIKE $1 OR phone LIKE $1",
        "DELETE FROM permission_groups WHERE name LIKE $1",
    ] {
        sqlx::query(sql)
            .bind(&like)
            .execute(&pool)
            .await
            .unwrap_or_else(|err| panic!("清理夹具失败（{sql}）：{err}"));
    }
    pool.close().await;
}

async fn snapshot_settings(pool: &PgPool) -> Value {
    sqlx::query_scalar("SELECT row_to_json(s) FROM shop_settings s WHERE id = 1")
        .fetch_one(pool)
        .await
        .expect("快照设置")
}

async fn restore_settings(pool: &PgPool, original: &Value) {
    sqlx::query(
        "UPDATE shop_settings
            SET shop_name = $1, service_phone = $2, service_note = $3, logo_key = $4,
                address = $5, business_hours = $6, notice = $7, min_order_cent = $8,
                pay_timeout_minutes = $9, after_sale_days = $10, auto_confirm_days = $11,
                cod_reminder_days = $12, cod_enabled = $13, online_pay_enabled = $14,
                wechat_mch_id = $15, notify_url = $16, miniprogram_app_id = $17
          WHERE id = 1",
    )
    .bind(original["shop_name"].as_str().unwrap_or_default())
    .bind(original["service_phone"].as_str().unwrap_or_default())
    .bind(original["service_note"].as_str().unwrap_or_default())
    .bind(original["logo_key"].as_str().unwrap_or_default())
    .bind(original["address"].as_str().unwrap_or_default())
    .bind(original["business_hours"].as_str().unwrap_or_default())
    .bind(original["notice"].as_str().unwrap_or_default())
    .bind(original["min_order_cent"].as_i64().unwrap_or(0))
    .bind(original["pay_timeout_minutes"].as_i64().unwrap_or(30) as i32)
    .bind(original["after_sale_days"].as_i64().unwrap_or(7) as i32)
    .bind(original["auto_confirm_days"].as_i64().unwrap_or(7) as i32)
    .bind(original["cod_reminder_days"].as_i64().unwrap_or(7) as i32)
    .bind(original["cod_enabled"].as_bool().unwrap_or(true))
    .bind(original["online_pay_enabled"].as_bool().unwrap_or(false))
    .bind(original["wechat_mch_id"].as_str().unwrap_or_default())
    .bind(original["notify_url"].as_str().unwrap_or_default())
    .bind(original["miniprogram_app_id"].as_str().unwrap_or_default())
    .execute(pool)
    .await
    .expect("恢复设置");
}

type SecretRow = (String, Vec<u8>, Vec<u8>, i16, Option<i64>, DateTime<Utc>);

async fn snapshot_secrets(pool: &PgPool) -> Vec<SecretRow> {
    sqlx::query_as(
        "SELECT name, cipher_text, nonce, key_version, updated_by, updated_at
           FROM app_secrets WHERE name = ANY($1) ORDER BY name",
    )
    .bind(
        SECRET_NAMES
            .iter()
            .map(|n| (*n).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_all(pool)
    .await
    .expect("快照凭据")
}

async fn restore_secrets(pool: &PgPool, rows: &[SecretRow]) {
    for name in SECRET_NAMES {
        sqlx::query("DELETE FROM app_secrets WHERE name = $1")
            .bind(name)
            .execute(pool)
            .await
            .expect("清理凭据");
    }
    for (name, cipher_text, nonce, key_version, updated_by, updated_at) in rows {
        sqlx::query(
            "INSERT INTO app_secrets (name, cipher_text, nonce, key_version, updated_by, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(name)
        .bind(cipher_text)
        .bind(nonce)
        .bind(key_version)
        .bind(updated_by)
        .bind(updated_at)
        .execute(pool)
        .await
        .expect("恢复凭据");
    }
}

async fn build_state(url: &str, cipher: SecretCipher) -> (Router, b2b_app::AppState) {
    let adapter = Arc::new(PgAdapter::connect(url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    )
    .with_secret_cipher(Arc::new(cipher));
    (b2b_app::build_router(state.clone()), state)
}

fn test_cipher() -> SecretCipher {
    SecretCipher::from_single_key(1, [7u8; 32]).expect("测试主密钥")
}

async fn seed_pending_order(pool: &PgPool, tag: &str) -> (i64, DateTime<Utc>) {
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("b3_set_cust_{tag}"))
            .bind(format!("139{tag}"))
            .fetch_one(pool)
            .await
            .expect("种客户账号");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("SETKH{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, contact_name, phone, status)
         VALUES ($1, $2, '设置客户', $3, 'approved') RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("B3设置客户{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户");
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name) VALUES ($1, 'B3设置仓') RETURNING id",
    )
    .bind(format!("SETWH{tag}"))
    .fetch_one(pool)
    .await
    .expect("种仓库");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 1000, 1000, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种报价");
    // 构造「已下单 20 分钟、原关单时长 30 分钟」的进行中订单：原截止时间仍在未来 5 分钟；
    // 之后把关单时长改为 15 分钟时，若误按新配置重算会立即到期，关单扫描必须仍不关单。
    let deadline: DateTime<Utc> = sqlx::query_scalar("SELECT now() + interval '5 minutes'")
        .fetch_one(pool)
        .await
        .expect("取截止时间");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, receiver,
            receiver_phone, receiver_address, pay_deadline_at, placed_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', 'pending_payment', 1000, 1000,
                 '设置收货人', $6, '设置地址', $7, now() - interval '20 minutes')
         RETURNING id",
    )
    .bind(format!("XS2026SET{tag}"))
    .bind(quote_id)
    .bind(customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .bind(format!("139{tag}"))
    .bind(deadline)
    .fetch_one(pool)
    .await
    .expect("种待付款订单");
    (order_id, deadline)
}

/// 为「新单按新关单时长生成 deadline」补齐可下单夹具（目录/库存/地址/客户支付方式）。
async fn seed_orderable_fixture(pool: &PgPool, tag: &str) -> (i64, i64, i64, String) {
    let phone = format!("139{tag}");
    let customer_id: i64 =
        sqlx::query_scalar("SELECT id FROM customers WHERE phone = $1 ORDER BY id DESC LIMIT 1")
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("查设置客户");
    sqlx::query(
        "UPDATE shop_settings SET online_pay_enabled = true, cod_enabled = true WHERE id = 1",
    )
    .execute(pool)
    .await
    .expect("打开店铺在线支付");
    sqlx::query(
        "UPDATE customers
            SET online_pay_enabled = true, cod_enabled = true, approved_at = COALESCE(approved_at, now())
          WHERE id = $1",
    )
    .bind(customer_id)
    .execute(pool)
    .await
    .expect("打开客户在线支付");
    let address_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_addresses
           (customer_id, receiver, phone, province, city, district, detail, is_default)
         VALUES ($1, '设置收货人', $2, '上海市', '上海市', '浦东新区', '设置路 25 号', true)
         RETURNING id",
    )
    .bind(customer_id)
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种客户地址");
    let warehouse_id: i64 = sqlx::query_scalar("SELECT id FROM warehouses WHERE code = $1")
        .bind(format!("SETWH{tag}"))
        .fetch_one(pool)
        .await
        .expect("查设置仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("B3设置分类{tag}"))
            .fetch_one(pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'B3设置测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("SETPT{tag}"))
    .bind(category_id)
    .fetch_one(pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("SETSKU{tag}"))
    .fetch_one(pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units
           (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
         VALUES ($1, '瓶', 1, 6000, 1, true, 'on') RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("种销售单位");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value)
         VALUES ($1, $2, 10, 60.0)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(pool)
    .await
    .expect("种库存");
    (address_id, sku_unit_id, warehouse_id, phone)
}

async fn audit_count_for_actor(pool: &PgPool, actor_user_id: i64, action: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs WHERE actor_user_id = $1 AND action = $2",
    )
    .bind(actor_user_id)
    .bind(action)
    .fetch_one(pool)
    .await
    .expect("查审计数")
}

/// 种一条公开文件记录（用于 logo_key 文件校验）；返回 (file_id, storage_key)。
async fn seed_public_file(pool: &PgPool, tag: &str, name: &str, mime: &str) -> (i64, String) {
    let storage_key = format!("b3-settings/{tag}/{name}");
    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files
           (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ($1, 'public', $2, 16, $3)
         RETURNING id",
    )
    .bind(&storage_key)
    .bind(mime)
    .bind(format!("sha-{tag}-{name}"))
    .fetch_one(pool)
    .await
    .expect("种公开文件");
    (file_id, storage_key)
}

async fn readiness_has_secrets_down(router: &Router) -> (StatusCode, bool, Value) {
    let (status, body) = call(router, Method::GET, "/health/ready", None, None, None).await;
    let secrets_down = body["checks"].as_array().is_some_and(|checks| {
        checks
            .iter()
            .any(|check| check["name"] == "secrets" && check["status"] == "down")
    });
    (status, secrets_down, body)
}

async fn seed_old_version_secret(
    pool: &PgPool,
    old_cipher: &SecretCipher,
    name: &str,
    plain: &str,
) {
    let encrypted = old_cipher.encrypt(name, plain).expect("旧密钥加密");
    sqlx::query(
        "INSERT INTO app_secrets
           (name, cipher_text, nonce, key_version, updated_by, updated_at)
         VALUES ($1, $2, $3, $4, NULL, now())
         ON CONFLICT (name) DO UPDATE
            SET cipher_text = EXCLUDED.cipher_text,
                nonce = EXCLUDED.nonce,
                key_version = EXCLUDED.key_version,
                updated_by = NULL,
                updated_at = now()",
    )
    .bind(name)
    .bind(&encrypted.cipher_text)
    .bind(&encrypted.nonce)
    .bind(encrypted.key_version)
    .execute(pool)
    .await
    .expect("种旧版本凭据行");
}

/// 查最近一条「二次确认失败」拒绝审计，断言 result=failed 且不含敏感值。
async fn assert_rejected_audit(
    pool: &PgPool,
    actor_user_id: i64,
    action: &str,
    reason: &str,
    expected_group: &str,
) -> Value {
    let after_data: Option<Value> = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = $2 AND result = 'failed'
            AND after_data->>'reason' = $3
          ORDER BY id DESC LIMIT 1",
    )
    .bind(actor_user_id)
    .bind(action)
    .bind(reason)
    .fetch_optional(pool)
    .await
    .expect("查拒绝审计");
    let after_data = after_data.unwrap_or_else(|| panic!("缺少 {action} 拒绝审计：{reason}"));
    assert_eq!(after_data["group"], expected_group);
    assert!(
        after_data.get("values").is_none(),
        "拒绝审计不得包含设置值/凭据：{after_data}"
    );
    assert!(
        !after_data.to_string().contains(PASSWORD),
        "拒绝审计不得包含登录口令：{after_data}"
    );
    after_data
}

#[tokio::test]
#[ignore]
async fn settings_shop_trade_payment_rw_audit_and_close_timeout_isolation() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let original_settings = snapshot_settings(&pool).await;
    let original_secrets = snapshot_secrets(&pool).await;
    let (router, state) = build_state(&url, test_cipher()).await;

    let (admin_user_id, _admin_identity, admin_login) =
        add_staff(&pool, tag, "admin", &["settings.manage"]).await;
    let admin_token = staff_login(&router, &admin_login).await;

    let (order_id, original_deadline) = seed_pending_order(&pool, tag).await;
    let (image_file_id, _image_key) = seed_public_file(&pool, tag, "logo.png", "image/png").await;
    let (pdf_file_id, _pdf_key) = seed_public_file(&pool, tag, "doc.pdf", "application/pdf").await;
    let logo_key = format!("/api/v1/files/{image_file_id}");

    // 缺失/空白 Idempotency-Key → 422（路由级）。
    for (label, key) in [("缺失", None), ("空白", Some("   "))] {
        let (status, body) = call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            Some(&admin_token),
            key,
            Some(json!({
                "group": "shop",
                "values": {
                    "shop_name": "无幂等键",
                    "service_phone": "",
                    "service_note": "",
                    "logo_key": "",
                    "address": "",
                    "business_hours": "",
                    "notice": ""
                },
                "confirm": true
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} Idempotency-Key 应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == "Idempotency-Key"),
            "422 应指向 Idempotency-Key（{label}）：{body}"
        );
    }

    // logo_key 非法值 422：非白名单 scheme / 路径穿越 / 不存在文件 / 非 image 文件。
    for (label, bad_logo) in [
        ("scheme", "https://evil.example/logo.png".to_owned()),
        ("traversal", "../secret.png".to_owned()),
        ("missing", "/api/v1/files/999999999".to_owned()),
        ("non_image", format!("/api/v1/files/{pdf_file_id}")),
    ] {
        let (status, body) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &admin_token,
            &format!("shop-badlogo-{label}-{tag}"),
            json!({
                "group": "shop",
                "values": {
                    "shop_name": "非法 Logo",
                    "service_phone": "",
                    "service_note": "",
                    "logo_key": bad_logo,
                    "address": "",
                    "business_hours": "",
                    "notice": ""
                },
                "confirm": true
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法 logo_key（{label}）应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == "logo_key"),
            "422 应指向 logo_key（{label}）：{body}"
        );
    }

    // 1) 店铺信息：写入 → 读回 → 直查库 → 审计。
    let (status, initial) = get(
        &router,
        "/api/v1/admin/settings/shop?group=shop",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读店铺设置失败：{initial}");
    assert_eq!(initial["group"], "shop");
    assert_eq!(
        initial["values"]["shop_name"],
        original_settings["shop_name"]
    );

    let shop_values = json!({
        "shop_name": format!("B3设置店{tag}"),
        "service_phone": "021-25000025",
        "service_note": "设置测试备注",
        "logo_key": logo_key.clone(),
        "address": "上海市测试路 25 号",
        "business_hours": "08:00-20:00",
        "notice": "测试公告"
    });
    let shop_key = format!("shop-{tag}");
    let shop_body = json!({
        "group": "shop",
        "values": shop_values,
        "confirm": true
    });
    let (status, saved) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &shop_key,
        shop_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "写店铺设置失败：{saved}");
    assert_eq!(saved["values"]["shop_name"], format!("B3设置店{tag}"));

    let (status, reread) = get(
        &router,
        "/api/v1/admin/settings/shop?group=shop",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读回店铺设置失败：{reread}");
    assert_eq!(reread["values"], saved["values"]);

    let db_shop: (String, String, String, String) = sqlx::query_as(
        "SELECT shop_name, service_phone, logo_key, address FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("直查店铺设置");
    assert_eq!(db_shop.0, format!("B3设置店{tag}"));
    assert_eq!(db_shop.1, "021-25000025");
    assert_eq!(db_shop.2, logo_key);
    assert_eq!(db_shop.3, "上海市测试路 25 号");

    let audit_after: Option<Value> = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.updated'
            AND after_data->>'group' = 'shop'
            AND after_data->'values'->>'shop_name' = $2
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .bind(format!("B3设置店{tag}"))
    .fetch_optional(&pool)
    .await
    .expect("查设置审计");
    let audit_after = audit_after.expect("写入设置必须落审计");
    assert_eq!(audit_after["confirmation"], "explicit");

    // 幂等：同键同参重放不重复写审计；同键异参 409。
    let audit_before_replay = audit_count_for_actor(&pool, admin_user_id, "settings.updated").await;
    let (status, replayed) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &shop_key,
        shop_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replayed}");
    assert_eq!(
        replayed["values"]["shop_name"],
        saved["values"]["shop_name"]
    );
    assert_eq!(
        audit_count_for_actor(&pool, admin_user_id, "settings.updated").await,
        audit_before_replay,
        "同键同参重放不得重复写审计"
    );
    let mut conflict_body = json!({
        "group": "shop",
        "values": {
            "shop_name": format!("B3冲突店{tag}"),
            "service_phone": "021-25000025",
            "service_note": "",
            "logo_key": "",
            "address": "",
            "business_hours": "",
            "notice": ""
        },
        "confirm": true
    });
    let (status, conflict) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &shop_key,
        conflict_body.take(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // 未显式确认 422；直查库确认 shop_settings / app_secrets 均未被改动。
    let settings_before_noconfirm = snapshot_settings(&pool).await;
    let secrets_before_noconfirm = snapshot_secrets(&pool).await;
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("shop-noconfirm-{tag}"),
        json!({
            "group": "shop",
            "values": shop_values,
            "confirm": false
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺确认应 422：{body}"
    );
    assert!(
        body["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|item| item["field"] == "confirm"),
        "422 应指向 confirm 字段：{body}"
    );
    let rejected = assert_rejected_audit(
        &pool,
        admin_user_id,
        "settings.updated",
        "confirmation_required",
        "shop",
    )
    .await;
    assert_eq!(rejected["confirmation"], "explicit");
    assert!(
        !rejected.to_string().contains(&format!("B3设置店{tag}")),
        "confirm 失败拒绝审计不得写入设置值：{rejected}"
    );
    assert_eq!(
        snapshot_settings(&pool).await,
        settings_before_noconfirm,
        "confirm=false 不得改动 shop_settings"
    );
    assert_eq!(
        snapshot_secrets(&pool).await,
        secrets_before_noconfirm,
        "confirm=false 不得改动 app_secrets"
    );

    // 2) 交易设置：非法值 422；改关单时长不影响既有 pending_payment 订单。
    let settings_before_invalid_trade = snapshot_settings(&pool).await;
    let secrets_before_invalid_trade = snapshot_secrets(&pool).await;
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("trade-bad-{tag}"),
        json!({
            "group": "trade",
            "values": {
                "min_order_cent": -1,
                "pay_timeout_minutes": 0,
                "after_sale_days": 7,
                "auto_confirm_days": 366,
                "cod_reminder_days": 7
            },
            "confirm": true
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法交易设置应 422：{body}"
    );
    let bad_fields: Vec<&str> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .filter_map(|item| item["field"].as_str())
        .collect();
    for field in ["min_order_cent", "pay_timeout_minutes", "auto_confirm_days"] {
        assert!(bad_fields.contains(&field), "422 缺少字段 {field}：{body}");
    }
    let (status, body) = get(
        &router,
        "/api/v1/admin/settings/shop?group=trade",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读交易设置失败：{body}");
    assert_eq!(
        body["values"]["pay_timeout_minutes"], original_settings["pay_timeout_minutes"],
        "422 不得改库"
    );
    assert_eq!(
        snapshot_settings(&pool).await,
        settings_before_invalid_trade,
        "非法交易值 422 不得改动 shop_settings"
    );
    assert_eq!(
        snapshot_secrets(&pool).await,
        secrets_before_invalid_trade,
        "非法交易值 422 不得改动 app_secrets"
    );

    let (status, saved_trade) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("trade-{tag}"),
        json!({
            "group": "trade",
            "values": {
                "min_order_cent": 5000,
                "pay_timeout_minutes": 15,
                "after_sale_days": 10,
                "auto_confirm_days": 5,
                "cod_reminder_days": 8
            },
            "confirm": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "写交易设置失败：{saved_trade}");
    assert_eq!(saved_trade["values"]["pay_timeout_minutes"], 15);
    assert_eq!(saved_trade["values"]["auto_confirm_days"], 5);

    let (status, reread_trade) = get(
        &router,
        "/api/v1/admin/settings/shop?group=trade",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读回交易设置失败：{reread_trade}");
    assert_eq!(reread_trade["values"], saved_trade["values"]);

    let (order_status, after_deadline): (String, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT status, pay_deadline_at FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&pool)
            .await
            .expect("直查进行中订单");
    assert_eq!(order_status, "pending_payment");
    assert_eq!(
        after_deadline,
        Some(original_deadline),
        "改关单时长不得修改既有 pending_payment 订单的 pay_deadline_at（下单快照）"
    );
    let (trade_after, trade_before): (Value, Value) = sqlx::query_as(
        "SELECT after_data, before_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.updated'
            AND after_data->>'group' = 'trade'
            AND after_data->'values'->>'pay_timeout_minutes' = '15'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查交易设置审计");
    assert_eq!(trade_after["values"]["min_order_cent"], 5000);
    assert_eq!(
        trade_before["values"]["pay_timeout_minutes"],
        original_settings["pay_timeout_minutes"]
    );

    // S6 关单扫描口径：改关单时长后，既有 pending_payment 订单仍未到期，关单扫描 closed=0 且状态不变。
    let close_report = state
        .close_orders_workflow()
        .run_once(100, Some("b3-0025-close-scan"))
        .await
        .expect("关单扫描");
    assert_eq!(
        close_report.closed, 0,
        "改关单时长后既有 pending_payment 订单不得被关单扫描关闭：{close_report:?}"
    );
    let (status_after_scan, deadline_after_scan): (String, Option<DateTime<Utc>>) =
        sqlx::query_as("SELECT status, pay_deadline_at FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&pool)
            .await
            .expect("关单扫描后直查进行中订单");
    assert_eq!(
        status_after_scan, "pending_payment",
        "关单扫描后既有订单仍应为 pending_payment"
    );
    assert_eq!(deadline_after_scan, Some(original_deadline));

    // 新单按新关单时长（15 分钟）生成 pay_deadline_at。
    let (address_id, sku_unit_id, warehouse_id, customer_phone) =
        seed_orderable_fixture(&pool, tag).await;
    let (status, mini) = call(
        &router,
        Method::POST,
        "/api/v1/auth/mini/login",
        None,
        None,
        Some(json!({"phone": customer_phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户小程序登录失败：{mini}");
    let customer_token = mini["token"].as_str().expect("客户 token").to_owned();
    let (status, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&customer_token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [{"sku_unit_id": sku_unit_id, "qty": 1}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新单报价失败：{quote}");
    let new_quote_id = quote["quote_id"].as_i64().expect("quote_id");
    let new_quote_version = quote["quote_version"]
        .as_str()
        .expect("quote_version")
        .to_owned();
    let (status, new_order) = call(
        &router,
        Method::POST,
        "/api/v1/orders",
        Some(&customer_token),
        Some(&format!("order-{tag}")),
        Some(json!({
            "quote_id": new_quote_id,
            "payment_method": "online",
            "quote_version": new_quote_version
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新单提交失败：{new_order}");
    assert_eq!(new_order["status"], "pending_payment");
    let (new_status, new_timeout_seconds): (String, f64) = sqlx::query_as(
        "SELECT status, EXTRACT(EPOCH FROM (pay_deadline_at - placed_at))::double precision
           FROM orders WHERE quote_id = $1",
    )
    .bind(new_quote_id)
    .fetch_one(&pool)
    .await
    .expect("查新单支付截止");
    assert_eq!(new_status, "pending_payment");
    assert!(
        (14.0 * 60.0..=16.0 * 60.0).contains(&new_timeout_seconds),
        "新单 deadline 应按新关单时长 15 分钟生成，实际 {new_timeout_seconds} 秒"
    );

    // 3) 支付设置：二次确认需当前登录密码；写入密钥后只回掩码；审计无明文。
    let payment_values = json!({
        "cod_enabled": true,
        "online_pay_enabled": true,
        "wechat_mch_id": "1900000025",
        "notify_url": "https://mall.example.com/api/v1/callbacks/wechatpay/order"
    });
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-nopass-{tag}"),
        json!({"group": "payment", "values": payment_values, "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺当前密码应 422：{body}"
    );
    assert!(
        body["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|item| item["field"] == "current_password"),
        "422 应指向 current_password：{body}"
    );
    let rejected = assert_rejected_audit(
        &pool,
        admin_user_id,
        "settings.confirm.denied",
        "password_required",
        "payment",
    )
    .await;
    assert!(
        !rejected.to_string().contains(PASSWORD),
        "拒绝审计不得包含口令：{rejected}"
    );
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-badpass-{tag}"),
        json!({
            "group": "payment",
            "values": payment_values,
            "confirm": true,
            "current_password": "wrong-password"
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "错误当前密码应 422：{body}"
    );
    assert!(
        body["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|item| item["field"] == "current_password"),
        "422 应指向 current_password：{body}"
    );
    let rejected = assert_rejected_audit(
        &pool,
        admin_user_id,
        "settings.confirm.denied",
        "password_mismatch",
        "payment",
    )
    .await;
    assert!(
        !rejected.to_string().contains("wrong-password"),
        "拒绝审计不得包含提交的密码：{rejected}"
    );

    // 输入校验收紧：notify_url 仅 https/合法公网地址；mch_id 字符集；文本拒 U+0000 → 422。
    let settings_before_bad_inputs = snapshot_settings(&pool).await;
    let secrets_before_bad_inputs = snapshot_secrets(&pool).await;
    for (label, bad_url) in [
        ("http", "http://mall.example.com/cb"),
        ("loopback", "https://127.0.0.1/cb"),
        ("private", "https://192.168.1.10/cb"),
        ("link_local", "https://169.254.169.254/latest"),
        ("ipv6_loopback", "https://[::1]/cb"),
        ("localhost", "https://localhost/cb"),
        ("nul", "https://mall.example.com/\u{0000}"),
    ] {
        let (status, body) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &admin_token,
            &format!("pay-badurl-{label}-{tag}"),
            json!({
                "group": "payment",
                "values": {"notify_url": bad_url},
                "confirm": true,
                "current_password": PASSWORD
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法 notify_url（{label}）应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == "notify_url"),
            "422 应指向 notify_url（{label}）：{body}"
        );
    }
    for (label, bad_mch) in [("space", "1900 0025"), ("symbol", "1900000025!")] {
        let (status, body) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &admin_token,
            &format!("pay-badmch-{label}-{tag}"),
            json!({
                "group": "payment",
                "values": {"wechat_mch_id": bad_mch},
                "confirm": true,
                "current_password": PASSWORD
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法 mch_id（{label}）应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == "wechat_mch_id"),
            "422 应指向 wechat_mch_id（{label}）：{body}"
        );
    }
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("shop-nul-{tag}"),
        json!({
            "group": "shop",
            "values": {
                "shop_name": "NUL",
                "service_phone": "",
                "service_note": "",
                "logo_key": "",
                "address": "",
                "business_hours": "",
                "notice": "bad\u{0000}text"
            },
            "confirm": true
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "含 U+0000 文本应 422：{body}"
    );
    assert!(
        body["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|item| item["field"] == "notice"),
        "422 应指向 notice：{body}"
    );
    assert_eq!(
        snapshot_settings(&pool).await,
        settings_before_bad_inputs,
        "非法 notify_url/mch_id/NUL 422 不得改动 shop_settings"
    );
    assert_eq!(
        snapshot_secrets(&pool).await,
        secrets_before_bad_inputs,
        "非法输入 422 不得改动 app_secrets"
    );

    let pay_secret = format!("pay-api-v3-{tag}-ABCD");
    let pay_mask = format!("****{}", &pay_secret[pay_secret.len() - 4..]);
    let (status, saved_payment) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-{tag}"),
        json!({
            "group": "payment",
            "values": {
                "cod_enabled": true,
                "online_pay_enabled": true,
                "wechat_mch_id": "1900000025",
                "notify_url": "https://mall.example.com/api/v1/callbacks/wechatpay/order",
                "wechatpay_api_v3_key": pay_secret
            },
            "confirm": true,
            "current_password": PASSWORD
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "写支付设置失败：{saved_payment}");
    assert_eq!(saved_payment["values"]["wechat_mch_id"], "1900000025");
    assert_eq!(
        saved_payment["values"]["wechatpay_api_v3_key_configured"],
        true
    );
    assert_eq!(
        saved_payment["values"]["wechatpay_api_v3_key_masked"],
        pay_mask
    );
    assert!(
        !saved_payment.to_string().contains(&pay_secret),
        "支付设置响应不得回显明文密钥"
    );

    let (status, reread_payment) = get(
        &router,
        "/api/v1/admin/settings/shop?group=payment",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读回支付设置失败：{reread_payment}");
    assert_eq!(
        reread_payment["values"]["wechatpay_api_v3_key_masked"],
        pay_mask
    );
    assert!(!reread_payment.to_string().contains(&pay_secret));

    let (cipher_text, nonce, key_version, updated_by): (Vec<u8>, Vec<u8>, i16, Option<i64>) =
        sqlx::query_as(
            "SELECT cipher_text, nonce, key_version, updated_by FROM app_secrets WHERE name = $1",
        )
        .bind("wechatpay_api_v3_key")
        .fetch_one(&pool)
        .await
        .expect("直查支付密钥密文");
    assert_eq!(key_version, 1);
    assert_eq!(nonce.len(), 12);
    assert_eq!(updated_by, Some(admin_user_id));
    assert!(
        !cipher_text
            .windows(pay_secret.len())
            .any(|window| window == pay_secret.as_bytes()),
        "app_secrets 中不得出现支付密钥明文"
    );
    assert_eq!(
        state
            .settings_admin_workflow()
            .reveal_secret_internal("wechatpay_api_v3_key")
            .await
            .expect("内部解密路径可用"),
        pay_secret
    );

    let (payment_after, payment_before): (Value, Value) = sqlx::query_as(
        "SELECT after_data, before_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.updated'
            AND after_data->>'group' = 'payment'
            AND after_data->'values'->>'wechatpay_api_v3_key_configured' = 'true'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查支付设置审计");
    assert_eq!(
        payment_after["values"]["wechatpay_api_v3_key_configured"],
        true
    );
    assert_eq!(
        payment_after["values"]["wechatpay_api_v3_key_masked"],
        pay_mask
    );
    assert_eq!(payment_after["values"]["wechat_mch_id"], "****0025");
    assert_eq!(payment_after["values"]["notify_url"], "mall.example.com");
    assert_eq!(
        payment_before["values"]["wechatpay_api_v3_key_configured"],
        false
    );
    let secret_audit: Option<Value> = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'secret.updated'
            AND after_data->>'field' = 'wechatpay_api_v3_key'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_optional(&pool)
    .await
    .expect("查凭据审计");
    let secret_audit = secret_audit.expect("写支付密钥必须写 secret.updated");
    assert_eq!(secret_audit["operation"], "set");
    assert_eq!(secret_audit["masked"], pay_mask);
    assert!(!secret_audit.to_string().contains(&pay_secret));

    // 非密钥字段可选补丁：只改 cod_enabled，其余字段保持。
    let (status, patched_payment) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-patch-{tag}"),
        json!({
            "group": "payment",
            "values": {"cod_enabled": false},
            "confirm": true,
            "current_password": PASSWORD
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "支付非密钥补丁失败：{patched_payment}"
    );
    assert_eq!(patched_payment["values"]["cod_enabled"], false);
    assert_eq!(patched_payment["values"]["online_pay_enabled"], true);
    assert_eq!(patched_payment["values"]["wechat_mch_id"], "1900000025");
    assert_eq!(
        patched_payment["values"]["notify_url"],
        "https://mall.example.com/api/v1/callbacks/wechatpay/order"
    );
    assert_eq!(
        patched_payment["values"]["wechatpay_api_v3_key_configured"],
        true
    );

    // 清除支付密钥：clear 非空且没有新密钥时不动非密钥列（即使 values 带了不同值）。
    let (status, cleared_payment) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-clear-{tag}"),
        json!({
            "group": "payment",
            "values": {
                "cod_enabled": true,
                "online_pay_enabled": false,
                "wechat_mch_id": "1900000099",
                "notify_url": "https://other.example/x"
            },
            "clear": ["wechatpay_api_v3_key"],
            "confirm": true,
            "current_password": PASSWORD
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "清除支付密钥失败：{cleared_payment}"
    );
    assert_eq!(
        cleared_payment["values"]["wechatpay_api_v3_key_configured"],
        false
    );
    assert_eq!(
        cleared_payment["values"]["wechatpay_api_v3_key_masked"],
        Value::Null
    );
    assert_eq!(cleared_payment["values"]["cod_enabled"], false);
    assert_eq!(cleared_payment["values"]["online_pay_enabled"], true);
    assert_eq!(cleared_payment["values"]["wechat_mch_id"], "1900000025");
    assert_eq!(
        cleared_payment["values"]["notify_url"],
        "https://mall.example.com/api/v1/callbacks/wechatpay/order"
    );
    let db_payment: (bool, bool, String, String) = sqlx::query_as(
        "SELECT cod_enabled, online_pay_enabled, wechat_mch_id, notify_url
           FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("直查清除后的支付非密钥列");
    assert!(!db_payment.0);
    assert!(db_payment.1);
    assert_eq!(db_payment.2, "1900000025");
    assert_eq!(
        db_payment.3,
        "https://mall.example.com/api/v1/callbacks/wechatpay/order"
    );
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM app_secrets WHERE name = $1")
            .bind("wechatpay_api_v3_key")
            .fetch_one(&pool)
            .await
            .expect("查清除后的凭据");
    assert_eq!(remaining, 0, "清除后 app_secrets 行应删除");

    // 审计全量检查：无明文密钥、无登录口令、无完整 notify_url 路径与完整 mch_id。
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE $2
                 OR COALESCE(after_data::text, '') LIKE $2
                 OR COALESCE(before_data::text, '') LIKE $3
                 OR COALESCE(after_data::text, '') LIKE $3
                 OR COALESCE(before_data::text, '') LIKE $4
                 OR COALESCE(after_data::text, '') LIKE $4
                 OR COALESCE(before_data::text, '') LIKE $5
                 OR COALESCE(after_data::text, '') LIKE $5)",
    )
    .bind(admin_user_id)
    .bind(format!("%{pay_secret}%"))
    .bind(format!("%{PASSWORD}%"))
    .bind("%/callbacks/wechatpay/order%")
    .bind("%1900000025%")
    .fetch_one(&pool)
    .await
    .expect("查审计明文泄漏");
    assert_eq!(
        leaked, 0,
        "审计不得出现明文密钥、登录口令、完整 notify_url 或完整 mch_id"
    );

    restore_secrets(&pool, &original_secrets).await;
    restore_settings(&pool, &original_settings).await;
    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn miniprogram_and_map_secrets_encrypted_masked_and_decryptable() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let original_settings = snapshot_settings(&pool).await;
    let original_secrets = snapshot_secrets(&pool).await;
    let (router, state) = build_state(&url, test_cipher()).await;

    let (admin_user_id, _admin_identity, admin_login) =
        add_staff(&pool, tag, "admin", &["settings.manage"]).await;
    let admin_token = staff_login(&router, &admin_login).await;

    // 1) 小程序：写入 AppID + AppSecret；只回掩码；库里只有密文；审计无明文。
    let app_id = format!("wx{tag}");
    let app_secret = format!("mini-secret-{tag}-WXYZ");
    let app_mask = format!("****{}", &app_secret[app_secret.len() - 4..]);
    let (status, saved) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-{tag}"),
        json!({
            "app_id": app_id,
            "app_secret": app_secret,
            "confirm": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "写小程序设置失败：{saved}");
    assert_eq!(saved["app_id"], app_id);
    assert_eq!(saved["app_secret_configured"], true);
    assert_eq!(saved["app_secret_masked"], app_mask);
    assert!(
        !saved.to_string().contains(&app_secret),
        "小程序设置响应不得回显明文 AppSecret"
    );

    let (status, reread) = get(&router, "/api/v1/admin/settings/miniprogram", &admin_token).await;
    assert_eq!(status, StatusCode::OK, "读小程序设置失败：{reread}");
    assert_eq!(reread["app_id"], app_id);
    assert_eq!(reread["app_secret_masked"], app_mask);
    assert!(!reread.to_string().contains(&app_secret));

    let (cipher_text, nonce, key_version, updated_by): (Vec<u8>, Vec<u8>, i16, Option<i64>) =
        sqlx::query_as(
            "SELECT cipher_text, nonce, key_version, updated_by FROM app_secrets WHERE name = $1",
        )
        .bind("miniprogram_app_secret")
        .fetch_one(&pool)
        .await
        .expect("直查小程序密文");
    assert_eq!(key_version, 1);
    assert_eq!(nonce.len(), 12);
    assert_eq!(updated_by, Some(admin_user_id));
    assert!(
        !cipher_text
            .windows(app_secret.len())
            .any(|window| window == app_secret.as_bytes()),
        "app_secrets 中不得出现 AppSecret 明文"
    );
    assert_eq!(
        state
            .settings_admin_workflow()
            .reveal_secret_internal("miniprogram_app_secret")
            .await
            .expect("内部解密路径可用"),
        app_secret
    );

    // 错误主密钥解密失败。
    let wrong_cipher = SecretCipher::from_single_key(1, [9u8; 32]).expect("错误密钥");
    assert!(
        wrong_cipher
            .decrypt("miniprogram_app_secret", &cipher_text, &nonce, key_version)
            .is_err(),
        "错误主密钥必须解密失败"
    );

    let mini_audit: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'secret.updated'
            AND after_data->>'field' = 'miniprogram_app_secret'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查小程序凭据审计");
    assert_eq!(mini_audit["masked"], app_mask);
    assert!(!mini_audit.to_string().contains(&app_secret));
    let app_id_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.updated'
            AND after_data->>'group' = 'miniprogram'
            AND after_data->'values'->>'app_id' = $2",
    )
    .bind(admin_user_id)
    .bind(&app_id)
    .fetch_one(&pool)
    .await
    .expect("查 AppID 审计");
    assert_eq!(app_id_audit, 1, "AppID 变更应写 settings.updated");

    // 替换 AppSecret：密文变化、掩码变化、审计 operation=replaced。
    let app_secret2 = format!("mini-secret-{tag}-MNOP");
    let app_mask2 = format!("****{}", &app_secret2[app_secret2.len() - 4..]);
    let (status, replaced) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-replace-{tag}"),
        json!({"app_secret": app_secret2, "confirm": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "替换小程序密钥失败：{replaced}");
    assert_eq!(replaced["app_secret_masked"], app_mask2);
    let (cipher2, nonce2): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT cipher_text, nonce FROM app_secrets WHERE name = $1")
            .bind("miniprogram_app_secret")
            .fetch_one(&pool)
            .await
            .expect("直查替换后密文");
    assert_ne!(cipher2, cipher_text, "替换必须重加密并换 nonce");
    assert_ne!(nonce2, nonce);
    let replace_audit: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'secret.updated'
            AND after_data->>'field' = 'miniprogram_app_secret'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查替换审计");
    assert_eq!(replace_audit["operation"], "replaced");
    assert_eq!(replace_audit["masked"], app_mask2);

    // 校验：app_id 非法字符/NUL 422。
    for (label, bad_app_id) in [("space", "wx bad!"), ("nul", "wx\u{0000}id")] {
        let (status, body) = put_key(
            &router,
            "/api/v1/admin/settings/miniprogram",
            &admin_token,
            &format!("mini-badapp-{label}-{tag}"),
            json!({"app_id": bad_app_id, "confirm": true}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法 app_id（{label}）应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == "app_id"),
            "422 应指向 app_id（{label}）：{body}"
        );
    }

    // 校验：未确认 422、空密钥 422、同时写入与清除 422。
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-bad-{tag}"),
        json!({"app_secret": "x", "confirm": false}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺确认应 422：{body}"
    );
    let rejected = assert_rejected_audit(
        &pool,
        admin_user_id,
        "settings.updated",
        "confirmation_required",
        "miniprogram",
    )
    .await;
    assert!(
        !rejected.to_string().contains("app_secret"),
        "拒绝审计不得包含凭据字段值：{rejected}"
    );
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-empty-{tag}"),
        json!({"app_secret": "  ", "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空密钥应 422：{body}"
    );
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-both-{tag}"),
        json!({"app_secret": "value", "clear": ["app_secret"], "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "同时写清应 422：{body}"
    );

    // 清除 AppSecret。
    let (status, cleared) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-clear-{tag}"),
        json!({"clear": ["app_secret"], "confirm": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "清除小程序密钥失败：{cleared}");
    assert_eq!(cleared["app_secret_configured"], false);
    assert_eq!(cleared["app_secret_masked"], Value::Null);
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM app_secrets WHERE name = $1")
            .bind("miniprogram_app_secret")
            .fetch_one(&pool)
            .await
            .expect("查小程序凭据行");
    assert_eq!(remaining, 0, "清除后小程序密钥行应删除");

    // 2) 地图凭据：写入两个、只回掩码、替换/清除、审计无明文。
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-noconfirm-{tag}"),
        json!({"amap_key": "should-not-store", "confirm": false}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "地图凭据缺确认应 422：{body}"
    );
    let rejected = assert_rejected_audit(
        &pool,
        admin_user_id,
        "secret.updated",
        "confirmation_required",
        "map",
    )
    .await;
    assert!(
        !rejected.to_string().contains("should-not-store"),
        "拒绝审计不得包含凭据值：{rejected}"
    );
    let amap_key = format!("amap-key-{tag}-QWER");
    let amap_code = format!("amap-code-{tag}-TYUI");
    let amap_mask = format!("****{}", &amap_key[amap_key.len() - 4..]);
    let code_mask = format!("****{}", &amap_code[amap_code.len() - 4..]);
    let (status, map_saved) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-{tag}"),
        json!({
            "amap_key": amap_key,
            "amap_security_code": amap_code,
            "confirm": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "写地图凭据失败：{map_saved}");
    assert_eq!(map_saved["amap_key_configured"], true);
    assert_eq!(map_saved["amap_key_masked"], amap_mask);
    assert_eq!(map_saved["amap_security_code_configured"], true);
    assert_eq!(map_saved["amap_security_code_masked"], code_mask);
    assert!(!map_saved.to_string().contains(&amap_key));
    assert!(!map_saved.to_string().contains(&amap_code));

    let (status, map_read) = get(&router, "/api/v1/admin/settings/map", &admin_token).await;
    assert_eq!(status, StatusCode::OK, "读地图凭据失败：{map_read}");
    assert_eq!(map_read["amap_key_masked"], amap_mask);
    assert_eq!(map_read["amap_security_code_masked"], code_mask);
    assert!(!map_read.to_string().contains(&amap_key));
    assert!(!map_read.to_string().contains(&amap_code));

    let rows: Vec<(String, Vec<u8>, Vec<u8>, i16)> = sqlx::query_as(
        "SELECT name, cipher_text, nonce, key_version FROM app_secrets
          WHERE name IN ('amap_key', 'amap_security_code') ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .expect("直查地图密文");
    assert_eq!(rows.len(), 2);
    for (name, cipher, nonce, key_version) in &rows {
        assert_eq!(nonce.len(), 12, "{name} nonce 必须 12 字节");
        assert_eq!(*key_version, 1);
        let plain = if name == "amap_key" {
            &amap_key
        } else {
            &amap_code
        };
        assert!(
            !cipher
                .windows(plain.len())
                .any(|window| window == plain.as_bytes()),
            "{name} 不得存明文"
        );
    }
    assert_eq!(
        state
            .settings_admin_workflow()
            .reveal_secret_internal("amap_key")
            .await
            .expect("内部解密 amap_key"),
        amap_key
    );
    assert_eq!(
        state
            .settings_admin_workflow()
            .reveal_secret_internal("amap_security_code")
            .await
            .expect("内部解密 amap_security_code"),
        amap_code
    );

    let amap_audit: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'secret.updated'
            AND after_data->>'field' = 'amap_key'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查地图凭据审计");
    assert_eq!(amap_audit["masked"], amap_mask);
    assert!(!amap_audit.to_string().contains(&amap_key));

    // 替换 amap_key + 清除 amap_security_code。
    let amap_key2 = format!("amap-key-{tag}-ASDF");
    let amap_mask2 = format!("****{}", &amap_key2[amap_key2.len() - 4..]);
    let (status, map_updated) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-upd-{tag}"),
        json!({
            "amap_key": amap_key2,
            "clear": ["amap_security_code"],
            "confirm": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "更新地图凭据失败：{map_updated}");
    assert_eq!(map_updated["amap_key_masked"], amap_mask2);
    assert_eq!(map_updated["amap_security_code_configured"], false);
    assert_eq!(map_updated["amap_security_code_masked"], Value::Null);
    let code_audit: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'secret.updated'
            AND after_data->>'field' = 'amap_security_code'
          ORDER BY id DESC LIMIT 1",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查清除地图凭据审计");
    assert_eq!(code_audit["operation"], "cleared");
    assert_eq!(code_audit["configured"], false);

    // 并发反向 clear 零 40P01 死锁：统一锁 + name 字典序。
    let amap_code3 = format!("amap-code3-{tag}-YYYY");
    let (status, reseeded) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-reseed-{tag}"),
        json!({
            "amap_key": amap_key2,
            "amap_security_code": amap_code3,
            "confirm": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重新写入地图凭据失败：{reseeded}");
    let clear_key_a = format!("map-conc-a-{tag}");
    let clear_key_b = format!("map-conc-b-{tag}");
    let clear_a = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &clear_key_a,
        json!({
            "clear": ["amap_key", "amap_security_code"],
            "confirm": true
        }),
    );
    let clear_b = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &clear_key_b,
        json!({
            "clear": ["amap_security_code", "amap_key"],
            "confirm": true
        }),
    );
    let ((status_a, body_a), (status_b, body_b)) = tokio::join!(clear_a, clear_b);
    assert_eq!(status_a, StatusCode::OK, "并发 clear A 应 200：{body_a}");
    assert_eq!(status_b, StatusCode::OK, "并发 clear B 应 200：{body_b}");
    let map_rows: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM app_secrets
          WHERE name IN ('amap_key', 'amap_security_code')",
    )
    .fetch_one(&pool)
    .await
    .expect("查并发清除后的地图凭据");
    assert_eq!(map_rows, 0, "并发反向 clear 后两行都应清除");

    // 全部审计不得出现任何明文凭据。
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE $2
                 OR COALESCE(after_data::text, '') LIKE $2
                 OR COALESCE(before_data::text, '') LIKE $3
                 OR COALESCE(after_data::text, '') LIKE $3
                 OR COALESCE(before_data::text, '') LIKE $4
                 OR COALESCE(after_data::text, '') LIKE $4
                 OR COALESCE(before_data::text, '') LIKE $5
                 OR COALESCE(after_data::text, '') LIKE $5)",
    )
    .bind(admin_user_id)
    .bind(format!("%{app_secret}%"))
    .bind(format!("%{app_secret2}%"))
    .bind(format!("%{amap_key}%"))
    .bind(format!("%{amap_code3}%"))
    .fetch_one(&pool)
    .await
    .expect("查审计明文泄漏");
    assert_eq!(leaked, 0, "审计不得出现明文凭据");

    restore_secrets(&pool, &original_secrets).await;
    restore_settings(&pool, &original_settings).await;
    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn old_key_missing_degrades_reads_writes_and_clear_without_500() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let original_settings = snapshot_settings(&pool).await;
    let original_secrets = snapshot_secrets(&pool).await;

    // 库里保留 v1 旧密钥加密的行；当前应用只注入 v2 主密钥（旧钥已移除）。
    let old_cipher = SecretCipher::from_single_key(1, [9u8; 32]).expect("旧主密钥");
    let pay_secret = format!("legacy-pay-{tag}-OLDP");
    let mini_secret = format!("legacy-mini-{tag}-OLDK");
    let amap_secret = format!("legacy-amap-{tag}-OLDQ");
    seed_old_version_secret(&pool, &old_cipher, "wechatpay_api_v3_key", &pay_secret).await;
    seed_old_version_secret(&pool, &old_cipher, "miniprogram_app_secret", &mini_secret).await;
    seed_old_version_secret(&pool, &old_cipher, "amap_key", &amap_secret).await;

    let rotated_only = SecretCipher::from_single_key(2, [7u8; 32]).expect("新主密钥");
    let (router, state) = build_state(&url, rotated_only).await;
    let (admin_user_id, _admin_identity, admin_login) =
        add_staff(&pool, tag, "admin", &["settings.manage"]).await;
    let admin_token = staff_login(&router, &admin_login).await;

    // readiness 密钥环完备性（B3-3 返工回退）：app_secrets 每行都是当前生效凭据，
    // 任何现存行 key_version 不在密钥环内即判 down（503），并记录带 active/missing 的告警日志。
    let (log_buffer, log_guard) = capture_logs();
    let (ready_status, secrets_down, ready_body) = readiness_has_secrets_down(&router).await;
    drop(log_guard);
    assert_eq!(
        ready_status,
        StatusCode::SERVICE_UNAVAILABLE,
        "存在密钥环外 key_version 时 readiness 应 503：{ready_body}"
    );
    assert!(secrets_down, "readiness 应包含 secrets=down：{ready_body}");
    let logs = String::from_utf8_lossy(&log_buffer.lock().expect("日志缓冲锁")).to_string();
    assert!(
        logs.contains("missing_key_versions")
            && logs.contains("[1]")
            && logs.contains("active_key_version")
            && logs.contains("2"),
        "密钥环外版本应记录含 active_key_version 与 missing_key_versions 的告警日志：{logs}"
    );

    // 内部解密路径会失败（旧钥缺失），但后台读接口必须降级 200 且不泄漏明文。
    assert!(
        state
            .settings_admin_workflow()
            .reveal_secret_internal("wechatpay_api_v3_key")
            .await
            .is_err(),
        "旧钥缺失时内部解密应失败"
    );

    // 支付段读：200，configured=true, masked=null。
    let (status, payment) = get(
        &router,
        "/api/v1/admin/settings/shop?group=payment",
        &admin_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时读支付设置不应 500：{payment}"
    );
    assert_eq!(payment["values"]["wechatpay_api_v3_key_configured"], true);
    assert_eq!(
        payment["values"]["wechatpay_api_v3_key_masked"],
        Value::Null
    );
    assert!(
        !payment.to_string().contains(&pay_secret),
        "响应不得泄漏明文"
    );

    // 支付段写非凭据字段：200（不因旧行无法解密而阻断），旧密文行保留。
    let payment_values = json!({
        "cod_enabled": true,
        "online_pay_enabled": true,
        "wechat_mch_id": "1900000026",
        "notify_url": "https://mall.example.com/api/v1/callbacks/wechatpay/order"
    });
    let (status, payment_saved) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-legacy-write-{tag}"),
        json!({
            "group": "payment",
            "values": payment_values,
            "confirm": true,
            "current_password": PASSWORD
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时写支付非凭据字段不应 500：{payment_saved}"
    );
    assert_eq!(payment_saved["values"]["wechat_mch_id"], "1900000026");
    assert_eq!(
        payment_saved["values"]["wechatpay_api_v3_key_configured"],
        true
    );
    assert_eq!(
        payment_saved["values"]["wechatpay_api_v3_key_masked"],
        Value::Null
    );
    assert!(!payment_saved.to_string().contains(&pay_secret));
    let db_mch: String = sqlx::query_scalar("SELECT wechat_mch_id FROM shop_settings WHERE id = 1")
        .fetch_one(&pool)
        .await
        .expect("直查支付设置");
    assert_eq!(db_mch, "1900000026");
    let still_there: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM app_secrets WHERE name = $1")
            .bind("wechatpay_api_v3_key")
            .fetch_one(&pool)
            .await
            .expect("查旧版本支付密钥行");
    assert_eq!(still_there, 1, "写非凭据字段不得删除旧版本密钥行");

    // 覆盖写入新密钥自愈坏行：200，旧 v1 行被 v2 密文替换。
    let pay_secret_new = format!("legacy-pay-new-{tag}-NEW2");
    let pay_mask_new = format!("****{}", &pay_secret_new[pay_secret_new.len() - 4..]);
    let (status, payment_overwritten) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-legacy-overwrite-{tag}"),
        json!({
            "group": "payment",
            "values": {"wechatpay_api_v3_key": pay_secret_new},
            "confirm": true,
            "current_password": PASSWORD
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时覆盖写入新密钥不应 500：{payment_overwritten}"
    );
    assert_eq!(
        payment_overwritten["values"]["wechatpay_api_v3_key_configured"],
        true
    );
    assert_eq!(
        payment_overwritten["values"]["wechatpay_api_v3_key_masked"],
        pay_mask_new
    );
    assert_eq!(
        payment_overwritten["values"]["wechat_mch_id"], "1900000026",
        "覆盖写入密钥不应覆盖非密钥列"
    );
    let overwritten_kv: i16 =
        sqlx::query_scalar("SELECT key_version FROM app_secrets WHERE name = $1")
            .bind("wechatpay_api_v3_key")
            .fetch_one(&pool)
            .await
            .expect("查覆盖后支付密钥版本");
    assert_eq!(overwritten_kv, 2, "覆盖写入应使用 active v2 自愈坏行");

    // 支付段清除：200，clear 不依赖解密，旧行删除；clear 不改非密钥列。
    let (status, payment_cleared) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-legacy-clear-{tag}"),
        json!({
            "group": "payment",
            "values": {"wechat_mch_id": "1900000099"},
            "clear": ["wechatpay_api_v3_key"],
            "confirm": true,
            "current_password": PASSWORD
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时清除支付密钥不应 500：{payment_cleared}"
    );
    assert_eq!(
        payment_cleared["values"]["wechatpay_api_v3_key_configured"],
        false
    );
    assert_eq!(
        payment_cleared["values"]["wechatpay_api_v3_key_masked"],
        Value::Null
    );
    assert_eq!(
        payment_cleared["values"]["wechat_mch_id"], "1900000026",
        "clear 不得覆盖非密钥列"
    );
    let db_mch_after_clear: String =
        sqlx::query_scalar("SELECT wechat_mch_id FROM shop_settings WHERE id = 1")
            .fetch_one(&pool)
            .await
            .expect("直查 clear 后支付设置");
    assert_eq!(db_mch_after_clear, "1900000026");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM app_secrets WHERE name = $1")
            .bind("wechatpay_api_v3_key")
            .fetch_one(&pool)
            .await
            .expect("查清除后的旧版本支付密钥");
    assert_eq!(remaining, 0, "clear 必须真正删除旧版本密钥行");

    // 小程序：GET 降级 200；只改 app_id 也 200；随后 clear 200。
    let (status, mini) = get(&router, "/api/v1/admin/settings/miniprogram", &admin_token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时读小程序设置不应 500：{mini}"
    );
    assert_eq!(mini["app_secret_configured"], true);
    assert_eq!(mini["app_secret_masked"], Value::Null);
    assert!(!mini.to_string().contains(&mini_secret));

    let new_app_id = format!("wxnew{tag}");
    let (status, mini_saved) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-legacy-appid-{tag}"),
        json!({"app_id": new_app_id, "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时只改小程序 app_id 不应 500：{mini_saved}"
    );
    assert_eq!(mini_saved["app_id"], new_app_id);
    assert_eq!(mini_saved["app_secret_configured"], true);
    assert_eq!(mini_saved["app_secret_masked"], Value::Null);
    assert!(!mini_saved.to_string().contains(&mini_secret));
    let mini_still: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM app_secrets WHERE name = $1")
            .bind("miniprogram_app_secret")
            .fetch_one(&pool)
            .await
            .expect("查旧版本小程序密钥行");
    assert_eq!(mini_still, 1, "只改 app_id 不得删除旧版本小程序密钥行");

    let mini_secret_new = format!("legacy-mini-new-{tag}-NEW2");
    let mini_mask_new = format!("****{}", &mini_secret_new[mini_secret_new.len() - 4..]);
    let (status, mini_overwritten) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-legacy-overwrite-{tag}"),
        json!({"app_secret": mini_secret_new, "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时覆盖小程序密钥不应 500：{mini_overwritten}"
    );
    assert_eq!(mini_overwritten["app_secret_configured"], true);
    assert_eq!(mini_overwritten["app_secret_masked"], mini_mask_new);
    let mini_overwritten_kv: i16 =
        sqlx::query_scalar("SELECT key_version FROM app_secrets WHERE name = $1")
            .bind("miniprogram_app_secret")
            .fetch_one(&pool)
            .await
            .expect("查覆盖后小程序密钥版本");
    assert_eq!(mini_overwritten_kv, 2, "覆盖写入应使用 active v2 自愈坏行");

    let (status, mini_cleared) = put_key(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &admin_token,
        &format!("mini-legacy-clear-{tag}"),
        json!({"clear": ["app_secret"], "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时清除小程序密钥不应 500：{mini_cleared}"
    );
    assert_eq!(mini_cleared["app_secret_configured"], false);
    assert_eq!(mini_cleared["app_secret_masked"], Value::Null);

    // 地图：GET 降级 200；未触碰字段坏行不拖垮另一字段写入；clear 200。
    let (status, map) = get(&router, "/api/v1/admin/settings/map", &admin_token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时读地图凭据不应 500：{map}"
    );
    assert_eq!(map["amap_key_configured"], true);
    assert_eq!(map["amap_key_masked"], Value::Null);
    assert!(!map.to_string().contains(&amap_secret));
    let map_code_new = format!("legacy-code-new-{tag}-GOOD");
    let map_code_mask = format!("****{}", &map_code_new[map_code_new.len() - 4..]);
    let (status, map_partial) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-legacy-partial-{tag}"),
        json!({"amap_security_code": map_code_new, "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "未触碰字段为坏行时写入另一字段不应 500：{map_partial}"
    );
    assert_eq!(map_partial["amap_key_configured"], true);
    assert_eq!(map_partial["amap_key_masked"], Value::Null);
    assert_eq!(map_partial["amap_security_code_configured"], true);
    assert_eq!(map_partial["amap_security_code_masked"], map_code_mask);
    assert!(!map_partial.to_string().contains(&map_code_new));
    let map_security_db: (Vec<u8>, i16) = sqlx::query_as(
        "SELECT cipher_text, key_version FROM app_secrets WHERE name = 'amap_security_code'",
    )
    .fetch_one(&pool)
    .await
    .expect("直查新写地图安全码");
    assert_eq!(map_security_db.1, 2, "新写入应使用 active v2 主密钥");
    let (status, map_key_cleared) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-legacy-clear-key-{tag}"),
        json!({"clear": ["amap_key"], "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧钥缺失时清除地图 key 不应 500：{map_key_cleared}"
    );
    assert_eq!(map_key_cleared["amap_key_configured"], false);
    assert_eq!(map_key_cleared["amap_key_masked"], Value::Null);
    assert_eq!(map_key_cleared["amap_security_code_configured"], true);
    assert_eq!(map_key_cleared["amap_security_code_masked"], map_code_mask);
    let (status, map_cleared) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &admin_token,
        &format!("map-legacy-clear-{tag}"),
        json!({"clear": ["amap_security_code"], "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "清除地图安全码不应 500：{map_cleared}"
    );
    assert_eq!(map_cleared["amap_key_configured"], false);
    assert_eq!(map_cleared["amap_security_code_configured"], false);

    // 旧版本行全部清除后 readiness 恢复 200（secrets 检查 up）。
    let (ready_status, secrets_down, ready_body) = readiness_has_secrets_down(&router).await;
    assert_eq!(
        ready_status,
        StatusCode::OK,
        "清除全部旧版本行后 readiness 应恢复 200：{ready_body}"
    );
    assert!(
        !secrets_down,
        "readiness secrets 检查应恢复 up：{ready_body}"
    );

    // 审计与响应均不含旧明文。
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE $2
                 OR COALESCE(after_data::text, '') LIKE $2
                 OR COALESCE(before_data::text, '') LIKE $3
                 OR COALESCE(after_data::text, '') LIKE $3
                 OR COALESCE(before_data::text, '') LIKE $4
                 OR COALESCE(after_data::text, '') LIKE $4)",
    )
    .bind(admin_user_id)
    .bind(format!("%{pay_secret}%"))
    .bind(format!("%{mini_secret}%"))
    .bind(format!("%{amap_secret}%"))
    .fetch_one(&pool)
    .await
    .expect("查旧明文泄漏");
    assert_eq!(leaked, 0, "降级路径不得把旧明文写入审计");

    restore_secrets(&pool, &original_secrets).await;
    restore_settings(&pool, &original_settings).await;
    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn password_attempt_rate_limit_returns_429_and_audits_denied() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let (router, _state) = build_state(&url, test_cipher()).await;
    let (admin_user_id, _admin_identity, admin_login) =
        add_staff(&pool, tag, "admin", &["settings.manage"]).await;
    let admin_token = staff_login(&router, &admin_login).await;
    let settings_before_rl = snapshot_settings(&pool).await;
    let secrets_before_rl = snapshot_secrets(&pool).await;

    // 固定窗口限频在整分钟边界会翻篇；循环累计到触发 429，避免用例恰跨窗口边界误报。
    let mut mismatch_attempts = 0i64;
    let mut locked_body: Option<Value> = None;
    for attempt in 0..25 {
        let (status, body) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &admin_token,
            &format!("pay-rl-{attempt}-{tag}"),
            json!({
                "group": "payment",
                "values": {"cod_enabled": true},
                "confirm": true,
                "current_password": "wrong-password"
            }),
        )
        .await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            assert!(
                attempt >= 10,
                "未超过失败上限不应 429（仅失败 {attempt} 次）：{body}"
            );
            mismatch_attempts = attempt as i64;
            locked_body = Some(body);
            break;
        }
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "第 {} 次错误密码应 422：{body}",
            attempt + 1
        );
    }
    let body = locked_body.expect("连续错误密码应触发 429");
    assert_eq!(body["code"], "RATE_LIMITED");
    assert!(
        body["retry_after_seconds"]
            .as_u64()
            .is_some_and(|value| value > 0),
        "429 应带 retry_after_seconds：{body}"
    );
    assert_eq!(
        snapshot_settings(&pool).await,
        settings_before_rl,
        "限频 429 不得改动 shop_settings"
    );
    assert_eq!(
        snapshot_secrets(&pool).await,
        secrets_before_rl,
        "限频 429 不得改动 app_secrets"
    );

    let mismatch_audits: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.confirm.denied'
            AND after_data->>'reason' = 'password_mismatch'",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查密码错误拒绝审计");
    assert_eq!(mismatch_audits, mismatch_attempts);
    let rate_limited_audits: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.confirm.denied'
            AND after_data->>'reason' = 'rate_limited'",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查限频拒绝审计");
    assert_eq!(rate_limited_audits, 1);
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE '%wrong-password%'
                 OR COALESCE(after_data::text, '') LIKE '%wrong-password%')",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查拒绝审计口令泄漏");
    assert_eq!(leaked, 0, "拒绝审计绝不得记录口令");

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn settings_manage_forbidden_and_bootstrap_grant() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let (router, _state) = build_state(&url, test_cipher()).await;

    // 无 settings.manage：读写均 403 且写 access.denied。
    let (no_perm_user_id, _no_perm_identity, no_perm_login) =
        add_staff(&pool, tag, "noperm", &["order.view"]).await;
    let no_perm_token = staff_login(&router, &no_perm_login).await;

    let (status, body) = get(
        &router,
        "/api/v1/admin/settings/shop?group=shop",
        &no_perm_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限读设置应 403：{body}");
    assert_eq!(body["code"], "FORBIDDEN");
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &no_perm_token,
        &format!("denied-{tag}"),
        json!({
            "group": "shop",
            "values": {
                "shop_name": "越权",
                "service_phone": "",
                "service_note": "",
                "logo_key": "",
                "address": "",
                "business_hours": "",
                "notice": ""
            },
            "confirm": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限写设置应 403：{body}");
    let (status, body) = get(
        &router,
        "/api/v1/admin/settings/miniprogram",
        &no_perm_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无权限读小程序设置应 403：{body}"
    );
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/map",
        &no_perm_token,
        &format!("denied-map-{tag}"),
        json!({"amap_key": "x", "confirm": true}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无权限写地图凭据应 403：{body}"
    );

    let denied_list: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND after_data->>'permission' = 'settings.manage'
            AND after_data->>'entry' = 'list'",
    )
    .bind(no_perm_user_id)
    .fetch_one(&pool)
    .await
    .expect("查列表越权审计");
    assert_eq!(
        denied_list, 2,
        "两次 GET 设置越权（shop / miniprogram）应各写 entry=list 的 access.denied"
    );
    let denied_detail: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND after_data->>'permission' = 'settings.manage'
            AND after_data->>'entry' = 'detail'",
    )
    .bind(no_perm_user_id)
    .fetch_one(&pool)
    .await
    .expect("查写越权审计");
    assert_eq!(
        denied_detail, 2,
        "两次 PUT 越权应各写 entry=detail 的 access.denied"
    );

    // 引导账号（admin.identity + admin.permission）向非本组、仅含 Staff 的目标组授予 settings.manage。
    let (_boot_user_id, _boot_identity, boot_login) =
        add_staff(&pool, tag, "boot", &["admin.identity", "admin.permission"]).await;
    let boot_token = staff_login(&router, &boot_login).await;
    let (target_user_id, _target_identity, target_login) =
        add_staff(&pool, tag, "target", &[]).await;
    let target_group_id: i64 =
        sqlx::query_scalar("SELECT sc.group_id FROM staff_credentials sc WHERE sc.login_name = $1")
            .bind(&target_login)
            .fetch_one(&pool)
            .await
            .expect("查目标组");
    let target_token_before = staff_login(&router, &target_login).await;
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group_id}/permissions"),
        Some(&boot_token),
        None,
        Some(json!({"permissions": ["settings.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "引导授予 settings.manage 失败：{body}"
    );
    let perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target_group_id)
            .fetch_one(&pool)
            .await
            .expect("查目标组授权");
    assert_eq!(perms, vec!["settings.manage".to_owned()]);

    // 权限变更 bump auth_version：旧 token 失效，重新登录后可访问设置。
    let (status, _) = get(
        &router,
        "/api/v1/admin/settings/shop?group=shop",
        &target_token_before,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "授权变更后旧会话应失效");
    let target_token = staff_login(&router, &target_login).await;
    let (status, body) = get(
        &router,
        "/api/v1/admin/settings/shop?group=shop",
        &target_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "引导授予后目标组应可读设置：{body}");
    let _ = target_user_id;

    // 普通持有者（仅 admin.permission + settings.manage，无 admin.identity）不得转授 settings.manage。
    let (_holder_user_id, _holder_identity, holder_login) = add_staff(
        &pool,
        tag,
        "holder",
        &["admin.permission", "settings.manage"],
    )
    .await;
    let holder_token = staff_login(&router, &holder_login).await;
    let (_target2_user, _target2_identity, target2_login) =
        add_staff(&pool, tag, "target2", &[]).await;
    let target2_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&target2_login)
            .fetch_one(&pool)
            .await
            .expect("查 target2 组");
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target2_group_id}/permissions"),
        Some(&holder_token),
        None,
        Some(json!({"permissions": ["settings.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "普通持有者转授 settings.manage 应 403：{body}"
    );
    let target2_perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target2_group_id)
            .fetch_one(&pool)
            .await
            .expect("查 target2 组授权");
    assert!(
        !target2_perms.iter().any(|code| code == "settings.manage"),
        "普通持有者转授被拒后不得落库：{target2_perms:?}"
    );
    let holder_denied_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'permission.change.denied'
            AND object_type = 'permission_group'
            AND object_id = $1
            AND result = 'failed'
            AND after_data->>'reason' LIKE '%超出操作者当前有效授权%'",
    )
    .bind(target2_group_id)
    .fetch_one(&pool)
    .await
    .expect("查普通持有者转授拒绝审计");
    assert_eq!(
        holder_denied_audit, 1,
        "普通持有者转授被拒应写 permission.change.denied"
    );

    // 含非 Staff 身份（salesperson）的目标组不得被引导授予 settings.manage。
    let (_ns_user_id, ns_identity_id, ns_login) = add_staff(&pool, tag, "ns", &[]).await;
    let ns_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&ns_login)
            .fetch_one(&pool)
            .await
            .expect("查 ns 组");
    sqlx::query("UPDATE identities SET kind = 'salesperson' WHERE id = $1")
        .bind(ns_identity_id)
        .execute(&pool)
        .await
        .expect("把 ns 身份改为非 Staff");
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{ns_group_id}/permissions"),
        Some(&boot_token),
        None,
        Some(json!({"permissions": ["settings.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "含非 Staff 身份的组不得授予 settings.manage：{body}"
    );
    let ns_perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(ns_group_id)
            .fetch_one(&pool)
            .await
            .expect("查 ns 组授权");
    assert!(
        !ns_perms.iter().any(|code| code == "settings.manage"),
        "非 Staff 组被拒后不得落库 settings.manage：{ns_perms:?}"
    );
    let ns_denied_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'permission.change.denied'
            AND object_type = 'permission_group'
            AND object_id = $1
            AND result = 'failed'
            AND after_data->>'reason' LIKE '%仅允许授予 Staff 管理组%'",
    )
    .bind(ns_group_id)
    .fetch_one(&pool)
    .await
    .expect("查非 Staff 组拒绝审计");
    assert_eq!(
        ns_denied_audit, 1,
        "非 Staff 组拒绝应写 permission.change.denied"
    );

    // 身份边界：即使组意外持有 settings.manage，salesperson 身份也必须 403 且写 access.denied。
    let (sp_user_id, sp_identity_id, _sp_login) =
        add_staff(&pool, tag, "sp", &["settings.manage"]).await;
    let sp_phone = format!("137{tag}");
    sqlx::query("UPDATE users SET phone = $1 WHERE id = $2")
        .bind(&sp_phone)
        .bind(sp_user_id)
        .execute(&pool)
        .await
        .expect("给 salesperson 账号补手机号");
    sqlx::query("UPDATE identities SET kind = 'salesperson' WHERE id = $1")
        .bind(sp_identity_id)
        .execute(&pool)
        .await
        .expect("改 salesperson 身份");
    let (status, mini) = call(
        &router,
        Method::POST,
        "/api/v1/auth/mini/login",
        None,
        None,
        Some(json!({"phone": sp_phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "salesperson 小程序登录失败：{mini}");
    let sp_token = mini["token"]
        .as_str()
        .expect("salesperson token")
        .to_owned();
    let (status, body) = get(&router, "/api/v1/admin/settings/shop?group=shop", &sp_token).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "salesperson 身份即使组有 settings.manage 也应 403：{body}"
    );
    let sp_denied_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND after_data->>'permission' = 'settings.manage'",
    )
    .bind(sp_user_id)
    .fetch_one(&pool)
    .await
    .expect("查 salesperson 越权审计");
    assert_eq!(
        sp_denied_audit, 1,
        "salesperson 被拒应写 access.denied 留痕"
    );

    // Customer 身份被拒同样写 access.denied（独立事务留痕）。
    let customer_phone = format!("136{tag}");
    let (status, mini) = call(
        &router,
        Method::POST,
        "/api/v1/auth/mini/login",
        None,
        None,
        Some(json!({"phone": customer_phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "customer 小程序登录失败：{mini}");
    let customer_token = mini["token"].as_str().expect("customer token").to_owned();
    let customer_user_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE phone = $1")
        .bind(&customer_phone)
        .fetch_one(&pool)
        .await
        .expect("查 customer 用户");
    let (status, body) = get(
        &router,
        "/api/v1/admin/settings/shop?group=shop",
        &customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "customer 身份应 403：{body}");
    let customer_denied_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND after_data->>'permission' = 'settings.manage'",
    )
    .bind(customer_user_id)
    .fetch_one(&pool)
    .await
    .expect("查 customer 越权审计");
    assert_eq!(
        customer_denied_audit, 1,
        "customer 被拒应写 access.denied 留痕"
    );

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn password_confirm_does_not_trim_leading_or_trailing_spaces() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let original_settings = snapshot_settings(&pool).await;
    let original_secrets = snapshot_secrets(&pool).await;
    let (router, _state) = build_state(&url, test_cipher()).await;

    let spaced = "  B3 space pass  ";
    let trimmed = "B3 space pass";
    let (admin_user_id, _admin_identity, admin_login) =
        add_staff_with_password(&pool, tag, "space", &["settings.manage"], spaced).await;

    // 登录口径：口令不 trim —— 原样（含首尾空格）可登录，去空格后登录失败。
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": admin_login, "password": spaced})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "含首尾空格口令原样登录应成功：{body}"
    );
    let admin_token = body["token"].as_str().expect("token").to_owned();
    assert_eq!(
        staff_login_with_password(&router, &admin_login, trimmed).await,
        StatusCode::UNAUTHORIZED,
        "去空格口令不得登录成功"
    );

    // 支付段二次确认：原样口令通过。
    let (status, body) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("space-pass-ok-{tag}"),
        json!({
            "group": "payment",
            "values": {"cod_enabled": true},
            "confirm": true,
            "current_password": spaced
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "含首尾空格口令原样二次确认应通过：{body}"
    );
    let settings_after_ok = snapshot_settings(&pool).await;
    let secrets_after_ok = snapshot_secrets(&pool).await;

    // 去空格口令必须失败（若实现 trim 则会误通过），且库内未被改动。
    for (label, submitted) in [("trimmed", trimmed), ("extra-space", "  B3 space pass   ")] {
        let (status, body) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &admin_token,
            &format!("space-pass-bad-{tag}-{label}"),
            json!({
                "group": "payment",
                "values": {"cod_enabled": false},
                "confirm": true,
                "current_password": submitted
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label}口令应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == "current_password"),
            "422 应指向 current_password（{label}）：{body}"
        );
        assert_eq!(
            snapshot_settings(&pool).await,
            settings_after_ok,
            "{label}口令失败不得改动 shop_settings"
        );
        assert_eq!(
            snapshot_secrets(&pool).await,
            secrets_after_ok,
            "{label}口令失败不得改动 app_secrets"
        );
    }
    let mismatch_audits: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'settings.confirm.denied'
            AND after_data->>'reason' = 'password_mismatch'",
    )
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查口令不匹配拒绝审计");
    assert_eq!(mismatch_audits, 2, "两次口令不匹配应各写一条脱敏审计");
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE $2
                 OR COALESCE(after_data::text, '') LIKE $2)",
    )
    .bind(admin_user_id)
    .bind(format!("%{spaced}%"))
    .fetch_one(&pool)
    .await
    .expect("查拒绝审计口令泄漏");
    assert_eq!(leaked, 0, "拒绝审计不得记录口令（含首尾空格原样）");

    restore_secrets(&pool, &original_secrets).await;
    restore_settings(&pool, &original_settings).await;
    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn readiness_secrets_check_is_200_when_keyring_covers_all_versions() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let original_secrets = snapshot_secrets(&pool).await;

    // 先清空 app_secrets（密钥环完整时无行应 200）。
    for name in SECRET_NAMES {
        sqlx::query("DELETE FROM app_secrets WHERE name = $1")
            .bind(name)
            .execute(&pool)
            .await
            .expect("清空凭据");
    }
    let cipher_v2 = SecretCipher::from_single_key(2, [7u8; 32]).expect("v2 主密钥");
    let (router, _state) = build_state(&url, cipher_v2.clone()).await;
    let (status, secrets_down, body) = readiness_has_secrets_down(&router).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "密钥环完整且无凭据行时 readiness 应 200：{body}"
    );
    assert!(!secrets_down, "secrets 检查应 up：{body}");

    // 写入一行 v2 密文（key_version 在密钥环内）→ 仍 200。
    seed_old_version_secret(&pool, &cipher_v2, "amap_key", "v2-secret-1234").await;
    let (status, secrets_down, body) = readiness_has_secrets_down(&router).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "现存行 key_version 均在密钥环内时 readiness 应 200：{body}"
    );
    assert!(!secrets_down, "secrets 检查应 up：{body}");
    let secrets_up = body["checks"].as_array().is_some_and(|checks| {
        checks
            .iter()
            .any(|check| check["name"] == "secrets" && check["status"] == "up")
    });
    assert!(secrets_up, "readiness 应包含 secrets=up：{body}");

    restore_secrets(&pool, &original_secrets).await;
    cleanup(tag).await;
}
