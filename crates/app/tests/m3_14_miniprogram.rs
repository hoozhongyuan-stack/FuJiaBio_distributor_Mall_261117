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
//!   reject 三终态 × 当事人鉴权顺序矩阵（N3，由 m3_05_delivery 迁入）；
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
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{nanos}{}", SEQ.fetch_add(1, Ordering::Relaxed))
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

async fn get_acting(
    router: &Router,
    uri: &str,
    token: &str,
    acting_customer_id: i64,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("X-Acting-Customer-Id", acting_customer_id.to_string())
        .body(Body::empty())
        .expect("构造代客请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post_acting_with_key(
    router: &Router,
    uri: &str,
    token: &str,
    acting_customer_id: i64,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("idempotency-key", key)
        .header("X-Acting-Customer-Id", acting_customer_id.to_string())
        .body(Body::from(body.to_string()))
        .expect("构造代客请求");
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
                receiver, receiver_phone, receiver_address, remark)
             VALUES ($1, $2, $3, $4, 'self', $5, $6, $7, 48000, 48000, $8,
                     '丁老板', '13900004444', '上海市浦东新区 M14 路 14 号', 'M14 配送备注')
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

    /// 种一个带权限组的员工会话（仅本文件异常列表测试用）。
    async fn add_staff(&self, suffix: &str, permissions: &[&str]) -> String {
        let group_id: i64 = sqlx::query_scalar(
            "INSERT INTO permission_groups
               (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
                months_limit, permissions, can_view_cost)
             VALUES ($1, true, '{}', 'all', 'all', NULL, $2, false)
             RETURNING id",
        )
        .bind(format!("M14PG-{}-staff-{suffix}", self.tag))
        .bind(
            permissions
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>(),
        )
        .fetch_one(&self.pool)
        .await
        .expect("种员工权限组");
        let user_id: i64 =
            sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
                .bind(format!("m3_14_staff_{}_{suffix}", self.tag))
                .fetch_one(&self.pool)
                .await
                .expect("种员工用户");
        let identity_id: i64 = sqlx::query_scalar(
            "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
        )
        .bind(user_id)
        .bind(format!("M14ST{}{suffix}", self.tag))
        .fetch_one(&self.pool)
        .await
        .expect("种员工身份");
        sqlx::query(
            "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
             VALUES ($1, $2, 'not-used', $3)",
        )
        .bind(identity_id)
        .bind(format!("m3_14_{}_{suffix}", self.tag))
        .bind(group_id)
        .execute(&self.pool)
        .await
        .expect("种员工凭据");
        let token = format!("m3-14-{}-staff-{suffix}", self.tag);
        sqlx::query(
            "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                                   auth_version, expires_at)
             VALUES ($1, $2, 'pc', $3, 1, now() + interval '1 day')",
        )
        .bind(user_id)
        .bind(session_token_hash(&token))
        .bind(identity_id)
        .execute(&self.pool)
        .await
        .expect("种员工会话");
        token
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
        "INSERT INTO customers (identity_id, company_name, store_short_name, phone, status, approved_at)
         VALUES ($1, $2, $3, $4, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M14 配送客户{tag}"))
    .bind(format!("M14门店{tag}"))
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
    assert_eq!(body["store_short_name"], format!("M14门店{tag}"));
    assert_eq!(body["remark"], "M14 配送备注");
    assert_eq!(body["receiver_phone"], "13900004444");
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
    // 0031：转单申请凭证图片字段——缺省/无凭证时 proof_file_id 必须显式为 null（契约 TransferRequest）。
    assert_eq!(
        transfers[0].get("proof_file_id"),
        Some(&serde_json::Value::Null),
        "未上传凭证时 transfers[].proof_file_id 必须为 null"
    );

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
    // 盲接字段集：任务号/客户简称/地址/件数/金额；隐藏电话（不入投影、不出现手机号）。
    assert_eq!(rows[0]["customer_company"], format!("M14 配送客户{tag}"));
    assert_eq!(rows[0]["store_short_name"], format!("M14门店{tag}"));
    assert_eq!(rows[0]["receiver_address"], "上海市浦东新区 M14 路 14 号");
    assert_eq!(rows[0]["box_count"], 10);
    assert_eq!(rows[0]["receivable_cent"], 48000);
    assert!(
        rows[0].get("receiver_phone").is_none(),
        "待确认转单不得返回手机号字段"
    );
    assert!(
        !incoming.to_string().contains("13900004444"),
        "待确认转单响应不得泄露客户手机号：{incoming}"
    );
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

/// 转单接收方盲接字段闭集 + 隐藏电话 + reject 鉴权顺序（非当事人先 403、当事人非 pending 409）。
#[tokio::test]
#[ignore]
async fn incoming_transfer_blind_fields_and_reject_auth_order() {
    let tag = format!("14z{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order("z", "pending_delivery", "cod", 0).await;
    let (task_no, _) = fx
        .seed_task(
            order.order_id,
            "z",
            "pending_delivery",
            fx.courier1.courier_id,
            None,
            0,
        )
        .await;
    let courier3 = add_courier(&fx.pool, &tag, 5, "active", "active").await;

    let (status, created) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.courier1.token,
        &format!("blind-{tag}"),
        json!({"to_courier_id": fx.courier2.courier_id, "reason": "盲接校验"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "转单申请失败：{created}");
    let request_id = created["request_id"].as_i64().expect("request_id");

    let (status, incoming) = get(
        &fx.router,
        "/api/v1/couriers/me/transfer-requests",
        &fx.courier2.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待确认转单失败：{incoming}");
    let rows = incoming.as_array().expect("数组");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    let expected_keys: std::collections::BTreeSet<&str> = [
        "request_id",
        "task_no",
        "from_courier_id",
        "from_courier_name",
        "reason",
        "status",
        "created_at",
        "customer_company",
        "store_short_name",
        "receiver_address",
        "box_count",
        "receivable_cent",
    ]
    .into_iter()
    .collect();
    let keys = row
        .as_object()
        .expect("待确认转单对象")
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(keys, expected_keys, "盲接精确字段集：{incoming}");
    assert_eq!(row["task_no"], task_no.as_str());
    assert_eq!(row["customer_company"], format!("M14 配送客户{tag}"));
    assert_eq!(row["store_short_name"], format!("M14门店{tag}"));
    assert_eq!(row["receiver_address"], "上海市浦东新区 M14 路 14 号");
    assert_eq!(row["box_count"], 10);
    assert_eq!(row["receivable_cent"], 48000);
    let raw = incoming.to_string();
    assert!(
        !raw.contains("13900004444") && !raw.contains("receiver_phone") && !raw.contains("phone"),
        "盲接响应不得含手机号字段/号码：{raw}"
    );

    // reject 鉴权顺序：非当事人 403（非 pending 下也是 403）；当事人非 pending 409。
    let reject_uri = format!("/api/v1/transfer-requests/{request_id}/reject");
    let (status, forbidden) = post_with_key(
        &fx.router,
        &reject_uri,
        &courier3.token,
        &format!("reject-other-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非当事人应 403：{forbidden}");
    assert_eq!(forbidden["code"], "FORBIDDEN");
    assert!(forbidden.get("current_status").is_none());
    assert!(forbidden.get("task_no").is_none());

    let (status, rejected) = post_with_key(
        &fx.router,
        &reject_uri,
        &fx.courier2.token,
        &format!("reject-party-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "接收方拒绝应 200：{rejected}");

    let (status, forbidden) = post_with_key(
        &fx.router,
        &reject_uri,
        &courier3.token,
        &format!("reject-other-after-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "终态下非当事人仍 403：{forbidden}"
    );
    assert_eq!(forbidden["code"], "FORBIDDEN");
    assert!(forbidden.get("current_status").is_none());

    let (status, conflict) = post_with_key(
        &fx.router,
        &reject_uri,
        &fx.courier2.token,
        &format!("reject-party-after-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "当事人非 pending 应 409：{conflict}"
    );
    assert_eq!(conflict["code"], "STATE_CONFLICT");
}

/// N3：拒绝/撤回转单鉴权顺序三终态 × 当事人矩阵
/// （非当事人 403 且不泄露状态；接收方/申请人在 accepted/rejected/withdrawn 均 409）。
/// 由 `m3_05_delivery` 迁入本套件：本套件缺库即 panic 且 CI 真库必跑。
#[tokio::test]
#[ignore]
async fn reject_checks_actor_before_transfer_state_three_terminal_states() {
    let tag = format!("14r{}", run_suffix());
    let fx = fixture(&tag).await;
    let courier3 = add_courier(&fx.pool, &tag, 6, "active", "active").await;
    let applicant = &fx.courier1;
    let receiver = &fx.courier2;

    for (state, suffix) in [("accepted", "a"), ("rejected", "b"), ("withdrawn", "c")] {
        let order = fx.seed_order(suffix, "pending_delivery", "cod", 0).await;
        let (task_no, _) = fx
            .seed_task(
                order.order_id,
                suffix,
                "pending_delivery",
                applicant.courier_id,
                None,
                0,
            )
            .await;
        let (status, created) = post_with_key(
            &fx.router,
            &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
            &applicant.token,
            &format!("m14-{tag}-apply-{state}"),
            json!({"to_courier_id": receiver.courier_id, "reason": format!("三终态-{state}")}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "发起转单失败：{created}");
        let request_id = created["request_id"].as_i64().expect("request_id");

        match state {
            "accepted" => {
                let (status, body) = post_with_key(
                    &fx.router,
                    &format!("/api/v1/transfer-requests/{request_id}/accept"),
                    &receiver.token,
                    &format!("m14-{tag}-accept-{state}"),
                    json!({}),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "接受失败：{body}");
            }
            "rejected" => {
                let (status, body) = post_with_key(
                    &fx.router,
                    &format!("/api/v1/transfer-requests/{request_id}/reject"),
                    &receiver.token,
                    &format!("m14-{tag}-reject-{state}"),
                    json!({}),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "接收方拒绝失败：{body}");
            }
            "withdrawn" => {
                let (status, body) = post_with_key(
                    &fx.router,
                    &format!("/api/v1/transfer-requests/{request_id}/reject"),
                    &applicant.token,
                    &format!("m14-{tag}-withdraw-{state}"),
                    json!({}),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "申请人撤回失败：{body}");
            }
            _ => unreachable!(),
        }

        // 非当事人（第三人）在三种终态下均 403，不泄露状态字段。
        let (status, forbidden) = post_with_key(
            &fx.router,
            &format!("/api/v1/transfer-requests/{request_id}/reject"),
            &courier3.token,
            &format!("m14-{tag}-other-{state}"),
            json!({}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{state} 状态下非当事方应 403：{forbidden}"
        );
        assert_eq!(forbidden["code"], "FORBIDDEN");
        assert!(forbidden.get("current_status").is_none(), "{forbidden}");
        assert!(forbidden.get("allowed_actions").is_none(), "{forbidden}");
        assert!(forbidden.get("status").is_none(), "{forbidden}");

        // 接收方 / 申请人在终态仍按状态冲突返回 409，顶层带 current_status。
        for (role, courier) in [("receiver", receiver), ("applicant", applicant)] {
            let (status, conflict) = post_with_key(
                &fx.router,
                &format!("/api/v1/transfer-requests/{request_id}/reject"),
                &courier.token,
                &format!("m14-{tag}-{role}-{state}"),
                json!({}),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::CONFLICT,
                "{state} 状态下 {role} 应 409：{conflict}"
            );
            assert_eq!(conflict["code"], "STATE_CONFLICT");
            assert_eq!(conflict["current_status"], "pending_delivery");
        }
    }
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

    // 进厅（N1）：大厅列表隐藏客户手机号（receiver_phone=null），公司/收货人/详细地址可见。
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
    assert!(
        row["receiver_phone"].is_null(),
        "大厅列表必须隐藏手机号：{pool}"
    );
    assert!(
        !pool.to_string().contains("13900004444"),
        "大厅列表响应不得含客户手机号：{pool}"
    );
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
    assert_eq!(
        detail["receiver_phone"], "13900004444",
        "抢单后本人任务详情可见手机号"
    );
    assert!(
        detail["allowed_actions"]
            .as_array()
            .expect("actions")
            .iter()
            .any(|item| item.as_str() == Some("start"))
    );
    // 抢单后本人任务列表（scope=mine）可见手机号。
    let (status, mine) = get(&fx.router, "/api/v1/delivery-tasks?scope=mine", &token).await;
    assert_eq!(status, StatusCode::OK, "我的配送失败：{mine}");
    let mine_row = mine["items"]
        .as_array()
        .expect("items 数组")
        .iter()
        .find(|item| item["task_no"] == task_no.as_str())
        .expect("我的配送应包含已抢任务");
    assert_eq!(
        mine_row["receiver_phone"], "13900004444",
        "领取后 mine 列表可见手机号"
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

fn json_has_integer(value: &Value, target: i64) -> bool {
    match value {
        Value::Number(number) => {
            number.as_i64() == Some(target) || number.as_u64() == Some(target as u64)
        }
        Value::Array(items) => items.iter().any(|item| json_has_integer(item, target)),
        Value::Object(map) => map.values().any(|item| json_has_integer(item, target)),
        _ => false,
    }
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
    let fixture_ids = [coupon_a, coupon_b, coupon_c];
    assert_eq!(
        items
            .iter()
            .filter(|item| fixture_ids.contains(&item["coupon_id"].as_i64().unwrap_or(-1)))
            .count(),
        3,
        "本次夹具 3 张活动券都应返回：{body}"
    );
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
        "miniprogram_app_id",
        "app_id",
        "mch_id",
        "callback_url",
        "service_phone_masked",
    ] {
        assert!(
            info.get(secret).is_none(),
            "公开店铺信息不得包含 {secret}: {info}"
        );
    }
    // 真实 HTTP 响应按契约 schema 校验（精确闭集 + 类型 + additionalProperties）。
    let contract: serde_yaml::Value =
        serde_yaml::from_str(include_str!("../../../contracts/openapi.yaml"))
            .expect("解析契约 YAML");
    let schema = &contract["components"]["schemas"]["PublicShopInfo"];
    assert_eq!(
        schema["additionalProperties"],
        serde_yaml::Value::Bool(false),
        "PublicShopInfo 必须声明 additionalProperties: false"
    );
    let schema_props = schema["properties"]
        .as_mapping()
        .expect("PublicShopInfo.properties");
    let schema_required = schema["required"]
        .as_sequence()
        .expect("PublicShopInfo.required")
        .iter()
        .map(|value| value.as_str().expect("required 字符串"))
        .collect::<std::collections::BTreeSet<_>>();
    let expected_keys: std::collections::BTreeSet<&str> = [
        "shop_name",
        "service_phone",
        "service_note",
        "logo_key",
        "address",
        "business_hours",
        "notice",
        "min_order_cent",
        "cod_enabled",
        "online_pay_enabled",
    ]
    .into_iter()
    .collect();
    let prop_keys = schema_props
        .keys()
        .map(|key| key.as_str().expect("属性名"))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(prop_keys, expected_keys, "契约字段集合必须精确闭集");
    assert_eq!(schema_required, expected_keys, "契约 required 必须精确闭集");
    let actual_keys = info
        .as_object()
        .expect("响应对象")
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        actual_keys, expected_keys,
        "真实响应键集合必须与契约 PublicShopInfo 精确相等：{info}"
    );
    for (key, prop) in schema_props {
        let key = key.as_str().expect("属性名");
        let expected_type = prop["type"].as_str().expect("字段类型");
        let value = &info[key];
        match expected_type {
            "string" => assert!(value.is_string(), "{key} 应为 string：{info}"),
            "integer" => assert!(
                value.is_i64() || value.is_u64(),
                "{key} 应为 integer：{info}"
            ),
            "boolean" => assert!(value.is_boolean(), "{key} 应为 boolean：{info}"),
            other => panic!("未支持的 schema 类型 {other}"),
        }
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
    for (order, label, status_value) in [
        (&order1, "fp1", "submitted"),
        (&order2, "fp2", "accepted"),
        (&order2, "fp3", "issued"),
    ] {
        sqlx::query(
            "INSERT INTO invoice_applications
               (application_no, customer_id, order_id, title_type, title_name, tax_no,
                amount_requested_cent, status, created_by, reviewed_by, reviewed_at)
             VALUES ($1, $2, $3, 'company', '测试抬头', '91310000MA1K123456', 48000, $4, $5,
                     CASE WHEN $4 = 'accepted' THEN $5 END,
                     CASE WHEN $4 = 'accepted' THEN now() END)",
        )
        .bind(format!("FP{tag}{label}"))
        .bind(fx.customer_id)
        .bind(order.order_id)
        .bind(status_value)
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
    // B-05/P1：status 过滤真实下推，非法值 422。
    let (status, by_status) = get(
        &fx.router,
        "/api/v1/customers/me/invoice-applications?status=submitted&page_size=50",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{by_status}");
    let submitted = by_status["items"].as_array().expect("items");
    assert_eq!(submitted.len(), 1, "submitted 仅夹具 1 条：{by_status}");
    assert_eq!(by_status["page"]["total"], 1);
    assert!(
        submitted.iter().all(|item| item["status"] == "submitted"),
        "status 过滤必须只返回 submitted：{by_status}"
    );
    assert!(
        submitted
            .iter()
            .all(|item| item["order_no"] != order2.order_no.as_str()),
        "order2 申请已 accepted/issued，不应出现在 submitted：{by_status}"
    );
    for (status_filter, expected_order) in [("accepted", &order2), ("issued", &order2)] {
        let (status, filtered_status) = get(
            &fx.router,
            &format!(
                "/api/v1/customers/me/invoice-applications?status={status_filter}&page_size=50"
            ),
            &fx.customer_token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{filtered_status}");
        let rows = filtered_status["items"].as_array().expect("items");
        assert_eq!(rows.len(), 1, "{status_filter} 过滤行数：{filtered_status}");
        assert_eq!(rows[0]["status"], status_filter);
        assert_eq!(rows[0]["order_no"], expected_order.order_no.as_str());
        assert_eq!(
            filtered_status["page"]["total"], 1,
            "过滤态分页 total 必须与过滤后行集一致：{filtered_status}"
        );
    }
    let (status, none) = get(
        &fx.router,
        "/api/v1/customers/me/invoice-applications?status=rejected&page_size=50",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{none}");
    assert_eq!(none["items"].as_array().expect("items").len(), 0);
    assert_eq!(none["page"]["total"], 0, "过滤态空集 totals 为 0：{none}");
    let (status, bad_status) = get(
        &fx.router,
        "/api/v1/customers/me/invoice-applications?status=bogus",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad_status}");
    assert_eq!(bad_status["details"][0]["field"], "status");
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

    // P2-1：非客户本人路径有 order.view 无 invoice.manage 时不返回发票摘要；补 invoice.manage 后可见。
    let (_inv_user, inv_identity, inv_token) =
        seed_salesperson(&fx.pool, &tag, "invperm", fx.warehouse_id, &["order.view"]).await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(inv_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("归属客户给发票权限测试身份");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(inv_identity)
        .bind(order1.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属发票权限测试身份（salesperson_scope=self）");
    let (status, staff_detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order1.order_no),
        &inv_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "无发票权限订单详情应可读：{staff_detail}"
    );
    assert!(
        staff_detail["invoice"].is_null(),
        "有 order.view 无 invoice.manage 不得返回发票摘要：{staff_detail}"
    );
    sqlx::query("UPDATE permission_groups SET permissions = ARRAY['order.view','invoice.manage'] WHERE name = $1")
        .bind(format!("M14PG-{tag}-invperm"))
        .execute(&fx.pool)
        .await
        .expect("补 invoice.manage");
    let (status, staff_detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order1.order_no),
        &inv_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{staff_detail}");
    assert_eq!(
        staff_detail["invoice"]["application_no"],
        format!("FP{tag}fp1"),
        "具备 invoice.manage 后可读发票摘要：{staff_detail}"
    );
    assert!(staff_detail["invoice"]["invoice_no"].is_null());

    // B-16：配送任务详情逐行费用 + 商家支付配送费 + 状态变更历史。
    sqlx::query("UPDATE products SET image_keys = $1 WHERE id = (SELECT product_id FROM skus WHERE id = $2)")
        .bind(vec![format!("b3/{tag}/task.png")])
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("设置商品图");
    let order3 = fx.seed_order("b3", "delivering", "cod", 0).await;
    // 多行不同费率：estimated_delivery_fee_cent = 300×10 + 700×4 = 5800（不得被配送员响应还原）。
    let unit2_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '瓶', 1, 400) RETURNING id",
    )
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种第二销售单位");
    sqlx::query(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent)
         VALUES ($1, $2, $3, 'M14 第二品', '500ml', '瓶', 1, 4, 4,
                 400, 'base', 1600, 1600, 700)",
    )
    .bind(order3.order_id)
    .bind(fx.sku_id)
    .bind(unit2_id)
    .execute(&fx.pool)
    .await
    .expect("种第二订单行");
    let (task_no, _task_id) = fx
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
        "UPDATE delivery_tasks SET courier_fee_cent = 4321, delivery_fee_cent = 7777 WHERE task_no = $1",
    )
    .bind(&task_no)
    .execute(&fx.pool)
    .await
    .expect("设置任务收益与成本列");
    sqlx::query(
        "INSERT INTO order_status_logs (order_id, from_status, to_status, event, operator_id)
         VALUES ($1, 'pending_delivery', 'delivering', 'delivery_started', $2),
                ($1, NULL, 'pending_print', 'submitted', $2),
                ($1, NULL, 'pending_grab', 'grab_published', $2)",
    )
    .bind(order3.order_id)
    .bind(fx.customer_user_id)
    .execute(&fx.pool)
    .await
    .expect("种状态流水");
    // operator 应按审计真实身份取，即使同一用户有多个身份也不得按 user_id 任取第一条。
    let multi_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_14_multi_{tag}"))
        .fetch_one(&fx.pool)
        .await
        .expect("种多身份用户");
    sqlx::query(
        "INSERT INTO identities (user_id, kind, code)
         VALUES ($1, 'customer', $2), ($1, 'courier', $3)",
    )
    .bind(multi_user)
    .bind(format!("M14MULTI-A{tag}"))
    .bind(format!("M14MULTI-B{tag}"))
    .execute(&fx.pool)
    .await
    .expect("种多身份");
    let req_id = format!("req-{tag}-signed");
    // 干扰审计：同 request_id 但 result=failed / actor_user_id 不匹配，必须被过滤掉。
    sqlx::query(
        "INSERT INTO audit_logs
           (actor_user_id, actor_identity, action, object_type, object_id, result, request_id)
         VALUES ($1, $2, 'delivery.task.signed', 'delivery_task', 1, 'failed', $4),
                ($3, $5, 'delivery.task.signed', 'delivery_task', 1, 'ok', $4),
                ($1, $6, 'delivery.task.signed', 'delivery_task', 1, 'ok', $4)",
    )
    .bind(multi_user)
    .bind(format!("courier:FAILED{tag}"))
    .bind(fx.customer_user_id)
    .bind(&req_id)
    .bind(format!("customer:WRONG{tag}"))
    .bind(format!("courier:EXPECTED{tag}"))
    .execute(&fx.pool)
    .await
    .expect("种签收审计与干扰审计");
    sqlx::query(
        "INSERT INTO order_status_logs (order_id, from_status, to_status, event, operator_id, request_id)
         VALUES ($1, 'delivering', 'completed', 'signed', $2, $3)",
    )
    .bind(order3.order_id)
    .bind(multi_user)
    .bind(&req_id)
    .execute(&fx.pool)
    .await
    .expect("种签收流水");
    let (status, task_detail) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{task_detail}");
    let detail_items = task_detail["items"].as_array().expect("items");
    assert_eq!(detail_items.len(), 2, "应返回两条不同费率的订单行");
    let expected_item_keys: std::collections::BTreeSet<&str> = [
        "order_item_id",
        "product_name",
        "spec_text",
        "unit_name",
        "qty",
        "image_key",
    ]
    .into_iter()
    .collect();
    for line in detail_items {
        let actual_keys = line
            .as_object()
            .expect("订单行对象")
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            actual_keys, expected_item_keys,
            "配送员任务详情 items[] 仅展示字段，不得含费用/成本：{task_detail}"
        );
    }
    assert_eq!(detail_items[0]["product_name"], "M14 配送测试品");
    assert_eq!(detail_items[0]["qty"], 10);
    assert_eq!(detail_items[0]["image_key"], format!("b3/{tag}/task.png"));
    assert_eq!(
        task_detail["courier_fee_cent"], 4321,
        "商家支付配送费仅任务级收益快照"
    );
    let task_raw = task_detail.to_string();
    assert!(
        !task_raw.contains("estimated_delivery_fee_cent")
            && !task_raw.contains("delivery_fee_cent")
            && !task_raw.contains("line_delivery_fee_cent")
            && !json_has_integer(&task_detail, 5800)
            && !json_has_integer(&task_detail, 7777),
        "配送员响应不得以任何字段/组合还原成本与预估配送费：{task_raw}"
    );
    let history = task_detail["history"].as_array().expect("history");
    assert!(
        history
            .iter()
            .any(|entry| entry["event"] == "delivery_started" && entry["result"] == "delivering"),
        "状态变更历史包含开始配送：{task_detail}"
    );
    assert!(
        history.iter().all(|entry| entry["event"] != "submitted"),
        "配送记录只回配送相关事件：{task_detail}"
    );
    let signed_entry = history
        .iter()
        .find(|entry| entry["event"] == "signed")
        .expect("历史包含签收");
    assert_eq!(
        signed_entry["operator"],
        format!("EXPECTED{tag}"),
        "operator 应取审计真实身份而非 user_id 任取：{task_detail}"
    );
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

    // B-07 + C17 裁决：待抢单任务只读复用任务详情字段并隐藏客户手机号
    // （多行不同费率 + 库里异常夹带 courier_id/abnormal_reason 也不得泄露）。
    let pool_order = fx.seed_order("pool", "pending_grab", "cod", 0).await;
    let pool_unit2: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '瓶', 1, 400) RETURNING id",
    )
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种池内第二单位");
    sqlx::query(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent)
         VALUES ($1, $2, $3, 'M14 池内第二品', '500ml', '瓶', 1, 4, 4,
                 400, 'base', 1600, 1600, 700)",
    )
    .bind(pool_order.order_id)
    .bind(fx.sku_id)
    .bind(pool_unit2)
    .execute(&fx.pool)
    .await
    .expect("种池内第二订单行");
    let pool_task = fx.seed_pool_task(pool_order.order_id, "pool").await;
    // 模拟历史订正/导入：pending_grab 携带原配送员与异常原因（DB 约束允许）。
    sqlx::query(
        "UPDATE delivery_tasks SET courier_id = $1, abnormal_reason = '历史订正夹带' WHERE task_no = $2",
    )
    .bind(fx.courier2.courier_id)
    .bind(&pool_task)
    .execute(&fx.pool)
    .await
    .expect("设置池内夹带字段");
    let (status, pool) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{pool_task}/pool-detail"),
        &fx.courier1.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "池内详情失败：{pool}");
    let expected_pool_keys: std::collections::BTreeSet<&str> = [
        "task_no",
        "order_no",
        "status",
        "warehouse_name",
        "customer_company",
        "store_short_name",
        "receiver",
        "receiver_phone",
        "receiver_address",
        "delivery_area",
        "expected_slot",
        "box_count",
        "estimated_weight_kg",
        "receivable_cent",
        "courier_fee_cent",
        "remark",
        "allowed_actions",
        "items",
    ]
    .into_iter()
    .collect();
    let pool_keys = pool
        .as_object()
        .expect("池内响应对象")
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        pool_keys, expected_pool_keys,
        "池内详情必须为显式白名单精确键集合（不含 courier_*/abnormal_reason/费用）：{pool}"
    );
    assert_eq!(pool["status"], "pending_grab");
    assert_eq!(pool["customer_company"], format!("M14 配送客户{tag}"));
    assert_eq!(pool["store_short_name"], format!("M14门店{tag}"));
    assert_eq!(pool["receiver"], "丁老板");
    assert!(
        pool["receiver_phone"].is_null(),
        "领取前必须隐藏客户手机号：{pool}"
    );
    assert_eq!(pool["receiver_address"], "上海市浦东新区 M14 路 14 号");
    assert_eq!(pool["remark"], "M14 配送备注");
    assert_eq!(pool["warehouse_name"], "M14 配送仓");
    assert_eq!(pool["courier_fee_cent"], 3000);
    assert_eq!(pool["receivable_cent"], 48000);
    let pool_items = pool["items"].as_array().expect("items");
    assert_eq!(pool_items.len(), 2);
    let expected_item_keys: std::collections::BTreeSet<&str> = [
        "order_item_id",
        "product_name",
        "spec_text",
        "unit_name",
        "qty",
        "image_key",
    ]
    .into_iter()
    .collect();
    for item in pool_items {
        let keys = item
            .as_object()
            .expect("池内明细对象")
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(keys, expected_item_keys, "池内明细仅展示字段：{pool}");
    }
    let pool_raw = pool.to_string();
    assert!(
        !pool_raw.contains("13900004444"),
        "池内详情不得泄露客户手机号：{pool_raw}"
    );
    assert!(
        !pool_raw.contains(&fx.courier2.name)
            && !pool_raw.contains("delivery_fee_cent")
            && !pool_raw.contains("estimated_delivery_fee_cent")
            && !json_has_integer(&pool, 5800)
            && !pool_raw.contains("cost")
            && !pool_raw.contains("margin"),
        "池内详情不得泄露配送员字段/成本或可还原预估配送费：{pool_raw}"
    );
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
    let (_sp2_user, sp2_identity, sp2_token) =
        seed_salesperson(&fx.pool, &tag, "sp2", fx.warehouse_id, &["order.view"]).await;
    let (_noperm_user, _noperm_identity, noperm_token) =
        seed_salesperson(&fx.pool, &tag, "noperm", fx.warehouse_id, &[]).await;
    // 复现安全 PoC：customer_scope=all + salesperson_scope=self（不得借此跨业务员读订单）。
    for label in ["sp1", "sp2"] {
        sqlx::query("UPDATE permission_groups SET customer_scope = 'all' WHERE name = $1")
            .bind(format!("M14PG-{tag}-{label}"))
            .execute(&fx.pool)
            .await
            .expect("设置 customer_scope=all");
    }
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(sp1_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("归属客户给 sp1");
    let order1 = fx.seed_order("cf1", "completed", "cod", 0).await;
    let order2 = fx.seed_order("cf2", "pending_payment", "online", 0).await;
    // 客户划转后历史订单快照仍归属 sp2：salesperson_scope=self 时 sp1 也不得看到。
    let order3 = fx.seed_order("cf3", "completed", "cod", 0).await;
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(sp1_identity)
        .bind(order1.order_id)
        .execute(&fx.pool)
        .await
        .expect("设置 order1 快照归属");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(sp1_identity)
        .bind(order2.order_id)
        .execute(&fx.pool)
        .await
        .expect("设置 order2 快照归属");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(sp2_identity)
        .bind(order3.order_id)
        .execute(&fx.pool)
        .await
        .expect("设置 order3 历史快照归属");
    let source_total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orders o
           JOIN customers c ON c.id = o.customer_id
          WHERE o.customer_id = $1
            AND c.salesperson_id = $2
            AND o.salesperson_id = $2",
    )
    .bind(fx.customer_id)
    .bind(sp1_identity)
    .fetch_one(&fx.pool)
    .await
    .expect("统计范围来源订单行数");
    let unscoped_total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orders WHERE customer_id = $1")
            .bind(fx.customer_id)
            .fetch_one(&fx.pool)
            .await
            .expect("统计客户全部订单数");
    assert_eq!(source_total, 2);
    assert_eq!(unscoped_total, 3);

    // 正常：归属业务员按客户筛选，分页总数与范围来源行集一致（不含划转历史快照订单）。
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
    assert!(
        !items
            .iter()
            .any(|item| item["order_no"] == order3.order_no.as_str()),
        "客户划转历史快照归属他人不得在 self 范围返回：{body}"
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

    // P1-2 PC 订单列表回归：/admin/orders 共用 scope_of，同样受 salesperson_scope 约束。
    let (status, admin_body) = get(
        &fx.router,
        "/api/v1/admin/orders?page=1&page_size=50",
        &sp1_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "PC 订单列表失败：{admin_body}");
    assert_eq!(
        admin_body["page"]["total"], source_total,
        "PC 订单列表也必须受 salesperson_scope=o.salesperson_id 约束：{admin_body}"
    );
    assert!(
        !admin_body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["order_no"] == order3.order_no.as_str()),
        "PC 订单列表不得返回历史快照归属他人的订单：{admin_body}"
    );

    // 越范围（含 PoC：customer_scope=all + salesperson_scope=self）：统一 404 并写 access.denied。
    let sp2_denied_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_identity = $1
            AND object_type = 'customers'",
    )
    .bind(format!("salesperson:M14SP{tag}sp2"))
    .fetch_one(&fx.pool)
    .await
    .expect("统计 sp2 拒绝审计");
    let (status, denied) = get(
        &fx.router,
        &format!("/api/v1/orders?customer_id={}", fx.customer_id),
        &sp2_token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{denied}");
    assert_eq!(denied["code"], "NOT_FOUND");
    let sp2_denied_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_identity = $1
            AND object_type = 'customers'",
    )
    .bind(format!("salesperson:M14SP{tag}sp2"))
    .fetch_one(&fx.pool)
    .await
    .expect("统计 sp2 拒绝审计");
    assert_eq!(sp2_denied_after, sp2_denied_before + 1);

    // 不存在客户同样 404 + access.denied（不泄露存在性）。
    let missing_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied' AND actor_identity = $1 AND object_type = 'customers'",
    )
    .bind(format!("salesperson:M14SP{tag}sp1"))
    .fetch_one(&fx.pool)
    .await
    .expect("统计 sp1 拒绝审计");
    let (status, missing) = get(
        &fx.router,
        "/api/v1/orders?customer_id=999999999",
        &sp1_token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing["code"], "NOT_FOUND");
    let missing_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied' AND actor_identity = $1 AND object_type = 'customers'",
    )
    .bind(format!("salesperson:M14SP{tag}sp1"))
    .fetch_one(&fx.pool)
    .await
    .expect("统计 sp1 拒绝审计");
    assert_eq!(missing_after, missing_before + 1);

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

    // 客户身份：只可传本人；传他人 403；不存在/非法 customer_id 统一 JSON 错误信封。
    let (status, own) = get(
        &fx.router,
        &format!("/api/v1/orders?customer_id={}", fx.customer_id),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户按本人筛选失败：{own}");
    assert_eq!(own["page"]["total"], unscoped_total);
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
    // customer_id 非法/空串/空白/+12/重复参数必须为统一 JSON 422 信封（不是 400 text/plain）。
    for raw_query in [
        "customer_id=abc",
        "customer_id=",
        "customer_id=%20",
        "customer_id=%2012",
        "customer_id=12%20",
        "customer_id=+12",
        "customer_id=%2B12",
        "customer_id=1&customer_id=2",
        "customer_id=0&page=1",
    ] {
        for token in [&sp1_token, &fx.customer_token] {
            let (status, bad) =
                get(&fx.router, &format!("/api/v1/orders?{raw_query}"), token).await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{raw_query} 应为 422：{bad}"
            );
            assert_eq!(bad["code"], "VALIDATION_FAILED", "{raw_query}: {bad}");
            assert_eq!(
                bad["details"][0]["field"], "customer_id",
                "{raw_query}: {bad}"
            );
            assert!(bad.get("request_id").is_some(), "必须为统一错误信封：{bad}");
        }
    }
}

async fn count_order_denied(pool: &PgPool, actor_identity: &str, permission: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_identity = $1
            AND after_data->>'permission' = $2",
    )
    .bind(actor_identity)
    .bind(permission)
    .fetch_one(pool)
    .await
    .expect("统计 order 拒绝审计")
}

/// 安全返工：员工代客头不得绕过 order.view / 四维范围 / 发票摘要权限 / 取消权限。
#[tokio::test]
#[ignore]
async fn mp_b3_acting_customer_header_scope_invoice_and_cancel() {
    let tag = format!("mb3f{}", run_suffix());
    let fx = fixture(&tag).await;
    let (_own_user, own_identity, own_token) = seed_salesperson(
        &fx.pool,
        &tag,
        "own",
        fx.warehouse_id,
        &["order.view", "order.edit"],
    )
    .await;
    let (_other_user, other_identity, other_token) = seed_salesperson(
        &fx.pool,
        &tag,
        "other",
        fx.warehouse_id,
        &["order.view", "order.edit"],
    )
    .await;
    let (_allself_user, _allself_identity, allself_token) = seed_salesperson(
        &fx.pool,
        &tag,
        "allself",
        fx.warehouse_id,
        &["order.view", "order.edit"],
    )
    .await;
    sqlx::query("UPDATE permission_groups SET customer_scope = 'all' WHERE name = $1")
        .bind(format!("M14PG-{tag}-allself"))
        .execute(&fx.pool)
        .await
        .expect("设置 customer_scope=all");
    let (_noperm_user, _noperm_identity, noperm_token) =
        seed_salesperson(&fx.pool, &tag, "noperm", fx.warehouse_id, &[]).await;
    let (_viewonly_user, viewonly_identity, viewonly_token) =
        seed_salesperson(&fx.pool, &tag, "viewonly", fx.warehouse_id, &["order.view"]).await;

    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(own_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属 own");
    let order_inv = fx.seed_order("fi", "pending_payment", "online", 0).await;
    let order_other = fx.seed_order("fo", "completed", "cod", 0).await;
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(own_identity)
        .bind(order_inv.order_id)
        .execute(&fx.pool)
        .await
        .expect("order_inv 快照归属 own");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(other_identity)
        .bind(order_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("order_other 快照归属 other");

    let detail_uri = format!("/api/v1/orders/{}", order_inv.order_no);
    let list_acting_uri = format!("/api/v1/orders?customer_id={}", fx.customer_id);

    // 正向：own 员工带代客头列表走员工分支（own+self：仅本人快照订单，不含他人快照）。
    let (status, own_list) =
        get_acting(&fx.router, "/api/v1/orders", &own_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::OK, "own 代客头列表失败：{own_list}");
    assert_eq!(own_list["page"]["total"], 1, "只含本人快照订单：{own_list}");
    assert!(
        !own_list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["order_no"] == order_other.order_no.as_str()),
        "不得返回他人快照订单：{own_list}"
    );

    // 代客头无 order.view：列表 403 + access.denied；详情 403；取消 403。
    let noperm_actor = format!("salesperson:M14SP{tag}noperm");
    let denied_before = count_order_denied(&fx.pool, &noperm_actor, "order.view").await;
    let (status, denied) =
        get_acting(&fx.router, &list_acting_uri, &noperm_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["code"], "FORBIDDEN");
    let denied_after = count_order_denied(&fx.pool, &noperm_actor, "order.view").await;
    assert_eq!(
        denied_after,
        denied_before + 1,
        "无 order.view 代客头列表必须写 access.denied"
    );
    let (status, denied_detail) =
        get_acting(&fx.router, &detail_uri, &noperm_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied_detail}");
    assert!(denied_detail.get("order_no").is_none());
    let (status, denied_cancel) = post_acting_with_key(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", order_inv.order_no),
        &noperm_token,
        fx.customer_id,
        &format!("mp3-noperm-{tag}"),
        json!({"reason": "无权限取消"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied_cancel}");

    // 代客头 + customer_scope=own 跨归属：列表 404 + 审计，详情 403。
    let other_actor = format!("salesperson:M14SP{tag}other");
    let other_denied_before = count_order_denied(&fx.pool, &other_actor, "order.view").await;
    let (status, cross_own) =
        get_acting(&fx.router, &list_acting_uri, &other_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{cross_own}");
    assert_eq!(cross_own["code"], "NOT_FOUND");
    assert_eq!(
        count_order_denied(&fx.pool, &other_actor, "order.view").await,
        other_denied_before + 1,
        "own 跨归属代客头列表必须写 access.denied"
    );
    let (status, cross_own_detail) =
        get_acting(&fx.router, &detail_uri, &other_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{cross_own_detail}");

    // 代客头 + customer_scope=all + salesperson_scope=self 跨业务员：404 + 审计，详情 403。
    let allself_actor = format!("salesperson:M14SP{tag}allself");
    let allself_before = count_order_denied(&fx.pool, &allself_actor, "order.view").await;
    let (status, cross_sp) =
        get_acting(&fx.router, &list_acting_uri, &allself_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{cross_sp}");
    assert_eq!(cross_sp["code"], "NOT_FOUND");
    assert_eq!(
        count_order_denied(&fx.pool, &allself_actor, "order.view").await,
        allself_before + 1,
        "all+self 跨业务员代客头列表必须写 access.denied"
    );
    let (status, cross_sp_detail) =
        get_acting(&fx.router, &detail_uri, &allself_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{cross_sp_detail}");

    // 已开票记录（invoice_file_id 非空）+ 无 invoice.manage + 代客头：detail 与 cancel 均不得返回摘要。
    let invoice_no = format!("FPNO{tag}");
    let tax_no = "91310000MA1K123456";
    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 128, $2, $3) RETURNING id",
    )
    .bind(format!("invoice/{tag}/issued.pdf"))
    .bind("a".repeat(64))
    .bind(fx.customer_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种发票附件");
    let application_id: i64 = sqlx::query_scalar(
        "INSERT INTO invoice_applications
           (application_no, customer_id, order_id, title_type, title_name, tax_no,
            amount_requested_cent, status, created_by, reviewed_by, reviewed_at)
         VALUES ($1, $2, $3, 'company', $4, $5, 48000, 'issued', $6, $6, now())
         RETURNING id",
    )
    .bind(format!("FPAPP{tag}"))
    .bind(fx.customer_id)
    .bind(order_inv.order_id)
    .bind(format!("测试抬头{tag}"))
    .bind(tax_no)
    .bind(fx.customer_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种已开票申请");
    sqlx::query(
        "INSERT INTO invoices
           (invoice_no, application_id, customer_id, order_id, invoice_type, amount_cent,
            issued_date, file_id, created_by)
         VALUES ($1, $2, $3, $4, 'normal', 48000, CURRENT_DATE, $5, $6)",
    )
    .bind(&invoice_no)
    .bind(application_id)
    .bind(fx.customer_id)
    .bind(order_inv.order_id)
    .bind(file_id)
    .bind(fx.customer_user_id)
    .execute(&fx.pool)
    .await
    .expect("种已开发票");

    let (status, detail_no_invoice) =
        get_acting(&fx.router, &detail_uri, &own_token, fx.customer_id).await;
    assert_eq!(status, StatusCode::OK, "{detail_no_invoice}");
    assert!(
        detail_no_invoice["invoice"].is_null(),
        "无 invoice.manage + 代客头不得返回发票摘要：{detail_no_invoice}"
    );
    let detail_raw = detail_no_invoice.to_string();
    assert!(
        !detail_raw.contains(&invoice_no)
            && !detail_raw.contains(tax_no)
            && !detail_raw.contains(&format!("测试抬头{tag}"))
            && !detail_raw.contains("invoice_file_id"),
        "detail 不得以任何字段泄露已开票摘要：{detail_raw}"
    );

    let (status, cancelled) = post_acting_with_key(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", order_inv.order_no),
        &own_token,
        fx.customer_id,
        &format!("mp3-cancel-{tag}"),
        json!({"reason": "代客取消无发票权限"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "代客头员工取消失败：{cancelled}");
    assert_eq!(cancelled["status"], "cancelled");
    assert!(
        cancelled["invoice"].is_null(),
        "无 invoice.manage + 代客头取消响应不得返回发票摘要：{cancelled}"
    );
    let cancel_raw = cancelled.to_string();
    assert!(
        !cancel_raw.contains(&invoice_no)
            && !cancel_raw.contains(tax_no)
            && !cancel_raw.contains(&format!("测试抬头{tag}"))
            && !cancel_raw.contains("invoice_file_id"),
        "cancel 不得以任何字段泄露已开票摘要：{cancel_raw}"
    );

    // 有 order.view 无 order.edit：代客头取消 403（不给本人取消权）。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(viewonly_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属 viewonly");
    let order_perm = fx.seed_order("vp", "pending_payment", "online", 0).await;
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(viewonly_identity)
        .bind(order_perm.order_id)
        .execute(&fx.pool)
        .await
        .expect("order_perm 快照归属 viewonly");
    let (status, view_detail) = get_acting(
        &fx.router,
        &format!("/api/v1/orders/{}", order_perm.order_no),
        &viewonly_token,
        fx.customer_id,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "viewonly 详情应可读：{view_detail}");
    assert!(view_detail["invoice"].is_null());
    let (status, no_edit) = post_acting_with_key(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", order_perm.order_no),
        &viewonly_token,
        fx.customer_id,
        &format!("mp3-noedit-{tag}"),
        json!({"reason": "无 order.edit"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{no_edit}");
}

/// 第三轮安全返工：支付三接口只允许客户本人（登录身份 customer 且档案归属本人），
/// 员工（含零权限 customer_scope=all 与有权限员工）加代客头不得查单/查单入账/建支付单。
#[tokio::test]
#[ignore]
async fn mp_b3_payment_acting_header_denied_and_customer_self() {
    let tag = format!("mb3p{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order("pay", "pending_payment", "online", 0).await;
    let payment_no = format!("ZF{tag}pay");
    let out_trade_no = format!("B2B{payment_no}");
    sqlx::query(
        "INSERT INTO payments (payment_no, order_id, channel, amount_cent, status, out_trade_no)
         VALUES ($1, $2, 'wechat', 48000, 'pending', $3)",
    )
    .bind(&payment_no)
    .bind(order.order_id)
    .bind(&out_trade_no)
    .execute(&fx.pool)
    .await
    .expect("种支付单");

    // 零权限员工：customer_scope=all + salesperson_scope=all（复现 PoC 前置）。
    let (_zero_user, _zero_identity, zero_token) =
        seed_salesperson(&fx.pool, &tag, "zeroall", fx.warehouse_id, &[]).await;
    sqlx::query(
        "UPDATE permission_groups
            SET customer_scope = 'all', salesperson_scope = 'all', all_warehouses = true
          WHERE name = $1",
    )
    .bind(format!("M14PG-{tag}-zeroall"))
    .execute(&fx.pool)
    .await
    .expect("零权限员工设全范围");
    // 有权限员工：持有订单权限，但支付契约仅客户本人，带代客头仍须 403。
    let (_priv_user, _priv_identity, priv_token) = seed_salesperson(
        &fx.pool,
        &tag,
        "privall",
        fx.warehouse_id,
        &["order.view", "order.edit"],
    )
    .await;
    sqlx::query(
        "UPDATE permission_groups
            SET customer_scope = 'all', salesperson_scope = 'all', all_warehouses = true
          WHERE name = $1",
    )
    .bind(format!("M14PG-{tag}-privall"))
    .execute(&fx.pool)
    .await
    .expect("有权限员工设全范围");

    let get_uri = format!("/api/v1/payments/{payment_no}");
    let sync_uri = format!("/api/v1/payments/{payment_no}/sync");
    let create_uri = format!("/api/v1/orders/{}/payments", order.order_no);
    for (label, token) in [("zeroall", &zero_token), ("privall", &priv_token)] {
        // GET 支付单：不得 200，且不泄露支付单字段。
        let (status, body) = get_acting(&fx.router, &get_uri, token, fx.customer_id).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客头查支付单必须 403：{body}"
        );
        assert_eq!(body["code"], "FORBIDDEN", "{label}: {body}");
        assert!(
            body.get("payment_no").is_none(),
            "{label} 不得泄露支付单：{body}"
        );

        // 不带代客头同样 403（员工不是客户本人）。
        let (status, no_header) = get(&fx.router, &get_uri, token).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 无代客头查支付单必须 403：{no_header}"
        );

        // 无代客头 sync/create 也必须 403（员工不是客户本人）。
        let (status, no_header_sync) = post_with_key(
            &fx.router,
            &sync_uri,
            token,
            &format!("mp3-pay-sync-nh-{label}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 无代客头主动查单必须 403：{no_header_sync}"
        );
        let no_header_key = format!("mp3-pay-create-nh-{label}-{tag}");
        let (status, no_header_create) =
            post_with_key(&fx.router, &create_uri, token, &no_header_key, json!({})).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 无代客头发起支付必须 403：{no_header_create}"
        );
        let no_header_idem: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM idempotency_keys WHERE scope = 'payment.create' AND key = $1",
        )
        .bind(&no_header_key)
        .fetch_one(&fx.pool)
        .await
        .expect("统计无头支付幂等键");
        assert_eq!(no_header_idem, 0, "{label} 无代客头越权不得占幂等");

        // sync：不得触发渠道查单/入账。
        let (status, body) = post_acting_with_key(
            &fx.router,
            &sync_uri,
            token,
            fx.customer_id,
            &format!("mp3-pay-sync-{label}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客头主动查单必须 403：{body}"
        );

        // create：不得建支付单、不得占幂等。
        let key = format!("mp3-pay-create-{label}-{tag}");
        let (status, body) = post_acting_with_key(
            &fx.router,
            &create_uri,
            token,
            fx.customer_id,
            &key,
            json!({}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客头发起支付必须 403：{body}"
        );
        let idem: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM idempotency_keys WHERE scope = 'payment.create' AND key = $1",
        )
        .bind(&key)
        .fetch_one(&fx.pool)
        .await
        .expect("统计支付幂等键");
        assert_eq!(idem, 0, "{label} 越权发起支付不得占幂等");
    }

    // 支付单状态未变且无渠道通知/新支付单。
    let payment_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("统计支付单");
    assert_eq!(payment_rows, 1, "越权请求不得新建支付单");
    let status_value: String =
        sqlx::query_scalar("SELECT status FROM payments WHERE payment_no = $1")
            .bind(&payment_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读支付单状态");
    assert_eq!(status_value, "pending", "越权 sync 不得推进支付单状态");
    let notifications: i64 =
        sqlx::query_scalar("SELECT count(*) FROM payment_notifications WHERE out_trade_no = $1")
            .bind(&out_trade_no)
            .fetch_one(&fx.pool)
            .await
            .expect("统计渠道通知");
    assert_eq!(notifications, 0, "越权 sync 不得写入渠道通知/入账记录");

    // 正向：客户本人可查自己的支付单；带他人代客头也忽略该头（仍按登录身份）。
    let (status, self_body) = get(&fx.router, &get_uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "客户本人查支付单失败：{self_body}");
    assert_eq!(self_body["payment_no"], payment_no.as_str());
    let (status, ignored_body) = get_acting(
        &fx.router,
        &get_uri,
        &fx.customer_token,
        fx.customer_id + 999_999,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "客户带他人代客头仍按本人登录身份处理：{ignored_body}"
    );
    assert_eq!(ignored_body["payment_no"], payment_no.as_str());

    // 双身份用例：同一用户同时挂员工身份（激活）与客户档案，锁死 identity_kind != Customer 早退。
    let dual_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_14_dual_{tag}"))
            .bind(unique_mobile("137"))
            .fetch_one(&fx.pool)
            .await
            .expect("种双身份用户");
    let dual_customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(dual_user_id)
    .bind(format!("M3DUALC{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种双身份客户身份");
    let dual_customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(dual_customer_identity)
    .bind(format!("M14 双身份客户{tag}"))
    .bind(unique_mobile("138"))
    .fetch_one(&fx.pool)
    .await
    .expect("种双身份客户档案");
    let dual_staff_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(dual_user_id)
    .bind(format!("M3DUALS{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种双身份员工身份");
    let dual_group: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', ARRAY['order.view','order.edit','sales.edit'],
                 false, NULL)
         RETURNING id",
    )
    .bind(format!("M14PG-{tag}-dual"))
    .fetch_one(&fx.pool)
    .await
    .expect("种双身份权限组");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, '$argon2id$placeholder', $3)",
    )
    .bind(dual_staff_identity)
    .bind(format!("m14_dual_staff_{tag}"))
    .bind(dual_group)
    .execute(&fx.pool)
    .await
    .expect("种双身份员工凭据");
    let dual_staff_token = format!("m3-14-{tag}-dualstaff");
    let dual_customer_token = format!("m3-14-{tag}-dualcust");
    for (token, identity_id) in [
        (&dual_staff_token, dual_staff_identity),
        (&dual_customer_token, dual_customer_identity),
    ] {
        sqlx::query(
            "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                                   auth_version, expires_at)
             VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
        )
        .bind(dual_user_id)
        .bind(session_token_hash(token))
        .bind(identity_id)
        .execute(&fx.pool)
        .await
        .expect("种双身份会话");
    }

    // 双身份员工激活态：即便同一用户挂客户档案，支付/报价仍按员工 403。
    let (status, dual_body) =
        get_acting(&fx.router, &get_uri, &dual_staff_token, fx.customer_id).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "双身份用户激活员工身份查支付单必须 403：{dual_body}"
    );
    assert!(dual_body.get("payment_no").is_none(), "{dual_body}");
    let dual_key = format!("mp3-pay-dual-{tag}");
    let (status, dual_create) = post_acting_with_key(
        &fx.router,
        &create_uri,
        &dual_staff_token,
        fx.customer_id,
        &dual_key,
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "双身份用户激活员工身份发起支付必须 403：{dual_create}"
    );
    let dual_sync_key = format!("mp3-pay-dual-sync-{tag}");
    let (status, dual_sync) = post_acting_with_key(
        &fx.router,
        &sync_uri,
        &dual_staff_token,
        fx.customer_id,
        &dual_sync_key,
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "双身份用户激活员工身份主动查单必须 403：{dual_sync}"
    );

    // 报价详情四组合：本人 200 / 本人+他人代客头 200（忽略头）/ 他人客户 403 / 员工+代客头 403。
    let quote_fx: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent,
                             payable_cent, version_hash, expires_at)
         VALUES ($1, 'self', $2, 4800, 0, 4800, $3, now() + interval '1 day') RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .bind(format!("v-{tag}-fx"))
    .fetch_one(&fx.pool)
    .await
    .expect("种客户报价");
    let quote_dual: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent,
                             payable_cent, version_hash, expires_at)
         VALUES ($1, 'self', $2, 4800, 0, 4800, $3, now() + interval '1 day') RETURNING id",
    )
    .bind(dual_customer_id)
    .bind(fx.warehouse_id)
    .bind(format!("v-{tag}-dual"))
    .fetch_one(&fx.pool)
    .await
    .expect("种双身份客户报价");
    let quote_uri = format!("/api/v1/quotes/{quote_fx}");
    let (status, quote_self) = get(&fx.router, &quote_uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "客户本人查报价应 200：{quote_self}");
    assert_eq!(quote_self["quote_id"], quote_fx);
    let (status, quote_ignored) =
        get_acting(&fx.router, &quote_uri, &fx.customer_token, dual_customer_id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "客户带他人代客头查自己报价应 200（忽略头）：{quote_ignored}"
    );
    assert_eq!(quote_ignored["quote_id"], quote_fx);
    for (label, token) in [
        ("other-customer", &dual_customer_token),
        ("priv-staff", &priv_token),
        ("zero-staff", &zero_token),
        ("dual-staff", &dual_staff_token),
    ] {
        let (status, body) = get_acting(&fx.router, &quote_uri, token, fx.customer_id).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 查他人报价必须 403：{body}"
        );
        assert!(
            body.get("quote_id").is_none()
                && body.get("goods_amount_cent").is_none()
                && body.get("payable_cent").is_none()
                && body.get("items").is_none(),
            "{label} 403 不得泄露报价字段：{body}"
        );
    }
    // 双身份客户激活客户身份：自己的报价可查（证明双身份档案真实存在）。
    let (status, dual_quote) = get(
        &fx.router,
        &format!("/api/v1/quotes/{quote_dual}"),
        &dual_customer_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "双身份客户激活客户身份查自己报价应 200：{dual_quote}"
    );
    assert_eq!(dual_quote["quote_id"], quote_dual);
}

/// 配送员任务列表 `abnormal_only`：仅 `abnormal_reason` 非空且非 `completed`/`cancelled`；
/// 签收/退仓后不再永久留在异常 Tab；`meta.total` 与列表一致；缺省行为不变。
/// 后台 `/admin/delivery-tasks?abnormal_only=true` 保持既有口径（仅 `abnormal_reason` 非空，含终态）。
#[tokio::test]
#[ignore]
async fn courier_abnormal_only_filter_and_terminal_cleanup() {
    let tag = format!("14abn{}", run_suffix());
    let fx = fixture(&tag).await;
    let courier = &fx.courier1;
    let staff_token = fx.add_staff("abn", &["delivery.manage"]).await;

    let order_sign = fx.seed_order("abs1", "delivering", "online", 48_000).await;
    let (task_sign, _) = fx
        .seed_task(
            order_sign.order_id,
            "abs1",
            "delivering",
            courier.courier_id,
            None,
            3_000,
        )
        .await;
    let order_normal = fx.seed_order("abs2", "delivering", "online", 48_000).await;
    let (task_normal, _) = fx
        .seed_task(
            order_normal.order_id,
            "abs2",
            "delivering",
            courier.courier_id,
            None,
            3_000,
        )
        .await;
    let order_return = fx.seed_order("abs3", "delivering", "online", 48_000).await;
    let (task_return, _) = fx
        .seed_task(
            order_return.order_id,
            "abs3",
            "delivering",
            courier.courier_id,
            None,
            3_000,
        )
        .await;

    let task_names = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .expect("items 数组")
            .iter()
            .filter_map(|item| item["task_no"].as_str().map(str::to_owned))
            .collect()
    };
    let total_of = |body: &Value| -> i64 {
        body["meta"]["total"]
            .as_i64()
            .unwrap_or_else(|| panic!("缺少 meta.total：{body}"))
    };
    let assert_total_matches_items = |body: &Value, label: &str| {
        assert_eq!(
            total_of(body),
            i64::try_from(task_names(body).len()).expect("len"),
            "{label} meta.total 必须与 items 数量一致：{body}"
        );
    };

    // 缺省行为不变：不传 abnormal_only 返回本人全部任务（含正常任务），total 与列表一致。
    let (status, default_mine) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=mine",
        &courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "默认我的配送失败：{default_mine}");
    let default_names = task_names(&default_mine);
    assert!(
        default_names.contains(&task_sign)
            && default_names.contains(&task_normal)
            && default_names.contains(&task_return),
        "缺省 scope=mine 应返回全部本人任务：{default_mine}"
    );
    assert_eq!(
        total_of(&default_mine),
        3,
        "缺省 total 应为 3：{default_mine}"
    );
    assert_total_matches_items(&default_mine, "缺省 scope=mine");

    // 初始无异常任务。
    let (status, initial) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=mine&abnormal_only=true",
        &courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "异常列表查询失败：{initial}");
    assert!(
        task_names(&initial).is_empty(),
        "初始 abnormal_only 应为空：{initial}"
    );
    assert_eq!(
        total_of(&initial),
        0,
        "初始异常列表 total 应为 0：{initial}"
    );
    assert_total_matches_items(&initial, "初始 abnormal_only");

    // 异常重派：任务回到待配送并写 abnormal_reason。
    let (status, rejected) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_sign}/reject"),
        &courier.token,
        &format!("abn-retry-{tag}"),
        json!({"reason": "破损", "action": "retry"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "异常重派失败：{rejected}");
    assert_eq!(rejected["task"]["status"], "pending_delivery");
    assert_eq!(rejected["task"]["abnormal_reason"], "破损");

    // 配送员 abnormal_only：只返回异常任务，不混入正常任务；total 与列表一致。
    let (status, mine_abnormal) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=mine&abnormal_only=true",
        &courier.token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "配送员异常列表失败：{mine_abnormal}"
    );
    let names = task_names(&mine_abnormal);
    assert!(
        names.contains(&task_sign),
        "应包含异常任务：{mine_abnormal}"
    );
    assert!(
        !names.contains(&task_normal),
        "abnormal_only 不得包含正常任务：{mine_abnormal}"
    );
    assert!(
        !names.contains(&task_return),
        "abnormal_only 不得包含无异常任务：{mine_abnormal}"
    );
    assert_eq!(
        total_of(&mine_abnormal),
        1,
        "异常列表 total 应为 1：{mine_abnormal}"
    );
    assert_total_matches_items(&mine_abnormal, "异常重派后 abnormal_only");

    // 缺省（不带 abnormal_only）仍返回全部本人任务，过滤不泄漏到默认列表。
    let (status, default_after_retry) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=mine",
        &courier.token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "缺省列表失败：{default_after_retry}"
    );
    let default_after_names = task_names(&default_after_retry);
    assert!(
        default_after_names.contains(&task_sign)
            && default_after_names.contains(&task_normal)
            && default_after_names.contains(&task_return),
        "缺省列表应保持返回全部本人任务：{default_after_retry}"
    );
    assert_eq!(total_of(&default_after_retry), 3);
    assert_total_matches_items(&default_after_retry, "异常重派后缺省 scope=mine");

    // 后台 abnormal_only 保持既有口径：仅 abnormal_reason 非空（含后续终态任务）。
    let (status, admin_abnormal) = get(
        &fx.router,
        "/api/v1/admin/delivery-tasks?abnormal_only=true",
        &staff_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台异常列表失败：{admin_abnormal}");
    let admin_names = task_names(&admin_abnormal);
    assert!(admin_names.contains(&task_sign), "后台应包含异常任务");
    assert!(!admin_names.contains(&task_normal), "后台不得包含正常任务");
    assert_total_matches_items(&admin_abnormal, "后台 abnormal_only");

    // 开始配送 + 签收：任务完成，abnormal_only 不再列出。
    let (status, started) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_sign}/start"),
        &courier.token,
        &format!("abn-start-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");
    let (status, signed) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_sign}/sign"),
        &courier.token,
        &format!("abn-sign-{tag}"),
        json!({
            "signer_name": "丁老板",
            "items": [{"order_item_id": order_sign.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 0,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{signed}");
    assert_eq!(signed["order_status"], "completed");
    let (status, after_sign) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=mine&abnormal_only=true",
        &courier.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收后异常列表失败：{after_sign}");
    assert!(
        !task_names(&after_sign).contains(&task_sign),
        "签收后不得永久留在异常 Tab：{after_sign}"
    );
    assert_eq!(
        total_of(&after_sign),
        0,
        "签收后异常列表 total 应为 0：{after_sign}"
    );
    assert_total_matches_items(&after_sign, "签收后 abnormal_only");

    // 后台既有口径：已签收但 abnormal_reason 非空的终态任务仍保留在后台异常筛选结果中。
    let (status, admin_after_sign) = get(
        &fx.router,
        "/api/v1/admin/delivery-tasks?abnormal_only=true",
        &staff_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "后台签收后列表失败：{admin_after_sign}"
    );
    assert!(
        task_names(&admin_after_sign).contains(&task_sign),
        "后台 abnormal_only 保持仅 abnormal_reason 非空口径（已签收仍应列出）：{admin_after_sign}"
    );
    assert_total_matches_items(&admin_after_sign, "后台签收后 abnormal_only");

    // 退仓：任务 cancelled，配送员 abnormal_only 不再列出；后台既有口径仍列出。
    let (status, returned) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_return}/reject"),
        &courier.token,
        &format!("abn-return-{tag}"),
        json!({"reason": "客户拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "整单退仓失败：{returned}");
    assert_eq!(returned["task"]["status"], "cancelled");
    assert_eq!(returned["task"]["abnormal_reason"], "客户拒收");
    let (status, admin_after_return) = get(
        &fx.router,
        "/api/v1/admin/delivery-tasks?abnormal_only=true",
        &staff_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "后台退仓后列表失败：{admin_after_return}"
    );
    assert!(
        task_names(&admin_after_return).contains(&task_return),
        "后台 abnormal_only 保持仅 abnormal_reason 非空口径（已取消仍应列出）：{admin_after_return}"
    );
    assert_total_matches_items(&admin_after_return, "后台退仓后 abnormal_only");
    let (status, mine_after_return) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=mine&abnormal_only=true",
        &courier.token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "配送员退仓后列表失败：{mine_after_return}"
    );
    assert!(
        !task_names(&mine_after_return).contains(&task_return),
        "配送员退仓后不得再列出：{mine_after_return}"
    );
    assert_eq!(total_of(&mine_after_return), 0);
    assert_total_matches_items(&mine_after_return, "退仓后配送员 abnormal_only");
}

/// 0031：转单申请凭证图片（proof_file_id）端到端——上传凭证后申请、详情回显、重复绑定唯一。
#[tokio::test]
#[ignore]
async fn courier_transfer_proof_file_roundtrip() {
    let tag = format!("14p{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order("p", "pending_delivery", "cod", 0).await;
    let (task_no, _) = fx
        .seed_task(
            order.order_id,
            "p",
            "pending_delivery",
            fx.courier1.courier_id,
            None,
            0,
        )
        .await;
    let detail_uri = format!("/api/v1/delivery-tasks/{task_no}");

    // 种一条公开文件（模拟已上传的转单凭证图片）。
    let storage_key = format!("transfer-proof-{tag}.jpg");
    let proof_file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, owner_type, mime, size_bytes, sha256)
         VALUES ($1, 'public', 'transfer_proof', 'image/jpeg', 1024, '0031proof')
         RETURNING id",
    )
    .bind(&storage_key)
    .fetch_one(&fx.pool)
    .await
    .expect("种公开凭证文件");

    // 配送员申请转单并携带 proof_file_id。
    let (status, created) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.courier1.token,
        &format!("tr-{tag}"),
        json!({
            "to_courier_id": fx.courier2.courier_id,
            "reason": "临时有事",
            "proof_file_id": proof_file_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "带凭证转单申请失败：{created}");
    assert_eq!(
        created["proof_file_id"], proof_file_id,
        "创建响应需回显 proof_file_id"
    );
    let request_id = created["request_id"].as_i64().expect("request_id");

    // 任务详情「交接历史」回显凭证 file_id。
    let (status, body) = get(&fx.router, &detail_uri, &fx.courier1.token).await;
    assert_eq!(status, StatusCode::OK);
    let transfers = body["transfers"].as_array().expect("transfers");
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0]["request_id"], request_id);
    assert_eq!(
        transfers[0]["proof_file_id"], proof_file_id,
        "交接历史需回显凭证 file_id"
    );

    // 同凭证不得被第二条转单申请复用（部分唯一索引 ux_transfer_request_proof_file）。
    let order2 = fx.seed_order("p2", "pending_delivery", "cod", 0).await;
    let (task_no2, _) = fx
        .seed_task(
            order2.order_id,
            "p2",
            "pending_delivery",
            fx.courier1.courier_id,
            None,
            0,
        )
        .await;
    let (status, dup) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no2}/transfer-requests"),
        &fx.courier1.token,
        &format!("tr2-{tag}"),
        json!({
            "to_courier_id": fx.courier2.courier_id,
            "reason": "重复凭证",
            "proof_file_id": proof_file_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复凭证绑定应 409：{dup}");
}
