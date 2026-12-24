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

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos().to_string())
        .unwrap_or_else(|_| "0".to_owned())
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
    .bind(hash_password(PASSWORD).expect("口令摘要"))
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

async fn cleanup(tag: &str) {
    let url = cleanup_database_url();
    let pool = PgPool::connect(&url).await.expect("连接清理库");
    let like = format!("%{tag}%");
    for sql in [
        "DELETE FROM audit_logs WHERE actor_user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM orders WHERE order_no LIKE $1",
        "DELETE FROM quotes WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1 OR company_name LIKE $1)",
        "DELETE FROM customers WHERE phone LIKE $1 OR company_name LIKE $1",
        "DELETE FROM warehouses WHERE code LIKE $1",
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
    let deadline: DateTime<Utc> = sqlx::query_scalar("SELECT now() + interval '30 minutes'")
        .fetch_one(pool)
        .await
        .expect("取截止时间");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, receiver,
            receiver_phone, receiver_address, pay_deadline_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', 'pending_payment', 1000, 1000,
                 '设置收货人', $6, '设置地址', $7)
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

#[tokio::test]
#[ignore]
async fn settings_shop_trade_payment_rw_audit_and_close_timeout_isolation() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = &suffix[suffix.len().saturating_sub(8)..];
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let original_settings = snapshot_settings(&pool).await;
    let original_secrets = snapshot_secrets(&pool).await;
    let (router, state) = build_state(&url, test_cipher()).await;

    let (admin_user_id, _admin_identity, admin_login) =
        add_staff(&pool, tag, "admin", &["settings.manage"]).await;
    let admin_token = staff_login(&router, &admin_login).await;

    let (order_id, original_deadline) = seed_pending_order(&pool, tag).await;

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
        "logo_key": "shop/logo-test.png",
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
    assert_eq!(db_shop.2, "shop/logo-test.png");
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

    // 未显式确认 422。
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

    // 2) 交易设置：非法值 422；改关单时长不影响既有 pending_payment 订单。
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
            AND after_data->>'confirmation' = 'password'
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

    // 清除支付密钥。
    let (status, cleared_payment) = put_key(
        &router,
        "/api/v1/admin/settings/shop",
        &admin_token,
        &format!("pay-clear-{tag}"),
        json!({
            "group": "payment",
            "values": {
                "cod_enabled": true,
                "online_pay_enabled": true,
                "wechat_mch_id": "1900000025",
                "notify_url": "https://mall.example.com/api/v1/callbacks/wechatpay/order"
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
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM app_secrets WHERE name = $1")
            .bind("wechatpay_api_v3_key")
            .fetch_one(&pool)
            .await
            .expect("查清除后的凭据");
    assert_eq!(remaining, 0, "清除后 app_secrets 行应删除");

    // 审计全量检查：无明文密钥、无登录口令。
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE $2
                 OR COALESCE(after_data::text, '') LIKE $2
                 OR COALESCE(before_data::text, '') LIKE $3
                 OR COALESCE(after_data::text, '') LIKE $3)",
    )
    .bind(admin_user_id)
    .bind(format!("%{pay_secret}%"))
    .bind(format!("%{PASSWORD}%"))
    .fetch_one(&pool)
    .await
    .expect("查审计明文泄漏");
    assert_eq!(leaked, 0, "审计不得出现明文密钥或登录口令");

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
    let tag = &suffix[suffix.len().saturating_sub(8)..];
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

    // 全部审计不得出现任何明文凭据。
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
    .bind(format!("%{app_secret}%"))
    .bind(format!("%{app_secret2}%"))
    .bind(format!("%{amap_key}%"))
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
async fn settings_manage_forbidden_and_bootstrap_grant() {
    let _guard = SETTINGS_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = &suffix[suffix.len().saturating_sub(8)..];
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

    cleanup(tag).await;
}
