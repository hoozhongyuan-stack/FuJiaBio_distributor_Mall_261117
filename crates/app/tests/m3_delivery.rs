//! M3-15 配送与售后边界端到端（真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_delivery -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖：
//! - 主链路：打印确认 → 出库 → 派单 E → E 申请转 F → F 接受 → 开始配送 → 签收代收 480 元 →
//!   财务确认交款 → 回单两联登记；三轴隔离（U72/U73/U74/U76/U78/U79/U82/U83/U123）；
//! - 抢单与拒收：发布 → 抢单 → 开始 → 整单拒收 → 仓库验收回补一次、订单 `closed`、
//!   配送费 0、无代收（U75/U86/U97）；
//! - 取消与越权：出库后创建取消单不改订单/库存 → 撤销取消 → 重建并验收（U84/U85/U96/U126）；
//!   客户乙访问客户甲资源 403/404 且不泄露收件资料（U103）；非责任人查详情/签收 403（U104）。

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

const PASSWORD: &str = "M3-delivery-e2e-pass";

struct CourierFixture {
    courier_id: i64,
    token: String,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    product_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    sku_id: i64,
    box_unit_id: i64,
    staff: String,
    courier_e: CourierFixture,
    courier_f: CourierFixture,
    customer_b_token: String,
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
                     '客户甲收货人', '13900002222', '深圳市南山区 M3 路 22 号')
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

    /// 锁定 120 瓶（预留 + 余额 + 锁定流水）。
    async fn lock_reservation(&self, order_id: i64) {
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
    }

    /// 直接造出「已出库」后的库存/单据状态：库存 880 瓶 / 2860 元，出库成本 390 元。
    ///
    /// 流水口径与生产一致：`consume` 的 ref 是订单，`sale_out` 的 ref 是出库明细
    /// （`ref_type='outbound_item'`，评审 N11）。
    async fn mark_outbound(&self, order: &SeededOrder) {
        self.mark_outbound_lines(order, &[(self.sku_id, 120, 325, 39000)])
            .await;
    }

    /// 按行造出库后状态；每行 `(sku_id, qty, unit_cost_cent, amount_cent)`。
    async fn mark_outbound_lines(&self, order: &SeededOrder, lines: &[(i64, i64, i64, i64)]) {
        let total_cost_cent: i64 = lines.iter().map(|(_, _, _, amount)| *amount).sum();
        let outbound_id: i64 = sqlx::query_scalar(
            "INSERT INTO outbounds
               (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_at)
             VALUES ($1, $2, $3, 'sale', 'confirmed', $4::numeric / 100, now())
             RETURNING id",
        )
        .bind(format!("CK2026{}{}", self.tag, order.order_no))
        .bind(order.order_id)
        .bind(self.warehouse_id)
        .bind(total_cost_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种出库单");
        for (sku_id, qty, unit_cost_cent, amount_cent) in lines {
            let outbound_item_id: i64 = sqlx::query_scalar(
                "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
                 VALUES ($1, $2, $3, $4::numeric / 100, $5::numeric / 100)
                 RETURNING id",
            )
            .bind(outbound_id)
            .bind(sku_id)
            .bind(qty)
            .bind(unit_cost_cent)
            .bind(amount_cent)
            .fetch_one(&self.pool)
            .await
            .expect("种出库明细");
            sqlx::query(
                "UPDATE stock_balances
                    SET on_hand = on_hand - $3,
                        cost_value = cost_value - $4::numeric / 100
                  WHERE warehouse_id = $1 AND sku_id = $2",
            )
            .bind(self.warehouse_id)
            .bind(sku_id)
            .bind(qty)
            .bind(amount_cent)
            .execute(&self.pool)
            .await
            .expect("置出库后库存");
            sqlx::query(
                "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status, closed_at)
                 VALUES ($1, $2, $3, $4, 'consumed', now())",
            )
            .bind(order.order_id)
            .bind(self.warehouse_id)
            .bind(sku_id)
            .bind(qty)
            .execute(&self.pool)
            .await
            .expect("种已消费预留");
            sqlx::query(
                "INSERT INTO stock_movements
                   (warehouse_id, sku_id, kind, qty_delta, reserved_delta, amount_delta, ref_type, ref_id)
                 VALUES
                   ($1, $2, 'reserve', 0, $3, 0, 'order', $4),
                   ($1, $2, 'consume', 0, -$3, 0, 'order', $4),
                   ($1, $2, 'sale_out', -$3, 0, -$5::numeric / 100, 'outbound_item', $6)",
            )
            .bind(self.warehouse_id)
            .bind(sku_id)
            .bind(qty)
            .bind(order.order_id)
            .bind(amount_cent)
            .bind(outbound_item_id)
            .execute(&self.pool)
            .await
            .expect("种出库流水");
        }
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
                started_at, courier_fee_cent)
             VALUES ($1, $2, $3, $4, $5,
                     CASE WHEN $4 = 'pending_grab' THEN now() ELSE NULL END,
                     CASE WHEN $4 IN ('delivering', 'completed') THEN now() ELSE NULL END,
                     3000)",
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

    async fn order_log_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM order_status_logs WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读状态流水数")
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
    .bind(format!("M3-delivery-e2e-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_del15_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_del15_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3D15{suffix}{tag}"))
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
    let token = format!("m3-del15-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_del15_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS15D{tag}C{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("配送员{}", index))
    .bind(format!("137{tag}{index}"))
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

async fn add_customer(pool: &PgPool, tag: &str, suffix: &str, company: &str) -> (i64, i64, String) {
    let suffix_digit = if suffix == "a" { "1" } else { "2" };
    let phone = format!(
        "136{}{suffix_digit}",
        tag.chars().filter(char::is_ascii_digit).collect::<String>()
    );
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_del15_customer_{suffix}_{tag}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M15D{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(company)
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种客户");
    let token = format!("m3-del15-{suffix}-{tag}");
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
    .expect("种客户会话");
    (customer_id, user_id, token)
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
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M15 配送仓', false)
         RETURNING id",
    )
    .bind(format!("M15DWH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M15D分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3啤酒 330ml', $2, 'on') RETURNING id",
    )
    .bind(format!("M15DPT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '330ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M15DSKU{tag}"))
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
    sqlx::query("INSERT INTO delivery_fee_rules (sku_unit_id, amount_cent) VALUES ($1, 300)")
        .bind(box_unit_id)
        .execute(&pool)
        .await
        .expect("种配送费规则");
    // 初始库存：1000 瓶 / 3250 元（均价 3.25 元/瓶），期初流水同源。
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

    let (customer_id, customer_user_id, _customer_a_token) =
        add_customer(&pool, tag, "a", &format!("M15 客户甲{tag}")).await;
    let (_customer_b_id, _customer_b_user_id, customer_b_token) =
        add_customer(&pool, tag, "b", &format!("M15 客户乙{tag}")).await;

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
    let courier_e = add_courier(&pool, tag, 0).await;
    let courier_f = add_courier(&pool, tag, 1).await;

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
        product_id,
        customer_id,
        customer_user_id,
        sku_id,
        box_unit_id,
        staff,
        courier_e,
        courier_f,
        customer_b_token,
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
               (SELECT id FROM warehouses WHERE code = 'M15DWH{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M15DWH{tag}')"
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
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name LIKE 'M15 客户%{tag}')"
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
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_del15\\_%{tag}%'"),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name LIKE 'M15 客户%{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-delivery-e2e-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M15DSKU{tag}%')"
        ),
        format!("DELETE FROM skus WHERE code LIKE 'M15DSKU{tag}%'"),
        format!("DELETE FROM products WHERE code = 'M15DPT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M15D分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M15DWH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// 主链路：打印确认 → 出库 → 派单 E → 转单 F → 开始 → 签收代收 → 交款确认 → 回单登记。
#[tokio::test]
#[ignore]
async fn delivery_full_lifecycle_with_transfer_sign_collection_and_receipts() {
    let tag = format!("15e1{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx
        .seed_order_base("a", "pending_print", "cod", 48_000, 0)
        .await;
    fx.lock_reservation(order.order_id).await;

    // 打印确认：订单 pending_print → pending_outbound，生成回单应交行。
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
    assert_eq!(fx.order_status(&order.order_no).await, "pending_outbound");

    // 确认出库：库存 1000/120/3250 → 880/0/2860，自动生成待分配任务。
    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/outbound", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-out"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出库失败：{outbound}");
    assert_eq!(outbound["total_cost"], "390.00000000");
    let (on_hand, reserved, cost_value) = fx.stock_row().await;
    assert_eq!(on_hand, 880);
    assert_eq!(reserved, 0);
    assert_eq!(cost_value, "2860.00000000");
    assert_eq!(fx.order_status(&order.order_no).await, "pending_assign");
    let task_no: String =
        sqlx::query_scalar("SELECT task_no FROM delivery_tasks WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("出库自动生成任务");

    // 派单给 E。
    let (status, assigned) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign"),
        Some(json!({"courier_id": fx.courier_e.courier_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{assigned}");
    assert_eq!(assigned["status"], "pending_delivery");
    assert_eq!(fx.order_status(&order.order_no).await, "pending_delivery");

    // E 申请转给 F → F 接受 → E 失去开始权限。
    let (status, request) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.courier_e.token,
        &format!("m3-{tag}-transfer"),
        Some(json!({"to_courier_id": fx.courier_f.courier_id, "reason": "临时有事"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请转单失败：{request}");
    let request_id = request["request_id"].as_i64().expect("request_id");
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{request_id}/accept"),
        &fx.courier_f.token,
        &format!("m3-{tag}-accept"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "接受转单失败：{accepted}");
    assert_eq!(accepted["courier_id"], fx.courier_f.courier_id);

    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_e.token,
        &format!("m3-{tag}-start-e"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "E 已失去开始权限");

    let (status, started) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_f.token,
        &format!("m3-{tag}-start-f"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "F 开始配送失败：{started}");
    assert_eq!(started["status"], "delivering");
    assert_eq!(fx.order_status(&order.order_no).await, "delivering");

    // 签收试算与正式签收同一配送费口径（U124）。
    let (status, preview) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign-preview"),
        &fx.courier_f.token,
        &format!("m3-{tag}-preview"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview}");
    assert_eq!(preview["courier_fee_cent"], 3000);
    assert_eq!(preview["receivable_cent"], 48000);

    let (status, signed) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &fx.courier_f.token,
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
    assert_eq!(status, StatusCode::OK, "签收失败：{signed}");
    assert_eq!(signed["order_status"], "completed");
    assert_eq!(signed["courier_fee_cent"], 3000);
    assert_eq!(signed["actual_collected_cent"], 48000);

    let (order_status, order_collected): (String, i64) =
        sqlx::query_as("SELECT status, collected_cent FROM orders WHERE id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单");
    assert_eq!(order_status, "completed");
    assert_eq!(order_collected, 48000);
    let (task_status, task_fee, task_collected): (String, i64, i64) = sqlx::query_as(
        "SELECT status, delivery_fee_cent, collected_cent FROM delivery_tasks WHERE task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务");
    assert_eq!(task_status, "completed");
    assert_eq!(task_fee, 3000);
    assert_eq!(task_collected, 48000);
    let (receivable, confirmed, cash_status): (i64, i64, String) = sqlx::query_as(
        "SELECT c.receivable_cent, c.confirmed_cent, c.status
           FROM cash_collections c JOIN delivery_tasks t ON t.id = c.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收行");
    assert_eq!((receivable, confirmed), (48000, 0));
    assert_eq!(cash_status, "pending");

    let logs_after_sign = fx.order_log_count(order.order_id).await;
    let signed_at_before: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT signed_at FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读签收时间");
    assert!(signed_at_before.is_some());

    // 财务确认交款 480 元 → cleared，订单/任务/流水不变。
    let (status, collection) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.staff,
        &format!("m3-{tag}-collect"),
        Some(json!({"amount_cent": 48000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "交款确认失败：{collection}");
    assert_eq!(collection["status"], "cleared");
    assert_eq!(collection["confirmed_cent"], 48000);
    assert_eq!(fx.order_log_count(order.order_id).await, logs_after_sign);
    assert_eq!(
        fx.order_status(&order.order_no).await,
        "completed",
        "交款不得改订单主状态"
    );
    let payments: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读支付单");
    assert_eq!(payments, 0, "代收交款不新增支付单");

    // 回单两联登记（财务联 + 回单联）→ 收齐；三轴不回写订单。
    let (status, receipts) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回单明细失败：{receipts}");
    let pages = receipts["pages"].as_array().expect("pages");
    let finance_page = pages
        .iter()
        .find(|page| page["copy_kind"] == "finance" && page["page_no"] == 1)
        .expect("财务联第 1 页");
    let returned_page = pages
        .iter()
        .find(|page| page["copy_kind"] == "returned" && page["page_no"] == 1)
        .expect("回单联第 1 页");
    let finance_id = finance_page["receipt_id"].as_i64().expect("财务联 id");
    let returned_id = returned_page["receipt_id"].as_i64().expect("回单联 id");
    for (receipt_id, kind) in [(finance_id, "finance"), (returned_id, "returned")] {
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/paper-receipts/{receipt_id}/receive"),
            &fx.staff,
            &format!("m3-{tag}-recv-{kind}"),
            Some(json!({"archived_location": "A-01", "remark": "齐全"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "登记回单失败（{kind}）：{body}");
    }
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "收齐后回单明细失败：{detail}");
    assert_eq!(detail["summary"]["finance_received_pages"], 1);
    assert_eq!(detail["summary"]["returned_received_pages"], 1);
    assert_eq!(detail["summary"]["status"], "received");
    assert_eq!(fx.order_log_count(order.order_id).await, logs_after_sign);
    let signed_at_after: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT signed_at FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读签收时间");
    assert_eq!(signed_at_after, signed_at_before, "回单/交款不改签收时间");
    let fee_after: i64 =
        sqlx::query_scalar("SELECT delivery_fee_cent FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读配送费");
    assert_eq!(fee_after, 3000, "三轴不重算配送费");

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "delivery-lifecycle").await;
    cleanup(&fx.pool, &tag).await;
}

/// 抢单快速失败增量评审：仅已分配（他人）/终态快速 409；`pending_assign` 必须回到加锁路径；
/// 快速与锁内 409 的顶层 `current_status`/`allowed_actions` 口径一致；按场景构造覆盖快/慢路径各 1 例。
#[tokio::test]
#[ignore]
async fn grab_fast_fail_only_assigned_or_terminal_and_conflict_shape() {
    let tag = format!("15e6{}", run_suffix());
    let fx = fixture(&tag).await;

    // 1) pending_delivery（他人）：快速失败 409，顶层平铺状态与可执行动作。
    let order_fast = fx
        .seed_order_base("fast", "pending_delivery", "cod", 48_000, 0)
        .await;
    let fast_task = fx
        .seed_task(
            order_fast.order_id,
            "fast",
            "pending_delivery",
            Some(fx.courier_e.courier_id),
        )
        .await;
    let (status, fast_body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{fast_task}/grab"),
        &fx.courier_f.token,
        &format!("m3-{tag}-fast"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "快速失败应为 409：{fast_body}"
    );
    assert_eq!(fast_body["code"], "STATE_CONFLICT");
    assert_eq!(fast_body["current_status"], "pending_delivery");
    assert_eq!(fast_body["allowed_actions"], json!(["start", "transfer"]));
    assert!(
        fast_body.get("details").is_none(),
        "409 的 current_status/allowed_actions 必须平铺顶层：{fast_body}"
    );

    // 2) pending_assign：不得快速失败，回到「订单 → 任务」加锁路径后在锁内判定 409。
    let order_slow = fx
        .seed_order_base("slow", "pending_assign", "cod", 48_000, 0)
        .await;
    let slow_task = fx
        .seed_task(order_slow.order_id, "slow", "pending_assign", None)
        .await;
    let (status, slow_body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{slow_task}/grab"),
        &fx.courier_f.token,
        &format!("m3-{tag}-slow"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "慢路径应为 409：{slow_body}");
    assert_eq!(slow_body["code"], "STATE_CONFLICT");
    assert_eq!(slow_body["current_status"], "pending_assign");
    assert_eq!(slow_body["allowed_actions"], json!(["publish", "assign"]));
    assert!(
        slow_body.get("details").is_none(),
        "锁内 409 也必须平铺顶层：{slow_body}"
    );

    // 3) 两条路径响应结构一致（同一 task_conflict 渲染，仅状态与动作随快照/锁内状态）。
    for body in [&fast_body, &slow_body] {
        assert!(body.get("request_id").is_some(), "响应应含 request_id");
        assert!(body["current_status"].is_string());
        assert!(body["allowed_actions"].is_array());
    }

    // 4) 快/慢路径均不修改任务与订单。
    let (fast_status, fast_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(&fast_task)
            .fetch_one(&fx.pool)
            .await
            .expect("读快速失败任务");
    assert_eq!(fast_status, "pending_delivery");
    assert_eq!(fast_courier, Some(fx.courier_e.courier_id));
    assert_eq!(
        fx.order_status(&order_fast.order_no).await,
        "pending_delivery"
    );
    let (slow_status, slow_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(&slow_task)
            .fetch_one(&fx.pool)
            .await
            .expect("读慢路径任务");
    assert_eq!(slow_status, "pending_assign");
    assert_eq!(slow_courier, None);
    assert_eq!(
        fx.order_status(&order_slow.order_no).await,
        "pending_assign"
    );

    println!(
        "场景构造：fast_fail 路径 1 例（pending_delivery 他人）/ slow_path 路径 1 例（pending_assign）；两条路径响应结构一致（非观测计数）"
    );

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "grab-fast-fail").await;
    cleanup(&fx.pool, &tag).await;
}

/// 发布 → 抢单 → 开始 → 整单拒收 → 验收回补一次；重复验收不再回补。
#[tokio::test]
#[ignore]
async fn delivery_publish_grab_reject_accept_restocks_and_closes() {
    let tag = format!("15e2{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx
        .seed_order_base("b", "pending_assign", "cod", 48_000, 0)
        .await;
    fx.mark_outbound(&order).await;
    let task_no = fx
        .seed_task(order.order_id, "b", "pending_assign", None)
        .await;
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));

    // 发布 → 抢单。
    let (status, published) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/publish"),
        &fx.staff,
        &format!("m3-{tag}-publish"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{published}");
    assert_eq!(published["status"], "pending_grab");
    let (status, grabbed) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/grab"),
        &fx.courier_f.token,
        &format!("m3-{tag}-grab"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "抢单失败：{grabbed}");
    assert_eq!(grabbed["status"], "pending_delivery");
    assert_eq!(grabbed["courier_id"], fx.courier_f.courier_id);

    let (status, started) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_f.token,
        &format!("m3-{tag}-start"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");
    assert_eq!(fx.order_status(&order.order_no).await, "delivering");

    // 整单拒收。
    let (status, rejected) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/reject"),
        &fx.courier_f.token,
        &format!("m3-{tag}-reject"),
        Some(json!({"reason": "客户整单拒收", "action": "return"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收失败：{rejected}");
    assert_eq!(rejected["task"]["status"], "cancelled");
    let inbound_no = rejected["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();
    assert!(inbound_no.starts_with("RT"));
    assert_eq!(fx.order_status(&order.order_no).await, "delivering");
    let (fee, collected): (i64, i64) = sqlx::query_as(
        "SELECT delivery_fee_cent, collected_cent FROM delivery_tasks WHERE task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务费用");
    assert_eq!((fee, collected), (0, 0), "拒收不计费、不标记已收");
    let cash_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_collections c JOIN delivery_tasks t ON t.id = c.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收行");
    assert_eq!(cash_rows, 0);

    // 仓库验收：整单回补一次。
    let accept_body = json!({
        "items": [{
            "order_item_id": order.order_item_id,
            "qty_received": 10,
            "qty_restock": 10,
            "qty_damaged": 0
        }],
        "remark": "整单退回验收"
    });
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_no}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept"),
        Some(accept_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "验收失败：{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert_eq!(accepted["source"], "delivery_rejected");
    assert_eq!(accepted["items"][0]["qty_restock"], 10);

    let (order_status, closed_reason, order_collected): (String, Option<String>, i64) =
        sqlx::query_as("SELECT status, closed_reason, collected_cent FROM orders WHERE id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单");
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("rejected"));
    assert_eq!(order_collected, 0);
    assert_eq!(fx.stock_row().await, (1000, 0, "3250.00000000".to_owned()));
    let (moves, amount): (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(sum(amount_delta), 0)::bigint
           FROM stock_movements
          WHERE warehouse_id = $1
            AND ref_type = 'return_inbound' AND kind = 'delivery_rejected_in'",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读拒收回补流水");
    assert_eq!(moves, 1, "同一入库单只回补一次");
    assert_eq!(amount, 390, "按原出库成本 390 元回补");
    let (task_status, task_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务");
    assert_eq!(task_status, "cancelled");
    assert_eq!(task_courier, None);

    // U86b/U97：不同键重复验收返回首次结果，不再二次回补。
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_no}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept-again"),
        Some(accept_body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复验收应 200：{replay}");
    assert_eq!(replay["status"], "accepted");
    assert_eq!(fx.stock_row().await, (1000, 0, "3250.00000000".to_owned()));
    let moves: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stock_movements
          WHERE warehouse_id = $1
            AND ref_type = 'return_inbound' AND kind = 'delivery_rejected_in'",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读拒收回补流水");
    assert_eq!(moves, 1, "重复验收不得二次回补");

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "delivery-reject").await;
    cleanup(&fx.pool, &tag).await;
}

/// 出库后取消：创建不改订单/库存 → 撤销 → 重建并验收；顺带 U103/U104 越权断言。
#[tokio::test]
#[ignore]
async fn delivery_cancel_withdraw_accept_and_cross_tenant_guards() {
    let tag = format!("15e3{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx
        .seed_order_base("c", "pending_delivery", "cod", 48_000, 0)
        .await;
    fx.mark_outbound(&order).await;
    let task_no = fx
        .seed_task(
            order.order_id,
            "c",
            "pending_delivery",
            Some(fx.courier_e.courier_id),
        )
        .await;
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));

    // U104：非责任人 F 查任务详情 / 签收均 403，且不返回任务摘要。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        &fx.courier_f.token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非责任人详情应 403：{body}");
    assert!(body.get("task_no").is_none(), "403 不得泄露任务摘要");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &fx.courier_f.token,
        &format!("m3-{tag}-sign-f"),
        Some(json!({
            "signer_name": "越权",
            "items": [{"order_item_id": order.order_item_id, "qty_received": 10}],
            "recovery_items": [],
            "actual_collected_cent": 0
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非责任人签收应 403：{body}");
    assert!(body.get("task_no").is_none(), "403 不得泄露任务摘要");

    // U103：客户乙访问客户甲的送货单/任务/退货入库单 → 403，且不泄露收件资料。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/orders/{}/delivery-note", order.order_no),
        &fx.customer_b_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客户乙看他人送货单应 403：{body}"
    );
    let raw = body.to_string();
    assert!(
        !raw.contains("客户甲") && !raw.contains("13900002222") && !raw.contains("M3 路 22 号"),
        "403 不得泄露收件资料：{raw}"
    );
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        &fx.customer_b_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客户乙看他人任务应 403：{body}"
    );

    // U84：创建取消单，不改订单主状态与库存。
    let create_body = json!({
        "reason": "客户临时取消",
        "items": [{"order_item_id": order.order_item_id, "qty": 10}],
        "collected_handling": null,
    });
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-cancel"),
        Some(create_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{created}");
    assert_eq!(created["status"], "awaiting_return");
    assert_eq!(created["order_status"], "pending_delivery");
    let cancel_no = created["cancel_no"].as_str().expect("cancel_no").to_owned();
    let inbound_no = created["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();
    assert!(cancel_no.starts_with("QX"));
    assert!(inbound_no.starts_with("RT"));
    assert_eq!(fx.order_status(&order.order_no).await, "pending_delivery");
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));

    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_no}"),
        &fx.customer_b_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客户乙看他人退货单应 403：{body}"
    );
    let raw = body.to_string();
    assert!(
        !raw.contains("客户甲") && !raw.contains("13900002222"),
        "403 不得泄露收件资料：{raw}"
    );

    // U96：撤销取消，订单/库存/任务均不变。
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/cancellations/{cancel_no}/withdraw"),
        &fx.staff,
        &format!("m3-{tag}-withdraw"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤销取消失败：{withdrawn}");
    assert_eq!(withdrawn["status"], "cancelled");
    assert_eq!(fx.order_status(&order.order_no).await, "pending_delivery");
    assert_eq!(fx.stock_row().await, (880, 0, "2860.00000000".to_owned()));
    let (task_status, task_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务");
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(task_courier, Some(fx.courier_e.courier_id));

    // 重建并验收：一次性回补，订单 closed，取消单 completed，任务 cancelled。
    let (status, recreated) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-cancel-again"),
        Some(create_body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "重建取消单失败：{recreated}");
    let cancel_no2 = recreated["cancel_no"]
        .as_str()
        .expect("cancel_no")
        .to_owned();
    let inbound_no2 = recreated["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_no2}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept"),
        Some(json!({
            "items": [{
                "order_item_id": order.order_item_id,
                "qty_received": 10,
                "qty_restock": 10,
                "qty_damaged": 0
            }],
            "remark": "仓库验收"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "验收失败：{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert_eq!(accepted["order_status"], "closed");
    let (order_status, closed_reason): (String, Option<String>) =
        sqlx::query_as("SELECT status, closed_reason FROM orders WHERE id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单");
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));
    assert_eq!(fx.stock_row().await, (1000, 0, "3250.00000000".to_owned()));
    let (moves, amount): (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(sum(amount_delta), 0)::bigint
           FROM stock_movements
          WHERE warehouse_id = $1
            AND ref_type = 'return_inbound' AND kind = 'cancel_return_in'",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读取消回补流水");
    assert_eq!(moves, 1);
    assert_eq!(amount, 390);
    let (cancellation_status, task_status, task_courier): (String, String, Option<i64>) =
        sqlx::query_as(
            "SELECT c.status, t.status, t.courier_id
               FROM cancellations c JOIN delivery_tasks t ON t.order_id = c.order_id
              WHERE c.cancel_no = $1",
        )
        .bind(&cancel_no2)
        .fetch_one(&fx.pool)
        .await
        .expect("读取消单/任务");
    assert_eq!(cancellation_status, "completed");
    assert_eq!(task_status, "cancelled");
    assert_eq!(task_courier, None);

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "delivery-cancel").await;
    cleanup(&fx.pool, &tag).await;
}

/// N1：多 SKU 退货入库验收后，§5.9 #4 按「退货单 + SKU」核对不误报。
#[tokio::test]
#[ignore]
async fn multi_sku_cancel_accept_reconciliation() {
    let tag = format!("15e4{}", run_suffix());
    let fx = fixture(&tag).await;

    // 第二 SKU：同商品下新规格 + 「件」单位（6 瓶/件）+ 初始库存 100 瓶 / 200 元。
    let second_sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '250ml×6', '瓶', 0.25, 'on') RETURNING id",
    )
    .bind(fx.product_id)
    .bind(format!("M15DSKU{tag}B"))
    .fetch_one(&fx.pool)
    .await
    .expect("种第二规格");
    let second_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '件', 6, 2000) RETURNING id",
    )
    .bind(second_sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种第二单位");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 100, 0, 200)",
    )
    .bind(fx.warehouse_id)
    .bind(second_sku_id)
    .execute(&fx.pool)
    .await
    .expect("种第二库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 100, 200, 'opening_import_row_seed')",
    )
    .bind(fx.warehouse_id)
    .bind(second_sku_id)
    .execute(&fx.pool)
    .await
    .expect("种第二期初流水");

    let order = fx
        .seed_order_base("d", "pending_delivery", "cod", 53_000, 0)
        .await;
    let second_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent)
         VALUES ($1, $2, $3, 'M3啤酒 330ml', '250ml×6', '件', 6, 5, 30,
                 1000, 'base', 5000, 5000, 0)
         RETURNING id",
    )
    .bind(order.order_id)
    .bind(second_sku_id)
    .bind(second_unit_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种第二订单行");
    fx.mark_outbound_lines(
        &order,
        &[(fx.sku_id, 120, 325, 39000), (second_sku_id, 30, 200, 6000)],
    )
    .await;
    let task_no = fx
        .seed_task(
            order.order_id,
            "d",
            "pending_delivery",
            Some(fx.courier_e.courier_id),
        )
        .await;

    let stock_after_outbound: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT on_hand, reserved, cost_value::text FROM stock_balances
          WHERE warehouse_id = $1 ORDER BY sku_id",
    )
    .bind(fx.warehouse_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读出库后库存");
    assert_eq!(stock_after_outbound.len(), 2);
    assert!(
        stock_after_outbound
            .iter()
            .any(|(on_hand, reserved, cost)| *on_hand == 880
                && *reserved == 0
                && cost == "2860.00000000"),
        "首 SKU 出库后应为 880/0/2860：{stock_after_outbound:?}"
    );
    assert!(
        stock_after_outbound
            .iter()
            .any(|(on_hand, reserved, cost)| *on_hand == 70
                && *reserved == 0
                && cost == "140.00000000"),
        "次 SKU 出库后应为 70/0/140：{stock_after_outbound:?}"
    );

    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-cancel"),
        Some(json!({
            "reason": "客户临时取消",
            "items": [
                {"order_item_id": order.order_item_id, "qty": 10},
                {"order_item_id": second_item_id, "qty": 5}
            ],
            "collected_handling": null,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{created}");
    let inbound_no = created["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_no}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept"),
        Some(json!({
            "items": [
                {
                    "order_item_id": order.order_item_id,
                    "qty_received": 10,
                    "qty_restock": 10,
                    "qty_damaged": 0
                },
                {
                    "order_item_id": second_item_id,
                    "qty_received": 5,
                    "qty_restock": 5,
                    "qty_damaged": 0
                }
            ],
            "remark": "多 SKU 仓库验收"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "多 SKU 验收失败：{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert_eq!(fx.order_status(&order.order_no).await, "closed");
    let task_status: String =
        sqlx::query_scalar("SELECT status FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务");
    assert_eq!(task_status, "cancelled");

    let (moves, sku_count): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(DISTINCT sku_id) FROM stock_movements
          WHERE ref_type = 'return_inbound' AND kind = 'cancel_return_in'
            AND ref_id = (SELECT id FROM return_inbounds WHERE inbound_no = $1)",
    )
    .bind(&inbound_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读多 SKU 回补流水");
    assert_eq!((moves, sku_count), (2, 2), "每个 SKU 一条回补流水");

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "multi-sku").await;

    cleanup(&fx.pool, &tag).await;
}

/// N1 回归：多 SKU 退货中一个 SKU 全破损（qty_restock=0）无回补流水、另一个 SKU 回补，
/// §5.9 #4a/#4b 不误报（只统计 qty_restock > 0 的 SKU）。
#[tokio::test]
#[ignore]
async fn multi_sku_partial_damaged_restock_reconciliation() {
    let tag = format!("15e5{}", run_suffix());
    let fx = fixture(&tag).await;

    let second_sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '250ml×6', '瓶', 0.25, 'on') RETURNING id",
    )
    .bind(fx.product_id)
    .bind(format!("M15DSKU{tag}B"))
    .fetch_one(&fx.pool)
    .await
    .expect("种第二规格");
    let second_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '件', 6, 2000) RETURNING id",
    )
    .bind(second_sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种第二单位");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 100, 0, 200)",
    )
    .bind(fx.warehouse_id)
    .bind(second_sku_id)
    .execute(&fx.pool)
    .await
    .expect("种第二库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 100, 200, 'opening_import_row_seed')",
    )
    .bind(fx.warehouse_id)
    .bind(second_sku_id)
    .execute(&fx.pool)
    .await
    .expect("种第二期初流水");

    let order = fx
        .seed_order_base("e", "pending_delivery", "cod", 53_000, 0)
        .await;
    let second_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent)
         VALUES ($1, $2, $3, 'M3啤酒 330ml', '250ml×6', '件', 6, 5, 30,
                 1000, 'base', 5000, 5000, 0)
         RETURNING id",
    )
    .bind(order.order_id)
    .bind(second_sku_id)
    .bind(second_unit_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种第二订单行");
    fx.mark_outbound_lines(
        &order,
        &[(fx.sku_id, 120, 325, 39000), (second_sku_id, 30, 200, 6000)],
    )
    .await;
    let task_no = fx
        .seed_task(
            order.order_id,
            "e",
            "pending_delivery",
            Some(fx.courier_e.courier_id),
        )
        .await;

    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancellations", order.order_no),
        &fx.staff,
        &format!("m3-{tag}-cancel"),
        Some(json!({
            "reason": "客户临时取消",
            "items": [
                {"order_item_id": order.order_item_id, "qty": 10},
                {"order_item_id": second_item_id, "qty": 5}
            ],
            "collected_handling": null,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{created}");
    let inbound_no = created["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();

    // 首 SKU 全破损（qty_restock=0），次 SKU 全部回补（qty_restock=5）。
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/return-inbounds/{inbound_no}/accept"),
        &fx.staff,
        &format!("m3-{tag}-accept"),
        Some(json!({
            "items": [
                {
                    "order_item_id": order.order_item_id,
                    "qty_received": 10,
                    "qty_restock": 0,
                    "qty_damaged": 10
                },
                {
                    "order_item_id": second_item_id,
                    "qty_received": 5,
                    "qty_restock": 5,
                    "qty_damaged": 0
                }
            ],
            "remark": "全破损 + 回补混合验收"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "混合验收失败：{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert_eq!(accepted["items"][0]["qty_restock"], 0);
    assert_eq!(accepted["items"][1]["qty_restock"], 5);
    assert_eq!(fx.order_status(&order.order_no).await, "closed");
    let task_status: String =
        sqlx::query_scalar("SELECT status FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务");
    assert_eq!(task_status, "cancelled");

    // 首 SKU 库存不变（仍 880/0/2860），次 SKU 回补 30 瓶 / 60 元（100/0/200）。
    let stock: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT on_hand, reserved, cost_value::text FROM stock_balances
          WHERE warehouse_id = $1 ORDER BY sku_id",
    )
    .bind(fx.warehouse_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读混合验收后库存");
    assert_eq!(stock.len(), 2);
    assert!(
        stock.iter().any(|(on_hand, reserved, cost)| *on_hand == 880
            && *reserved == 0
            && cost == "2860.00000000"),
        "全破损 SKU 库存不得变化：{stock:?}"
    );
    assert!(
        stock.iter().any(|(on_hand, reserved, cost)| *on_hand == 100
            && *reserved == 0
            && cost == "200.00000000"),
        "回补 SKU 应回到 100/0/200：{stock:?}"
    );
    let moves: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT sku_id, qty_delta, amount_delta::text FROM stock_movements
          WHERE ref_type = 'return_inbound' AND kind = 'cancel_return_in'
            AND ref_id = (SELECT id FROM return_inbounds WHERE inbound_no = $1)",
    )
    .bind(&inbound_no)
    .fetch_all(&fx.pool)
    .await
    .expect("读回补流水");
    assert_eq!(moves.len(), 1, "只有回补 SKU 产生流水：{moves:?}");
    assert_eq!(moves[0].0, second_sku_id);
    assert_eq!(moves[0].1, 30);
    assert_eq!(moves[0].2.as_str(), "60.00000000");

    let order_like = format!("XS2026%{tag}%");
    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, &order_like, "multi-sku-damaged").await;

    cleanup(&fx.pool, &tag).await;
}
