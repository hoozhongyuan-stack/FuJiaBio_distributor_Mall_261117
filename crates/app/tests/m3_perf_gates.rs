//! M3 §5.10 延迟门禁（独立二进制 + 串行采样 + 真实 PostgreSQL）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_perf_gates -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 口径（评审 B2/N5）：
//! - 本文件只有延迟门禁一个用例，单独成 CI step，不与 U107–U115 重并发用例同二进制并行；
//! - 延迟统计只计 2xx 服务响应；409/422 业务拒绝单独计数，不混入 P95；
//! - 每个场景显式断言 2xx 样本数、P95 阈值（出库 ≤800ms、打印视图 ≤300ms、
//!   抢单 ≤500ms、签收 ≤800ms）与非预期错误率 <0.1%；
//! - 100 并发抢单容量结论由部署环境 50/100/200×15min 压测产出；本文件是单请求服务延迟门禁。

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
use tower::ServiceExt;

#[path = "support/reconciliation.rs"]
mod reconciliation;

use reconciliation::assert_reconciliation_clean;

const PASSWORD: &str = "M3-perf-gates-pass";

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
    courier: CourierFixture,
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
                     '客户甲收货人', '13900004444', '深圳市南山区 M3 路 44 号')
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

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 16).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M15 延迟仓', false)
         RETURNING id",
    )
    .bind(format!("M15PWH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M15P分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3啤酒 330ml', $2, 'on') RETURNING id",
    )
    .bind(format!("M15PPT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '330ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M15PSKU{tag}"))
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
    // 20 单 × 120 瓶 = 2400 瓶；期初 5000 瓶 / 16250 元（3.25 元/瓶）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 5000, 0, 16250)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 5000, 16250, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种期初流水");

    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_perf_customer_{tag}"))
            .bind(format!("133{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M15PKH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M15P 客户{tag}"))
    .bind(format!("133{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, true)
         RETURNING id",
    )
    .bind(format!("M3-perf-group-{tag}"))
    .bind(vec![
        "print.execute".to_owned(),
        "order.edit".to_owned(),
        "order.view".to_owned(),
        "outbound.confirm".to_owned(),
        "delivery.manage".to_owned(),
        "collection.confirm".to_owned(),
        "receipt.confirm".to_owned(),
        "cost.view".to_owned(),
    ])
    .fetch_one(&pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_perf_staff_{tag}");
    let staff_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_perf_staff_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种员工用户");
    let staff_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(staff_user_id)
    .bind(format!("M3P15{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种员工身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(staff_identity_id)
    .bind(&login_name)
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(&pool)
    .await
    .expect("种员工凭据");

    let courier_token = format!("m3-perf-{tag}-courier");
    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_perf_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("PS15P{tag}C"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, '延迟配送员', $2) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(format!("132{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员档案");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(courier_user_id)
    .bind(session_token_hash(&courier_token))
    .bind(courier_identity_id)
    .execute(&pool)
    .await
    .expect("种配送员会话");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &login_name).await;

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
        courier: CourierFixture {
            courier_id,
            token: courier_token,
        },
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
               (SELECT id FROM warehouses WHERE code = 'M15PWH{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M15PWH{tag}')"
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
               (SELECT id FROM customers WHERE company_name = 'M15P 客户{tag}')"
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
        format!(
            "DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_perf\\_staff\\_%{tag}%'"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M15P 客户{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-perf-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M15PSKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M15PSKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M15PPT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M15P分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M15PWH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// §5.10 延迟门禁：只统计 2xx 服务延迟（409/422 单独计数），每个场景显式断言样本数与 P95。
#[tokio::test]
#[ignore]
async fn section_5_10_latency_gates() {
    let tag = format!("15p{}", run_suffix());
    let fx = fixture(&tag).await;
    let mut unexpected = 0_i64;
    let mut business_rejected = 0_i64;
    let mut total_requests = 0_i64;

    // 确认出库：20 单顺序出库（每单 120 瓶，期初 5000 瓶足够）。
    let mut outbound_latencies = Vec::new();
    for index in 0..20 {
        let order = fx
            .seed_order_base(&format!("o{index}"), "pending_outbound", "cod", 48_000, 0)
            .await;
        fx.lock_reservation(order.order_id, 120).await;
        let started = Instant::now();
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/orders/{}/outbound", order.order_no),
            &fx.staff,
            &format!("m3-{tag}-out-{index}"),
            None,
        )
        .await;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        total_requests += 1;
        match status {
            StatusCode::OK => outbound_latencies.push(elapsed),
            StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY => business_rejected += 1,
            _ => {
                unexpected += 1;
                eprintln!("出库延迟样本失败：{body}");
            }
        }
    }
    assert_eq!(outbound_latencies.len(), 20, "出库 2xx 样本数必须为 20");
    let outbound_p95 = p95_ms(outbound_latencies);
    assert!(
        outbound_p95 <= 800.0,
        "确认出库 P95 应 ≤800ms，实际 {outbound_p95:.1}ms"
    );

    // 打印视图：对一单先建送货单，再测 30 次 GET。
    let print_order = fx
        .seed_order_base("p", "pending_print", "cod", 48_000, 0)
        .await;
    let (status, note) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/delivery-note", print_order.order_no),
        &fx.staff,
        &format!("m3-{tag}-note"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建送货单失败：{note}");
    let mut print_latencies = Vec::new();
    for _ in 0..30 {
        let started = Instant::now();
        let (status, body) = get(
            &fx.router,
            &format!("/api/v1/orders/{}/delivery-note", print_order.order_no),
            &fx.staff,
        )
        .await;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        total_requests += 1;
        match status {
            StatusCode::OK => print_latencies.push(elapsed),
            StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY => business_rejected += 1,
            _ => {
                unexpected += 1;
                eprintln!("打印视图延迟样本失败：{body}");
            }
        }
    }
    assert_eq!(print_latencies.len(), 30, "打印视图 2xx 样本数必须为 30");
    let print_p95 = p95_ms(print_latencies);
    assert!(
        print_p95 <= 300.0,
        "打印视图 P95 应 ≤300ms，实际 {print_p95:.1}ms"
    );

    // 抢单：30 个独立待抢单任务顺序抢单（每个请求都应 2xx，测单请求服务延迟）。
    let mut grab_latencies = Vec::new();
    for index in 0..30 {
        let order = fx
            .seed_order_base(&format!("g{index}"), "pending_grab", "cod", 48_000, 0)
            .await;
        let task_no = fx
            .seed_task(order.order_id, &format!("g{index}"), "pending_grab", None)
            .await;
        let started = Instant::now();
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/delivery-tasks/{task_no}/grab"),
            &fx.courier.token,
            &format!("m3-{tag}-grab-{index}"),
            Some(json!({})),
        )
        .await;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        total_requests += 1;
        match status {
            StatusCode::OK => grab_latencies.push(elapsed),
            StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY => business_rejected += 1,
            _ => {
                unexpected += 1;
                eprintln!("抢单延迟样本失败：{body}");
            }
        }
    }
    assert_eq!(grab_latencies.len(), 30, "抢单 2xx 样本数必须为 30");
    let grab_p95 = p95_ms(grab_latencies);
    assert!(
        grab_p95 <= 500.0,
        "抢单 P95 应 ≤500ms，实际 {grab_p95:.1}ms"
    );

    // 签收：16 单顺序签收（COD 全量，含代收行生成）。
    let mut sign_latencies = Vec::new();
    for index in 0..16 {
        let order = fx
            .seed_order_base(&format!("s{index}"), "delivering", "cod", 48_000, 0)
            .await;
        let task_no = fx
            .seed_task(
                order.order_id,
                &format!("s{index}"),
                "delivering",
                Some(fx.courier.courier_id),
            )
            .await;
        let started = Instant::now();
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/delivery-tasks/{task_no}/sign"),
            &fx.courier.token,
            &format!("m3-{tag}-sign-{index}"),
            Some(json!({
                "signer_name": "客户甲收货人",
                "items": [{"order_item_id": order.order_item_id, "qty_received": 10}],
                "recovery_items": [],
                "actual_collected_cent": 48_000,
                "pay_channel": "cash",
            })),
        )
        .await;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        total_requests += 1;
        match status {
            StatusCode::OK => sign_latencies.push(elapsed),
            StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY => business_rejected += 1,
            _ => {
                unexpected += 1;
                eprintln!("签收延迟样本失败：{body}");
            }
        }
    }
    assert_eq!(sign_latencies.len(), 16, "签收 2xx 样本数必须为 16");
    let sign_p95 = p95_ms(sign_latencies);
    assert!(
        sign_p95 <= 800.0,
        "签收 P95 应 ≤800ms，实际 {sign_p95:.1}ms"
    );

    let error_rate = unexpected as f64 / total_requests as f64;
    assert_eq!(business_rejected, 0, "顺序门禁不应出现 409/422 业务拒绝");
    assert!(
        error_rate < 0.001,
        "非预期错误率应 <0.1%，实际 {error_rate}（{unexpected}/{total_requests}）"
    );
    println!(
        "§5.10 延迟门禁（2xx 服务延迟，409/422 不计入；隔离二进制顺序采样）：出库 n=20 P95={outbound_p95:.1}ms（≤800）/ 打印视图 n=30 P95={print_p95:.1}ms（≤300）/ 抢单 n=30 P95={grab_p95:.1}ms（≤500）/ 签收 n=16 P95={sign_p95:.1}ms（≤800）/ 业务拒绝={business_rejected} / 非预期错误率={error_rate:.4}%（{unexpected}/{total_requests}）"
    );

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "perf-gates").await;
    cleanup(&fx.pool, &tag).await;
}
