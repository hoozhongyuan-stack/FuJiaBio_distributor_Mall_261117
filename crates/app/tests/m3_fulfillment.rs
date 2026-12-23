//! M3-15 端到端验收：PRD §15.1 第 2–5 步 + M3 §5.9 八条账实核对（真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_fulfillment -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖：
//! - 第 2 步基线：10 箱（120 瓶）、商品 500 元、20 元券、应付 480 元、锁定 120 瓶、可用 2280 瓶；
//! - 第 3 步：三联送货单建单 → 打印任务 → 确认出纸（订单 `pending_outbound`）→ 确认出库
//!   （库存 2280 瓶 / 7410 元、锁定归零、出库成本 390 元、任务自动生成）；
//! - 第 4 步：派单给 A → A 申请转给 B → B 接受 → B 开始配送 → B 签收并代收 480 元
//!   （待上交 480 元、配送费 30 元、提成 20 元、COD 券核销）；
//! - 第 5 步：财务确认 B 上交 480 元 → 待上交归零、客户累计收款仍 480 元；
//!   商品毛利 = 480 − 390 = 90 元，扣提成 20 元与配送费 30 元后 = 40 元；
//! - §5.9 八条账实核对 SQL（按本用例仓库/订单隔离范围执行）全部 0 行。

use std::sync::Arc;
use std::time::Duration;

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

const PASSWORD: &str = "M3-fulfillment-pass";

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
    courier_a: CourierFixture,
    courier_b: CourierFixture,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
    coupon_instance_id: i64,
}

impl Fixture {
    /// 第 2 步后的状态：订单 `pending_print`、COD、500 元商品 / 20 元券 / 应付 480 元，
    /// 锁定 120 瓶，库存 2400 瓶 / 7800 元（均价 3.25 元/瓶）。
    async fn seed_order_after_step2(&self, suffix: &str) -> SeededOrder {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent,
                payable_cent, expires_at)
             VALUES ($1, 'self', $2, 50000, 2000, 48000, now() + interval '1 day')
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
                payment_method, status, goods_amount_cent, discount_cent, payable_cent,
                paid_cent, receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'pending_print',
                     50000, 2000, 48000, 0, '客户甲收货人', '13900001111',
                     '深圳市南山区 M3 路 15 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.customer_user_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        let coupon_id: i64 = sqlx::query_scalar(
            "INSERT INTO coupons
               (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
                per_user_limit, valid_from, valid_to, status)
             VALUES ($1, 'no_threshold', 2000, 0, 10, 9, 1, 1,
                     now() - interval '1 day', now() + interval '30 days', 'active')
             RETURNING id",
        )
        .bind(format!("M3履约券{}", self.tag))
        .fetch_one(&self.pool)
        .await
        .expect("种券");
        let coupon_instance_id: i64 = sqlx::query_scalar(
            "INSERT INTO coupon_instances
               (coupon_id, customer_id, status, source, expires_at, occupied_order_id)
             VALUES ($1, $2, 'occupied', 'self', now() + interval '30 days', $3)
             RETURNING id",
        )
        .bind(coupon_id)
        .bind(self.customer_id)
        .bind(order_id)
        .fetch_one(&self.pool)
        .await
        .expect("种券实例");
        sqlx::query(
            "INSERT INTO order_coupons
               (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
             VALUES ($1, $2, $3, 2000, 2000, 1)",
        )
        .bind(order_id)
        .bind(coupon_instance_id)
        .bind(coupon_id)
        .execute(&self.pool)
        .await
        .expect("种订单券");
        sqlx::query("UPDATE orders SET coupon_instance_id = $2 WHERE id = $1")
            .bind(order_id)
            .bind(coupon_instance_id)
            .execute(&self.pool)
            .await
            .expect("回填订单券");
        sqlx::query("UPDATE quotes SET coupon_instance_id = $2 WHERE id = $1")
            .bind(quote_id)
            .bind(coupon_instance_id)
            .execute(&self.pool)
            .await
            .expect("回填报价券");

        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, discount_share_cent, net_amount_cent,
                commission_kind, commission_amount_cent, commission_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3啤酒 330ml', '330ml×12', '箱', 12, 10, 120,
                     5000, 'customer', 50000, 2000, 48000, 'fixed', 200, 2000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");

        // 第 2 步锁定 120 瓶：预留 + 余额 reserved + 锁定流水（账实核对同源）。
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
            "UPDATE stock_balances SET reserved = 120
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .execute(&self.pool)
        .await
        .expect("抬锁定数");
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

        SeededOrder {
            order_no,
            order_id,
            order_item_id,
            coupon_instance_id,
        }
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
        .expect("读库存余额")
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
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
    .bind(format!("M3-fulfillment-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_ful_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_ful_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3F15{suffix}{tag}"))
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
    let token = format!("m3-ful-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_ful_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS15{tag}C{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("履约配送员{index}"))
    .bind(format!("138{tag}{index}"))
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

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 深圳仓', false)
         RETURNING id",
    )
    .bind(format!("M15WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M15分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3啤酒 330ml', $2, 'on') RETURNING id",
    )
    .bind(format!("M15PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '330ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M15SKU{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 5200) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");
    // 配送员收益业务规则：300 分/箱（出库建任务快照 courier_fee_cent）。
    sqlx::query("INSERT INTO delivery_fee_rules (sku_unit_id, amount_cent) VALUES ($1, 300)")
        .bind(box_unit_id)
        .execute(&pool)
        .await
        .expect("种配送费规则");
    // 第 1 步基线：2400 瓶 / 7800 元（均价 3.25 元/瓶）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 0, 7800)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 2400, 7800, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种期初流水");

    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_ful_customer_{tag}"))
            .bind(format!("136{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M15KH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M15 客户甲{tag}"))
    .bind(format!("136{tag}"))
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
    let courier_a = add_courier(&pool, tag, 0).await;
    let courier_b = add_courier(&pool, tag, 1).await;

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
        courier_a,
        courier_b,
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
               (SELECT id FROM warehouses WHERE code = 'M15WH{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M15WH{tag}')"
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
            "DELETE FROM coupon_instances WHERE coupon_id IN
               (SELECT id FROM coupons WHERE name = 'M3履约券{tag}')"
        ),
        format!("DELETE FROM coupons WHERE name = 'M3履约券{tag}'"),
        format!(
            "DELETE FROM quotes WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M15 客户甲{tag}')"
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
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_ful\\_%{tag}%'"),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M15 客户甲{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-fulfillment-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M15SKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M15SKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M15PT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M15分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M15WH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

#[tokio::test]
#[ignore]
async fn prd_15_1_steps_2_to_5_and_section_5_9_reconciliation() {
    let tag = format!("15{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order_after_step2("a").await;

    // 第 2 步基线：可用 2280 瓶（2400 − 锁定 120），库存金额 7800 元。
    let (on_hand, reserved, cost_value) = fx.stock_row().await;
    assert_eq!(
        (on_hand, reserved, cost_value.as_str()),
        (2400, 120, "7800.00000000"),
        "第 2 步后应为 2400 瓶 / 锁定 120 / 7800 元"
    );

    // 第 3 步：建送货单 → 打印任务 → 确认出纸（订单推进 pending_outbound）。
    let (status, note) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/delivery-note", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-note"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建送货单失败：{note}");
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    assert!(note_no.starts_with("SH"), "送货单号应为 SH 前缀：{note_no}");
    assert_eq!(note["current_version_no"], 1);
    assert_eq!(note["versions"][0]["status"], "active");
    assert!(
        note["versions"][0]["page_total"].as_i64().unwrap_or(0) >= 1,
        "page_total 至少 1：{note}"
    );

    let (status, view) = get(
        &fx.router,
        &format!("/api/v1/orders/{}/delivery-note", order.order_no),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "打印视图失败：{view}");
    assert_eq!(view["copies"].as_array().map(Vec::len), Some(3), "三联数据");
    assert_eq!(view["goods_amount_cent"], 50000);
    assert_eq!(view["discount_cent"], 2000);
    assert_eq!(view["payable_cent"], 48000);
    assert_eq!(view["paid_cent"], 0);
    assert_eq!(view["receivable_cent"], 48000, "COD 应收 = 应付 − 已付");
    assert_eq!(view["lines"][0]["qty"], 10);
    assert_eq!(view["lines"][0]["packing_text"], "12瓶/箱");
    let view_raw = view.to_string();
    for forbidden in [
        "total_cost",
        "unit_cost",
        "commission",
        "delivery_fee",
        "customer_level",
    ] {
        assert!(
            !view_raw.contains(forbidden),
            "打印视图不得出现 {forbidden}：{view_raw}"
        );
    }

    let (status, job) = post(
        &fx.router,
        &format!("/api/v1/delivery-notes/{note_no}/print-jobs"),
        &fx.staff,
        &format!("m3-{tag}-job"),
        Some(json!({"pages": 1, "is_reprint": false, "reprint_reason": null})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建打印任务失败：{job}");
    let job_id = job["job_id"].as_i64().expect("job_id");
    assert_eq!(job["status"], "pending");
    assert_eq!(fx.order_status(&order.order_no).await, "pending_print");

    let (status, confirmed) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{job_id}/confirm"),
        &fx.staff,
        &format!("m3-{tag}-confirm"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出纸失败：{confirmed}");
    assert_eq!(confirmed["status"], "printed");
    assert_eq!(
        fx.order_status(&order.order_no).await,
        "pending_outbound",
        "确认出纸后订单进入待出库"
    );
    let (on_hand, reserved, cost_value) = fx.stock_row().await;
    assert_eq!(
        (on_hand, reserved, cost_value.as_str()),
        (2400, 120, "7800.00000000"),
        "打印不得改库存"
    );

    // 第 3 步：确认出库（成本 390 元、库存 2280 瓶 / 7410 元、锁定归零）。
    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/outbound", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-out"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出库失败：{outbound}");
    assert_eq!(outbound["kind"], "sale");
    assert_eq!(
        outbound["total_cost"], "390.00000000",
        "出库成本应为 390 元：{outbound}"
    );
    assert_eq!(outbound["items"][0]["qty"], 120);
    assert_eq!(outbound["items"][0]["unit_cost"], "3.25000000");
    assert!(
        outbound["outbound_no"]
            .as_str()
            .is_some_and(|no| no.starts_with("CK")),
        "出库单号 CK 前缀：{outbound}"
    );
    let (on_hand, reserved, cost_value) = fx.stock_row().await;
    assert_eq!(on_hand, 2280, "实际 2280 瓶");
    assert_eq!(reserved, 0, "锁定归零");
    assert_eq!(cost_value, "7410.00000000", "库存金额 7800 → 7410 元");
    assert_eq!(
        fx.order_status(&order.order_no).await,
        "pending_assign",
        "出库后订单待分配"
    );
    let task_no: String =
        sqlx::query_scalar("SELECT task_no FROM delivery_tasks WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("出库应自动生成配送任务");
    let (task_status, task_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读配送任务");
    assert_eq!(task_status, "pending_assign");
    assert_eq!(task_courier, None);

    // 第 4 步：派单给 A → A 申请转给 B → B 接受 → B 开始配送 → B 签收并代收 480 元。
    let (status, assigned) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign"),
        Some(json!({"courier_id": fx.courier_a.courier_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{assigned}");
    assert_eq!(assigned["status"], "pending_delivery");
    assert_eq!(assigned["courier_id"], fx.courier_a.courier_id);

    let (status, request) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.courier_a.token,
        &format!("m3-{tag}-transfer"),
        Some(json!({
            "to_courier_id": fx.courier_b.courier_id,
            "reason": "A 临时有事，转给 B"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "A 申请转单失败：{request}");
    assert_eq!(request["status"], "pending");
    let request_id = request["request_id"].as_i64().expect("request_id");

    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{request_id}/accept"),
        &fx.courier_b.token,
        &format!("m3-{tag}-accept"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "B 接受转单失败：{accepted}");
    assert_eq!(accepted["courier_id"], fx.courier_b.courier_id);

    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_a.token,
        &format!("m3-{tag}-start-a"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "A 已失去开始配送权限");

    let (status, started) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_b.token,
        &format!("m3-{tag}-start-b"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "B 开始配送失败：{started}");
    assert_eq!(started["status"], "delivering");
    assert_eq!(fx.order_status(&order.order_no).await, "delivering");

    let (status, preview) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign-preview"),
        &fx.courier_b.token,
        &format!("m3-{tag}-preview"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收试算失败：{preview}");
    assert_eq!(preview["receivable_cent"], 48000);
    assert_eq!(
        preview["courier_fee_cent"], 3000,
        "3 元/箱 × 10 箱 = 30 元（收益快照）"
    );

    let (status, signed) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &fx.courier_b.token,
        &format!("m3-{tag}-sign"),
        Some(json!({
            "signer_name": "客户甲收货人",
            "items": [{"order_item_id": order.order_item_id, "qty_received": 10}],
            "recovery_items": [],
            "actual_collected_cent": 48000,
            "pay_channel": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "B 签收失败：{signed}");
    assert_eq!(signed["order_status"], "completed");
    assert_eq!(signed["actual_collected_cent"], 48000);
    assert_eq!(signed["courier_fee_cent"], 3000);
    assert!(signed["shortage_inbound_no"].is_null());

    let (task_status, task_fee, task_collected, task_recovery, task_signed): (
        String,
        i64,
        i64,
        i64,
        bool,
    ) = sqlx::query_as(
        "SELECT status, delivery_fee_cent, collected_cent, recovery_cent,
                signed_at IS NOT NULL
           FROM delivery_tasks WHERE task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务");
    assert_eq!(task_status, "completed");
    assert!(task_signed);
    assert_eq!(task_fee, 3000, "配送费 30 元");
    assert_eq!(task_collected, 48000, "B 待上交 480 元");
    assert_eq!(task_recovery, 0);

    let (order_status, order_collected, order_recovery): (String, i64, i64) =
        sqlx::query_as("SELECT status, collected_cent, recovery_cent FROM orders WHERE id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单");
    assert_eq!(order_status, "completed");
    assert_eq!(order_collected, 48000, "客户已付 480 元");
    assert_eq!(order_recovery, 0);

    let (coupon_status, coupon_used_order, coupon_used_at): (String, Option<i64>, bool) =
        sqlx::query_as(
            "SELECT status, used_order_id, used_at IS NOT NULL
               FROM coupon_instances WHERE id = $1",
        )
        .bind(order.coupon_instance_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读券实例");
    assert_eq!(coupon_status, "used", "COD 签收核销 20 元券");
    assert_eq!(coupon_used_order, Some(order.order_id));
    assert!(coupon_used_at);

    let (cash_receivable, cash_confirmed, cash_status): (i64, i64, String) = sqlx::query_as(
        "SELECT c.receivable_cent, c.confirmed_cent, c.status
               FROM cash_collections c JOIN delivery_tasks t ON t.id = c.task_id
              WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收行");
    assert_eq!(cash_receivable, 48000);
    assert_eq!(cash_confirmed, 0);
    assert_eq!(cash_status, "pending");

    let log_count_after_sign: i64 =
        sqlx::query_scalar("SELECT count(*) FROM order_status_logs WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读状态流水");
    let signed_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_status_logs WHERE order_id = $1 AND event = 'signed'",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读签收流水");
    assert_eq!(signed_logs, 1, "签收写 1 条状态流水");

    // 第 5 步：财务确认 B 上交 480 元 → 待上交归零、客户累计收款仍 480 元。
    let (status, collection) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.staff,
        &format!("m3-{tag}-collect"),
        Some(json!({"amount_cent": 48000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "财务确认交款失败：{collection}");
    assert_eq!(collection["confirmed_cent"], 48000);
    assert_eq!(collection["status"], "cleared");

    let (cash_receivable, cash_confirmed, cash_status): (i64, i64, String) = sqlx::query_as(
        "SELECT c.receivable_cent, c.confirmed_cent, c.status
               FROM cash_collections c JOIN delivery_tasks t ON t.id = c.task_id
              WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收行");
    assert_eq!((cash_receivable, cash_confirmed), (48000, 48000));
    assert_eq!(cash_status, "cleared", "待上交归零");

    let (order_status, paid_cent, collected_cent, payable_cent): (String, i64, i64, i64) =
        sqlx::query_as(
            "SELECT status, paid_cent, collected_cent, payable_cent FROM orders WHERE id = $1",
        )
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单金额");
    assert_eq!(order_status, "completed");
    assert_eq!(paid_cent, 0, "COD 不经在线支付");
    assert_eq!(collected_cent, 48000, "客户累计收款仍为 480 元");
    assert_eq!(paid_cent + collected_cent, 48000, "客户累计收款 = 480 元");
    let payment_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读支付单");
    assert_eq!(payment_rows, 0, "代收交款不得新增支付单/销售收入");

    let log_count_after_collect: i64 =
        sqlx::query_scalar("SELECT count(*) FROM order_status_logs WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读状态流水");
    assert_eq!(
        log_count_after_collect, log_count_after_sign,
        "交款确认不得回写订单状态日志（三轴隔离）"
    );

    // 核算：出库成本 390 元、提成 20 元、配送费 30 元、毛利 90 元、扣两项费用后 40 元。
    let outbound_cost_cent: i64 = sqlx::query_scalar(
        "SELECT (total_cost * 100)::bigint FROM outbounds WHERE order_id = $1 AND kind = 'sale'",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读出库成本");
    let (commission_cent, unit_fee_cent): (i64, i64) =
        sqlx::query_as("SELECT commission_cent, delivery_fee_cent FROM order_items WHERE id = $1")
            .bind(order.order_item_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单行提成/配送费快照");
    let task_fee: i64 =
        sqlx::query_scalar("SELECT delivery_fee_cent FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务配送费");
    assert_eq!(outbound_cost_cent, 39000, "出库成本 390 元");
    assert_eq!(commission_cent, 2000, "张三提成 20 元");
    assert_eq!(unit_fee_cent, 300, "单位配送费快照 3 元/箱");
    assert_eq!(task_fee, 3000, "B 配送费 30 元");
    let gross_margin = payable_cent - outbound_cost_cent;
    let net_margin = gross_margin - commission_cent - task_fee;
    assert_eq!(gross_margin, 9000, "商品毛利 90 元");
    assert_eq!(net_margin, 4000, "扣两项费用后 40 元");
    println!(
        "PRD §15.1 第 2–5 步账实：锁定 120 瓶 → 出库成本 {} 元 → 待上交 480 元 → 毛利 {} 元 → 扣费用后 {} 元",
        outbound_cost_cent / 100,
        gross_margin / 100,
        net_margin / 100
    );

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "fulfillment").await;
    cleanup(&fx.pool, &tag).await;
}
