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

#![allow(dead_code)]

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
const SECRET_NAMES: [&str; 6] = [
    "miniprogram_app_secret",
    "amap_key",
    "amap_security_code",
    "wechatpay_api_v3_key",
    "wechatpay_api_v3_key_previous",
    "wechatpay_mch_private_key",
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

// ---------------------------------------------------------------------------
// 配置中心 M1（R2.6.2）重写后的 7 个真库集成测试
// ---------------------------------------------------------------------------

mod m1_test_common;
use axum::http::HeaderMap;
use b2b_core::settings_config::WriteFenceMode;
use b2b_modules::settings_config::EnvLeaseDefaults;
use m1_test_common as m1c;

fn origin_from_env() -> String {
    m1c::public_base().trim_end_matches('/').to_owned()
}

fn shop_values7(logo_key: &str, shop_name: &str) -> Value {
    json!({
        "shop_name": shop_name,
        "service_phone": "4008001234",
        "service_note": "工作日在线",
        "logo_key": logo_key,
        "address": "上海市浦东新区测试路 1 号",
        "business_hours": "09:00-18:00",
        "notice": "M1 非密设置",
    })
}

fn trade_values5(pay_timeout: i32, auto_confirm: i32) -> Value {
    json!({
        "min_order_cent": 0,
        "pay_timeout_minutes": pay_timeout,
        "after_sale_days": 7,
        "auto_confirm_days": auto_confirm,
        "cod_reminder_days": 3,
    })
}

async fn shop_row_json(pool: &PgPool) -> Value {
    let s: String =
        sqlx::query_scalar("SELECT row_to_json(t)::text FROM shop_settings t WHERE id = 1")
            .fetch_one(pool)
            .await
            .expect("读 shop_settings 快照");
    serde_json::from_str(&s).expect("解析 shop 快照")
}

async fn restore_shop_keep_version(pool: &PgPool, snap: &Value) {
    sqlx::query(
        "UPDATE shop_settings t SET \
           shop_name = s.shop_name, service_phone = s.service_phone, service_note = s.service_note, \
           logo_key = s.logo_key, address = s.address, business_hours = s.business_hours, notice = s.notice, \
           min_order_cent = s.min_order_cent, cod_enabled = s.cod_enabled, online_pay_enabled = s.online_pay_enabled, \
           pay_timeout_minutes = s.pay_timeout_minutes, after_sale_days = s.after_sale_days, \
           auto_confirm_days = s.auto_confirm_days, cod_reminder_days = s.cod_reminder_days, \
           wechat_mch_id = s.wechat_mch_id, wechat_pay_app_id = s.wechat_pay_app_id, \
           wechat_mch_serial_no = s.wechat_mch_serial_no, notify_url = s.notify_url, \
           refund_notify_url = s.refund_notify_url, miniprogram_app_id = s.miniprogram_app_id, \
           payment_source_mode = s.payment_source_mode, payment_identity_locked = s.payment_identity_locked, \
           locked_mch_id = s.locked_mch_id, locked_effective_appid = s.locked_effective_appid, \
           locked_config_version = s.locked_config_version, locked_at = s.locked_at, locked_by = s.locked_by, \
           apiv3_previous_expires_at = s.apiv3_previous_expires_at \
         FROM (SELECT * FROM json_populate_record(NULL::shop_settings, $1::json)) s WHERE t.id = 1 AND s.id = 1",
    )
    .bind(snap.to_string())
    .execute(pool)
    .await
    .expect("恢复 shop 非 version 列");
}

fn find_check<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["checks"]
        .as_array()
        .expect("checks 数组")
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("缺少 readiness 检查 {name}：{body}"))
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn settings_shop_trade_payment_rw_audit_and_close_timeout_isolation() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    let orig_shop = shop_row_json(&p).await;
    let orig_secrets = snapshot_secrets(&p).await;
    m1c::reset_m1_state(&p).await;

    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff_a = m1c::seed_staff(
        &p,
        &tag,
        "adm",
        &["settings.manage", "settings.credentials.manage"],
        PASSWORD,
    )
    .await;
    let token_a = m1c::login_staff(&router, &staff_a.login_name, PASSWORD).await;
    let staff_b = m1c::seed_staff(&p, &tag, "credonly", &[m1c::M1_CODE], PASSWORD).await;
    let token_b = m1c::login_staff(&router, &staff_b.login_name, PASSWORD).await;
    let staff_audit = m1c::seed_staff(&p, &tag, "aud", &["audit.view"], PASSWORD).await;
    let token_audit = m1c::login_staff(&router, &staff_audit.login_name, PASSWORD).await;

    let result: Result<(), String> = async {
        let (file_id, _) = seed_public_file(&p, &tag, "logo.png", "image/png").await;
        let logo_key = format!("/api/v1/files/{file_id}");
        let shop_v = shop_values7(&logo_key, "M1B3测试店");

        // 仅持 settings.credentials.manage 不可写 E0-3 非密 shop。
        let (s, b) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &token_b,
            &m1c::idem_key("shop-noperm"),
            json!({"group": "shop", "values": shop_v, "confirm": true, "clear": []}),
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{b}");
        m1c::assert_err_shape(&b, "FORBIDDEN");

        // 1) shop / trade 非密直写保留，且关单时长改动不改既有 pending 订单 deadline。
        let (order_id, dl_before) = seed_pending_order(&p, &tag).await;
        let (s, b) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &token_a,
            &m1c::idem_key("shop-ok"),
            json!({"group": "shop", "values": shop_v, "confirm": true, "clear": []}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "shop 非密写应 200：{b}");
        let shop_after: String = sqlx::query_scalar("SELECT shop_name FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(shop_after, "M1B3测试店");

        let (s, b) = put_key(
            &router,
            "/api/v1/admin/settings/shop",
            &token_a,
            &m1c::idem_key("trade-ok"),
            json!({"group": "trade", "values": trade_values5(15, 9), "confirm": true, "clear": []}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "trade 非密写应 200：{b}");
        let timeout_now: i32 = sqlx::query_scalar("SELECT pay_timeout_minutes FROM shop_settings WHERE id = 1")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(timeout_now, 15);
        let dl_after: DateTime<Utc> = sqlx::query_scalar("SELECT pay_deadline_at FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(dl_after, dl_before, "改关单时长不得重算既有订单 deadline");

        // 2) 支付直写三种真实 body + query 攻击 → 410，且两键 details、库值不变。
        let origin = origin_from_env();
        let pay_url = format!("{origin}/api/v1/callbacks/wechatpay/order");
        let pay_before = shop_row_json(&p).await;
        let attacks: Vec<(&str, Value, &str)> = vec![
            (
                "/api/v1/admin/settings/shop",
                json!({"group": "payment", "values": {"notify_url": pay_url}, "confirm": true, "clear": []}),
                "body_group_payment",
            ),
            (
                "/api/v1/admin/settings/shop",
                json!({"group": "shop", "values": {"wechat_mch_id": "1900001234", "shop_name": "x"}, "confirm": true, "clear": []}),
                "nested_payment_key",
            ),
            (
                "/api/v1/admin/settings/shop",
                json!({"group": "shop", "values": shop_v, "confirm": true, "clear": ["wechatpay_api_v3_key"]}),
                "secret_clear_name",
            ),
            (
                "/api/v1/admin/settings/shop?group=payment",
                json!({"group": "payment", "values": {"notify_url": pay_url}, "confirm": true, "clear": []}),
                "query_group_present",
            ),
        ];
        for (uri, body, expected_reason) in attacks {
            let (s, b) = put_key(
                &router,
                uri,
                &token_a,
                &m1c::idem_key("legacy"),
                body.clone(),
            )
            .await;
            assert_eq!(s, StatusCode::GONE, "支付直写攻击应 410：{body} -> {b}");
            m1c::assert_err_shape(&b, "SETTINGS_LEGACY_WRITE_REMOVED");
            let details = b["details"].as_array().expect("410 必有非空 details");
            assert!(!details.is_empty(), "410 details 非空：{b}");
            m1c::assert_legacy_shop_details(&b["details"]);
            assert!(
                details.iter().all(|d| d["reason"] == "payment_fields_require_draft_publish_flow"),
                "details reason 应为 payment_fields_require_draft_publish_flow（{expected_reason}）：{b}"
            );
        }
        // 多触发源优先级：body group="payment" + query group=shop 不一致 → group_mismatch 优先（R3.6.2）。
        let (s, b) = put_key(
            &router,
            "/api/v1/admin/settings/shop?group=shop",
            &token_a,
            &m1c::idem_key("legacy-prio"),
            json!({"group": "payment", "values": {"wechat_mch_id": "1900001234"}, "confirm": true, "clear": ["api_v3_key"]}),
        )
        .await;
        assert_eq!(s, StatusCode::GONE);
        assert_eq!(b["details"][0]["reason"], "payment_fields_require_draft_publish_flow");

        // 匿名支付特征请求也先 410（先于 401）。
        let (s, b) = call(
            &router,
            Method::PUT,
            "/api/v1/admin/settings/shop",
            None,
            Some(&m1c::idem_key("anon410")),
            Some(json!({"group": "payment", "values": {"notify_url": pay_url}, "confirm": true, "clear": []})),
        )
        .await;
        assert_eq!(s, StatusCode::GONE, "匿名命中支付特征同样 410：{b}");

        // E0-1/E0-2 PUT 410、GET 200 掩码视图（两码任一可读）。
        for (path, body) in [
            ("/api/v1/admin/settings/miniprogram", json!({"app_secret": "x".repeat(32), "confirm": true})),
            ("/api/v1/admin/settings/map", json!({"amap_key": "k", "confirm": true})),
        ] {
            let (s, b) = put_key(&router, path, &token_a, &m1c::idem_key("e0old"), body).await;
            assert_eq!(s, StatusCode::GONE, "{path} 应 410：{b}");
            assert_eq!(b["code"], "SETTINGS_LEGACY_WRITE_REMOVED");
        }
        let (s, b) = get(&router, "/api/v1/admin/settings/miniprogram", &token_b).await;
        assert_eq!(s, StatusCode::OK, "仅 credentials 码也可 GET 掩码视图：{b}");
        let (s, _) = get(&router, "/api/v1/admin/settings/map", &token_a).await;
        assert_eq!(s, StatusCode::OK);

        // 支付列零部分写入；Staff 410 审计落库。
        let pay_after = shop_row_json(&p).await;
        for k in ["wechat_mch_id", "wechat_pay_app_id", "notify_url", "online_pay_enabled", "payment_source_mode"] {
            assert_eq!(pay_after[k], pay_before[k], "410 后 {k} 不得变化");
        }
        let legacy_json_str: String = sqlx::query_scalar(
            "SELECT coalesce(json_agg(a.after_data)::text, '[]') FROM (SELECT after_data FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.legacy_write.denied') a",
        )
        .bind(staff_a.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        let legacy_arr: Vec<Value> = serde_json::from_str(&legacy_json_str).unwrap_or_default();
        assert!(legacy_arr.len() >= 6, "Staff 410 审计应落库：{legacy_arr:?}");
        assert!(legacy_arr.iter().all(|v| v.get("rejected_fields").is_some()));
        assert!(legacy_arr.iter().any(|v| !v["reason_code"].is_string()), "E0-1/E0-2 reason_code 可空");
        for rc in ["body_group_payment", "nested_payment_key", "secret_clear_name", "query_group_present"] {
            assert!(
                legacy_arr.iter().any(|v| v["reason_code"] == rc),
                "审计 reason_code 应包含 {rc}：{legacy_arr:?}"
            );
        }
        assert!(
            legacy_arr.iter().any(|v| v["group"] == "payment" && v["reason_code"] == "group_mismatch"),
            "多触发源优先级 group_mismatch 最高：{legacy_arr:?}"
        );
        assert!(legacy_arr.iter().any(|v| v["reason_code"] == "group_mismatch"), "应覆盖 group_mismatch 主码");

        // 3) 经 E2-D + E2-P 发布支付 notify_url，审计与 E8 详情允许完整 canonical URL 且无秘密。
        let (_, draft_rev, _) = m1c::state_group(&p, "payment").await;
        let (s, b) = m1c::e2d_pass(
            &router,
            &token_a,
            "payment",
            draft_rev,
            json!({
                "notify_url": format!("{origin}/api/v1/callbacks/wechatpay/order"),
                "refund_notify_url": format!("{origin}/api/v1/callbacks/wechatpay/refund"),
            }),
            m1c::payment_secrets(),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E2-D payment 应 200：{b}");
        let new_dr = b["draft_revision"].as_i64().expect("draft_revision");
        assert_eq!(new_dr, draft_rev + 1);
        let ver = m1c::shop_version(&p).await;
        let (s, b) = m1c::e2p(
            &router,
            &token_a,
            &["payment"],
            json!({"payment": new_dr}),
            ver,
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E2-P payment 应 200：{b}");

        let full_url = format!("{origin}/api/v1/callbacks/wechatpay/order");
        let pub_row: Option<(i64, Value)> = sqlx::query_as(
            "SELECT id, after_data FROM audit_logs WHERE action = 'settings.draft.published' ORDER BY id DESC LIMIT 1",
        )
        .fetch_optional(&p)
        .await
        .expect("查发布审计");
        let (audit_id, after) = pub_row.expect("有发布审计");
        let after_s = after.to_string();
        assert!(after_s.contains(&full_url), "审计允许完整 canonical URL：{after_s}");
        assert!(!after_s.contains(m1c::APIV3_KEY), "审计不得含 api_v3 明文");
        assert!(!after_s.contains("BEGIN PRIVATE KEY"), "审计不得含私钥 PEM");
        let s_text: String = sqlx::query_scalar(
            "SELECT coalesce(string_agg(encode(a.cipher_text, 'base64'), ''), '') FROM app_secrets a",
        )
        .fetch_one(&p)
        .await
        .unwrap_or_default();
        if !s_text.is_empty() {
            assert!(!after_s.contains(&s_text), "审计不得含密文 base64");
        }

        let (s, eb) = get(&router, &format!("/api/v1/admin/audit-logs/{audit_id}"), &token_audit).await;
        assert_eq!(s, StatusCode::OK, "E8 详情可读：{eb}");
        let eb_s = eb.to_string();
        assert!(eb_s.contains(&full_url), "E8 详情保留完整 notify_url：{eb_s}");
        assert!(!eb_s.contains(m1c::APIV3_KEY), "E8 不含秘密明文");
        Ok(())
    }
    .await;

    restore_secrets(&p, &orig_secrets).await;
    restore_shop_keep_version(&p, &orig_shop).await;
    m1c::reset_m1_state(&p).await;
    cleanup(&tag).await;
    let _ = snapshot_settings(&p).await;
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}

#[tokio::test]
#[ignore = "需要真实数据库"]
#[allow(clippy::type_complexity)]
async fn miniprogram_and_map_secrets_encrypted_masked_and_decryptable() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    let orig_shop = shop_row_json(&p).await;
    let orig_secrets = snapshot_secrets(&p).await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(
        &p,
        &tag,
        "sec",
        &["settings.manage", "settings.credentials.manage"],
        PASSWORD,
    )
    .await;
    let token = m1c::login_staff(&router, &staff.login_name, PASSWORD).await;
    let cipher = test_cipher();
    const APP_SECRET_PLAIN: &str = "0123456789abcdefABCDEF0123456789";

    let result: Result<(), String> = async {
        // 1) 两段旧 PUT 改 410，GET 掩码视图保留 200。
        for (path, body) in [
            ("/api/v1/admin/settings/miniprogram", json!({"app_secret": APP_SECRET_PLAIN, "confirm": true})),
            ("/api/v1/admin/settings/map", json!({"amap_key": "old-amap-key-123456", "confirm": true})),
        ] {
            let (s, b) = put_key(&router, path, &token, &m1c::idem_key("oldput"), body).await;
            assert_eq!(s, StatusCode::GONE, "旧 PUT 应为 410：{path} -> {b}");
            assert_eq!(b["code"], "SETTINGS_LEGACY_WRITE_REMOVED");
        }
        let (s, b) = get(&router, "/api/v1/admin/settings/miniprogram", &token).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert!(!b.to_string().contains(APP_SECRET_PLAIN));
        let (s, b) = get(&router, "/api/v1/admin/settings/map", &token).await;
        assert_eq!(s, StatusCode::OK, "{b}");

        // confirm:false → 422 VALIDATION_FAILED reason=required field=confirm。
        let (_, map_dr, _) = m1c::state_group(&p, "map").await;
        let (s, b) = m1c::e2d(
            &router,
            &token,
            "map",
            json!({
                "expected_draft_revision": map_dr,
                "confirm": false,
                "current_password": PASSWORD,
                "values": {},
                "secrets": {"amap_key": "amap-key-value-1001"},
                "clears": [],
            }),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "confirm:false 应 422：{b}");
        m1c::assert_err_shape(&b, "VALIDATION_FAILED");
        m1c::assert_two_key_details(&b["details"]);
        assert!(
            b["details"].as_array().unwrap().iter().any(|d| d["field"] == "confirm" && d["reason"] == "required"),
            "{b}"
        );

        // 2) E2-D 写入 map 两字段（group=map）+ miniprogram app_secret：落 app_secret_drafts 密文与草稿 AAD。
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "map",
            map_dr,
            json!({}),
            json!({"amap_key": "amap-key-value-1001", "amap_security_code": "amap-sec-code-2002"}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E2-D map 应 200：{b}");
        let map_new_dr = b["draft_revision"].as_i64().unwrap();

        let (_, mp_dr, _) = m1c::state_group(&p, "miniprogram").await;
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "miniprogram",
            mp_dr,
            json!({}),
            json!({"app_secret": APP_SECRET_PLAIN}),
            json!([]),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E2-D miniprogram 应 200：{b}");
        let mp_new_dr = b["draft_revision"].as_i64().unwrap();

        let draft_rows: Vec<(String, String, Vec<u8>, Vec<u8>, i16)> = sqlx::query_as(
            "SELECT \"group\", field, cipher_text, nonce, key_version FROM app_secret_drafts ORDER BY \"group\", field",
        )
        .fetch_all(&p)
        .await
        .unwrap();
        assert_eq!(draft_rows.len(), 3, "应有 3 行草稿秘密：{draft_rows:?}");
        for (g, field, ct, nonce, kv) in &draft_rows {
            let aad = std::str::from_utf8(b2b_core::settings_config::draft_aad(g, field).unwrap()).unwrap().to_owned();
            let pt = cipher.decrypt(&aad, ct, nonce, *kv).expect("草稿 AAD 可解");
            assert!(!pt.is_empty(), "密文非空");
            assert!(!ct.is_empty() && nonce.len() == 12 && *kv >= 1, "密文/nonce/kv 非空");
            assert!(
                cipher.decrypt(field, ct, nonce, *kv).is_err(),
                "草稿密文用 active AAD（{field}）必须解不开"
            );
        }
        let amap_row = draft_rows.iter().find(|r| r.0 == "map" && r.1 == "amap_key").unwrap();
        assert!(
            cipher.decrypt("amap_key", &amap_row.2, &amap_row.3, amap_row.4).is_err(),
            "draft:map:amap_key 密文以 active amap_key AAD 解密必失败（解密错误而非 500）"
        );
        assert!(
            cipher.decrypt("draft:map:amap_security_code", &amap_row.2, &amap_row.3, amap_row.4).is_err(),
            "跨草稿字段 AAD 不可互解"
        );

        let (_, st) = m1c::get_state(&router, &token).await;
        assert!(!st.to_string().contains("amap-key-value-1001"), "E1 不回草稿秘密明文");
        assert!(!st.to_string().contains(APP_SECRET_PLAIN));

        // 3) E2-P 发布 → app_secrets active 行密文/key_version 非空且 active AAD 可解，草稿清除，掩码正确。
        let ver = m1c::shop_version(&p).await;
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["map", "miniprogram"],
            json!({"map": map_new_dr, "miniprogram": mp_new_dr}),
            ver,
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "E2-P map+miniprogram 应 200：{b}");
        let ver_after = b["config_version"].as_i64().unwrap();
        assert_eq!(ver_after, ver + 1);

        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app_secret_drafts WHERE \"group\" IN ('map', 'miniprogram')",
        )
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(remaining, 0, "发布后草稿秘密行应清除");

        let active_rows: Vec<(String, Vec<u8>, Vec<u8>, i16)> = sqlx::query_as(
            "SELECT name, cipher_text, nonce, key_version FROM app_secrets WHERE name IN ('amap_key', 'amap_security_code', 'miniprogram_app_secret')",
        )
        .fetch_all(&p)
        .await
        .unwrap();
        assert_eq!(active_rows.len(), 3, "active 秘密三行应落库");
        for (name, ct, nonce, kv) in &active_rows {
            assert!(!ct.is_empty() && nonce.len() == 12 && *kv >= 1);
            let pt = cipher.decrypt(name, ct, nonce, *kv).expect("active AAD 应可解");
            assert!(cipher.decrypt("draft:map:amap_key", ct, nonce, *kv).is_err(), "active 密文不能用草稿 AAD 解");
            if name == "amap_key" {
                assert_eq!(pt, "amap-key-value-1001");
            } else if name == "app_secret" || name == "miniprogram_app_secret" {
                assert_eq!(pt, APP_SECRET_PLAIN);
            }
        }

        let (s, st) = m1c::get_state(&router, &token).await;
        assert_eq!(s, StatusCode::OK, "{st}");
        assert_eq!(st["map"]["amap_key_state"]["configured"], true);
        let mt = st["map"]["amap_key_state"]["masked_tail"].as_str().unwrap_or("");
        assert!(mt.starts_with("****"), "掩码格式正确：{mt}");
        assert_eq!(st["miniprogram"]["app_secret_state"]["configured"], true);
        assert!(!st.to_string().contains("amap-key-value-1001"));
        assert!(!st.to_string().contains(APP_SECRET_PLAIN));

        let (s, gb) = get(&router, "/api/v1/admin/settings/map", &token).await;
        assert_eq!(s, StatusCode::OK);
        assert!(!gb.to_string().contains("amap-key-value-1001"));
        let (s, gb) = get(&router, "/api/v1/admin/settings/miniprogram", &token).await;
        assert_eq!(s, StatusCode::OK);
        assert!(!gb.to_string().contains(APP_SECRET_PLAIN));
        Ok(())
    }
    .await;

    restore_secrets(&p, &orig_secrets).await;
    restore_shop_keep_version(&p, &orig_shop).await;
    m1c::reset_m1_state(&p).await;
    cleanup(&tag).await;
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn old_key_missing_degrades_reads_writes_and_clear_without_500() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    let orig_shop = shop_row_json(&p).await;
    let orig_secrets = snapshot_secrets(&p).await;
    m1c::reset_m1_state(&p).await;

    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "oldk", &[m1c::M1_CODE], PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, PASSWORD).await;

    let result: Result<(), String> = async {
        // A) key_version=1 在密钥环内但密文损坏/密钥不匹配：GCM 解密失败仅 degraded，ready 仍 200。
        let wrong_key_cipher = SecretCipher::from_single_key(1, [99u8; 32]).unwrap();
        seed_old_version_secret(&p, &wrong_key_cipher, "amap_key", "amap-plain-broken-123").await;
        let ok_enc = test_cipher().encrypt("amap_security_code", "amap-sec-ok-4567").unwrap();
        sqlx::query(
            "INSERT INTO app_secrets (name, cipher_text, nonce, key_version) VALUES ('amap_security_code', $1, $2, $3)",
        )
        .bind(&ok_enc.cipher_text)
        .bind(&ok_enc.nonce)
        .bind(ok_enc.key_version)
        .execute(&p)
        .await
        .unwrap();

        let (rs, _sd0, rbody) = readiness_has_secrets_down(&router).await;
        assert_eq!(rs, StatusCode::OK, "kv 覆盖时 GCM 解密失败不得导致 ready 503：{rbody}");
        assert_eq!(rbody["status"], "up");
        assert!(!readiness_secrets_is_down(&rbody));

        let (s, st) = m1c::get_state(&router, &token).await;
        assert_eq!(s, StatusCode::OK, "E1 读取不得 500：{st}");
        assert_eq!(st["map"]["amap_key_state"]["configured"], true);
        assert_eq!(st["map"]["amap_key_state"]["masked_tail"], Value::Null);
        assert_eq!(st["map"]["amap_key_state"]["decrypt_error"], true, "解密失败字段须标 decrypt_error：{st}");
        assert_eq!(st["map"]["amap_security_code_state"]["configured"], true);
        assert!(st["map"]["amap_security_code_state"]["masked_tail"].as_str().unwrap_or("").starts_with("****"), "其它字段不受影响");
        assert!(!st.to_string().contains("amap-plain-broken-123"));

        let (s, gb) = get(&router, "/api/v1/admin/settings/map", &token).await;
        assert_eq!(s, StatusCode::OK, "旧 GET 也不得 500：{gb}");

        // B) key_version=9 不在密钥环：同样读模型 degraded 不 500，ready 按 key_version 覆盖裁决为 503。
        let kv9_cipher = SecretCipher::from_single_key(9, [99u8; 32]).unwrap();
        seed_old_version_secret(&p, &kv9_cipher, "miniprogram_app_secret", "mp-secret-kv9-1234").await;
        let (s, st) = m1c::get_state(&router, &token).await;
        assert_eq!(s, StatusCode::OK, "{st}");
        assert_eq!(st["miniprogram"]["app_secret_state"]["decrypt_error"], true, "{st}");
        assert_eq!(st["miniprogram"]["app_secret_state"]["masked_tail"], Value::Null);
        let (rs, sd, rb) = readiness_has_secrets_down(&router).await;
        assert_eq!(rs, StatusCode::SERVICE_UNAVAILABLE, "kv=9 未覆盖应 ready 503：{rb}");
        assert!(sd && rb["status"] == "down");
        // 删除未覆盖行后 ready 恢复 200。
        sqlx::query("DELETE FROM app_secrets WHERE name = 'miniprogram_app_secret'")
            .execute(&p)
            .await
            .unwrap();
        let (rs, _, rb) = readiness_has_secrets_down(&router).await;
        assert_eq!(rs, StatusCode::OK, "移除未覆盖版本后恢复 200：{rb}");

        // C) 通过 E2-D clears + E2-P 清除解密失败的 active 秘密，全程无 5xx。
        let (_, map_dr, _) = m1c::state_group(&p, "map").await;
        let (s, b) = m1c::e2d_pass(
            &router,
            &token,
            "map",
            map_dr,
            json!({}),
            json!({}),
            json!(["amap_key_clear"]),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "解密失败的秘密仍可 clear：{b}");
        let new_dr = b["draft_revision"].as_i64().unwrap();
        let ver = m1c::shop_version(&p).await;
        let (s, b) = m1c::e2p(
            &router,
            &token,
            &["map"],
            json!({"map": new_dr}),
            ver,
            json!({}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "清除秘密发布应 200：{b}");
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM app_secrets WHERE name = 'amap_key'")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(left, 0, "active amap_key 已清除");
        let (_, st) = m1c::get_state(&router, &token).await;
        assert_eq!(st["map"]["amap_key_state"]["configured"], false);
        assert_ne!(st["map"]["amap_key_state"]["decrypt_error"], true);
        Ok(())
    }
    .await;

    restore_secrets(&p, &orig_secrets).await;
    restore_shop_keep_version(&p, &orig_shop).await;
    m1c::reset_m1_state(&p).await;
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}

fn readiness_secrets_is_down(body: &Value) -> bool {
    body["checks"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .any(|c| c["name"] == "secrets" && c["status"] == "down")
        })
        .unwrap_or(false)
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn password_attempt_rate_limit_returns_429_and_audits_denied() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    let orig_shop = shop_row_json(&p).await;
    let orig_secrets = snapshot_secrets(&p).await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    let staff = m1c::seed_staff(&p, &tag, "rl", &[m1c::M1_CODE], PASSWORD).await;
    let token = m1c::login_staff(&router, &staff.login_name, PASSWORD).await;

    let result: Result<(), String> = async {
        let (_, dr, _) = m1c::state_group(&p, "map").await;
        let mut used_keys = Vec::new();
        for attempt in 1..=11 {
            let k = m1c::idem_key("pwfail");
            used_keys.push(k.clone());
            let (s, headers, b) = m1c::send_raw(
                &router,
                Method::PUT,
                "/api/v1/admin/settings/drafts/map",
                Some(&token),
                Some(&k),
                &[],
                Some(
                    json!({
                        "expected_draft_revision": dr,
                        "confirm": true,
                        "current_password": "definitely-wrong-password",
                        "values": {},
                    })
                    .to_string()
                    .into_bytes(),
                ),
            )
            .await;
            if attempt <= 10 {
                assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "第 {attempt} 次错密码应 422：{b}");
                m1c::assert_err_shape(&b, "VALIDATION_FAILED");
                m1c::assert_two_key_details(&b["details"]);
                assert!(b["details"][0]["field"] == "current_password" && b["details"][0]["reason"] == "incorrect", "{b}");
            } else {
                assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "第 11 次应 429：{b}");
                m1c::assert_err_shape(&b, "RATE_LIMITED");
                assert!(b["retry_after_seconds"].as_i64().unwrap_or(0) > 0, "429 必带 retry_after_seconds：{b}");
                assert!(headers.get("retry-after").is_some(), "429 必带 Retry-After 头");
            }
        }

        // 幂等键未在密码失败路径占用。
        let claimed: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = ANY($1)")
            .bind(&used_keys)
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(claimed, 0, "密码失败的请求不得占用 idempotency_keys");

        // 审计 action 全为 settings.confirm.denied、载荷键 reason_code 且无 reason。
        let rows: Vec<(String, String, Value)> = sqlx::query_as(
            "SELECT result, action, after_data FROM audit_logs WHERE actor_user_id = $1 AND action = 'settings.confirm.denied' ORDER BY id",
        )
        .bind(staff.user_id)
        .fetch_all(&p)
        .await
        .unwrap();
        assert!(rows.len() >= 11, "应有 >=11 条 settings.confirm.denied 审计，实得 {}：{:?}", rows.len(), rows);
        for (res, act, ad) in &rows {
            assert_eq!(act.as_str(), "settings.confirm.denied");
            assert_eq!(res, "failed");
            assert!(ad.get("reason_code").is_some(), "审计载荷须用 reason_code：{ad}");
            assert!(ad.get("reason").is_none(), "审计载荷不得用 reason：{ad}");
            assert!(!ad.to_string().contains("definitely-wrong-password"));
        }
        assert_eq!(rows[0].2["reason_code"], "incorrect");
        assert_eq!(rows[10].2["reason_code"], "locked");

        // 输对一次密码后窗口重置：另起一个身份避免上面 429 未过期窗口，先错 3 次 → 对 1 次 → 再错 1 次仍 422。
        let tag2 = m1c::run_tag();
        let staff2 = m1c::seed_staff(&p, &tag2, "rl2", &[m1c::M1_CODE], PASSWORD).await;
        let token2 = m1c::login_staff(&router, &staff2.login_name, PASSWORD).await;
        for i in 1..=3 {
            let (s, b) = m1c::e2d(
                &router,
                &token2,
                "map",
                json!({"expected_draft_revision": dr, "confirm": true, "current_password": "bad", "values": {}}),
            )
            .await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "前 {i} 次错密码 422：{b}");
        }
        let (s, b) = m1c::e2d(
            &router,
            &token2,
            "map",
            json!({"expected_draft_revision": dr, "confirm": true, "current_password": PASSWORD, "values": {}, "secrets": {"amap_key": "after-correct-key-001"}, "clears": []}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "第 4 次输对密码应成功（清窗口）：{b}");
        let (s, b) = m1c::e2d(
            &router,
            &token2,
            "map",
            json!({"expected_draft_revision": b["draft_revision"], "confirm": true, "current_password": "bad-again", "values": {}, "clears": ["amap_key_clear"]}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "成功后计数清零，再错第 1 次仍 422 而非 429：{b}");
        Ok(())
    }
    .await;

    restore_secrets(&p, &orig_secrets).await;
    restore_shop_keep_version(&p, &orig_shop).await;
    m1c::reset_m1_state(&p).await;
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn settings_manage_forbidden_and_bootstrap_grant() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();

    let result: Result<(), String> = async {
        // 1) 无 settings.manage / settings.credentials.manage → 403 + access.denied。
        let plain = m1c::seed_staff(&p, &tag, "plain", &["audit.view"], PASSWORD).await;
        let plain_token = m1c::login_staff(&router, &plain.login_name, PASSWORD).await;
        let (s, b) = get(&router, "/api/v1/admin/settings/shop?group=shop", &plain_token).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "无 settings.manage GET 403：{b}");
        assert_eq!(b["code"], "FORBIDDEN");
        let (_, b) = m1c::e2d_pass(&router, &plain_token, "map", 1, json!({}), json!({}), json!([])).await;
        assert_eq!(b["code"], "FORBIDDEN", "无 credentials 码 E2-D 403：{b}");
        let denied_cnt: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'access.denied'",
        )
        .bind(plain.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        assert!(denied_cnt >= 2, "权限拒绝须写 access.denied：{denied_cnt}");

        // 2) 引导管理员（有 admin.permission、无 settings.credentials.manage）授予该码 → 403 + permission.change failed grant_delegation_denied。
        let boot = m1c::seed_staff(&p, &tag, "boot", &["admin.identity", "admin.permission"], PASSWORD).await;
        let boot_token = m1c::login_staff(&router, &boot.login_name, PASSWORD).await;
        let target_pure = m1c::seed_staff(&p, &tag, "pure", &[], PASSWORD).await;
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            &format!("/api/v1/admin/permission-groups/{}/permissions", target_pure.group_id),
            Some(&boot_token),
            None,
            Some(json!({"permissions": [m1c::M1_CODE]})),
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "引导管理员不得授予 settings.credentials.manage：{b}");
        assert_eq!(b["code"], "FORBIDDEN");
        let grant_deny: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'permission.change' AND result = 'failed' AND after_data->>'change' = 'grant_delegation_denied'",
        )
        .bind(boot.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(grant_deny, 1, "须有且仅有 1 条 permission.change failed grant_delegation_denied");
        let granted_now: bool = sqlx::query_scalar("SELECT permissions @> ARRAY[$1]::text[] FROM permission_groups WHERE id = $2")
            .bind(m1c::M1_CODE)
            .bind(target_pure.group_id)
            .fetch_one(&p)
            .await
            .unwrap();
        assert!(!granted_now, "被拒授予不得改目标组权限");

        // 3) 非 Staff 身份持码：访问配置接口 → 403 FORBIDDEN + access.denied。
        let cust = m1c::seed_customer(&p, &tag, "approved", true).await;
        let g_ns: i64 = sqlx::query_scalar(
            "INSERT INTO permission_groups (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope, permissions, can_view_cost) \
             VALUES ($1, true, '{}', 'all', 'all', ARRAY[$2]::text[], false) RETURNING id",
        )
        .bind(format!("m1-grp-{tag}-ns"))
        .bind(m1c::M1_CODE)
        .fetch_one(&p)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(cust.identity_id)
        .bind(format!("m1_{tag}_custlink"))
        .bind(hash_password(PASSWORD).unwrap())
        .bind(g_ns)
        .execute(&p)
        .await
        .unwrap();
        // 重新 mint 会话确保按最新组权限加载。
        let ns_token = m1c::mint_session(&p, cust.user_id, cust.identity_id, "mini").await;
        let (s, b) = m1c::get_state(&router, &ns_token).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "非 Staff 持码访问 E1 仍 403：{b}");
        assert_eq!(b["code"], "FORBIDDEN");
        let ns_denied: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'access.denied'",
        )
        .bind(cust.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        assert!(ns_denied >= 1, "非 Staff 持码拒绝须写 access.denied");

        // 4) 向含非 Staff 成员的组委派该码 → 403 + permission.change failed grant_delegation_denied。
        let operator = m1c::seed_staff(&p, &tag, "op", &[m1c::M1_CODE], PASSWORD).await;
        let op_token = m1c::login_staff(&router, &operator.login_name, PASSWORD).await;
        // g_ns 含非 Staff（cust.identity_id）持 staff_credentials，向 g_ns 委派（当前已含码，先移除码再委派使其成为新增授权）。
        sqlx::query("UPDATE permission_groups SET permissions = '{}'::text[] WHERE id = $1")
            .bind(g_ns)
            .execute(&p)
            .await
            .unwrap();
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            &format!("/api/v1/admin/permission-groups/{g_ns}/permissions"),
            Some(&op_token),
            None,
            Some(json!({"permissions": [m1c::M1_CODE]})),
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "含非 Staff 成员组委派凭据码应 403：{b}");
        let ns_deny_audit: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs WHERE actor_user_id = $1 AND action = 'permission.change' AND result = 'failed' AND after_data->>'change' = 'grant_delegation_denied' AND after_data->>'reason_code' = 'non_staff_target'",
        )
        .bind(operator.user_id)
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(ns_deny_audit, 1, "非 Staff 组委派拒绝审计不符");

        // 5) 纯 Staff 组由持码者委派成功（200、成员旧会话立即失效、principal_auth_version bump）及回收。
        let member = m1c::seed_staff(&p, &tag, "mb", &[], PASSWORD).await;
        let member_old_token = m1c::login_staff(&router, &member.login_name, PASSWORD).await;
        let auth_ver_before: i64 = sqlx::query_scalar(
            "SELECT COALESCE((SELECT auth_version FROM principal_auth_version WHERE identity_id = $1), 1)",
        )
        .bind(member.identity_id)
        .fetch_one(&p)
        .await
        .unwrap();
        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            &format!("/api/v1/admin/permission-groups/{}/permissions", member.group_id),
            Some(&op_token),
            None,
            Some(json!({"permissions": [m1c::M1_CODE]})),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "纯 Staff 组持码者委派应成功：{b}");
        let auth_ver_after: i64 = sqlx::query_scalar("SELECT auth_version FROM principal_auth_version WHERE identity_id = $1")
            .bind(member.identity_id)
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(auth_ver_after, auth_ver_before + 1, "授权成功 bump principal_auth_version");
        let (s, b) = get(&router, "/api/v1/admin/settings/state", &member_old_token).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "授权 bump 后旧会话下一请求 401：{b}");
        assert_eq!(b["code"], "AUTH_REQUIRED");
        let member_new_token = m1c::login_staff(&router, &member.login_name, PASSWORD).await;
        let (s, _) = get(&router, "/api/v1/admin/settings/state", &member_new_token).await;
        assert_eq!(s, StatusCode::OK);

        let (s, b) = m1c::call(
            &router,
            Method::PUT,
            &format!("/api/v1/admin/permission-groups/{}/permissions", member.group_id),
            Some(&op_token),
            None,
            Some(json!({"permissions": []})),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "回收凭据码应 200：{b}");
        let (s, _) = get(&router, "/api/v1/admin/settings/state", &member_new_token).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "回收后旧会话下一请求 401");

        // 清理本测试非 Staff 组所持码，断言全库无组持码（0031_upgrade_assert 语义）。
        sqlx::query("UPDATE permission_groups SET permissions = array_remove(permissions, $1) WHERE permissions @> ARRAY[$1]::text[]")
            .bind(m1c::M1_CODE)
            .execute(&p)
            .await
            .unwrap();
        let holders: i64 = sqlx::query_scalar("SELECT count(*) FROM permission_groups WHERE permissions @> ARRAY[$1]::text[]")
            .bind(m1c::M1_CODE)
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(holders, 0, "迁移后初始态/测试收尾无组持 settings.credentials.manage");

        // 静态核对 0031 四位 upgrade_assert 与终态 assert 内容分工。
        let up_assert = include_str!("../../../migrations/verify/0031_upgrade_assert.sql");
        let final_assert = include_str!("../../../migrations/verify/0031_settings_credentials_closure_assert.sql");
        assert!(!up_assert.contains("SET ROLE"), "0031_upgrade_assert 不含 SET ROLE");
        assert!(final_assert.contains("app_secrets_name_check"), "终态 assert 含 6 名闭集检查");
        assert!(up_assert.contains("permission_groups"), "0031_upgrade_assert 含无组持码检查");
        Ok(())
    }
    .await;

    m1c::reset_m1_state(&p).await;
    cleanup(&tag).await;
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn password_confirm_does_not_trim_leading_or_trailing_spaces() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;
    let tag = m1c::run_tag();
    const SPACED: &str = "  M1-space-pass  ";
    let staff = m1c::seed_staff(&p, &tag, "sp", &[m1c::M1_CODE], SPACED).await;

    let result: Result<(), String> = async {
        // 登录不 trim：去空格登录失败，原文登录成功。
        let trimmed = SPACED.trim();
        assert_eq!(staff_login_with_password(&router, &staff.login_name, trimmed).await, StatusCode::UNAUTHORIZED);
        let token = m1c::login_staff(&router, &staff.login_name, SPACED).await;
        let (_, dr, _) = m1c::state_group(&p, "map").await;

        for variant in [trimmed, " M1-space-pass ", "  M1-space-pass"] {
            let (s, b) = m1c::e2d(
                &router,
                &token,
                "map",
                json!({"expected_draft_revision": dr, "confirm": true, "current_password": variant, "values": {}}),
            )
            .await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "变体密码应 422：{variant:?} -> {b}");
            m1c::assert_two_key_details(&b["details"]);
            assert_eq!(b["details"][0]["field"], "current_password");
            assert_eq!(b["details"][0]["reason"], "incorrect");
        }

        // E2-V 二次确认同样不 trim（密码错误应在版本/确认其它失败之前判定）。
        let (s, b) = m1c::e2v(
            &router,
            &token,
            json!({"expected_version": m1c::shop_version(&p).await, "reason_code": "drill", "confirm": true, "current_password": trimmed}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "E2-V 去空格密码应 422：{b}");
        assert_eq!(b["details"][0]["field"], "current_password");
        assert_eq!(b["details"][0]["reason"], "incorrect");

        // 原文密码（含首尾空格）通过密码确认 → 200。
        let (s, b) = m1c::e2d(
            &router,
            &token,
            "map",
            json!({"expected_draft_revision": dr, "confirm": true, "current_password": SPACED, "values": {}, "secrets": {"amap_key": "spaced-pw-amap-key-99"}, "clears": []}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "原文含空格密码应通过确认：{b}");
        assert!(s != StatusCode::INTERNAL_SERVER_ERROR);
        Ok(())
    }
    .await;

    m1c::reset_m1_state(&p).await;
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}

#[tokio::test]
#[ignore = "需要真实数据库"]
async fn readiness_secrets_check_is_200_when_keyring_covers_all_versions() {
    let _guard = m1c::DB_TEST_LOCK.lock().await;
    let p = m1c::admin_pool().await;
    let orig_shop = shop_row_json(&p).await;
    let orig_secrets = snapshot_secrets(&p).await;
    m1c::reset_m1_state(&p).await;
    let (router, _state, _) = m1c::build_m1_router(
        &database_url(),
        test_cipher(),
        WriteFenceMode::Off,
        false,
        EnvLeaseDefaults::default(),
        false,
        None,
    )
    .await;

    let result: Result<(), String> = async {
        for (i, name) in ["miniprogram_app_secret", "amap_key", "amap_security_code", "wechatpay_api_v3_key"].iter().enumerate() {
            let e = test_cipher().encrypt(name, &format!("plain-{i:04}")).unwrap();
            sqlx::query("INSERT INTO app_secrets (name, cipher_text, nonce, key_version) VALUES ($1, $2, $3, $4)")
                .bind(name)
                .bind(&e.cipher_text)
                .bind(&e.nonce)
                .bind(e.key_version)
                .execute(&p)
                .await
                .unwrap();
        }
        let (s, b) = m1c::call(&router, Method::GET, "/health/ready", None, None, None).await;
        assert_eq!(s, StatusCode::OK, "全部 active kv 被覆盖时 ready 应 200：{b}");
        assert_eq!(b["status"], "up");
        let names: Vec<&str> = b["checks"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["database", "schema", "secrets", "fence"], "readiness 固定四项顺序");
        assert!(find_check(&b, "secrets").get("detail").is_none(), "secrets up 不带 detail：{b}");
        assert_eq!(find_check(&b, "fence")["status"], "up");
        assert!(find_check(&b, "fence")["detail"].as_str().unwrap_or("").contains("mode=off"));
        let raw = b.to_string();
        assert!(!raw.contains("active_key_version") && !raw.contains("missing_key_versions"));

        // 无覆盖 key_version=77 行 → 503 且 detail 通用串、不含两字段。
        let kv77 = SecretCipher::from_single_key(77, [77u8; 32]).unwrap();
        seed_old_version_secret(&p, &kv77, "wechatpay_mch_private_key", "some-pem-dummy") .await;
        let (s, b) = m1c::call(&router, Method::GET, "/health/ready", None, None, None).await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "无覆盖版本应 503：{b}");
        assert_eq!(b["status"], "down");
        assert_eq!(find_check(&b, "secrets")["status"], "down");
        assert_eq!(find_check(&b, "secrets")["detail"].as_str(), Some("凭据密钥环不完整"));
        let raw = b.to_string();
        assert!(!raw.contains("active_key_version") && !raw.contains("missing_key_versions"));
        assert_eq!(find_check(&b, "database")["status"], "up");
        assert_eq!(find_check(&b, "schema")["status"], "up");

        sqlx::query("DELETE FROM app_secrets WHERE name = 'wechatpay_mch_private_key'")
            .execute(&p)
            .await
            .unwrap();
        let (s, _) = m1c::call(&router, Method::GET, "/health/ready", None, None, None).await;
        assert_eq!(s, StatusCode::OK, "清除未覆盖版本后恢复 200");

        // 写栅栏 rolling / rollback 下 ready 仍 200，fence check 仅展示 mode。
        for (mode, label) in [(WriteFenceMode::Rolling, "rolling"), (WriteFenceMode::Rollback, "rollback")] {
            let (r2, _s2, _) = m1c::build_m1_router(
                &database_url(),
                test_cipher(),
                mode,
                false,
                EnvLeaseDefaults::default(),
                false,
                None,
            )
            .await;
            let (s, b) = m1c::call(&r2, Method::GET, "/health/ready", None, None, None).await;
            assert_eq!(s, StatusCode::OK, "栅栏 {label} 下 ready 仍 200：{b}");
            assert_eq!(find_check(&b, "fence")["status"], "up");
            assert!(find_check(&b, "fence")["detail"].as_str().unwrap_or("").contains(label));
            let raw = b.to_string();
            assert!(!raw.contains("active_key_version") && !raw.contains("missing_key_versions"));
        }
        Ok(())
    }
    .await;

    restore_secrets(&p, &orig_secrets).await;
    restore_shop_keep_version(&p, &orig_shop).await;
    m1c::reset_m1_state(&p).await;
    let _ = HeaderMap::new();
    if let Err(e) = result {
        panic!("测试失败：{e}");
    }
}
