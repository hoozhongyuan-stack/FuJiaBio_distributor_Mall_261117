//! M3-15 并发正确性与性能门禁（U107–U114 + M3 §5.10 延迟门禁，真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_concurrency -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖：
//! - U107：100 名配送员并发抢 1 单，恰 1 人成功，其余 409 且顶层带
//!   `current_status` + `allowed_actions`；成功(2xx) 与 409 排队延迟分开统计并显式断言
//!   （本用例为应用级串行化验证，非容量结论；容量压测见 scripts/perf/m3_tiers.js 与部署环境）；
//! - U108：派单与发布并发，只允许一方成功；
//! - U109：接受与撤回并发，恰一方成功、终态唯一；
//! - U110：10 个并发出库（不同幂等键）只扣减一次；
//! - U111：10 个并发签收只落 1 条签收/代收/outbox/审计；
//! - U112：5 个并发创建打印任务只允许 1 个 `pending`；
//! - U113：签收与取消验收并发，只有一方推进订单且不双回补（对称断言，不依赖 sleep 定序）；
//! - U114：出库与创建取消单并发，库存与单据始终一致（对称断言 + 确定性 409 分支）；
//! - U115：同一幂等键重复出库 5 次返回同一出库单、库存只减一次；
//! - 每个用例收尾执行 §5.9 账实核对共享助手（support/reconciliation.rs）；
//! - §5.10 单请求延迟门禁已拆到独立二进制 `m3_perf_gates.rs`（不与本文件重并发用例并行）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use tower::ServiceExt;

#[path = "support/reconciliation.rs"]
mod reconciliation;

use reconciliation::assert_reconciliation_clean;

const PASSWORD: &str = "M3-concurrency-pass";

struct CourierFixture {
    courier_id: i64,
    token: String,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    sku_id: i64,
    box_unit_id: i64,
    staff: String,
    couriers: Vec<CourierFixture>,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

impl Fixture {
    async fn seed_order_base(
        &self,
        suffix: &str,
        status: &str,
        payment_method: &str,
        payable_cent: i64,
        paid_cent: i64,
    ) -> SeededOrder {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, $3, $3, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .bind(payable_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, $6, $7, $8, $8, $9,
                     '客户甲收货人', '13900003333', '深圳市南山区 M3 路 33 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.customer_user_id)
        .bind(self.warehouse_id)
        .bind(payment_method)
        .bind(status)
        .bind(payable_cent)
        .bind(paid_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
                     4800, 'base', 48000, 48000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        SeededOrder {
            order_no,
            order_id,
            order_item_id,
        }
    }

    async fn lock_reservation(&self, order_id: i64, qty: i64) {
        sqlx::query(
            "UPDATE stock_balances SET reserved = reserved + $3
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(qty)
        .execute(&self.pool)
        .await
        .expect("抬锁定数");
        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
             VALUES ($1, $2, 'reserve', 0, $3, 'order', $4)",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(qty)
        .bind(order_id)
        .execute(&self.pool)
        .await
        .expect("种锁定流水");
        sqlx::query(
            "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
             VALUES ($1, $2, $3, $4, 'active')",
        )
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(qty)
        .execute(&self.pool)
        .await
        .expect("种预留");
    }

    async fn seed_task(
        &self,
        order_id: i64,
        suffix: &str,
        status: &str,
        courier_id: Option<i64>,
    ) -> String {
        let task_no = format!("PS2026{}{suffix}", self.tag);
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, grab_published_at,
                started_at)
             VALUES ($1, $2, $3, $4, $5,
                     CASE WHEN $4 = 'pending_grab' THEN now() ELSE NULL END,
                     CASE WHEN $4 IN ('delivering', 'completed') THEN now() ELSE NULL END)",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(status)
        .bind(courier_id)
        .execute(&self.pool)
        .await
        .expect("种配送任务");
        task_no
    }

    /// 种送货单 + active 版本（不建打印任务，供 U112 并发建任务用）。
    async fn seed_note(&self, order_id: i64, suffix: &str) -> String {
        let note_no = format!("SH2026{}{suffix}", self.tag);
        let note_id: i64 = sqlx::query_scalar(
            "INSERT INTO delivery_notes (note_no, order_id, status)
             VALUES ($1, $2, 'active') RETURNING id",
        )
        .bind(&note_no)
        .bind(order_id)
        .fetch_one(&self.pool)
        .await
        .expect("种送货单");
        sqlx::query(
            "INSERT INTO delivery_note_versions (note_id, version_no, status, snapshot, page_total)
             VALUES ($1, 1, 'active', '{}'::jsonb, 1)",
        )
        .bind(note_id)
        .execute(&self.pool)
        .await
        .expect("种版本");
        note_no
    }

    async fn outbound_via_api(&self, order: &SeededOrder, key_suffix: &str) -> Value {
        let (status, body) = post(
            &self.router,
            &format!("/api/v1/orders/{}/outbound", order.order_no),
            &self.staff,
            &format!("m3-{}-out-{key_suffix}", self.tag),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "出库失败：{body}");
        body
    }

    async fn assign_and_start(&self, task_no: &str, courier: &CourierFixture, suffix: &str) {
        let (status, assigned) = post(
            &self.router,
            &format!("/api/v1/delivery-tasks/{task_no}/assign"),
            &self.staff,
            &format!("m3-{}-assign-{suffix}", self.tag),
            Some(json!({"courier_id": courier.courier_id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "派单失败：{assigned}");
        let (status, started) = post(
            &self.router,
            &format!("/api/v1/delivery-tasks/{task_no}/start"),
            &courier.token,
            &format!("m3-{}-start-{suffix}", self.tag),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");
    }

    async fn stock_row(&self) -> (i64, i64, String) {
        sqlx::query_as(
            "SELECT on_hand, reserved, cost_value::text FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("读库存")
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
    }

    async fn task_row(&self, task_no: &str) -> (String, Option<i64>) {
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(task_no)
            .fetch_one(&self.pool)
            .await
            .expect("读任务")
    }

    async fn outbound_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outbounds WHERE order_id = $1 AND kind = 'sale'")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读出库单数")
    }

    async fn task_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM delivery_tasks WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读任务数")
    }

    async fn pending_transfer_count(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM transfer_requests r
               JOIN delivery_tasks t ON t.id = r.task_id
              WHERE t.task_no = $1 AND r.status = 'pending'",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读待确认转单")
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

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", key);
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("构造请求"),
        None => builder.body(Body::empty()).expect("构造请求"),
    };
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post_owned(
    router: Router,
    uri: String,
    token: String,
    key: String,
    body: Option<Value>,
) -> (StatusCode, Value) {
    post(&router, &uri, &token, &key, body).await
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

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

fn p95_ms(mut samples: Vec<f64>) -> f64 {
    assert!(!samples.is_empty(), "延迟样本不能为空");
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((samples.len() as f64 * 0.95).ceil() as usize).saturating_sub(1);
    samples[index.min(samples.len() - 1)]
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

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, true)
         RETURNING id",
    )
    .bind(format!("M3-concurrency-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_conc_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_conc_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3C15{suffix}{tag}"))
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
    login_name
}

async fn add_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let token = format!("m3-conc-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_conc_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS15C{tag}C{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("并发配送员{index}"))
    .bind(format!("135{tag}{index}"))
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
    CourierFixture { courier_id, token }
}

async fn fixture(tag: &str, courier_count: usize) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter_pool = if courier_count >= 100 { 64 } else { 16 };
    let adapter = Arc::new(
        PgAdapter::connect(&url, adapter_pool)
            .await
            .expect("连接测试库"),
    );
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M15 并发仓', false)
         RETURNING id",
    )
    .bind(format!("M15CWH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M15C分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3啤酒 330ml', $2, 'on') RETURNING id",
    )
    .bind(format!("M15CPT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '330ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M15CSKU{tag}"))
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
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 1000, 0, 3250)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 1000, 3250, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种期初流水");

    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_conc_customer_{tag}"))
            .bind(format!("134{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M15CKH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M15C 客户{tag}"))
    .bind(format!("134{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let full_login = add_staff(
        &pool,
        tag,
        "full",
        vec![
            "print.execute".to_owned(),
            "order.edit".to_owned(),
            "order.view".to_owned(),
            "outbound.confirm".to_owned(),
            "delivery.manage".to_owned(),
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
            "cost.view".to_owned(),
        ],
    )
    .await;
    let mut couriers = Vec::with_capacity(courier_count);
    for index in 0..courier_count {
        couriers.push(add_courier(&pool, tag, index).await);
    }

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &full_login).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_user_id,
        sku_id,
        box_unit_id,
        staff,
        couriers,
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
            "DELETE FROM paper_receipts WHERE note_id IN
               (SELECT n.id FROM delivery_notes n JOIN orders o ON o.id = n.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM print_jobs WHERE note_version_id IN
               (SELECT v.id FROM delivery_note_versions v
                  JOIN delivery_notes n ON n.id = v.note_id
                  JOIN orders o ON o.id = n.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_note_versions WHERE note_id IN
               (SELECT n.id FROM delivery_notes n JOIN orders o ON o.id = n.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_notes WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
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
            "DELETE FROM cancellations WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM refunds WHERE order_id IN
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
            "DELETE FROM reservations WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM stock_movements WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M15CWH{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M15CWH{tag}')"
        ),
        format!(
            "DELETE FROM outbound_items WHERE outbound_id IN
               (SELECT id FROM outbounds WHERE order_id IN
                  (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM outbounds WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M15C 客户{tag}')"
        ),
        format!("DELETE FROM idempotency_keys WHERE key LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_conc\\_%{tag}%'"),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M15C 客户{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-concurrency-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M15CSKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M15CSKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M15CPT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M15C分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M15CWH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// U107：100 名配送员并发抢 1 单，恰 1 人成功，其余 409 带顶层状态与动作。
///
/// 延迟口径（评审 B2/N5/复评）：100 并发只 1 个 2xx，故称「成功请求耗时」（非 P95）并
/// 显式断言 ≤500ms；99 个 409 的排队延迟单独统计 P95 并断言 ≤500ms（不计入服务延迟）。
/// 本用例验证应用级串行化，容量结论由部署环境分档压测产出。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn u107_concurrent_grab_single_winner() {
    let tag = format!("15c1{}", run_suffix());
    let fx = fixture(&tag, 100).await;
    let order = fx
        .seed_order_base("a", "pending_grab", "cod", 48_000, 0)
        .await;
    let task_no = fx
        .seed_task(order.order_id, "a", "pending_grab", None)
        .await;

    // 夹具预热（评审 B2/N5）：100 次并发只读大厅查询，预热适配器连接池与运行时，
    // 避免把首次建连风暴计入 100 并发抢单成功请求的服务延迟。
    let warm_token = fx.couriers[0].token.clone();
    let mut warm_set = JoinSet::new();
    for _ in 0..100 {
        let router = fx.router.clone();
        let token = warm_token.clone();
        warm_set.spawn(async move {
            get(&router, "/api/v1/delivery-tasks?scope=pool", &token)
                .await
                .0
        });
    }
    while let Some(result) = warm_set.join_next().await {
        assert_eq!(
            result.expect("预热任务不得 panic"),
            StatusCode::OK,
            "连接池预热查询失败"
        );
    }

    // 二次预热：对一张一次性任务跑一次 100 并发抢单（不计量），预热抢单语句缓存与行锁路径，
    // 使后续计量轮更稳定；该任务同样被 §5.9 收尾核对覆盖。
    let warm_order = fx
        .seed_order_base("warm", "pending_grab", "cod", 48_000, 0)
        .await;
    let warm_task_no = fx
        .seed_task(warm_order.order_id, "warm", "pending_grab", None)
        .await;
    let mut warm_grab = JoinSet::new();
    for (index, courier) in fx.couriers.iter().enumerate() {
        let router = fx.router.clone();
        let token = courier.token.clone();
        let uri = format!("/api/v1/delivery-tasks/{warm_task_no}/grab");
        let key = format!("m3-{tag}-warm-grab-{index}");
        warm_grab.spawn(async move { post_owned(router, uri, token, key, Some(json!({}))).await });
    }
    let mut warm_ok = 0;
    let mut warm_conflict = 0;
    while let Some(result) = warm_grab.join_next().await {
        match result.expect("抢单预热任务不得 panic").0 {
            StatusCode::OK => warm_ok += 1,
            StatusCode::CONFLICT => warm_conflict += 1,
            other => panic!("U107 预热轮非预期状态码 {other}"),
        }
    }
    assert_eq!(
        (warm_ok, warm_conflict),
        (1, 99),
        "U107 预热轮也应 1 成功 99 冲突"
    );

    let mut set = JoinSet::new();
    for (index, courier) in fx.couriers.iter().enumerate() {
        let router = fx.router.clone();
        let token = courier.token.clone();
        let uri = format!("/api/v1/delivery-tasks/{task_no}/grab");
        let key = format!("m3-{tag}-grab-{index}");
        set.spawn(async move {
            let started = Instant::now();
            let (status, body) = post_owned(router, uri, token, key, Some(json!({}))).await;
            (
                index,
                status,
                body,
                started.elapsed().as_secs_f64() * 1000.0,
            )
        });
    }

    let mut winners = Vec::new();
    let mut conflicts = 0;
    let mut success_latencies = Vec::new();
    let mut conflict_latencies = Vec::new();
    while let Some(result) = set.join_next().await {
        let (index, status, body, elapsed_ms) = result.expect("并发任务不得 panic");
        match status {
            StatusCode::OK => {
                success_latencies.push(elapsed_ms);
                winners.push(index);
            }
            StatusCode::CONFLICT => {
                assert_eq!(body["code"], "STATE_CONFLICT");
                assert!(body["current_status"].is_string());
                assert!(body["allowed_actions"].is_array());
                conflict_latencies.push(elapsed_ms);
                conflicts += 1;
            }
            other => panic!("U107 非预期状态码 {other}：{body}"),
        }
    }
    assert_eq!(winners.len(), 1, "100 人抢 1 单只能 1 人成功");
    assert_eq!(conflicts, 99, "其余 99 人应 409");
    let winner = &fx.couriers[winners[0]];
    let (task_status, task_courier) = fx.task_row(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(task_courier, Some(winner.courier_id));
    assert_eq!(fx.order_status(&order.order_no).await, "pending_delivery");
    assert_eq!(
        success_latencies.len(),
        1,
        "100 并发只允许 1 个成功请求样本"
    );
    let winner_latency_ms = success_latencies[0];
    let conflict_p95 = p95_ms(conflict_latencies);
    assert!(
        winner_latency_ms <= 500.0,
        "U107 100 并发抢单成功请求耗时应 ≤500ms，实际 {winner_latency_ms:.1}ms（409 排队 P95={conflict_p95:.1}ms 单列不计入服务延迟）"
    );
    assert!(
        conflict_p95 <= 500.0,
        "U107 100 并发抢单 409 排队 P95 应 ≤500ms，实际 {conflict_p95:.1}ms"
    );
    println!(
        "U107：100 并发抢单 1 成功 / 99 冲突；成功请求耗时={winner_latency_ms:.1}ms（≤500）/ 409 排队 P95={conflict_p95:.1}ms（≤500，单列不计入服务延迟）"
    );

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "concurrency-u107").await;
    cleanup(&fx.pool, &tag).await;
}

/// U108 + U109：派单 vs 发布、接受 vs 撤回并发，均恰一方成功。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn u108_u109_delivery_races_have_single_winner() {
    let tag = format!("15c2{}", run_suffix());
    let fx = fixture(&tag, 2).await;
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];

    // U108：派单与发布并发。
    let order_a = fx
        .seed_order_base("a", "pending_assign", "cod", 48_000, 0)
        .await;
    let task_a = fx
        .seed_task(order_a.order_id, "a", "pending_assign", None)
        .await;
    let publish = post_owned(
        fx.router.clone(),
        format!("/api/v1/delivery-tasks/{task_a}/publish"),
        fx.staff.clone(),
        format!("m3-{tag}-publish"),
        Some(json!({})),
    );
    let assign = post_owned(
        fx.router.clone(),
        format!("/api/v1/delivery-tasks/{task_a}/assign"),
        fx.staff.clone(),
        format!("m3-{tag}-assign"),
        Some(json!({"courier_id": e.courier_id})),
    );
    let ((publish_status, publish_body), (assign_status, assign_body)) =
        tokio::join!(publish, assign);
    let successes =
        i32::from(publish_status == StatusCode::OK) + i32::from(assign_status == StatusCode::OK);
    assert_eq!(
        successes, 1,
        "U108 只能一方成功：发布={publish_body} 派单={assign_body}"
    );
    let loser = if publish_status == StatusCode::OK {
        assign_body
    } else {
        publish_body
    };
    assert_eq!(loser["code"], "STATE_CONFLICT");
    assert!(loser["current_status"].is_string());
    assert!(loser["allowed_actions"].is_array());
    let (task_status, task_courier) = fx.task_row(&task_a).await;
    match task_status.as_str() {
        "pending_grab" => assert_eq!(task_courier, None, "待抢单不得已有责任人"),
        "pending_delivery" => assert_eq!(task_courier, Some(e.courier_id)),
        other => panic!("U108 非预期任务状态 {other}"),
    }
    assert_eq!(fx.order_status(&order_a.order_no).await, task_status);

    // U109：接受与撤回并发。
    let order_b = fx
        .seed_order_base("b", "pending_delivery", "cod", 48_000, 0)
        .await;
    let task_b = fx
        .seed_task(
            order_b.order_id,
            "b",
            "pending_delivery",
            Some(e.courier_id),
        )
        .await;
    let (status, request) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_b}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply"),
        Some(json!({"to_courier_id": f.courier_id, "reason": "并发测试"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请转单失败：{request}");
    let request_id = request["request_id"].as_i64().expect("request_id");
    let accept = post_owned(
        fx.router.clone(),
        format!("/api/v1/transfer-requests/{request_id}/accept"),
        f.token.clone(),
        format!("m3-{tag}-accept"),
        Some(json!({})),
    );
    let withdraw = post_owned(
        fx.router.clone(),
        format!("/api/v1/transfer-requests/{request_id}/reject"),
        e.token.clone(),
        format!("m3-{tag}-withdraw"),
        Some(json!({})),
    );
    let ((accept_status, accept_body), (withdraw_status, withdraw_body)) =
        tokio::join!(accept, withdraw);
    let wins =
        i32::from(accept_status == StatusCode::OK) + i32::from(withdraw_status == StatusCode::OK);
    assert_eq!(wins, 1, "U109 接受与撤回只允许一方成功");
    let row_status: String =
        sqlx::query_scalar("SELECT status FROM transfer_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读转单状态");
    let (task_status, task_courier) = fx.task_row(&task_b).await;
    if accept_status == StatusCode::OK {
        assert_eq!(withdraw_status, StatusCode::CONFLICT, "{withdraw_body}");
        assert_eq!(row_status, "accepted");
        assert_eq!(task_courier, Some(f.courier_id));
        assert_eq!(accept_body["courier_id"], f.courier_id);
    } else {
        assert_eq!(accept_status, StatusCode::CONFLICT, "{accept_body}");
        assert_eq!(row_status, "withdrawn");
        assert_eq!(task_courier, Some(e.courier_id));
        assert_eq!(withdraw_body["status"], "withdrawn");
    }
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(fx.pending_transfer_count(&task_b).await, 0);

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(
        &fx.pool,
        fx.warehouse_id,
        &order_like,
        "concurrency-u108-u109",
    )
    .await;
    cleanup(&fx.pool, &tag).await;
}

/// U110 / U114 / U115：出库并发、出库 vs 取消创建、同键重复出库。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn u110_u114_u115_outbound_and_cancel_races() {
    let tag = format!("15c3{}", run_suffix());
    let fx = fixture(&tag, 1).await;

    // U110：10 个并发出库（不同幂等键），只成功 1 个、库存只减一次。
    let order_a = fx
        .seed_order_base("a", "pending_outbound", "cod", 48_000, 0)
        .await;
    fx.lock_reservation(order_a.order_id, 120).await;
    let mut set = JoinSet::new();
    for index in 0..10 {
        let router = fx.router.clone();
        let staff = fx.staff.clone();
        let uri = format!("/api/v1/orders/{}/outbound", order_a.order_no);
        let key = format!("m3-{tag}-out-{index}");
        set.spawn(async move { post_owned(router, uri, staff, key, None).await });
    }
    let mut ok = 0;
    let mut conflict = 0;
    while let Some(result) = set.join_next().await {
        let (status, body) = result.expect("并发任务不得 panic");
        match status {
            StatusCode::OK => ok += 1,
            StatusCode::CONFLICT => {
                assert_eq!(body["code"], "STATE_CONFLICT");
                assert!(body["current_status"].is_string());
                assert!(body["allowed_actions"].is_array());
                conflict += 1;
            }
            other => panic!("U110 非预期状态码 {other}：{body}"),
        }
    }
    assert_eq!((ok, conflict), (1, 9), "U110 应 1 成功 9 冲突");
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));
    assert_eq!(fx.outbound_count(order_a.order_id).await, 1);
    assert_eq!(fx.task_count(order_a.order_id).await, 1);
    let movement_kinds: i64 = sqlx::query_scalar(
        "SELECT
           (SELECT count(*) FROM stock_movements
             WHERE ref_type = 'order' AND ref_id = $1 AND kind = 'consume')
         + (SELECT count(*) FROM stock_movements m
              JOIN outbound_items oi ON oi.id = m.ref_id AND m.ref_type = 'outbound_item'
              JOIN outbounds ob ON ob.id = oi.outbound_id
             WHERE ob.order_id = $1 AND m.kind = 'sale_out')",
    )
    .bind(order_a.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读出库流水");
    assert_eq!(movement_kinds, 2, "每个出库只应 sale_out + consume 各一条");

    // U114 并发轮：出库与创建取消单同时发起（不依赖 sleep 定序）。
    // 出库必成功（取消不改订单）；取消可能 201（出库先提交）或 409 CANCELLATION_NOT_ALLOWED
    // （未出库时先拿到订单锁），两种结果都断言终态与库存一致。
    let order_b = fx
        .seed_order_base("b", "pending_outbound", "cod", 48_000, 0)
        .await;
    fx.lock_reservation(order_b.order_id, 120).await;
    let cancel_body = json!({
        "reason": "客户临时取消",
        "items": [{"order_item_id": order_b.order_item_id, "qty": 10}],
        "collected_handling": null,
    });
    let outbound = post_owned(
        fx.router.clone(),
        format!("/api/v1/orders/{}/outbound", order_b.order_no),
        fx.staff.clone(),
        format!("m3-{tag}-out-b"),
        None,
    );
    let cancel = post_owned(
        fx.router.clone(),
        format!("/api/v1/orders/{}/cancellations", order_b.order_no),
        fx.staff.clone(),
        format!("m3-{tag}-cancel-b"),
        Some(cancel_body.clone()),
    );
    let ((out_status, out_body), (cancel_status, cancel_resp)) = tokio::join!(outbound, cancel);
    assert_eq!(out_status, StatusCode::OK, "U114 出库失败：{out_body}");
    let inbound_b = match cancel_status {
        StatusCode::CREATED => cancel_resp["return_inbound_no"]
            .as_str()
            .expect("return_inbound_no")
            .to_owned(),
        StatusCode::CONFLICT => {
            assert_eq!(cancel_resp["code"], "CANCELLATION_NOT_ALLOWED");
            assert_eq!(cancel_resp["current_status"], "pending_outbound");
            assert_eq!(cancel_resp["allowed_actions"], json!(["cancel"]));
            let (status, retry) = post(
                &fx.router,
                &format!("/api/v1/orders/{}/cancellations", order_b.order_no),
                &fx.staff,
                &format!("m3-{tag}-cancel-b-retry"),
                Some(cancel_body),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "出库后重试创建应 201：{retry}");
            retry["return_inbound_no"]
                .as_str()
                .expect("return_inbound_no")
                .to_owned()
        }
        other => panic!("U114 取消创建非预期状态 {other}：{cancel_resp}"),
    };
    assert_eq!(fx.stock_row().await, (760, 0, "2470.00000000".to_owned()));
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_b}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept-b"),
        Some(json!({
            "items": [{
                "order_item_id": order_b.order_item_id,
                "qty_received": 10,
                "qty_restock": 10,
                "qty_damaged": 0
            }],
            "remark": "仓库验收"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "U114 并发轮验收失败：{accepted}");
    assert_eq!(fx.order_status(&order_b.order_no).await, "closed");
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));

    // U114 确定性分支：未出库先创建取消单 → 409，随后出库 200，重试创建 201。
    let order_c = fx
        .seed_order_base("c", "pending_outbound", "cod", 48_000, 0)
        .await;
    fx.lock_reservation(order_c.order_id, 120).await;
    let cancel_body_c = json!({
        "reason": "客户临时取消",
        "items": [{"order_item_id": order_c.order_item_id, "qty": 10}],
        "collected_handling": null,
    });
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order_c.order_no),
        &fx.staff,
        &format!("m3-{tag}-cancel-c"),
        Some(cancel_body_c.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "未出库时创建取消单应 409：{conflict}"
    );
    assert_eq!(conflict["code"], "CANCELLATION_NOT_ALLOWED");
    assert_eq!(conflict["current_status"], "pending_outbound");
    assert_eq!(conflict["allowed_actions"], json!(["cancel"]));
    let (status, out_body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/outbound", order_c.order_no),
        &fx.staff,
        &format!("m3-{tag}-out-c"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "U114 出库失败：{out_body}");
    assert_eq!(fx.stock_row().await, (760, 0, "2470.00000000".to_owned()));
    let (status, retry) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order_c.order_no),
        &fx.staff,
        &format!("m3-{tag}-cancel-c-retry"),
        Some(cancel_body_c),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "出库后重试创建应 201：{retry}");
    let inbound_c = retry["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_c}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept-c"),
        Some(json!({
            "items": [{
                "order_item_id": order_c.order_item_id,
                "qty_received": 10,
                "qty_restock": 10,
                "qty_damaged": 0
            }],
            "remark": "仓库验收"
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "U114 确定性分支验收失败：{accepted}"
    );
    assert_eq!(fx.order_status(&order_c.order_no).await, "closed");
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));

    // U115：同一幂等键重复出库 5 次，返回同一出库单、库存只减一次。
    let order_d = fx
        .seed_order_base("d", "pending_outbound", "cod", 48_000, 0)
        .await;
    fx.lock_reservation(order_d.order_id, 120).await;
    let key = format!("m3-{tag}-idem-d");
    let mut outbound_no = None;
    for _ in 0..5 {
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/orders/{}/outbound", order_d.order_no),
            &fx.staff,
            &key,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "U115 幂等重放必须 200：{body}");
        let current = body["outbound_no"]
            .as_str()
            .expect("outbound_no")
            .to_owned();
        match &outbound_no {
            Some(previous) => assert_eq!(previous, &current, "必须返回同一出库单号"),
            None => outbound_no = Some(current),
        }
    }
    assert_eq!(fx.stock_row().await, (760, 0, "2470.00000000".to_owned()));
    assert_eq!(fx.outbound_count(order_d.order_id).await, 1);
    let outbound_items: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbound_items oi
           JOIN outbounds ob ON ob.id = oi.outbound_id
          WHERE ob.order_id = $1",
    )
    .bind(order_d.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读出库明细数");
    assert_eq!(outbound_items, 1, "幂等重放不得新增出库明细");

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(
        &fx.pool,
        fx.warehouse_id,
        &order_like,
        "concurrency-u110-u114-u115",
    )
    .await;
    cleanup(&fx.pool, &tag).await;
}

/// U111 / U112 / U122：并发签收串行化、并发建打印任务单进行中、重复签收幂等。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn u111_u112_u122_sign_and_print_concurrency() {
    let tag = format!("15c4{}", run_suffix());
    let fx = fixture(&tag, 1).await;
    let courier = &fx.couriers[0];

    // U111：10 个并发签收（同参、不同键）全部 200，只落 1 条签收/代收/事件。
    let order = fx
        .seed_order_base("a", "delivering", "cod", 48_000, 0)
        .await;
    let task_no = fx
        .seed_task(order.order_id, "a", "delivering", Some(courier.courier_id))
        .await;
    let mut set = JoinSet::new();
    for index in 0..10 {
        let router = fx.router.clone();
        let token = courier.token.clone();
        let uri = format!("/api/v1/delivery-tasks/{task_no}/sign");
        let key = format!("m3-{tag}-sign-{index}");
        let item = order.order_item_id;
        set.spawn(async move {
            post_owned(
                router,
                uri,
                token,
                key,
                Some(json!({
                    "signer_name": "并发签收",
                    "items": [{"order_item_id": item, "qty_received": 10}],
                    "actual_collected_cent": 48_000,
                    "pay_channel": "cash",
                })),
            )
            .await
        });
    }
    let mut success = 0;
    while let Some(result) = set.join_next().await {
        let (status, body) = result.expect("并发任务不得 panic");
        assert_eq!(status, StatusCode::OK, "并发签收必须幂等 200：{body}");
        success += 1;
    }
    assert_eq!(success, 10);
    let sign_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sign_records s JOIN delivery_tasks t ON t.id = s.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读签收数");
    assert_eq!(sign_count, 1, "只落 1 条签收记录");
    let cash_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_collections c JOIN delivery_tasks t ON t.id = c.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收行");
    assert_eq!(cash_rows, 1);
    let (task_status, task_fee, task_collected): (String, i64, i64) = sqlx::query_as(
        "SELECT status, delivery_fee_cent, collected_cent FROM delivery_tasks WHERE task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务");
    assert_eq!(task_status, "completed");
    assert_eq!(task_fee, 3000, "配送费只写一次");
    assert_eq!(task_collected, 48_000, "代收只写一次");
    let outbox_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE dedupe_key IN ($1, $2)")
            .bind(format!("order.signed:{}", order.order_no))
            .bind(format!("delivery.signed:{task_no}"))
            .fetch_one(&fx.pool)
            .await
            .expect("读 outbox");
    assert_eq!(outbox_count, 2, "order.signed / delivery.signed 各只发一次");

    // U122：已完成后重复签收（不同键）返回首次结果，不再新增代收/费用。
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &courier.token,
        &format!("m3-{tag}-sign-again"),
        Some(json!({
            "signer_name": "并发签收",
            "items": [{"order_item_id": order.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复签收应 200：{replay}");
    assert_eq!(replay["order_status"], "completed");
    let sign_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sign_records s JOIN delivery_tasks t ON t.id = s.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读签收数");
    assert_eq!(sign_count, 1, "重复签收不得新增签收记录");

    // U112：5 个并发创建打印任务，只允许 1 个 pending。
    let order_print = fx
        .seed_order_base("b", "pending_print", "cod", 48_000, 0)
        .await;
    let note_no = fx.seed_note(order_print.order_id, "b").await;
    let mut set = JoinSet::new();
    for index in 0..5 {
        let router = fx.router.clone();
        let staff = fx.staff.clone();
        let uri = format!("/api/v1/delivery-notes/{note_no}/print-jobs");
        let key = format!("m3-{tag}-job-{index}");
        set.spawn(async move {
            post_owned(
                router,
                uri,
                staff,
                key,
                Some(json!({"pages": 1, "is_reprint": false})),
            )
            .await
        });
    }
    let mut created = 0;
    let mut inflight = 0;
    while let Some(result) = set.join_next().await {
        let (status, body) = result.expect("并发任务不得 panic");
        match status {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => {
                assert_eq!(body["code"], "PRINT_JOB_INFLIGHT", "{body}");
                assert_eq!(body["current_status"], "pending");
                assert!(body["allowed_actions"].is_array());
                inflight += 1;
            }
            other => panic!("U112 非预期状态码 {other}：{body}"),
        }
    }
    assert_eq!((created, inflight), (1, 4), "U112 应 1 个 201、4 个 409");
    let pending_jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM print_jobs j
           JOIN delivery_note_versions v ON v.id = j.note_version_id
           JOIN delivery_notes n ON n.id = v.note_id
          WHERE n.note_no = $1 AND j.status = 'pending'",
    )
    .bind(&note_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读进行中打印任务");
    assert_eq!(pending_jobs, 1, "ux_print_jobs_inflight 下仅 1 行 pending");

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(
        &fx.pool,
        fx.warehouse_id,
        &order_like,
        "concurrency-u111-u112-u122",
    )
    .await;
    cleanup(&fx.pool, &tag).await;
}

struct U113Round {
    order: SeededOrder,
    task_no: String,
    cancel_no: String,
    inbound_no: String,
}

fn u113_sign_body(order_item_id: i64) -> Value {
    json!({
        "signer_name": "客户甲收货人",
        "items": [{"order_item_id": order_item_id, "qty_received": 10}],
        "recovery_items": [],
        "actual_collected_cent": 48_000,
        "pay_channel": "cash",
    })
}

fn u113_accept_body(order_item_id: i64) -> Value {
    json!({
        "items": [{
            "order_item_id": order_item_id,
            "qty_received": 10,
            "qty_restock": 10,
            "qty_damaged": 0
        }],
        "remark": "仓库验收"
    })
}

async fn prepare_u113_round(fx: &Fixture, courier: &CourierFixture, suffix: &str) -> U113Round {
    let order = fx
        .seed_order_base(suffix, "pending_outbound", "cod", 48_000, 0)
        .await;
    fx.lock_reservation(order.order_id, 120).await;
    fx.outbound_via_api(&order, suffix).await;
    let task_no: String =
        sqlx::query_scalar("SELECT task_no FROM delivery_tasks WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("出库生成任务");
    fx.assign_and_start(&task_no, courier, suffix).await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order.order_no),
        &fx.staff,
        &format!("m3-{}-cancel-{suffix}", fx.tag),
        Some(json!({
            "reason": "客户临时取消",
            "items": [{"order_item_id": order.order_item_id, "qty": 10}],
            "collected_handling": null,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{created}");
    U113Round {
        cancel_no: created["cancel_no"].as_str().expect("cancel_no").to_owned(),
        inbound_no: created["return_inbound_no"]
            .as_str()
            .expect("return_inbound_no")
            .to_owned(),
        order,
        task_no,
    }
}

async fn verify_u113_sign_win(
    fx: &Fixture,
    round: &U113Round,
    stock_before: &(i64, i64, String),
    accept_status: StatusCode,
    accept_resp: &Value,
) {
    assert_eq!(
        accept_status,
        StatusCode::CONFLICT,
        "签收赢则验收应 409：{accept_resp}"
    );
    assert!(accept_resp["current_status"].is_string());
    assert!(accept_resp["allowed_actions"].is_array());
    assert_eq!(fx.order_status(&round.order.order_no).await, "completed");
    assert_eq!(&fx.stock_row().await, stock_before, "签收赢不得回补库存");
    let cancel_status: String =
        sqlx::query_scalar("SELECT status FROM cancellations WHERE cancel_no = $1")
            .bind(&round.cancel_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读取消单");
    assert_eq!(cancel_status, "cancelled", "签收胜出作废取消单");
    let inbound_status: String =
        sqlx::query_scalar("SELECT status FROM return_inbounds WHERE inbound_no = $1")
            .bind(&round.inbound_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读入库单");
    assert_eq!(inbound_status, "cancelled", "签收胜出作废 pending RT");
    let restock_moves: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stock_movements
          WHERE ref_type = 'return_inbound' AND kind = 'cancel_return_in'
            AND ref_id = (SELECT id FROM return_inbounds WHERE inbound_no = $1)",
    )
    .bind(&round.inbound_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读回补流水");
    assert_eq!(restock_moves, 0, "签收赢不得产生回补流水");
    let (task_status, _) = fx.task_row(&round.task_no).await;
    assert_eq!(task_status, "completed");
}

async fn verify_u113_accept_win(
    fx: &Fixture,
    round: &U113Round,
    stock_before: &(i64, i64, String),
    sign_status: StatusCode,
    sign_resp: &Value,
) {
    assert_eq!(
        sign_status,
        StatusCode::CONFLICT,
        "验收赢则签收应 409：{sign_resp}"
    );
    assert!(sign_resp["current_status"].is_string());
    assert!(sign_resp["allowed_actions"].is_array());
    let (order_status, closed_reason): (String, Option<String>) =
        sqlx::query_as("SELECT status, closed_reason FROM orders WHERE id = $1")
            .bind(round.order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单");
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));
    let stock_after = fx.stock_row().await;
    assert_eq!(stock_after.0, stock_before.0 + 120, "验收回补 120 瓶");
    assert_eq!(stock_after.1, 0);
    let restock: (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(sum(amount_delta), 0)::bigint
           FROM stock_movements
          WHERE warehouse_id = $1
            AND ref_type = 'return_inbound' AND kind = 'cancel_return_in'
            AND ref_id = (SELECT id FROM return_inbounds WHERE inbound_no = $2)",
    )
    .bind(fx.warehouse_id)
    .bind(&round.inbound_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读取消回补流水");
    assert_eq!(restock, (1, 390), "只回补一次 390 元");
    let cancel_status: String =
        sqlx::query_scalar("SELECT status FROM cancellations WHERE cancel_no = $1")
            .bind(&round.cancel_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读取消单");
    assert_eq!(cancel_status, "completed");
    let (task_status, task_courier) = fx.task_row(&round.task_no).await;
    assert_eq!(task_status, "cancelled");
    assert_eq!(task_courier, None);
}

/// U113：签收 vs 取消验收并发，只有一方推进订单，不得双回补。
///
/// 覆盖策略（评审复评）：
/// - 2 轮真并发（无 sleep，按实际赢家对称断言）；
/// - 确定性「签收先手」1 轮（await 签收响应作为同步点，再发验收）；
/// - 确定性「验收先手」1 轮（await 验收响应作为同步点，再发签收）——确保 accept-win 分支必被覆盖。
/// 同步点均为请求完成 await（可控同步原语），不依赖 sleep，不引入 flaky。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn u113_sign_vs_accept_only_one_wins() {
    let tag = format!("15c5{}", run_suffix());
    let fx = fixture(&tag, 1).await;
    let courier = &fx.couriers[0];
    let mut sign_wins = 0;
    let mut accept_wins = 0;

    // 2 轮真并发（不依赖 sleep 定序）。
    for suffix in ["a", "b"] {
        let round = prepare_u113_round(&fx, courier, suffix).await;
        let stock_before = fx.stock_row().await;
        let sign_handle = tokio::spawn(post_owned(
            fx.router.clone(),
            format!("/api/v1/delivery-tasks/{}/sign", round.task_no),
            courier.token.clone(),
            format!("m3-{tag}-sign-{suffix}"),
            Some(u113_sign_body(round.order.order_item_id)),
        ));
        let accept_handle = tokio::spawn(post_owned(
            fx.router.clone(),
            format!("/api/v1/return-inbounds/{}/accept", round.inbound_no),
            fx.staff.clone(),
            format!("m3-{tag}-accept-{suffix}"),
            Some(u113_accept_body(round.order.order_item_id)),
        ));
        let (sign_status, sign_resp) = sign_handle.await.expect("签收任务");
        let (accept_status, accept_resp) = accept_handle.await.expect("验收任务");
        let wins =
            i32::from(sign_status == StatusCode::OK) + i32::from(accept_status == StatusCode::OK);
        assert_eq!(
            wins, 1,
            "U113 并发轮 {suffix} 只允许一方成功：签收={sign_resp} 验收={accept_resp}"
        );
        if sign_status == StatusCode::OK {
            sign_wins += 1;
            verify_u113_sign_win(&fx, &round, &stock_before, accept_status, &accept_resp).await;
        } else {
            accept_wins += 1;
            verify_u113_accept_win(&fx, &round, &stock_before, sign_status, &sign_resp).await;
        }
    }

    // 确定性分支 1：签收先完成（await 同步点），再发起验收 → 签收胜。
    {
        let round = prepare_u113_round(&fx, courier, "c").await;
        let stock_before = fx.stock_row().await;
        let (sign_status, sign_resp) = post_owned(
            fx.router.clone(),
            format!("/api/v1/delivery-tasks/{}/sign", round.task_no),
            courier.token.clone(),
            format!("m3-{tag}-sign-c"),
            Some(u113_sign_body(round.order.order_item_id)),
        )
        .await;
        assert_eq!(
            sign_status,
            StatusCode::OK,
            "确定性签收先手应成功：{sign_resp}"
        );
        let (accept_status, accept_resp) = post_owned(
            fx.router.clone(),
            format!("/api/v1/return-inbounds/{}/accept", round.inbound_no),
            fx.staff.clone(),
            format!("m3-{tag}-accept-c"),
            Some(u113_accept_body(round.order.order_item_id)),
        )
        .await;
        sign_wins += 1;
        verify_u113_sign_win(&fx, &round, &stock_before, accept_status, &accept_resp).await;
    }

    // 确定性分支 2：验收先完成（await 同步点），再发起签收 → 验收胜。
    {
        let round = prepare_u113_round(&fx, courier, "d").await;
        let stock_before = fx.stock_row().await;
        let (accept_status, accept_resp) = post_owned(
            fx.router.clone(),
            format!("/api/v1/return-inbounds/{}/accept", round.inbound_no),
            fx.staff.clone(),
            format!("m3-{tag}-accept-d"),
            Some(u113_accept_body(round.order.order_item_id)),
        )
        .await;
        assert_eq!(
            accept_status,
            StatusCode::OK,
            "确定性验收先手应成功：{accept_resp}"
        );
        let (sign_status, sign_resp) = post_owned(
            fx.router.clone(),
            format!("/api/v1/delivery-tasks/{}/sign", round.task_no),
            courier.token.clone(),
            format!("m3-{tag}-sign-d"),
            Some(u113_sign_body(round.order.order_item_id)),
        )
        .await;
        accept_wins += 1;
        verify_u113_accept_win(&fx, &round, &stock_before, sign_status, &sign_resp).await;
    }

    assert!(sign_wins >= 1, "至少覆盖一次签收胜出分支");
    assert!(accept_wins >= 1, "至少覆盖一次验收胜出分支");
    println!(
        "U113：并发 2 轮 + 确定性签收先手/验收先手各 1 轮；签收胜 {sign_wins} / 验收胜 {accept_wins}（每轮恰一方成功）"
    );

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "concurrency-u113").await;
    cleanup(&fx.pool, &tag).await;
}
