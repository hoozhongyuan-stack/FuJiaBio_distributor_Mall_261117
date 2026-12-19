//! M2-07 – M2-11 端到端验收（订单查询/取消、支付、关单、通知），需要真实数据库。
//!
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:19222/b2b_dev' \
//!   cargo test -p b2b-app --test m2_ops -- --nocapture
//! ```
//! 未设置时整组测试跳过（CI 的 sqlx job 会显式注入）。
//!
//! 覆盖点：
//! - U54 一单最多一笔在途支付单（重复发起返回同一笔）；
//! - U55 回调验签失败 401、金额不符只记异常（不改订单）；
//! - U09/U56 关单与入账互斥：关单后迟到到账只记 `anomaly`，不重开订单、不恢复库存、不核销券；
//! - U43/U64 支付成功 → 待打印 + `paid_cent` + 券核销 + 站内通知；重复回调只入账一次；
//! - U60 未支付取消：释放预留与券、状态流水、幂等重放、再次取消 409；
//! - U66 关单幂等（第二次扫描 0 关闭）；
//! - U27 COD 第 8 天进入提醒清单；
//! - 四维范围：非归属业务员看别家订单 403。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::payment::{LocalGateway, LocalGatewayConfig};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::hash_password;
use b2b_core::ports::BoxFuture;
use b2b_core::{
    AppError, ChannelNotification, ChannelNotificationHeaders, ChannelPaymentState,
    ChannelQueryResult, PaymentGateway, PrepayParams, PrepayRequest,
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ADMIN_LOGIN: &str = "m4_admin";
const SALES_A_LOGIN: &str = "m4_sales_a";
const SALES_B_LOGIN: &str = "m4_sales_b";
const PASSWORD: &str = "M4-ops-pass";

/// 店铺设置是全局单行：本组用例会临时打开在线支付，
/// 必须串行执行并在结束时还原，避免影响其他测试二进制（m1 会断言默认关闭）。
static SETTINGS_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

async fn lock_settings() -> tokio::sync::MutexGuard<'static, ()> {
    SETTINGS_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

async fn restore_settings(pool: &PgPool) {
    let _ = sqlx::query("UPDATE shop_settings SET online_pay_enabled = false WHERE id = 1")
        .execute(pool)
        .await;
}

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

/// 统一 HTTP 调用：只拼请求、读响应，不做断言。
async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    send(router, builder, body).await
}

/// 带 `Idempotency-Key` 的命令调用。
async fn call_with_idem(
    router: &Router,
    method: Method,
    uri: &str,
    token: &str,
    idempotency_key: &str,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", idempotency_key);
    if body.is_none() {
        builder = builder.header("content-length", "0");
    }
    send(router, builder, body).await
}

async fn send(
    router: &Router,
    builder: axum::http::request::Builder,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let request = builder
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

async fn send_raw(
    router: &Router,
    headers: &[(&str, String)],
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/callbacks/wechatpay/order")
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, value.clone());
    }
    let request = builder.body(Body::from(body)).expect("构造回调请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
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

async fn staff_login(router: &Router, login_name: &str, password: &str) -> String {
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn mini_login(router: &Router, phone: &str) -> String {
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/mini/login",
        None,
        Some(json!({"phone": phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "小程序登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn seed_group(pool: &PgPool, name: &str, permissions: &[&str], customer_scope: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', $2, $3, false)
         ON CONFLICT (name) DO UPDATE SET
           customer_scope = EXCLUDED.customer_scope,
           permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(name)
    .bind(customer_scope)
    .bind(
        permissions
            .iter()
            .map(|p| (*p).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组")
}

async fn seed_login(
    pool: &PgPool,
    openid: &str,
    code: &str,
    kind: &str,
    login_name: &str,
    group_id: i64,
) -> i64 {
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (openid) VALUES ($1)
         ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid
         RETURNING id",
    )
    .bind(openid)
    .fetch_one(pool)
    .await
    .expect("种用户");

    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, $2, $3)
         ON CONFLICT (code) DO UPDATE SET user_id = EXCLUDED.user_id, kind = EXCLUDED.kind
         RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(code)
    .fetch_one(pool)
    .await
    .expect("种身份");

    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (identity_id) DO UPDATE SET
           login_name = EXCLUDED.login_name,
           password_hash = EXCLUDED.password_hash,
           group_id = EXCLUDED.group_id",
    )
    .bind(identity_id)
    .bind(login_name)
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种凭据");

    identity_id
}

/// 清理本用例造的数据（追加型表删不掉时忽略，靠唯一手机号/编号隔离）。
async fn cleanup(pool: &PgPool, phone: &str) {
    let statements = [
        format!(
            "DELETE FROM payment_notifications WHERE out_trade_no LIKE 'B2BZF%' AND payment_id IN (SELECT id FROM payments WHERE order_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')))"
        ),
        format!(
            "DELETE FROM payments WHERE order_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM notifications WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM notification_untouched WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM outbox_events WHERE aggregate_type = 'order' AND aggregate_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM order_coupons WHERE order_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM reservations WHERE order_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM stock_movements WHERE ref_type = 'order' AND ref_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        "DELETE FROM stock_balances WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M4SKU%')".to_string(),
        format!(
            "DELETE FROM quote_items WHERE quote_id IN (SELECT id FROM quotes WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM quotes WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM cart_items WHERE cart_id IN (SELECT id FROM carts WHERE owner_user_id IN (SELECT id FROM users WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM carts WHERE owner_user_id IN (SELECT id FROM users WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM customer_addresses WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM customer_prices WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM customer_ownership_changes WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!("DELETE FROM customers WHERE phone LIKE '{phone}'"),
        "DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE openid LIKE 'm4_%')".to_string(),
        "DELETE FROM principal_auth_version WHERE identity_id IN (SELECT id FROM identities WHERE code LIKE 'M4SP%' OR code LIKE 'M4YWY%')".to_string(),
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN (SELECT id FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M4SKU%'))".to_string(),
        "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M4SKU%')".to_string(),
        "DELETE FROM skus WHERE code LIKE 'M4SKU%'".to_string(),
        "DELETE FROM products WHERE code LIKE 'M4PT%'".to_string(),
        "DELETE FROM categories WHERE name LIKE 'M4%'".to_string(),
        "DELETE FROM customer_levels WHERE name LIKE 'M4%'".to_string(),
        "DELETE FROM warehouses WHERE code LIKE 'M4WH%'".to_string(),
        "DELETE FROM users WHERE openid LIKE 'm4_%'".to_string(),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

fn detail_unit(detail: &Value, factor: i64) -> &Value {
    detail["skus"]
        .as_array()
        .expect("skus")
        .iter()
        .flat_map(|sku| sku["units"].as_array().expect("units"))
        .find(|unit| unit["factor_to_base"].as_i64() == Some(factor))
        .expect("销售单位存在")
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// 构造一条本地网关可验签的回调（签名与生产无关，见 `adapters::payment::local`）。
fn signed_callback(
    gateway: &LocalGateway,
    key: &str,
    out_trade_no: &str,
    amount_cent: i64,
) -> (Vec<(&'static str, String)>, Vec<u8>) {
    let inner = json!({
        "out_trade_no": out_trade_no,
        "transaction_id": format!("LOCAL-{key}"),
        "amount_cent": amount_cent,
        "mchid": "LOCALMCHID",
        "appid": "LOCALAPPID",
        "trade_state": "SUCCESS",
        "paid_at": Utc::now().to_rfc3339(),
    });
    let body = json!({
        "id": key,
        "event_type": "TRANSACTION.SUCCESS",
        "resource": {
            "algorithm": "LOCAL_HEX_JSON",
            "ciphertext": hex_encode(inner.to_string().as_bytes()),
            "nonce": "nonce",
            "associated_data": ""
        }
    })
    .to_string()
    .into_bytes();
    let timestamp = Utc::now().timestamp().to_string();
    let nonce = "m4-nonce".to_owned();
    let signature = gateway.sign_for_test(&timestamp, &nonce, &body);
    (
        vec![
            ("wechatpay-serial", "LOCAL".to_owned()),
            ("wechatpay-signature", signature),
            ("wechatpay-timestamp", timestamp),
            ("wechatpay-nonce", nonce),
        ],
        body,
    )
}

struct Fixture {
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    gateway: LocalGateway,
    admin: String,
    warehouse_id: i64,
    token: String,
    phone: String,
    box_unit: i64,
}

impl Fixture {
    /// 提交一张在线支付订单（1 箱 = 12 瓶），返回订单号。
    async fn submit_online(&self, idem: &str) -> String {
        let (quote, address_id) = self.quote().await;
        let (status, _, order) = call_with_idem(
            &self.router,
            Method::POST,
            "/api/v1/orders",
            &self.token,
            idem,
            Some(json!({
                "quote_id": quote["quote_id"].as_i64().expect("quote_id"),
                "payment_method": "online",
                "quote_version": quote["quote_version"].as_str().expect("version"),
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "在线下单失败：{order}");
        assert_eq!(order["status"].as_str(), Some("pending_payment"));
        let _ = address_id;
        order["order_no"].as_str().expect("order_no").to_owned()
    }

    async fn submit_cod(&self, idem: &str) -> String {
        let (quote, _) = self.quote().await;
        let (status, _, order) = call_with_idem(
            &self.router,
            Method::POST,
            "/api/v1/orders",
            &self.token,
            idem,
            Some(json!({
                "quote_id": quote["quote_id"].as_i64().expect("quote_id"),
                "payment_method": "cod",
                "quote_version": quote["quote_version"].as_str().expect("version"),
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "COD 下单失败：{order}");
        assert_eq!(order["status"].as_str(), Some("pending_print"));
        order["order_no"].as_str().expect("order_no").to_owned()
    }

    async fn quote(&self) -> (Value, i64) {
        let (status, _, address) = call(
            &self.router,
            Method::POST,
            "/api/v1/customers/me/addresses",
            Some(&self.token),
            Some(json!({
                "receiver": "丁老板",
                "phone": self.phone.clone(),
                "province": "上海市",
                "city": "上海市",
                "district": "浦东新区",
                "detail": "M4 路 1 号",
                "is_default": true
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "建地址失败：{address}");
        let address_id = address["address_id"].as_i64().expect("address_id");

        let (status, _, quote) = call(
            &self.router,
            Method::POST,
            "/api/v1/quotes",
            Some(&self.token),
            Some(json!({
                "warehouse_id": self.warehouse_id,
                "address_id": address_id,
                "items": [{"sku_unit_id": self.box_unit, "qty": 1}]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "生成报价失败：{quote}");
        (quote, address_id)
    }

    async fn run_outbox(&self) {
        let worker = self
            .state
            .outbox_worker(Arc::new(b2b_app::worker::dispatcher(&self.state)));
        // 同一 CI 数据库会被前序测试/步骤留下待消费事件，必须一直排到空，
        // 不能固定只拉几批（否则本用例自己的通知事件可能排在积压之后）。
        for _ in 0..200 {
            let handled = worker.run_once().await.expect("outbox 消费");
            if handled == 0 {
                return;
            }
        }
        panic!("outbox 积压超过 200 批仍未排空");
    }

    async fn order_row(&self, order_no: &str) -> (i64, String, i64, i64) {
        sqlx::query_as("SELECT id, status, paid_cent, payable_cent FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单行")
    }
}

#[allow(clippy::too_many_lines)]
async fn fixture(phone: &str) -> Option<Fixture> {
    let url = database_url()?;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, phone).await;
    // 在线支付开关归属店铺设置：默认关闭，本组用例要验证在线支付链路，显式打开。
    sqlx::query("UPDATE shop_settings SET online_pay_enabled = true WHERE id = 1")
        .execute(&pool)
        .await
        .expect("开启在线支付");

    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() % 1_000_000_000)
        .unwrap_or(0);
    let product_code = format!("M4PT{run}");
    let sku_code = format!("M4SKU{run}");

    let admin_group = seed_group(
        &pool,
        "M4-admin-group",
        &[
            "customer.view",
            "customer.approve",
            "customer.edit",
            "price.view",
            "price.edit",
            "catalog.edit",
            "order.view",
            "order.edit",
        ],
        "all",
    )
    .await;
    seed_login(
        &pool,
        "m4_admin",
        "M4SP0001",
        "staff",
        ADMIN_LOGIN,
        admin_group,
    )
    .await;
    let sales_group = seed_group(
        &pool,
        "M4-sales-group",
        &["customer.view", "order.view"],
        "own",
    )
    .await;
    let salesperson = seed_login(
        &pool,
        "m4_sales_a",
        "M4YWY0001",
        "salesperson",
        SALES_A_LOGIN,
        sales_group,
    )
    .await;
    seed_login(
        &pool,
        "m4_sales_b",
        "M4YWY0002",
        "salesperson",
        SALES_B_LOGIN,
        sales_group,
    )
    .await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 运营仓', false)
         RETURNING id",
    )
    .bind(format!("M4WH{run}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    )
    // 默认是「未接入渠道」，在线支付链路要显式注入本地网关（与 server.rs 的装配口径一致）。
    .with_payment_gateway(Arc::new(LocalGateway::new(
        LocalGatewayConfig::development_default(),
    )));
    let router = b2b_app::build_router(state.clone());
    let admin = staff_login(&router, ADMIN_LOGIN, PASSWORD).await;

    let level_name = format!("M4等级{run}");
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": level_name, "discount_bps": 1000, "sort_no": 1, "active": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级失败：{body}");
    let level_id = body["level_id"].as_i64().expect("level_id");

    let category_name = format!("M4分类{run}");
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/categories",
        Some(&admin),
        Some(json!({"name": category_name, "sort_no": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建分类失败：{body}");
    let category_id = body["category_id"].as_i64().expect("category_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&admin),
        Some(json!({
            "code": product_code,
            "name": "M4 矿泉水",
            "category_id": category_id,
            "status": "on",
            "skus": [{
                "code": sku_code,
                "spec_text": "550ml",
                "base_unit": "瓶",
                "weight_kg": 0.55,
                "units": [
                    {"unit_name": "瓶", "factor_to_base": 1, "base_price_cent": 500, "min_order_qty": 1},
                    {"unit_name": "箱", "factor_to_base": 12, "base_price_cent": 5200, "min_order_qty": 1}
                ]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建商品失败：{body}");
    let product_id = body["product_id"].as_i64().expect("product_id");

    let (status, _, detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "商品详情失败：{detail}");
    let box_unit = detail_unit(&detail, 12)["sku_unit_id"]
        .as_i64()
        .expect("箱单位");

    let sku_id: i64 = sqlx::query_scalar("SELECT id FROM skus WHERE code = $1")
        .bind(&sku_code)
        .fetch_one(&pool)
        .await
        .expect("读 sku_id");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value)
         VALUES ($1, $2, 200, 200.0)
         ON CONFLICT (warehouse_id, sku_id) DO UPDATE
           SET on_hand = 200, reserved = 0, cost_value = 200.0",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");

    let token = mini_login(&router, phone).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token),
        Some(json!({
            "company_name": "M4 丁商贸",
            "store_short_name": "丁店",
            "group_name": "M4 丁集团",
            "contact_name": "丁老板",
            "phone": phone
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交申请失败：{body}");
    let customer_id = body["customer_id"].as_i64().expect("customer_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_id}/review"),
        Some(&admin),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod", "online"],
            "salesperson_id": salesperson
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{body}");

    Some(Fixture {
        pool,
        router,
        state,
        gateway: LocalGateway::new(LocalGatewayConfig::development_default()),
        admin,
        warehouse_id,
        token,
        phone: phone.to_owned(),
        box_unit,
    })
}

/// 测试网关：`prepay` 固定返回「渠道明确拒绝」或「结果未知（超时）」。
///
/// 用于在真库端到端用例里覆盖 `WechatGateway` 之外的两条分支（4xx 拒绝 / 5xx 超时）。
#[derive(Debug)]
struct FixedPrepayGateway {
    outcome: &'static str,
}

impl PaymentGateway for FixedPrepayGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "test-fixed"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn merchant(&self) -> (&str, &str) {
        ("LOCALMCHID", "LOCALAPPID")
    }

    fn prepay<'a>(
        &'a self,
        _request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        let outcome = self.outcome;
        Box::pin(async move {
            match outcome {
                "reject" => Err(AppError::PaymentChannelRejected {
                    channel: "wechat".to_owned(),
                }),
                _ => Err(AppError::Internal("模拟渠道超时".to_owned())),
            }
        })
    }

    fn query<'a>(
        &'a self,
        _out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        Box::pin(async {
            Ok(ChannelQueryResult {
                state: ChannelPaymentState::Pending,
                transaction_id: None,
                amount_cent: None,
                paid_at: None,
            })
        })
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        _headers: &'a ChannelNotificationHeaders,
        _raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        Box::pin(async { Err(AppError::AuthRequired) })
    }
}

/// P1：渠道明确拒绝（4xx）返回 422，且同一 `Idempotency-Key` 重试仍 422、不 500。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_payment_channel_rejected_releases_idempotency() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1396{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_online(&format!("m4-pay-rej-{run}")).await;
    let (order_id, _, _, _) = f.order_row(&order_no).await;

    let rejecting = f
        .state
        .clone()
        .with_payment_gateway(Arc::new(FixedPrepayGateway { outcome: "reject" }));
    let router = b2b_app::build_router(rejecting);
    let key = format!("m4-pay-rej-key-{run}");

    for attempt in 1..=2 {
        let (status, _, body) = call_with_idem(
            &router,
            Method::POST,
            &format!("/api/v1/orders/{order_no}/payments"),
            &f.token,
            &key,
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "第 {attempt} 次（同 key）重试必须仍为 422、不得 500：{body}"
        );
        assert_eq!(body["code"], "PAYMENT_CHANNEL_REJECTED");
        assert!(body["details"].is_array(), "422 必须带 details 数组");
        assert_eq!(body["details"][0]["field"], "channel");
        assert!(
            body["details"][0]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("wechat")),
            "details 只标渠道类别：{body}"
        );
        assert!(body.get("current_status").is_none());
    }

    let failed_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payments WHERE order_id = $1 AND status = 'failed'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读支付单");
    assert_eq!(failed_rows, 2, "每次被拒的支付单都置 failed，不留在途单");

    let placeholders: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys
          WHERE scope = 'payment.create' AND key = $1 AND response_code IS NULL",
    )
    .bind(&key)
    .fetch_one(&f.pool)
    .await
    .expect("读幂等占位");
    assert_eq!(placeholders, 0, "拒绝后必须释放幂等占位");
    restore_settings(&f.pool).await;
}

/// P1 同型：`unknown` 早返回（换 key 复用已 unknown 的支付单）必须回填幂等响应，同键重试不 500。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_payment_unknown_early_return_backfills_idempotency() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1397{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_online(&format!("m4-pay-unk-{run}")).await;
    let (order_id, _, _, _) = f.order_row(&order_no).await;

    let timing_out = f
        .state
        .clone()
        .with_payment_gateway(Arc::new(FixedPrepayGateway { outcome: "timeout" }));
    let router = b2b_app::build_router(timing_out);

    // 第一次：渠道超时 → 200 + unknown（响应已回填）。
    let key1 = format!("m4-pay-unk-1-{run}");
    let (status, _, first) = call_with_idem(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &key1,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "超时必须 200 + unknown：{first}");
    assert_eq!(first["payment"]["status"], "unknown");
    assert!(first["prepay"].is_null());
    let payment_no = first["payment"]["payment_no"]
        .as_str()
        .expect("payment_no")
        .to_owned();

    // 换 key：命中已 unknown 的在途单 → 早返回（必须回填幂等响应）。
    let key2 = format!("m4-pay-unk-2-{run}");
    let (status, _, second) = call_with_idem(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &key2,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "unknown 早返回必须 200：{second}");
    assert_eq!(second["payment"]["status"], "unknown");
    assert_eq!(second["payment"]["payment_no"], payment_no);
    assert!(second["prepay"].is_null());

    // 同 key2 再试：必须重放 200，不能 500。
    let (status, _, replay) = call_with_idem(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &key2,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重试不得 500：{replay}");
    assert_eq!(replay["payment"]["payment_no"], payment_no);
    assert_eq!(replay["payment"]["status"], "unknown");

    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
        .bind(order_id)
        .fetch_one(&f.pool)
        .await
        .expect("读支付单");
    assert_eq!(rows, 1, "unknown 仍在途，不得产生第二笔支付单");
    restore_settings(&f.pool).await;
}

/// V4-B：渠道未就绪（`disabled`）时发起支付走 422 短路口。
///
/// 断言三件事：① 返回 422 `PAYMENT_CHANNEL_DISABLED`（不是 200 + `unknown`）；
/// ② 不留下「永远调不起来」的在途支付单；③ 幂等占位随事务一并回滚。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_payment_channel_disabled_short_circuits() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1395{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_online(&format!("m4-pay-off-{run}")).await;
    let (order_id, _, _, _) = f.order_row(&order_no).await;

    // 同一份状态换一个网关：只有这里换成「未接入渠道」。
    let disabled = f
        .state
        .clone()
        .with_payment_gateway(Arc::new(b2b_adapters::payment::DisabledGateway));
    let router = b2b_app::build_router(disabled);

    let (status, _, body) = call_with_idem(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &format!("m4-pay-off-1-{run}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "渠道未就绪必须 422 短路：{body}"
    );
    assert_eq!(body["code"], "PAYMENT_CHANNEL_DISABLED");
    assert!(body["details"].is_array(), "422 必须带 details 数组");
    assert!(
        body.get("current_status").is_none(),
        "422 不带 current_status"
    );

    let payment_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
        .bind(order_id)
        .fetch_one(&f.pool)
        .await
        .expect("读支付单");
    assert_eq!(payment_rows, 0, "422 短路不得留下在途支付单");

    // 幂等占位已回滚：换 key 重试同样 422，不会拿到上一次的 200 重放。
    let (status, _, retry) = call_with_idem(
        &router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &format!("m4-pay-off-2-{run}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{retry}");
    assert_eq!(retry["code"], "PAYMENT_CHANNEL_DISABLED");
    restore_settings(&f.pool).await;
}

/// U54/U55/U43/U64：发起支付 → 回调入账 → 通知，重复回调与金额不符的边界。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_payment_and_notifications() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1394{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_online(&format!("m4-pay-{run}")).await;
    let (order_id, _, _, payable) = f.order_row(&order_no).await;
    assert_eq!(payable, 5200, "1 箱 = 5200 分");

    // ---------- U54：发起支付，一单最多一笔在途 ----------
    let (status, _, first) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &format!("m4-p1-{run}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起支付失败：{first}");
    let payment_no = first["payment"]["payment_no"]
        .as_str()
        .expect("payment_no")
        .to_owned();
    assert_eq!(first["payment"]["status"].as_str(), Some("pending"));
    assert_eq!(first["payment"]["amount_cent"].as_i64(), Some(5200));
    assert!(
        first["prepay"]["paySign"]
            .as_str()
            .is_some_and(|v| !v.is_empty()),
        "首次发起必须返回调起参数：{first}"
    );

    let (status, _, second) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &format!("m4-p2-{run}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复发起失败：{second}");
    assert_eq!(
        second["payment"]["payment_no"].as_str(),
        Some(payment_no.as_str()),
        "重复发起必须复用同一笔在途支付单（U54）"
    );
    let payment_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
        .bind(order_id)
        .fetch_one(&f.pool)
        .await
        .expect("读支付单");
    assert_eq!(payment_rows, 1, "一单最多一笔在途支付单");

    let out_trade_no: String =
        sqlx::query_scalar("SELECT out_trade_no FROM payments WHERE payment_no = $1")
            .bind(&payment_no)
            .fetch_one(&f.pool)
            .await
            .expect("读 out_trade_no");
    assert!(
        out_trade_no.starts_with("B2BZF"),
        "渠道单号必须带 B2B 前缀：{out_trade_no}"
    );

    // ---------- U55：验签失败 401，且不改任何事实 ----------
    let (headers, body) =
        signed_callback(&f.gateway, &format!("ntf-bad-{run}"), &out_trade_no, 5200);
    let tampered = {
        let mut value: Value = serde_json::from_slice(&body).expect("回调体");
        value["resource"]["ciphertext"] = Value::String(hex_encode(
            json!({
                "out_trade_no": out_trade_no,
                "transaction_id": "LOCAL-x",
                "amount_cent": 1,
                "mchid": "LOCALMCHID",
                "appid": "LOCALAPPID",
                "trade_state": "SUCCESS",
                "paid_at": Utc::now().to_rfc3339(),
            })
            .to_string()
            .as_bytes(),
        ));
        value.to_string().into_bytes()
    };
    let (status, _) = send_raw(&f.router, &headers, tampered).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "篡改必须验签失败");

    // ---------- 金额不符：只记异常，订单不动 ----------
    let (headers, body) =
        signed_callback(&f.gateway, &format!("ntf-mismatch-{run}"), &out_trade_no, 1);
    let (status, _) = send_raw(&f.router, &headers, body).await;
    assert_eq!(status, StatusCode::OK, "渠道协议上一律 200");
    let (_, order_status, paid_cent, _) = f.order_row(&order_no).await;
    assert_eq!(order_status, "pending_payment", "金额不符不得入账");
    assert_eq!(paid_cent, 0);
    let mismatch_result: String =
        sqlx::query_scalar("SELECT result FROM payment_notifications WHERE notification_key = $1")
            .bind(format!("ntf-mismatch-{run}"))
            .fetch_one(&f.pool)
            .await
            .expect("读通知结论");
    assert_eq!(mismatch_result, "anomaly");

    // ---------- U43/U64：正常回调 → 待打印 + 实付 + 通知；重复回调只入账一次 ----------
    let key = format!("ntf-ok-{run}");
    let (headers, body) = signed_callback(&f.gateway, &key, &out_trade_no, 5200);
    let (status, _) = send_raw(&f.router, &headers, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "回调入账");

    let (_, order_status, paid_cent, payable) = f.order_row(&order_no).await;
    assert_eq!(order_status, "pending_print", "支付成功进入待打印");
    assert_eq!(paid_cent, payable, "实付 = 应付");
    let payment_status: String =
        sqlx::query_scalar("SELECT status FROM payments WHERE payment_no = $1")
            .bind(&payment_no)
            .fetch_one(&f.pool)
            .await
            .expect("读支付状态");
    assert_eq!(payment_status, "succeeded");

    let (status, _) = send_raw(&f.router, &headers, body).await;
    assert_eq!(status, StatusCode::OK, "重复回调仍 200");
    let paid_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_status_logs WHERE order_id = $1 AND event = 'paid'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读流水");
    assert_eq!(paid_logs, 1, "重复回调不得重复写流水（U64）");
    let succeeded_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payments WHERE order_id = $1 AND status = 'succeeded'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读支付");
    assert_eq!(succeeded_rows, 1);

    // outbox → 站内通知：提交 1 条 + 支付 1 条（U43）。
    f.run_outbox().await;
    let notifications: Vec<String> =
        sqlx::query_scalar("SELECT node FROM notifications WHERE order_id = $1 ORDER BY node")
            .bind(order_id)
            .fetch_all(&f.pool)
            .await
            .expect("读通知");
    assert_eq!(
        notifications,
        vec!["order_submitted".to_owned(), "payment_succeeded".to_owned()],
        "提交与支付各一条站内通知"
    );
    let untouched: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notification_untouched WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&f.pool)
            .await
            .expect("读未触达");
    assert_eq!(untouched, 2, "订阅消息未接线必须留痕（每节点一条）");

    // ---------- 查询：客户列表/详情 + 后台列表 ----------
    let (status, _, list) = call(
        &f.router,
        Method::GET,
        "/api/v1/orders?customer_status=pending_shipment",
        Some(&f.token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户列表失败：{list}");
    assert_eq!(list["page"]["total"].as_i64(), Some(1), "5 态过滤：{list}");
    assert_eq!(
        list["items"][0]["order_no"].as_str(),
        Some(order_no.as_str())
    );

    let (status, _, detail) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/orders/{order_no}"),
        Some(&f.token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["customer_status"].as_str(), Some("pending_shipment"));
    assert_eq!(detail["paid_cent"].as_i64(), Some(5200));
    // 待打印：确认出纸（M3-02/U87）或未出库取消（M3-09）。
    assert_eq!(
        detail["allowed_actions"].as_array().expect("allowed"),
        &vec![json!("confirm_print"), json!("cancel")],
        "待打印可确认出纸或未出库取消"
    );
    assert!(
        detail["timeline"].as_array().expect("timeline").len() >= 2,
        "时间线必须含提交与支付：{detail}"
    );

    let (status, _, admin_list) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/admin/orders?order_no={order_no}"),
        Some(&f.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台列表失败：{admin_list}");
    assert_eq!(admin_list["page"]["total"].as_i64(), Some(1));

    // 非归属业务员：详情 403，列表看不到（四维范围，U60 的授权侧断言）。
    let sales_b = staff_login(&f.router, SALES_B_LOGIN, PASSWORD).await;
    let (status, _, body) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/orders/{order_no}"),
        Some(&sales_b),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "非归属业务员必须 403：{body}"
    );
    let (status, _, body) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/admin/orders?order_no={order_no}"),
        Some(&sales_b),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["page"]["total"].as_i64(),
        Some(0),
        "他人客户订单不得出现在列表（范围在后端注入）"
    );

    // 归属业务员可以看（own 范围命中）。
    let sales_a = staff_login(&f.router, SALES_A_LOGIN, PASSWORD).await;
    let (status, _, body) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/orders/{order_no}"),
        Some(&sales_a),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属业务员可看：{body}");

    restore_settings(&f.pool).await;
    f.pool.close().await;
}

/// U60：取消释放预留、幂等重放、重复取消 409、越权 403。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_cancel_releases_reservations() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1395{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_online(&format!("m4-cancel-{run}")).await;
    let (order_id, status, _, _) = f.order_row(&order_no).await;
    assert_eq!(status, "pending_payment");

    let reserved_before: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(f.warehouse_id)
    .fetch_one(&f.pool)
    .await
    .expect("读预留");
    assert_eq!(reserved_before, 12, "1 箱 = 12 瓶预留");

    // 越权：非归属业务员没有 order.edit，必须 403。
    let sales_b = staff_login(&f.router, SALES_B_LOGIN, PASSWORD).await;
    let (status, _, body) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/cancel"),
        &sales_b,
        &format!("m4-cancel-b-{run}"),
        Some(json!({"reason": "越权尝试"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 order.edit 必须 403：{body}"
    );

    let key = format!("m4-cancel-a-{run}");
    let (status, _, cancelled) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/cancel"),
        &f.token,
        &key,
        Some(json!({"reason": "不想要了"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "取消失败：{cancelled}");
    assert_eq!(cancelled["status"].as_str(), Some("cancelled"));
    assert_eq!(cancelled["customer_status"].as_str(), Some("cancelled"));
    assert_eq!(cancelled["closed_reason"].as_str(), Some("不想要了"));

    let reserved_after: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(f.warehouse_id)
    .fetch_one(&f.pool)
    .await
    .expect("读预留");
    assert_eq!(reserved_after, 0, "取消必须释放预留");
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations WHERE order_id = $1 AND status = 'active'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读预留行");
    assert_eq!(active, 0, "预留必须置为 released");

    let (_, status, _, _) = f.order_row(&order_no).await;
    assert_eq!(status, "cancelled");
    let cancel_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_status_logs WHERE order_id = $1 AND event = 'cancelled'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读流水");
    assert_eq!(cancel_logs, 1, "取消必须写一条流水");

    // 幂等重放：同键同参返回首次响应，不再写库。
    let (status, _, replayed) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/cancel"),
        &f.token,
        &key,
        Some(json!({"reason": "不想要了"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放必须 200");
    assert_eq!(replayed["status"].as_str(), Some("cancelled"));
    let cancel_logs_again: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_status_logs WHERE order_id = $1 AND event = 'cancelled'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读流水");
    assert_eq!(cancel_logs_again, 1, "重放不得重复写流水");

    // 换键再取消：已取消 → 409 且顶层带 current_status。
    let (status, _, body) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/cancel"),
        &f.token,
        &format!("m4-cancel-again-{run}"),
        Some(json!({"reason": "再取消一次"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已取消再取消必须 409：{body}");
    assert_eq!(body["code"].as_str(), Some("CANCELLATION_NOT_ALLOWED"));
    assert_eq!(body["current_status"].as_str(), Some("cancelled"));
    assert!(
        body.get("details").is_none(),
        "状态必须平铺顶层（AGENTS R6）"
    );

    // 后台取消：有 order.edit 的员工可取消他人未支付订单。
    let order_no2 = f.submit_online(&format!("m4-cancel2-{run}")).await;
    let (status, _, body) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no2}/cancel"),
        &f.admin,
        &format!("m4-cancel-admin-{run}"),
        Some(json!({"reason": "后台关单"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台取消失败：{body}");
    assert_eq!(body["status"].as_str(), Some("cancelled"));

    restore_settings(&f.pool).await;
    f.pool.close().await;
}

/// U09/U56/U66：超时关单释放库存与券、重复扫描幂等、关单后迟到到账只记异常。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_close_orders_and_late_payment() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1396{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_online(&format!("m4-close-{run}")).await;
    let (order_id, _, _, _) = f.order_row(&order_no).await;

    // 发起支付（在途），随后把截止时间拨到过去。
    let (status, _, created) = call_with_idem(
        &f.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/payments"),
        &f.token,
        &format!("m4-close-pay-{run}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起支付失败：{created}");
    let payment_no = created["payment"]["payment_no"]
        .as_str()
        .expect("payment_no")
        .to_owned();
    let out_trade_no: String =
        sqlx::query_scalar("SELECT out_trade_no FROM payments WHERE payment_no = $1")
            .bind(&payment_no)
            .fetch_one(&f.pool)
            .await
            .expect("读 out_trade_no");

    sqlx::query("UPDATE orders SET pay_deadline_at = now() - interval '1 minute' WHERE id = $1")
        .bind(order_id)
        .execute(&f.pool)
        .await
        .expect("拨时间");

    let report = f
        .state
        .close_orders_workflow()
        .run_once(50, None)
        .await
        .expect("关单");
    assert!(
        report.closed >= 1,
        "到期订单必须被关闭（历史遗留的到期单也会被扫到）：{report:?}"
    );

    let (_, status_after, paid_cent, _) = f.order_row(&order_no).await;
    assert_eq!(status_after, "closed");
    assert_eq!(paid_cent, 0, "关单不得入账");
    let reason: Option<String> =
        sqlx::query_scalar("SELECT closed_reason FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&f.pool)
            .await
            .expect("读关单原因");
    assert_eq!(reason.as_deref(), Some("pay_timeout"));
    let reserved: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(f.warehouse_id)
    .fetch_one(&f.pool)
    .await
    .expect("读预留");
    assert_eq!(reserved, 0, "关单必须释放预留");

    // U66：再扫一次不会重复关单、也不会二次释放。
    let again = f
        .state
        .close_orders_workflow()
        .run_once(50, None)
        .await
        .expect("再关单");
    assert_eq!(again.closed, 0, "重复扫描必须 0 关闭：{again:?}");
    let close_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_status_logs WHERE order_id = $1 AND event = 'closed'",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读流水");
    assert_eq!(close_logs, 1);
    let close_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'order.timeout_closed' AND object_type = 'order' AND object_id = $1",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读关单审计");
    assert_eq!(
        close_audits, 1,
        "关单必须落一条批次审计，且重复扫描不重复写"
    );
    let (before_data, after_data): (Value, Value) = sqlx::query_as(
        "SELECT before_data, after_data FROM audit_logs
          WHERE action = 'order.timeout_closed' AND object_type = 'order' AND object_id = $1",
    )
    .bind(order_id)
    .fetch_one(&f.pool)
    .await
    .expect("读关单审计字段");
    assert_eq!(
        before_data,
        json!({"status": "pending_payment"}),
        "关单审计 before_data 只放旧状态"
    );
    assert_eq!(
        after_data,
        json!({"status": "closed", "closed_reason": "pay_timeout"}),
        "关单审计 after_data 放新状态与关单原因"
    );

    // U09/U56：关单后支付成功回调 → 只记 anomaly，不重开订单、不恢复库存。
    let key = format!("ntf-late-{run}");
    let (headers, body) = signed_callback(&f.gateway, &key, &out_trade_no, 5200);
    let (status, _) = send_raw(&f.router, &headers, body).await;
    assert_eq!(status, StatusCode::OK);
    let (_, status_late, paid_late, _) = f.order_row(&order_no).await;
    assert_eq!(status_late, "closed", "迟到到账不得重开订单（U56）");
    assert_eq!(paid_late, 0, "迟到到账不得记实付");
    let result: String =
        sqlx::query_scalar("SELECT result FROM payment_notifications WHERE notification_key = $1")
            .bind(&key)
            .fetch_one(&f.pool)
            .await
            .expect("读通知结论");
    assert_eq!(result, "anomaly", "迟到到账进异常清单");
    let reserved_late: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(f.warehouse_id)
    .fetch_one(&f.pool)
    .await
    .expect("读预留");
    assert_eq!(reserved_late, 0, "不得恢复库存");

    restore_settings(&f.pool).await;
    f.pool.close().await;
}

/// U27：COD 第 8 天进入提醒清单，第 7 天不进入。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_ops_cod_overdue_list() {
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 100_000)
        .unwrap_or(0);
    let _settings = lock_settings().await;
    let phone = format!("1397{run:07}");
    let Some(f) = fixture(&phone).await else {
        return;
    };

    let order_no = f.submit_cod(&format!("m4-cod-{run}")).await;
    let (order_id, _, _, _) = f.order_row(&order_no).await;

    // 第 7 天（下单日算第 1 天，6 天前）：不命中。
    sqlx::query("UPDATE orders SET placed_at = now() - interval '6 days' WHERE id = $1")
        .bind(order_id)
        .execute(&f.pool)
        .await
        .expect("拨时间");
    let (status, _, body) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/admin/orders?cod_overdue=true&order_no={order_no}"),
        Some(&f.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提醒清单失败：{body}");
    assert_eq!(
        body["page"]["total"].as_i64(),
        Some(0),
        "第 7 天内还不提醒：{body}"
    );

    // 第 8 天（下单日算第 1 天，7 天前）：命中，且行上 `cod_overdue=true`。
    sqlx::query("UPDATE orders SET placed_at = now() - interval '7 days' WHERE id = $1")
        .bind(order_id)
        .execute(&f.pool)
        .await
        .expect("拨时间");
    let (status, _, body) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/admin/orders?cod_overdue=true&order_no={order_no}"),
        Some(&f.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提醒清单失败：{body}");
    assert_eq!(body["page"]["total"].as_i64(), Some(1), "第 8 天必须提醒");
    assert_eq!(
        body["items"][0]["order_no"].as_str(),
        Some(order_no.as_str())
    );
    assert_eq!(body["items"][0]["cod_overdue"].as_bool(), Some(true));

    // 不带开关时仍可查到该单，但 `cod_overdue` 标记为 true。
    let (status, _, body) = call(
        &f.router,
        Method::GET,
        &format!("/api/v1/admin/orders?order_no={order_no}"),
        Some(&f.admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["cod_overdue"].as_bool(), Some(true));

    restore_settings(&f.pool).await;
    f.pool.close().await;
}
