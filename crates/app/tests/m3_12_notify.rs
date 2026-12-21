//! M3-12 履约通知节点 4/5/6（真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_12_notify -- --include-ignored --nocapture
//! ```
//! 用例默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖（M3 §6.2 M3-12 DoD）：
//! - U73 出库 → `outbound.confirmed` → 站内通知 `outbound_created` 1 条 + 未触达 1 条；
//! - U78 开始配送 → `delivery.started` → 站内通知 `delivery_started` 1 条（含配送员姓名/电话）；
//! - U79 签收 → `order.signed` / `delivery.signed` → 站内通知 `order_signed` 1 条
//!   （含实收金额、回收抵扣、售后截止日），两事件去重只落一条；
//! - 重复事件不多发；通知处理失败不回滚业务、事件保留重试；
//! - `delivery.assigned` / 转单事件落 outbox 且被 worker 消费为完成。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{Duration as ChronoDuration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M3-notify-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    warehouse_id: i64,
    customer_id: i64,
    sku_id: i64,
    box_unit_id: i64,
    recovery_id: i64,
    courier_id: i64,
    courier_name: String,
    courier_phone: String,
    courier_token: String,
    admin_token: String,
}

impl Fixture {
    /// 种一张 `pending_outbound` 的 COD 订单（10 箱 / 应付 480 元 / 配送费 3 元/箱）。
    async fn seed_pending_outbound(&self, suffix: &str) -> (String, i64, i64) {
        let order_no = format!("XS2026121{}{suffix}", self.tag);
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

        let placed_by_user_id: i64 = sqlx::query_scalar(
            "SELECT user_id FROM identities
              WHERE id = (SELECT identity_id FROM customers WHERE id = $1)",
        )
        .bind(self.customer_id)
        .fetch_one(&self.pool)
        .await
        .expect("读客户用户");

        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'pending_outbound', 48000, 48000, 0,
                     '丁老板', '13900001212', '上海市浦东新区 M12 路 12 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(placed_by_user_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M12 通知测试品', '500ml×12', '箱', 12, 10, 120,
                     4800, 'base', 48000, 48000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");

        sqlx::query(
            "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
             VALUES ($1, $2, 240, 120, 780.00, 1)",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .execute(&self.pool)
        .await
        .expect("种库存余额");

        sqlx::query(
            "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
             VALUES ($1, $2, $3, 120, 'active')",
        )
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .execute(&self.pool)
        .await
        .expect("种预留");

        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
             VALUES ($1, $2, 'opening', 240, 780.00, 'opening_seed')",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .execute(&self.pool)
        .await
        .expect("种期初流水");

        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
             VALUES ($1, $2, 'reserve', 0, 120, 'order', $3)",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(order_id)
        .execute(&self.pool)
        .await
        .expect("种锁定流水");

        sqlx::query(
            "INSERT INTO delivery_notes (note_no, order_id) VALUES ($1, $2)
             ON CONFLICT (order_id) DO NOTHING",
        )
        .bind(format!("SH2026121{}{suffix}", self.tag))
        .bind(order_id)
        .execute(&self.pool)
        .await
        .expect("种送货单");

        (order_no, order_id, order_item_id)
    }

    async fn run_outbox(&self) {
        let worker = self
            .state
            .outbox_worker(Arc::new(b2b_app::worker::dispatcher(&self.state)));
        for _ in 0..10 {
            let handled = worker.run_once().await.expect("outbox 消费");
            if handled == 0 {
                return;
            }
        }
        panic!("outbox 消费未在 10 轮内清空");
    }

    async fn notifications(&self, order_id: i64) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT node, title, body FROM notifications
              WHERE order_id = $1 ORDER BY id",
        )
        .bind(order_id)
        .fetch_all(&self.pool)
        .await
        .expect("读通知")
    }

    async fn notification_count(&self, order_id: i64, node: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM notifications WHERE order_id = $1 AND node = $2")
            .bind(order_id)
            .bind(node)
            .fetch_one(&self.pool)
            .await
            .expect("读通知条数")
    }

    async fn untouched_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM notification_untouched WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读未触达条数")
    }

    async fn untouched_nodes(&self, order_id: i64) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT node FROM notification_untouched WHERE order_id = $1 ORDER BY node",
        )
        .bind(order_id)
        .fetch_all(&self.pool)
        .await
        .expect("读未触达节点")
    }

    async fn outbox_status(&self, dedupe_key: &str) -> (String, i32) {
        sqlx::query_as("SELECT status, attempts FROM outbox_events WHERE dedupe_key = $1")
            .bind(dedupe_key)
            .fetch_one(&self.pool)
            .await
            .expect("读 outbox 状态")
    }

    async fn event_status_by_type_and_order(&self, event_type: &str, order_no: &str) -> String {
        sqlx::query_scalar(
            "SELECT status FROM outbox_events
              WHERE event_type = $1 AND payload->>'order_no' = $2
              ORDER BY id DESC LIMIT 1",
        )
        .bind(event_type)
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读履约事件状态")
    }
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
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

async fn post_json(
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

async fn post_empty(router: &Router, uri: &str, token: &str, key: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", key)
        .body(Body::empty())
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() % 1_000_000)
        .unwrap_or(0)
        .to_string()
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/staff/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"login_name": login_name, "password": PASSWORD}).to_string(),
        ))
        .expect("构造登录请求");
    let (status, _, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn fixture(tag: &str) -> Fixture {
    let url = std::env::var("B2B_TEST_DATABASE_URL")
        .expect("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过");
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 通知仓', false)
         RETURNING id",
    )
    .bind(format!("M3WH12{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3通知分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M12 通知测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PT12{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU12{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 4800) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");

    let recovery_id: i64 = sqlx::query_scalar(
        "INSERT INTO recovery_products (name, unit_name, unit_price_cent, status)
         VALUES ($1, '个', 1000, 'on') RETURNING id",
    )
    .bind(format!("周转箱{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种回收商品");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_notify_customer_{tag}"))
            .bind(format!("139{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3KH12{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M3 通知客户{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, false)
         ON CONFLICT (name) DO UPDATE SET permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(format!("M3-notify-group-{tag}"))
    .bind(vec![
        "outbound.confirm".to_owned(),
        "delivery.manage".to_owned(),
        "order.view".to_owned(),
    ])
    .fetch_one(&pool)
    .await
    .expect("种权限组");

    let login_name = format!("m3_notify_admin_{tag}");
    let admin_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_notify_admin_{tag}"))
        .fetch_one(&pool)
        .await
        .expect("种员工用户");
    let admin_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(admin_user)
    .bind(format!("M3SP12{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种员工身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(admin_identity)
    .bind(&login_name)
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(&pool)
    .await
    .expect("种员工凭据");

    let courier_name = format!("通知配送员{tag}");
    let courier_phone = format!("139{tag}1212");
    let courier_token = format!("m3-notify-{tag}-courier");
    let courier_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_notify_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user)
    .bind(format!("PS12{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(courier_identity)
    .bind(&courier_name)
    .bind(&courier_phone)
    .fetch_one(&pool)
    .await
    .expect("种配送员档案");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(courier_user)
    .bind(session_token_hash(&courier_token))
    .bind(courier_identity)
    .execute(&pool)
    .await
    .expect("种配送员会话");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());
    let admin_token = staff_login(&router, &login_name).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        state,
        warehouse_id,
        customer_id,
        sku_id,
        box_unit_id,
        recovery_id,
        courier_id,
        courier_name,
        courier_phone,
        courier_token,
        admin_token,
    }
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026121{tag}%'");
    let statements = [
        format!(
            "DELETE FROM notifications WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM notification_untouched WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM outbox_events WHERE payload::text LIKE '%{tag}%' OR dedupe_key LIKE '%{tag}%'"
        ),
        format!(
            "DELETE FROM sign_records WHERE task_id IN
               (SELECT id FROM delivery_tasks WHERE order_id IN (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM cash_collections WHERE task_id IN
               (SELECT id FROM delivery_tasks WHERE order_id IN (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM return_inbound_items WHERE inbound_id IN
               (SELECT id FROM return_inbounds WHERE order_id IN (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM return_inbounds WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM stock_movements WHERE ref_type = 'order' AND ref_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM stock_movements WHERE ref_type = 'outbound_item' AND ref_id IN
               (SELECT id FROM outbound_items WHERE outbound_id IN
                  (SELECT id FROM outbounds WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})))"
        ),
        format!(
            "DELETE FROM outbound_items WHERE outbound_id IN
               (SELECT id FROM outbounds WHERE order_id IN (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_notes WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM outbounds WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM reservations WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id IN
               (SELECT id FROM warehouses WHERE code = 'M3WH12{tag}')"
        ),
        format!(
            "DELETE FROM stock_movements WHERE warehouse_id IN
               (SELECT id FROM warehouses WHERE code = 'M3WH12{tag}')"
        ),
        format!("DELETE FROM warehouses WHERE code = 'M3WH12{tag}'"),
        format!("DELETE FROM staff_credentials WHERE login_name = 'm3_notify_admin_{tag}'"),
        format!("DELETE FROM permission_groups WHERE name = 'M3-notify-group-{tag}'"),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name LIKE '%{tag}%'"),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM identities WHERE code LIKE '%{tag}%'"),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!("DELETE FROM recovery_products WHERE name = '周转箱{tag}'"),
        format!("DELETE FROM skus WHERE code = 'M3SKU12{tag}'"),
        format!("DELETE FROM products WHERE code = 'M3PT12{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3通知分类{tag}'"),
    ];
    for statement in statements {
        // 只追加表（order_status_logs / stock_movements）对 b2b_login 无 DELETE 权限，
        // 订单删除会被 RESTRICT 挡住；每次运行 tag 唯一，残留行按 tag 隔离，清理尽力而为。
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn fulfillment_notifications_nodes_4_5_6_and_idempotency() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    let (order_no, order_id, order_item_id) = fx.seed_pending_outbound("A").await;

    // ---------- U73：确认出库 → outbound.confirmed → 节点 4 ----------
    let (status, body) = post_empty(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/outbound"),
        &fx.admin_token,
        &format!("m3-12-out-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "U73 出库失败：{body}");

    let task_no: String =
        sqlx::query_scalar("SELECT task_no FROM delivery_tasks WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读出库生成的配送任务");
    let task_id: i64 = sqlx::query_scalar("SELECT id FROM delivery_tasks WHERE order_id = $1")
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读任务 id");

    fx.run_outbox().await;
    let notifications = fx.notifications(order_id).await;
    assert_eq!(
        notifications.len(),
        1,
        "U73 应只产生 1 条站内通知：{notifications:?}"
    );
    assert_eq!(notifications[0].0, "outbound_created");
    assert_eq!(fx.notification_count(order_id, "outbound_created").await, 1);
    assert_eq!(fx.untouched_count(order_id).await, 1);
    assert_eq!(
        fx.untouched_nodes(order_id).await,
        vec!["outbound_created".to_owned()]
    );
    let (outbox_status, outbox_attempts) = fx
        .outbox_status(&format!(
            "outbound.confirmed:{}",
            body["outbound_no"].as_str().unwrap_or_default()
        ))
        .await;
    assert_eq!(outbox_status, "done");
    assert_eq!(outbox_attempts, 1);

    // ---------- U74/U78：派单 → 开始配送 → delivery.assigned / delivery.started ----------
    let (status, assign_body) = post_json(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.admin_token,
        &format!("m3-12-assign-{tag}"),
        json!({"courier_id": fx.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{assign_body}");
    let (status, start_body) = post_empty(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_token,
        &format!("m3-12-start-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "U78 开始配送失败：{start_body}");

    fx.run_outbox().await;
    assert_eq!(
        fx.event_status_by_type_and_order("delivery.assigned", &order_no)
            .await,
        "done",
        "delivery.assigned 应被 worker 消费完成"
    );
    assert_eq!(
        fx.event_status_by_type_and_order("delivery.started", &order_no)
            .await,
        "done",
        "delivery.started 应被 worker 消费完成"
    );
    assert_eq!(fx.notification_count(order_id, "delivery_started").await, 1);
    let notifications = fx.notifications(order_id).await;
    assert_eq!(
        notifications.len(),
        3,
        "U78 后应有 3 条通知（含 delivery_assigned）：{notifications:?}"
    );
    let started = notifications
        .iter()
        .find(|(node, _, _)| node == "delivery_started")
        .expect("节点 5 通知");
    assert!(
        started.2.contains(&fx.courier_name),
        "节点 5 含配送员姓名：{}",
        started.2
    );
    assert!(
        started.2.contains(&fx.courier_phone),
        "节点 5 含配送员电话：{}",
        started.2
    );
    assert_eq!(fx.untouched_count(order_id).await, 3);
    assert_eq!(
        fx.untouched_nodes(order_id).await,
        vec![
            "delivery_assigned".to_owned(),
            "delivery_started".to_owned(),
            "outbound_created".to_owned()
        ]
    );

    // ---------- U79：签收 → order.signed / delivery.signed → 节点 6 ----------
    let (status, sign_body) = post_json(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &fx.courier_token,
        &format!("m3-12-sign-{tag}"),
        json!({
            "signer_name": "丁老板",
            "items": [{"order_item_id": order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": fx.recovery_id, "qty": 20}],
            "actual_collected_cent": 28000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "U79 签收失败：{sign_body}");

    fx.run_outbox().await;
    assert_eq!(
        fx.outbox_status(&format!("order.signed:{order_no}"))
            .await
            .0,
        "done"
    );
    assert_eq!(
        fx.outbox_status(&format!("delivery.signed:{task_no}"))
            .await
            .0,
        "done"
    );
    assert_eq!(
        fx.notification_count(order_id, "order_signed").await,
        1,
        "order.signed 与 delivery.signed 去重后只落 1 条节点 6"
    );
    let notifications = fx.notifications(order_id).await;
    assert_eq!(
        notifications.len(),
        4,
        "U79 后应有 4 条通知：{notifications:?}"
    );
    let signed_at: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT signed_at FROM delivery_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读签收时间");
    let after_sale_days: i32 =
        sqlx::query_scalar("SELECT after_sale_days FROM shop_settings WHERE id = 1")
            .fetch_one(&fx.pool)
            .await
            .expect("读售后天数");
    let deadline = ShopTimeZone::default_cn()
        .business_date(signed_at + ChronoDuration::days(i64::from(after_sale_days)))
        .to_string();
    let signed = notifications
        .iter()
        .find(|(node, _, _)| node == "order_signed")
        .expect("节点 6 通知");
    assert!(
        signed.2.contains("实收 280.00 元"),
        "节点 6 含实收金额：{}",
        signed.2
    );
    assert!(
        signed.2.contains("回收抵扣 200.00 元"),
        "节点 6 含回收抵扣：{}",
        signed.2
    );
    assert!(
        signed.2.contains(&format!("售后截止 {deadline}")),
        "节点 6 含售后截止日 {deadline}：{}",
        signed.2
    );
    assert_eq!(fx.untouched_count(order_id).await, 4);
    assert_eq!(
        fx.untouched_nodes(order_id).await,
        vec![
            "delivery_assigned".to_owned(),
            "delivery_started".to_owned(),
            "order_signed".to_owned(),
            "outbound_created".to_owned()
        ]
    );
    let reason: String = sqlx::query_scalar(
        "SELECT reason FROM notification_untouched WHERE order_id = $1 AND node = 'order_signed'",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读未触达原因");
    assert_eq!(reason.as_str(), b2b_workflows::UNTOUCHED_REASON);

    // ---------- 重复事件不多发：再投一条同载荷 order.signed ----------
    sqlx::query(
        "INSERT INTO outbox_events (event_type, aggregate_type, aggregate_id, payload, dedupe_key)
         SELECT 'order.signed', aggregate_type, aggregate_id, payload, $1
           FROM outbox_events WHERE dedupe_key = $2",
    )
    .bind(format!("order.signed:dup:{order_no}"))
    .bind(format!("order.signed:{order_no}"))
    .execute(&fx.pool)
    .await
    .expect("投重复事件");
    fx.run_outbox().await;
    assert_eq!(
        fx.notification_count(order_id, "order_signed").await,
        1,
        "重复事件不得多发通知"
    );
    assert_eq!(
        fx.untouched_count(order_id).await,
        4,
        "重复事件不得重复留痕"
    );
    assert_eq!(
        fx.outbox_status(&format!("order.signed:dup:{order_no}"))
            .await
            .0,
        "done"
    );

    // ---------- 通知失败不回滚业务：缺 customer_id 的事件重试，业务事实不变 ----------
    let order_status_before: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单状态");
    assert_eq!(order_status_before, "completed");
    sqlx::query(
        "INSERT INTO outbox_events (event_type, aggregate_type, aggregate_id, payload, dedupe_key)
         VALUES ('delivery.started', 'delivery_task', $1, '{}'::jsonb, $2)",
    )
    .bind(task_id)
    .bind(format!("bad-delivery-started-{tag}"))
    .execute(&fx.pool)
    .await
    .expect("投坏事件");
    let worker = fx
        .state
        .outbox_worker(Arc::new(b2b_app::worker::dispatcher(&fx.state)));
    let handled = worker.run_once().await.expect("处理坏事件");
    assert_eq!(handled, 1, "坏事件应被认领处理");
    let (bad_status, bad_attempts) = fx
        .outbox_status(&format!("bad-delivery-started-{tag}"))
        .await;
    assert_ne!(bad_status, "done", "缺字段事件不得被标记完成");
    assert!(bad_attempts >= 1, "失败事件应累加 attempts");
    let order_status_after: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单状态");
    assert_eq!(order_status_after, "completed", "通知失败不得回滚业务");
    assert_eq!(
        fx.notifications(order_id).await.len(),
        4,
        "失败事件不得写通知"
    );

    cleanup(&fx.pool, &tag).await;
}
