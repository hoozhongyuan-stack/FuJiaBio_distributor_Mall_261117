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
    // 小程序登录按手机号（纯数字）校验；tag 含用例字母前缀，这里只取数字段。
    let digits: String = tag.chars().filter(char::is_ascii_digit).collect();
    let phone = format!("137{digits}{index}");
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

    let digits: String = tag.chars().filter(char::is_ascii_digit).collect();
    let customer_phone = format!("136{digits}");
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
            "DELETE FROM quotes WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M14 配送客户{tag}')"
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
        format!("DELETE FROM customers WHERE company_name = 'M14 配送客户{tag}'"),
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
    let digits: String = tag.chars().filter(char::is_ascii_digit).collect();
    let phone = format!("135{digits}9");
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
