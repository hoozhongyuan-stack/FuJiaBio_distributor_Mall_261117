//! M3-14 小程序配送端（真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_14_miniprogram -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖（M3 §6.2 M3-14 后端依赖）：
//! - `GET /delivery-tasks/{task_no}`：责任人可见（订单行 / 交接历史 / 可转单对象 / 无预估配送费）、
//!   非责任人 403 不泄露摘要、客户 403、不存在 404、停用身份 403 `IDENTITY_DISABLED`；
//! - `GET /couriers/me/transfer-requests`：仅接收方看到待确认申请，接受后从列表消失；
//! - `GET /couriers/me/delivery-fees`：按店铺时区自然月统计、`settled_cent=0`、月份非法 422；
//! - 小程序登录：仅绑定 `courier` 身份的手机号激活 `courier` 身份，停用身份 403 `IDENTITY_DISABLED`；
//! - 客户订单详情：`delivery` 段配送员姓名/电话、`items[].qty_received`、`after_sale_deadline_at`。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::session_token_hash;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

#[path = "support/unique_mobile.rs"]
mod unique_mobile;

use unique_mobile::unique_mobile;

struct CourierFixture {
    courier_id: i64,
    identity_id: i64,
    token: String,
    name: String,
    phone: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    customer_phone: String,
    customer_token: String,
    sku_id: i64,
    unit_id: i64,
    courier1: CourierFixture,
    courier2: CourierFixture,
    /// 档案在用但绑定身份已停用（不得出现在可转单对象，旧会话 403 `IDENTITY_DISABLED`）。
    disabled_courier: CourierFixture,
    disabled_courier_id: i64,
    /// 身份启用但配送员档案已停用（登录与旧会话均 403 `IDENTITY_DISABLED`）。
    archive_disabled_courier: CourierFixture,
}

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

fn utc(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .expect("合法时间")
        .with_timezone(&Utc)
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.expect("路由响应");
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

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post_with_key(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("idempotency-key", key)
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post_anon(router: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn add_courier(
    pool: &PgPool,
    tag: &str,
    index: usize,
    identity_status: &str,
    archive_status: &str,
) -> CourierFixture {
    let token = format!("m3-14-{tag}-courier-{index}");
    // 小程序登录按手机号（纯数字）校验；用 11 位合法号段避免过滤 tag 后并行撞号/超长。
    let phone = unique_mobile("137");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_14_courier_{tag}_{index}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code, status)
         VALUES ($1, 'courier', $2, $3) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS14{tag}C{index}"))
    .bind(identity_status)
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let name = format!("配送员{index}{tag}");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone, status)
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(identity_id)
    .bind(&name)
    .bind(&phone)
    .bind(archive_status)
    .fetch_one(pool)
    .await
    .expect("种配送员档案");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种配送员会话");
    CourierFixture {
        courier_id,
        identity_id,
        token,
        name,
        phone,
    }
}

impl Fixture {
    #[allow(clippy::too_many_arguments)]
    async fn seed_order(
        &self,
        suffix: &str,
        status: &str,
        payment_method: &str,
        paid_cent: i64,
    ) -> SeededOrder {
        let order_no = format!("XS2026{}{suffix}", self.tag);
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 48000, 48000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, $6, $7, 48000, 48000, $8,
                     '丁老板', '13900004444', '上海市浦东新区 M14 路 14 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.customer_user_id)
        .bind(self.warehouse_id)
        .bind(payment_method)
        .bind(status)
        .bind(paid_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M14 配送测试品', '500ml×12', '箱', 12, 10, 120,
                     4800, 'base', 48000, 48000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        SeededOrder {
            order_no,
            order_id,
            order_item_id,
        }
    }

    async fn seed_task(
        &self,
        order_id: i64,
        suffix: &str,
        status: &str,
        courier_id: i64,
        signed_at: Option<DateTime<Utc>>,
        delivery_fee_cent: i64,
    ) -> (String, i64) {
        let task_no = format!("PS2026{}{suffix}", self.tag);
        let courier_fee_cent = (delivery_fee_cent > 0).then_some(delivery_fee_cent);
        let task_id: i64 = sqlx::query_scalar(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, signed_at,
                delivery_fee_cent, courier_fee_cent)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING id",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(status)
        .bind(courier_id)
        .bind(signed_at)
        .bind(delivery_fee_cent)
        .bind(courier_fee_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种配送任务");
        (task_no, task_id)
    }

    /// 待抢单任务（`pending_grab` 无责任人，供大厅抢单流程用）。
    async fn seed_pool_task(&self, order_id: i64, suffix: &str) -> String {
        let task_no = format!("PS2026{}{suffix}", self.tag);
        sqlx::query(
            "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_fee_cent)
             VALUES ($1, $2, $3, 'pending_grab', 3000)",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .execute(&self.pool)
        .await
        .expect("种待抢单任务");
        task_no
    }

    async fn seed_sign(
        &self,
        task_id: i64,
        order_item_id: i64,
        qty_received: i64,
        signed_at: DateTime<Utc>,
        courier_id: i64,
    ) {
        let sign_id: i64 = sqlx::query_scalar(
            "INSERT INTO sign_records
               (task_id, signer_name, courier_id, pay_channel, actual_collected_cent, signed_at)
             VALUES ($1, '签收人乙', $2, 'cash', 3800, $3)
             RETURNING id",
        )
        .bind(task_id)
        .bind(courier_id)
        .bind(signed_at)
        .fetch_one(&self.pool)
        .await
        .expect("种签收记录");
        sqlx::query(
            "INSERT INTO sign_items (sign_id, order_item_id, qty_received)
             VALUES ($1, $2, $3)",
        )
        .bind(sign_id)
        .bind(order_item_id)
        .bind(qty_received)
        .execute(&self.pool)
        .await
        .expect("种签收明细");
    }
}

async fn fixture(tag: &str) -> Fixture {
    let url = database_url();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M14 配送仓', false)
         RETURNING id",
    )
    .bind(format!("M14WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M14分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M14 配送测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M14PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M14SKU{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 4800) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");

    let customer_phone = unique_mobile("136");
    let customer_token = format!("m3-14-{tag}-customer");
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_14_customer_{tag}"))
            .bind(&customer_phone)
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M3KH14{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M14 配送客户{tag}"))
    .bind(&customer_phone)
    .fetch_one(&pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(customer_user_id)
    .bind(session_token_hash(&customer_token))
    .bind(customer_identity_id)
    .execute(&pool)
    .await
    .expect("种客户会话");

    let courier1 = add_courier(&pool, tag, 1, "active", "active").await;
    let courier2 = add_courier(&pool, tag, 2, "active", "active").await;
    let disabled_courier = add_courier(&pool, tag, 3, "disabled", "active").await;
    let archive_disabled_courier = add_courier(&pool, tag, 4, "active", "disabled").await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_user_id,
        customer_phone,
        customer_token,
        sku_id,
        unit_id,
        courier1,
        courier2,
        disabled_courier_id: disabled_courier.courier_id,
        disabled_courier,
        archive_disabled_courier,
    }
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!("DELETE FROM outbox_events WHERE dedupe_key LIKE '%{tag}%'"),
        format!("DELETE FROM notifications WHERE dedupe_key LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sign_records WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM cash_collections WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM return_inbound_items WHERE inbound_id IN
               (SELECT id FROM return_inbounds WHERE order_id IN
                  (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM return_inbounds WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_coupons WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_fee_settlement_items WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!("DELETE FROM delivery_fee_settlements WHERE settlement_no LIKE 'JZ{tag}%'"),
        format!(
            "DELETE FROM invoice_applications WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM coupon_instances WHERE coupon_id IN
               (SELECT id FROM coupons WHERE name LIKE 'M14券%{tag}%')"
        ),
        format!("DELETE FROM coupons WHERE name LIKE 'M14券%{tag}%'"),
        format!(
            "DELETE FROM transfer_requests WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM carts WHERE owner_user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name LIKE 'M14%{tag}%')"
        ),
        format!("DELETE FROM recovery_products WHERE name LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM staff_credentials WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name LIKE 'M14%{tag}%'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M14PG-{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M14SKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M14SKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M14PT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M14分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M14WH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// 配送员任务详情 + 转单接收方待办 + 可转单对象（排除自己与停用身份）。
#[tokio::test]
#[ignore]
async fn courier_detail_transfer_and_incoming() {
    let tag = format!("14a{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order("a", "pending_delivery", "cod", 0).await;
    let (task_no, _) = fx
        .seed_task(
            order.order_id,
            "a",
            "pending_delivery",
            fx.courier1.courier_id,
            None,
            0,
        )
        .await;
    let detail_uri = format!("/api/v1/delivery-tasks/{task_no}");

    // 非责任人 403 且不返回任务摘要；客户 403；不存在 404。
    let (status, body) = get(&fx.router, &detail_uri, &fx.courier2.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "FORBIDDEN");
    assert!(body.get("task_no").is_none(), "403 不得返回任务摘要");
    let (status, _) = get(&fx.router, &detail_uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(
        &fx.router,
        "/api/v1/delivery-tasks/PS2026NOTEXIST",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 责任人可见：订单行、交接历史空、可转单对象、无预估配送费。
    let (status, body) = get(&fx.router, &detail_uri, &fx.courier1.token).await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{body}");
    assert_eq!(body["task_no"], task_no.as_str());
    assert_eq!(body["order_no"], order.order_no.as_str());
    assert_eq!(body["status"], "pending_delivery");
    assert!(
        body.get("estimated_delivery_fee_cent").is_none(),
        "配送员任务详情不得下发预估配送费"
    );
    let items = body["items"].as_array().expect("items 数组");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["order_item_id"], order.order_item_id);
    assert_eq!(items[0]["product_name"], "M14 配送测试品");
    assert_eq!(items[0]["qty"], 10);
    assert!(items[0].get("unit_price_cent").is_none(), "订单行不含单价");
    assert!(
        body["transfers"]
            .as_array()
            .expect("transfers 数组")
            .is_empty()
    );
    let actions = body["allowed_actions"].as_array().expect("allowed_actions");
    assert!(actions.iter().any(|item| item.as_str() == Some("start")));
    assert!(actions.iter().any(|item| item.as_str() == Some("transfer")));
    let candidates = body["transfer_candidates"].as_array().expect("候选");
    assert!(
        candidates
            .iter()
            .any(|item| item["courier_id"] == fx.courier2.courier_id),
        "在用配送员应在候选里"
    );
    assert!(
        !candidates
            .iter()
            .any(|item| item["courier_id"] == fx.courier1.courier_id),
        "候选不得包含自己"
    );
    assert!(
        !candidates
            .iter()
            .any(|item| item["courier_id"] == fx.disabled_courier_id),
        "绑定身份停用的配送员不得出现在候选里"
    );

    // 配送员申请转单 → 接收方待确认列表可见。
    let (status, created) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.courier1.token,
        &format!("tr-{tag}"),
        json!({"to_courier_id": fx.courier2.courier_id, "reason": "临时有事"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "转单申请失败：{created}");
    let request_id = created["request_id"].as_i64().expect("request_id");

    let (status, body) = get(&fx.router, &detail_uri, &fx.courier1.token).await;
    assert_eq!(status, StatusCode::OK);
    let transfers = body["transfers"].as_array().expect("transfers");
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0]["request_id"], request_id);
    assert_eq!(transfers[0]["status"], "pending");
    assert_eq!(transfers[0]["reason"], "临时有事");

    let (status, incoming) = get(
        &fx.router,
        "/api/v1/couriers/me/transfer-requests",
        &fx.courier2.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待确认转单失败：{incoming}");
    let rows = incoming.as_array().expect("数组");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["request_id"], request_id);
    assert_eq!(rows[0]["task_no"], task_no.as_str());
    assert_eq!(rows[0]["from_courier_name"], fx.courier1.name.as_str());
    let (status, own) = get(
        &fx.router,
        "/api/v1/couriers/me/transfer-requests",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(own.as_array().expect("数组").is_empty(), "申请方不是接收方");

    // 接收方接受 → 责任人换人，原责任人立即 403，申请从待确认列表消失。
    let (status, accepted) = post_with_key(
        &fx.router,
        &format!("/api/v1/transfer-requests/{request_id}/accept"),
        &fx.courier2.token,
        &format!("accept-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "接受转单失败：{accepted}");
    assert_eq!(accepted["courier_id"], fx.courier2.courier_id);

    let (status, incoming) = get(
        &fx.router,
        "/api/v1/couriers/me/transfer-requests",
        &fx.courier2.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(incoming.as_array().expect("数组").is_empty());

    let (status, _) = get(&fx.router, &detail_uri, &fx.courier1.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = get(&fx.router, &detail_uri, &fx.courier2.token).await;
    assert_eq!(status, StatusCode::OK, "新责任人查看详情失败：{body}");
    assert_eq!(body["transfers"][0]["status"], "accepted");

    // 停用身份旧会话：明确 403 IDENTITY_DISABLED（不返回任务摘要）。
    let (status, body) = get(&fx.router, &detail_uri, &fx.disabled_courier.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    assert!(body.get("task_no").is_none());
}

/// 我的配送费：店铺时区自然月、已结恒 0、非法月份 422、非配送员 403。
#[tokio::test]
#[ignore]
async fn courier_delivery_fees_month_and_timezone() {
    let tag = format!("14b{}", run_suffix());
    let fx = fixture(&tag).await;

    // 2026-12-10 10:00 北京时间 → 计入 2026-12。
    let dec_order = fx.seed_order("b1", "completed", "cod", 0).await;
    let dec_signed = utc("2026-12-10T02:00:00Z");
    let (dec_task, dec_task_id) = fx
        .seed_task(
            dec_order.order_id,
            "b1",
            "completed",
            fx.courier1.courier_id,
            Some(dec_signed),
            3_000,
        )
        .await;
    fx.seed_sign(
        dec_task_id,
        dec_order.order_item_id,
        10,
        dec_signed,
        fx.courier1.courier_id,
    )
    .await;

    // UTC 2026-12-31 16:30 = 北京 2027-01-01 00:30 → 计入 2027-01，不计入 2026-12。
    let jan_order = fx.seed_order("b2", "completed", "cod", 0).await;
    let jan_signed = utc("2026-12-31T16:30:00Z");
    let (jan_task, _) = fx
        .seed_task(
            jan_order.order_id,
            "b2",
            "completed",
            fx.courier1.courier_id,
            Some(jan_signed),
            1_500,
        )
        .await;

    // 其他配送员的单不计入本人。
    let other_order = fx.seed_order("b3", "completed", "cod", 0).await;
    fx.seed_task(
        other_order.order_id,
        "b3",
        "completed",
        fx.courier2.courier_id,
        Some(utc("2026-12-15T02:00:00Z")),
        9_999,
    )
    .await;
    // 未签收任务不计入。
    let open_order = fx.seed_order("b4", "delivering", "cod", 0).await;
    fx.seed_task(
        open_order.order_id,
        "b4",
        "delivering",
        fx.courier1.courier_id,
        None,
        0,
    )
    .await;

    let (status, body) = get(
        &fx.router,
        "/api/v1/couriers/me/delivery-fees?month=2026-12",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费查询失败：{body}");
    assert_eq!(body["month"], "2026-12");
    assert_eq!(body["total_cent"], 3_000);
    assert_eq!(body["settled_cent"], 0, "M3 只计提不结算");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["task_no"], dec_task.as_str());
    assert_eq!(items[0]["order_no"], dec_order.order_no.as_str());
    assert_eq!(items[0]["courier_fee_cent"], 3_000);
    assert!(items[0]["signed_at"].is_string());

    let (status, body) = get(
        &fx.router,
        "/api/v1/couriers/me/delivery-fees?month=2027-01",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total_cent"], 1_500, "跨月按店铺时区归属");
    assert_eq!(body["items"][0]["task_no"], jan_task.as_str());

    let (status, body) = get(
        &fx.router,
        "/api/v1/couriers/me/delivery-fees?month=2026-11",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total_cent"], 0);
    assert!(body["items"].as_array().expect("items").is_empty());

    for uri in [
        "/api/v1/couriers/me/delivery-fees?month=2026-13",
        "/api/v1/couriers/me/delivery-fees?month=2026-1",
        "/api/v1/couriers/me/delivery-fees",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.courier1.token).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{uri} 应 422：{body}"
        );
        assert_eq!(body["code"], "VALIDATION_FAILED");
        assert_eq!(body["details"][0]["field"], "month");
    }

    let (status, _) = get(
        &fx.router,
        "/api/v1/couriers/me/delivery-fees?month=2026-12",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = get(
        &fx.router,
        "/api/v1/couriers/me/delivery-fees?month=2026-12",
        &fx.disabled_courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "IDENTITY_DISABLED");
}

/// DoD 后端链路：进厅 → 抢单 → 领货（开始配送）→ 签收（含回收/代收）→ 查看配送费。
#[tokio::test]
#[ignore]
async fn mini_courier_pool_grab_start_sign_fees_flow() {
    let tag = format!("14d{}", run_suffix());
    let fx = fixture(&tag).await;
    let recovery_id: i64 = sqlx::query_scalar(
        "INSERT INTO recovery_products (name, unit_name, unit_price_cent, status)
         VALUES ($1, '个', 1000, 'on') RETURNING id",
    )
    .bind(format!("M14周转箱{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种回收商品");
    let order = fx.seed_order("d1", "pending_grab", "cod", 0).await;
    let task_no = fx.seed_pool_task(order.order_id, "d1").await;

    // 小程序登录：仅绑定 courier 身份的手机号激活配送员身份。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": fx.courier1.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员登录失败：{body}");
    let token = body["token"].as_str().expect("token").to_owned();

    // 进厅：C17 不脱敏（公司/收货人/电话/详细地址），不含预估配送费。
    let (status, pool) = get(&fx.router, "/api/v1/delivery-tasks?scope=pool", &token).await;
    assert_eq!(status, StatusCode::OK, "进厅失败：{pool}");
    let row = pool["items"]
        .as_array()
        .expect("items 数组")
        .iter()
        .find(|item| item["task_no"] == task_no.as_str())
        .expect("大厅应包含待抢任务");
    assert_eq!(row["customer_company"], format!("M14 配送客户{tag}"));
    assert_eq!(row["receiver"], "丁老板");
    assert_eq!(row["receiver_phone"], "13900004444");
    assert_eq!(row["receiver_address"], "上海市浦东新区 M14 路 14 号");
    assert!(row.get("estimated_delivery_fee_cent").is_none());
    assert_eq!(row["courier_fee_cent"], 3_000);

    // 抢单。
    let (status, grabbed) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/grab"),
        &token,
        &format!("grab-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "抢单失败：{grabbed}");
    assert_eq!(grabbed["courier_id"], fx.courier1.courier_id);

    // 任务详情。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{detail}");
    assert_eq!(detail["status"], "pending_delivery");
    assert!(
        detail["allowed_actions"]
            .as_array()
            .expect("actions")
            .iter()
            .any(|item| item.as_str() == Some("start"))
    );

    // 领货（开始配送）。
    let (status, started) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &token,
        &format!("start-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");
    assert_eq!(started["status"], "delivering");

    // 签收试算：与正式签收同一算法（3 元/箱 × 10 箱 = 30 元）。
    let (status, preview) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign-preview"),
        &token,
        &format!("preview-{tag}"),
        json!({"items": [{"order_item_id": order.order_item_id, "qty_received": 10}]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview}");
    assert_eq!(preview["receivable_cent"], 48_000);
    assert_eq!(preview["courier_fee_cent"], 3_000);
    assert!(
        preview["recovery_candidates"]
            .as_array()
            .expect("候选")
            .iter()
            .any(|item| item["recovery_product_id"] == recovery_id)
    );

    // 签收（回收 20 个 = 20000 分，代收 28000 分）。
    let (status, signed) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &token,
        &format!("sign-{tag}"),
        json!({
            "signer_name": "丁老板",
            "items": [{"order_item_id": order.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": recovery_id, "qty": 20}],
            "actual_collected_cent": 28_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{signed}");
    assert_eq!(signed["courier_fee_cent"], 3_000);
    assert_eq!(signed["recovery_cent"], 20_000);
    assert_eq!(signed["actual_collected_cent"], 28_000);

    // 查看配送费：当月汇总包含本单计提。
    let month = ShopTimeZone::default_cn()
        .business_date(Utc::now())
        .format("%Y-%m")
        .to_string();
    let (status, fees) = get(
        &fx.router,
        &format!("/api/v1/couriers/me/delivery-fees?month={month}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费查询失败：{fees}");
    assert_eq!(fees["total_cent"], 3_000);
    assert!(
        fees["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["task_no"] == task_no.as_str() && item["courier_fee_cent"] == 3_000)
    );
}

/// B3：混合身份（courier + customer）拒绝登录且不静默降级；档案停用的配送员拒绝登录。
#[tokio::test]
#[ignore]
async fn mixed_identity_and_disabled_archive_login_guards() {
    let tag = format!("14e{}", run_suffix());
    let fx = fixture(&tag).await;
    let phone = unique_mobile("135");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_14_mixed_{tag}"))
            .bind(&phone)
            .fetch_one(&fx.pool)
            .await
            .expect("种混合身份用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS14{tag}MIXC"))
    .fetch_one(&fx.pool)
    .await
    .expect("种混合 courier 身份");
    let _customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3KH14{tag}MIX"))
    .fetch_one(&fx.pool)
    .await
    .expect("种混合 customer 身份");
    sqlx::query("INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3)")
        .bind(courier_identity_id)
        .bind(format!("混合身份配送员{tag}"))
        .bind(&phone)
        .execute(&fx.pool)
        .await
        .expect("种混合身份配送员档案");

    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "混合身份登录应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "phone");
    assert!(
        body["details"][0]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("已关联其他身份"),
        "错误需明确说明手机号已关联其他身份：{body}"
    );
    assert!(body.get("token").is_none(), "不得签发任何会话");
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读会话数");
    assert_eq!(sessions, 0, "混合身份不得落会话");
    let customer_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identities WHERE user_id = $1 AND kind = 'customer'",
    )
    .bind(user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读客户身份数");
    assert_eq!(customer_count, 1, "不得重复补建或静默降级客户身份");

    // 配送员档案停用（绑定身份仍启用）：登录 403 IDENTITY_DISABLED；
    // 旧会话进厅同样 403 IDENTITY_DISABLED（与 `current_courier` 可用性口径一致）。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": fx.archive_disabled_courier.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "档案停用登录应 403：{body}");
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    let (status, body) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=pool",
        &fx.archive_disabled_courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "IDENTITY_DISABLED");
}

/// 客户订单详情履约段（配送员/实收差异/售后截止日）与小程序登录激活配送员身份。
#[tokio::test]
#[ignore]
async fn customer_order_detail_and_mini_login_courier_identity() {
    let tag = format!("14c{}", run_suffix());
    let fx = fixture(&tag).await;

    // 已完成订单：签收 8/10，配送员为 courier1。
    let signed_at = utc("2026-12-18T04:00:00Z");
    let order = fx.seed_order("c1", "completed", "cod", 0).await;
    let (task_no, task_id) = fx
        .seed_task(
            order.order_id,
            "c1",
            "completed",
            fx.courier1.courier_id,
            Some(signed_at),
            2_400,
        )
        .await;
    fx.seed_sign(
        task_id,
        order.order_item_id,
        8,
        signed_at,
        fx.courier1.courier_id,
    )
    .await;

    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order.order_no),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "订单详情失败：{body}");
    assert_eq!(body["delivery"]["task_no"], task_no.as_str());
    assert_eq!(body["delivery"]["task_status"], "completed");
    assert_eq!(body["delivery"]["courier_name"], fx.courier1.name.as_str());
    assert_eq!(
        body["delivery"]["courier_phone"],
        fx.courier1.phone.as_str()
    );
    assert!(body["delivery"]["signed_at"].is_string());
    assert_eq!(body["items"][0]["qty_received"], 8, "客户侧实收差异标记");
    assert!(body["documents"].is_object());
    let after_sale_days: i32 =
        sqlx::query_scalar("SELECT after_sale_days FROM shop_settings WHERE id = 1")
            .fetch_one(&fx.pool)
            .await
            .expect("读售后天数");
    let expected_deadline = signed_at + ChronoDuration::days(i64::from(after_sale_days));
    assert_eq!(
        body["after_sale_deadline_at"],
        json!(expected_deadline),
        "售后截止日 = signed_at + after_sale_days"
    );

    // 未出库订单：delivery 为 null、未签收 qty_received 为 null。
    let open = fx.seed_order("c2", "pending_outbound", "cod", 0).await;
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", open.order_no),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "未出库订单详情失败：{body}");
    assert!(body["delivery"].is_null());
    assert!(body["after_sale_deadline_at"].is_null());
    assert!(body["items"][0]["qty_received"].is_null());

    // 小程序登录：仅绑定 courier 身份的手机号激活 courier 身份。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": fx.courier1.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员小程序登录失败：{body}");
    let courier_token = body["token"].as_str().expect("token").to_owned();
    let (status, me) = get(&fx.router, "/api/v1/auth/me", &courier_token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["identity_kind"], "courier");
    assert_eq!(me["identity_id"], fx.courier1.identity_id);

    // 客户手机号仍激活客户身份。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": fx.customer_phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户小程序登录失败：{body}");
    let customer_token = body["token"].as_str().expect("token").to_owned();
    let (status, me) = get(&fx.router, "/api/v1/auth/me", &customer_token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["identity_kind"], "customer");

    // 停用配送员身份登录：403 IDENTITY_DISABLED。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": fx.disabled_courier.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "IDENTITY_DISABLED");
}

async fn get_anon(router: &Router, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .body(Body::empty())
        .expect("构造匿名请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

#[allow(clippy::too_many_arguments)]
async fn seed_coupon(
    pool: &PgPool,
    tag: &str,
    label: &str,
    face_cent: i64,
    total_qty: i32,
    remaining_qty: i32,
    issued_qty: i32,
    status: &str,
    valid_to: DateTime<Utc>,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'threshold', $2, 50000, $3, $4, $5, 1,
                 $6::timestamptz - interval '14 days', $6, $7)
         RETURNING id",
    )
    .bind(format!("M14券{tag}{label}"))
    .bind(face_cent)
    .bind(total_qty)
    .bind(remaining_qty)
    .bind(issued_qty)
    .bind(valid_to)
    .bind(status)
    .fetch_one(pool)
    .await
    .expect("种优惠券")
}

async fn seed_salesperson(
    pool: &PgPool,
    tag: &str,
    label: &str,
    warehouse_id: i64,
    permissions: &[&str],
) -> (i64, i64, String) {
    let phone = unique_mobile("135");
    let token = format!("m3-14-{tag}-{label}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_14_sales_{tag}_{label}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种业务员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'salesperson', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M14SP{tag}{label}"))
    .fetch_one(pool)
    .await
    .expect("种业务员身份");
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, warehouse_ids, all_warehouses, salesperson_scope, customer_scope,
            months_limit, permissions, can_view_cost)
         VALUES ($1, $2, false, 'self', 'own', NULL, $3, false)
         RETURNING id",
    )
    .bind(format!("M14PG-{tag}-{label}"))
    .bind(vec![warehouse_id])
    .bind(
        permissions
            .iter()
            .map(|permission| (*permission).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种业务员权限组");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, '$argon2id$placeholder', $3)",
    )
    .bind(identity_id)
    .bind(format!("m14_{tag}_{label}"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种业务员凭据");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种业务员会话");
    (user_id, identity_id, token)
}

/// B-01 可领券列表 + B-13 购物车缩略图 + B-12 公开店铺信息。
#[tokio::test]
#[ignore]
async fn mp_b3_coupons_cart_cover_and_public_shop_info() {
    let tag = format!("mb3a{}", run_suffix());
    let fx = fixture(&tag).await;

    // B-01：A 已达限领 / B 已领完 / C 可领 / D 暂停 / E 已过期（D/E 不应出现）。
    let future = Utc::now() + ChronoDuration::days(7);
    let past = Utc::now() - ChronoDuration::days(1);
    let coupon_a = seed_coupon(&fx.pool, &tag, "a", 2000, 10, 5, 5, "active", future).await;
    let coupon_b = seed_coupon(&fx.pool, &tag, "b", 1000, 2, 0, 2, "active", future).await;
    let coupon_c = seed_coupon(&fx.pool, &tag, "c", 500, 4, 4, 0, "active", future).await;
    let coupon_d = seed_coupon(&fx.pool, &tag, "d", 3000, 4, 4, 0, "paused", future).await;
    let coupon_e = seed_coupon(&fx.pool, &tag, "e", 4000, 4, 4, 0, "active", past).await;
    sqlx::query(
        "INSERT INTO coupon_instances
           (coupon_id, customer_id, status, source, claimed_at, expires_at)
         VALUES ($1, $2, 'available', 'self', now(), $3)",
    )
    .bind(coupon_a)
    .bind(fx.customer_id)
    .bind(future)
    .execute(&fx.pool)
    .await
    .expect("种客户已领券实例");

    let (status, body) = get(&fx.router, "/api/v1/coupons", &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "可领券列表失败：{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 3, "只返回进行中且未过期的活动券：{body}");
    let find = |id: i64| {
        items
            .iter()
            .find(|item| item["coupon_id"] == id)
            .unwrap_or_else(|| panic!("缺少券 {id}: {body}"))
    };
    let a = find(coupon_a);
    assert_eq!(a["claimed_count"], 1);
    assert_eq!(a["can_claim"], false);
    assert_eq!(a["unavailable_reason"], "已达每人限领");
    let b = find(coupon_b);
    assert_eq!(b["remaining_qty"], 0);
    assert_eq!(b["can_claim"], false);
    assert_eq!(b["unavailable_reason"], "已领完");
    let c = find(coupon_c);
    assert_eq!(c["claimed_count"], 0);
    assert_eq!(c["can_claim"], true);
    assert!(c["unavailable_reason"].is_null());
    assert!(!items.iter().any(|item| item["coupon_id"] == coupon_d));
    assert!(!items.iter().any(|item| item["coupon_id"] == coupon_e));
    // 非客户身份 403；错误方法 4xx 不 500。
    let (status, _) = get(&fx.router, "/api/v1/coupons", &fx.courier1.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/coupons")
        .header("authorization", format!("Bearer {}", fx.customer_token))
        .body(Body::empty())
        .expect("构造 POST");
    let (status, _, _) = send(&fx.router, request).await;
    assert!(status.is_client_error() && status != StatusCode::NOT_FOUND);

    // B-13：购物车行返回封面键；无图返回 null。
    sqlx::query("UPDATE products SET image_keys = $1 WHERE id = (SELECT product_id FROM skus WHERE id = $2)")
        .bind(vec![format!("b3/{tag}/cover.png")])
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("设置商品封面");
    let (status, cart) = post_with_key(
        &fx.router,
        "/api/v1/cart/items",
        &fx.customer_token,
        &format!("cart-{tag}"),
        json!({"sku_unit_id": fx.unit_id, "qty": 2}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "加购失败：{cart}");
    assert_eq!(cart["items"][0]["cover_key"], format!("b3/{tag}/cover.png"));
    sqlx::query("UPDATE products SET image_keys = '{}' WHERE id = (SELECT product_id FROM skus WHERE id = $1)")
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("清空商品封面");
    let (status, cart) = get(&fx.router, "/api/v1/cart", &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "读购物车失败：{cart}");
    assert!(cart["items"][0]["cover_key"].is_null());
    // 非法加购数量 422，不 500。
    let (status, bad) = post_with_key(
        &fx.router,
        "/api/v1/cart/items",
        &fx.customer_token,
        &format!("cart-bad-{tag}"),
        json!({"sku_unit_id": fx.unit_id, "qty": 0}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(bad["code"], "VALIDATION_FAILED");

    // B-12：公开店铺信息匿名可读，字段与 shop_settings 一致，不含敏感字段。
    let (shop_name, service_phone, service_note, min_order_cent, cod_enabled): (
        String,
        String,
        String,
        i64,
        bool,
    ) = sqlx::query_as(
        "SELECT shop_name, service_phone, service_note, min_order_cent, cod_enabled
           FROM shop_settings WHERE id = 1",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读店铺设置");
    let (status, info) = get_anon(&fx.router, "/api/v1/shop-info").await;
    assert_eq!(status, StatusCode::OK, "公开店铺信息失败：{info}");
    assert_eq!(info["shop_name"], shop_name);
    assert_eq!(info["service_phone"], service_phone);
    assert_eq!(info["service_note"], service_note);
    assert_eq!(info["min_order_cent"], min_order_cent);
    assert_eq!(info["cod_enabled"], cod_enabled);
    for secret in [
        "wechat_mch_id",
        "notify_url",
        "wechatpay_api_v3_key",
        "app_secret",
    ] {
        assert!(
            info.get(secret).is_none(),
            "公开店铺信息不得包含 {secret}: {info}"
        );
    }
}

/// B-04 订单列表商品行 + B-05 发票摘要/按订单筛选 + B-16 配送任务详情。
#[tokio::test]
#[ignore]
async fn mp_b3_order_items_invoice_and_courier_task_detail() {
    let tag = format!("mb3b{}", run_suffix());
    let fx = fixture(&tag).await;
    let order1 = fx.seed_order("b1", "completed", "cod", 48000).await;
    let order2 = fx.seed_order("b2", "completed", "cod", 48000).await;

    // B-04：订单列表带商品行，且与订单详情行集一致（口径断言）。
    let (status, list) = get(
        &fx.router,
        "/api/v1/orders?page=1&page_size=20",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "订单列表失败：{list}");
    let row = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["order_no"] == order1.order_no.as_str())
        .expect("列表包含订单");
    let row_items = row["items"].as_array().expect("OrderSummary.items");
    assert_eq!(row_items.len(), 1);
    assert_eq!(row_items[0]["product_name"], "M14 配送测试品");
    assert_eq!(row_items[0]["spec_text"], "500ml×12");
    assert_eq!(row_items[0]["unit_name"], "箱");
    assert_eq!(row_items[0]["qty"], 10);
    assert_eq!(row_items[0]["unit_price_cent"], 4800);
    assert_eq!(row_items[0]["line_amount_cent"], 48000);
    assert_eq!(row["item_kind_count"], 1);
    assert_eq!(row["total_qty"], 10);
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order1.order_no),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "订单详情失败：{detail}");
    let detail_items = detail["items"].as_array().expect("detail.items");
    assert_eq!(
        detail_items.len(),
        row_items.len(),
        "列表与详情商品行集一致"
    );
    for (summary, detail_line) in row_items.iter().zip(detail_items.iter()) {
        assert_eq!(summary["order_item_id"], detail_line["order_item_id"]);
        assert_eq!(summary["product_name"], detail_line["product_name"]);
        assert_eq!(summary["qty"], detail_line["qty"]);
        assert_eq!(summary["unit_price_cent"], detail_line["unit_price_cent"]);
        assert_eq!(summary["line_amount_cent"], detail_line["line_amount_cent"]);
    }

    // B-05：订单详情无申请时为 null；两张申请按订单筛选互不串。
    assert!(detail["invoice"].is_null());
    for (order, label) in [(&order1, "fp1"), (&order2, "fp2")] {
        sqlx::query(
            "INSERT INTO invoice_applications
               (application_no, customer_id, order_id, title_type, title_name, tax_no,
                amount_requested_cent, status, created_by)
             VALUES ($1, $2, $3, 'company', '测试抬头', '91310000MA1K123456', 48000, 'submitted', $4)",
        )
        .bind(format!("FP{tag}{label}"))
        .bind(fx.customer_id)
        .bind(order.order_id)
        .bind(fx.customer_user_id)
        .execute(&fx.pool)
        .await
        .expect("种发票申请");
    }
    let (status, filtered) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/invoice-applications?order_no={}",
            order1.order_no
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的发票筛选失败：{filtered}");
    let apps = filtered["items"].as_array().expect("items");
    assert_eq!(apps.len(), 1, "按订单筛选只返回该订单申请：{filtered}");
    assert_eq!(apps[0]["order_no"], order1.order_no.as_str());
    let (status, all) = get(
        &fx.router,
        "/api/v1/customers/me/invoice-applications?page_size=50",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert!(all["items"].as_array().expect("items").len() >= 2);
    let (status, bad) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/invoice-applications?order_no={}",
            "X".repeat(65)
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(bad["details"][0]["field"], "order_no");
    // 订单详情带发票申请摘要。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order1.order_no),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["invoice"]["application_no"], format!("FP{tag}fp1"));
    assert_eq!(detail["invoice"]["status"], "submitted");
    assert_eq!(detail["invoice"]["title_name"], "测试抬头");
    assert_eq!(detail["invoice"]["amount_requested_cent"], 48000);
    assert!(detail["invoice"]["invoice_no"].is_null());
    // 非客户 403。
    let (status, _) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/invoice-applications?order_no={}",
            order1.order_no
        ),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // B-16：配送任务详情逐行费用 + 商家支付配送费 + 状态变更历史。
    sqlx::query("UPDATE products SET image_keys = $1 WHERE id = (SELECT product_id FROM skus WHERE id = $2)")
        .bind(vec![format!("b3/{tag}/task.png")])
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("设置商品图");
    let order3 = fx.seed_order("b3", "delivering", "cod", 0).await;
    let (task_no, task_id) = fx
        .seed_task(
            order3.order_id,
            "b3",
            "delivering",
            fx.courier1.courier_id,
            None,
            3000,
        )
        .await;
    sqlx::query(
        "INSERT INTO order_status_logs (order_id, from_status, to_status, event, operator_id)
         VALUES ($1, 'pending_delivery', 'delivering', 'delivery_started', $2)",
    )
    .bind(order3.order_id)
    .bind(fx.customer_user_id)
    .execute(&fx.pool)
    .await
    .expect("种状态流水");
    let (status, task_detail) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{task_detail}");
    let item = &task_detail["items"][0];
    assert_eq!(item["product_name"], "M14 配送测试品");
    assert_eq!(item["qty"], 10);
    assert_eq!(item["image_key"], format!("b3/{tag}/task.png"));
    assert_eq!(item["delivery_fee_cent"], 300);
    assert_eq!(item["line_delivery_fee_cent"], 3000);
    assert_eq!(task_detail["courier_fee_cent"], 3000, "商家支付配送费");
    assert!(
        task_detail.get("estimated_delivery_fee_cent").is_none(),
        "不得下发成本可见性字段"
    );
    let history = task_detail["history"].as_array().expect("history");
    assert!(
        history
            .iter()
            .any(|entry| entry["event"] == "delivery_started" && entry["result"] == "delivering"),
        "状态变更历史包含开始配送：{task_detail}"
    );
    let _ = task_id;
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        &fx.courier2.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// B-06 配送员代收待上交 + B-07 池内脱敏详情 + B-08 配送费待签收/结算/店铺名。
#[tokio::test]
#[ignore]
async fn mp_b3_courier_pool_cash_and_fees() {
    let tag = format!("mb3c{}", run_suffix());
    let fx = fixture(&tag).await;

    // B-07：待抢单任务脱敏详情。
    let pool_order = fx.seed_order("pool", "pending_grab", "cod", 0).await;
    let pool_task = fx.seed_pool_task(pool_order.order_id, "pool").await;
    let (status, pool) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{pool_task}/pool-detail"),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "池内详情失败：{pool}");
    assert_eq!(pool["status"], "pending_grab");
    assert!(pool["customer_company"].is_null(), "领取前隐藏门店：{pool}");
    assert!(pool["receiver"].is_null(), "领取前隐藏联系人：{pool}");
    assert!(pool["receiver_phone"].is_null());
    assert!(pool["receiver_address"].is_null());
    assert_eq!(pool["warehouse_name"], "M14 配送仓");
    assert_eq!(pool["courier_fee_cent"], 3000);
    assert_eq!(pool["receivable_cent"], 48000);
    assert_eq!(pool["items"][0]["delivery_fee_cent"], 300);
    assert_eq!(pool["items"][0]["line_delivery_fee_cent"], 3000);
    assert!(pool.get("estimated_delivery_fee_cent").is_none());
    // 非待抢单 409、不存在 404、客户 403、空白任务号 422。
    let non_pool_order = fx.seed_order("np", "pending_delivery", "cod", 0).await;
    let (non_pool_task, _) = fx
        .seed_task(
            non_pool_order.order_id,
            "np",
            "pending_delivery",
            fx.courier2.courier_id,
            None,
            0,
        )
        .await;
    let (status, conflict) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{non_pool_task}/pool-detail"),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "pending_delivery");
    let (status, _) = get(
        &fx.router,
        "/api/v1/delivery-tasks/NOPE-POOL/pool-detail",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{pool_task}/pool-detail"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, blank) = get(
        &fx.router,
        "/api/v1/delivery-tasks/%20/pool-detail",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{blank}");

    // B-08 + B-06：本月已签收（已结算/待结算）+ 待签收预估 + 代收。
    let now = Utc::now();
    let month = ShopTimeZone::default_cn()
        .business_date(now)
        .format("%Y-%m")
        .to_string();
    let settled_order = fx.seed_order("fs", "completed", "cod", 0).await;
    let (settled_task, settled_task_id) = fx
        .seed_task(
            settled_order.order_id,
            "fs",
            "completed",
            fx.courier1.courier_id,
            Some(now),
            2000,
        )
        .await;
    let unsettled_order = fx.seed_order("fu", "completed", "cod", 0).await;
    let (unsettled_task, unsettled_task_id) = fx
        .seed_task(
            unsettled_order.order_id,
            "fu",
            "completed",
            fx.courier1.courier_id,
            Some(now),
            1500,
        )
        .await;
    let settle_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_fee_settlements
           (settlement_no, courier_id, period_start, period_end, status,
            accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent,
            confirmed_by, confirmed_at)
         VALUES ($1, $2, CURRENT_DATE - 30, CURRENT_DATE, 'confirmed', 2000, 0, 0, 0, 2000, $3, now())
         RETURNING id",
    )
    .bind(format!("JZ{tag}1"))
    .bind(fx.courier1.courier_id)
    .bind(fx.customer_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种配送费结算单");
    sqlx::query(
        "INSERT INTO delivery_fee_settlement_items
           (settlement_id, task_id, kind, amount_cent, qty_received_base)
         VALUES ($1, $2, 'accrual', 2000, 120)",
    )
    .bind(settle_id)
    .bind(settled_task_id)
    .execute(&fx.pool)
    .await
    .expect("种配送费结算明细");
    let pending_order = fx.seed_order("fp", "pending_delivery", "cod", 0).await;
    let (pending_task, _) = fx
        .seed_task(
            pending_order.order_id,
            "fp",
            "pending_delivery",
            fx.courier1.courier_id,
            None,
            800,
        )
        .await;
    let delivering_order = fx.seed_order("fd", "delivering", "cod", 0).await;
    let (_delivering_task, _) = fx
        .seed_task(
            delivering_order.order_id,
            "fd",
            "delivering",
            fx.courier1.courier_id,
            None,
            700,
        )
        .await;
    // 其他配送员任务不得混入。
    let other_order = fx.seed_order("fo", "completed", "cod", 0).await;
    let (_other_task, other_task_id) = fx
        .seed_task(
            other_order.order_id,
            "fo",
            "completed",
            fx.courier2.courier_id,
            Some(now),
            9999,
        )
        .await;

    let (status, fees) = get(
        &fx.router,
        &format!("/api/v1/couriers/me/delivery-fees?month={month}"),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费查询失败：{fees}");
    assert_eq!(fees["total_cent"], 3500);
    assert_eq!(fees["settled_cent"], 2000);
    assert_eq!(fees["pending_settle_cent"], 1500);
    assert_eq!(fees["pending_sign_cent"], 1500);
    assert_eq!(fees["pending_sign_count"], 2);
    let fee_items = fees["items"].as_array().expect("items");
    assert_eq!(fee_items.len(), 2);
    let sum_fee: i64 = fee_items
        .iter()
        .map(|item| item["courier_fee_cent"].as_i64().unwrap_or(0))
        .sum();
    let sum_settled: i64 = fee_items
        .iter()
        .filter(|item| item["settled"] == true)
        .map(|item| item["courier_fee_cent"].as_i64().unwrap_or(0))
        .sum();
    assert_eq!(sum_fee, fees["total_cent"], "逐单行集与合计口径一致");
    assert_eq!(sum_settled, fees["settled_cent"]);
    let settled_row = fee_items
        .iter()
        .find(|item| item["task_no"] == settled_task.as_str())
        .expect("已结算行");
    assert_eq!(settled_row["settled"], true);
    assert_eq!(
        settled_row["customer_company"],
        format!("M14 配送客户{tag}")
    );
    assert_eq!(settled_row["warehouse_name"], "M14 配送仓");
    let unsettled_row = fee_items
        .iter()
        .find(|item| item["task_no"] == unsettled_task.as_str())
        .expect("待结算行");
    assert_eq!(unsettled_row["settled"], false);
    let pending_items = fees["pending_items"].as_array().expect("pending_items");
    assert_eq!(pending_items.len(), 2);
    let sum_pending: i64 = pending_items
        .iter()
        .map(|item| item["courier_fee_cent"].as_i64().unwrap_or(0))
        .sum();
    assert_eq!(sum_pending, fees["pending_sign_cent"]);
    assert!(pending_items.iter().any(
        |item| item["task_no"] == pending_task.as_str() && item["status"] == "pending_delivery"
    ));
    assert!(
        !fee_items
            .iter()
            .any(|item| item["courier_fee_cent"] == 9999)
    );
    // 非配送员 403；档案停用 403 IDENTITY_DISABLED。
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/couriers/me/delivery-fees?month={month}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, disabled) = get(
        &fx.router,
        &format!("/api/v1/couriers/me/delivery-fees?month={month}"),
        &fx.archive_disabled_courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(disabled["code"], "IDENTITY_DISABLED");

    // B-06：本人代收行合计，不混入他人；非配送员 403；停用档案 403 IDENTITY_DISABLED。
    sqlx::query(
        "INSERT INTO cash_collections (task_id, receivable_cent, confirmed_cent, status)
         VALUES ($1, 3800, 1000, 'partial'), ($2, 2000, 0, 'pending'), ($3, 5555, 0, 'pending')",
    )
    .bind(settled_task_id)
    .bind(unsettled_task_id)
    .bind(other_task_id)
    .execute(&fx.pool)
    .await
    .expect("种代收行");
    let (status, cash) = get(
        &fx.router,
        "/api/v1/couriers/me/cash-collections",
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "代收待上交失败：{cash}");
    assert_eq!(cash["outstanding_cent"], 4800);
    let cash_items = cash["items"].as_array().expect("items");
    assert_eq!(cash_items.len(), 2, "只返回本人代收行：{cash}");
    assert!(
        cash_items
            .iter()
            .any(|item| item["task_no"] == settled_task.as_str()
                && item["outstanding_cent"] == 2800
                && item["status"] == "partial")
    );
    assert!(
        cash_items
            .iter()
            .any(|item| item["task_no"] == unsettled_task.as_str()
                && item["outstanding_cent"] == 2000)
    );
    assert!(
        !cash_items
            .iter()
            .any(|item| item["outstanding_cent"] == 5555)
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/couriers/me/cash-collections",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, disabled) = get(
        &fx.router,
        "/api/v1/couriers/me/cash-collections",
        &fx.archive_disabled_courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(disabled["code"], "IDENTITY_DISABLED");
}

/// B-15：GET /orders 按客户筛选（业务员/员工范围校验 + 403/access.denied + 非法输入）。
#[tokio::test]
#[ignore]
async fn mp_b3_orders_customer_filter_scope_and_denied_audit() {
    let tag = format!("mb3d{}", run_suffix());
    let fx = fixture(&tag).await;
    let (_sp1_user, sp1_identity, sp1_token) =
        seed_salesperson(&fx.pool, &tag, "sp1", fx.warehouse_id, &["order.view"]).await;
    let (_sp2_user, _sp2_identity, sp2_token) =
        seed_salesperson(&fx.pool, &tag, "sp2", fx.warehouse_id, &["order.view"]).await;
    let (_noperm_user, _noperm_identity, noperm_token) =
        seed_salesperson(&fx.pool, &tag, "noperm", fx.warehouse_id, &[]).await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(sp1_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("归属客户给 sp1");
    let order1 = fx.seed_order("cf1", "completed", "cod", 0).await;
    let order2 = fx.seed_order("cf2", "pending_payment", "online", 0).await;
    let source_total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orders WHERE customer_id = $1")
            .bind(fx.customer_id)
            .fetch_one(&fx.pool)
            .await
            .expect("统计来源订单行数");

    // 正常：归属业务员按客户筛选，分页总数与来源列表行集一致。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/orders?customer_id={}&page=1&page_size=20",
            fx.customer_id
        ),
        &sp1_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员按客户筛选失败：{body}");
    assert_eq!(body["page"]["total"], source_total);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len() as i64, source_total);
    assert!(
        items
            .iter()
            .any(|item| item["order_no"] == order1.order_no.as_str())
    );
    assert!(
        items
            .iter()
            .any(|item| item["order_no"] == order2.order_no.as_str())
    );
    for item in items {
        assert_eq!(item["customer_id"], fx.customer_id);
        assert_eq!(item["items"][0]["qty"], 10);
        let line_sum: i64 = item["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|line| line["line_amount_cent"].as_i64().unwrap_or(0))
            .sum();
        assert_eq!(line_sum, item["goods_amount_cent"]);
    }

    // 越范围：其他业务员（own 范围）查归属 sp1 的客户 → 403。
    let (status, denied) = get(
        &fx.router,
        &format!("/api/v1/orders?customer_id={}", fx.customer_id),
        &sp2_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["code"], "FORBIDDEN");

    // 无 order.view 授权：403 并写 access.denied。
    let before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied'
            AND after_data->>'permission' = 'order.view'
            AND actor_identity LIKE $1",
    )
    .bind(format!("%{tag}%"))
    .fetch_one(&fx.pool)
    .await
    .expect("统计拒绝审计");
    let (status, denied) = get(
        &fx.router,
        &format!("/api/v1/orders?customer_id={}", fx.customer_id),
        &noperm_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied'
            AND after_data->>'permission' = 'order.view'
            AND actor_identity LIKE $1",
    )
    .bind(format!("%{tag}%"))
    .fetch_one(&fx.pool)
    .await
    .expect("统计拒绝审计");
    assert_eq!(after, before + 1, "缺少 order.view 应写一条 access.denied");

    // 客户身份：只可传本人；传他人 403；非法 customer_id 422。
    let (status, own) = get(
        &fx.router,
        &format!("/api/v1/orders?customer_id={}", fx.customer_id),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户按本人筛选失败：{own}");
    assert_eq!(own["page"]["total"], source_total);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/orders?customer_id={}", fx.customer_id + 1),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, bad) = get(&fx.router, "/api/v1/orders?customer_id=0", &sp1_token).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(bad["code"], "VALIDATION_FAILED");
    assert_eq!(bad["details"][0]["field"], "customer_id");
}
