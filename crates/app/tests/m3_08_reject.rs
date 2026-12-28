//! M3-08 异常重派 / 整单拒收（D10 / O14）集成用例。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_08_reject -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-08 DoD）：
//! - U86 整单拒收：建 `delivery_rejected` 退回单、任务 `cancelled`、订单仍 `delivering`；
//!   仓库验收后订单 `closed`（`closed_reason='rejected'`）、库存按原出库成本回补一次、
//!   配送费 0、无代收行、`collected_cent` 保持 0（未收款不得标记已收）；
//! - U86b 重复验收（不同幂等键）返回首次结果，不二次回补；
//! - D10 异常重派：任务与订单同向回 `pending_delivery`，清 `started_at`、写原因、不计费；
//! - 越权：非责任人/客户/无 `delivery.manage` 员工拒收 403，无 `outbound.confirm` 验收 403，
//!   仓库范围越权 403，客户身份验收 403；
//! - 已签收再拒收 409（顶层 `current_status` + `allowed_actions`）；
//! - 整单拒收验收：实收不等于应退（9/10、0/10、11/10）或可回库+破损不等于应退均 422
//!   `RETURN_QTY_EXCEEDS`，失败后仍可正常验收；
//! - 多 SKU 整单拒收按 SKU 逐行回补；同键拒收重放返回首次结果。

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

const PASSWORD: &str = "M3-reject-pass";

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
    sku_id: i64,
    box_unit_id: i64,
    /// 多 SKU 拒收用例的第二个规格（同商品、不同 SKU/换算）。
    second_sku_id: i64,
    second_box_unit_id: i64,
    courier: CourierFixture,
    other_courier: CourierFixture,
    customer_token: String,
    /// `delivery.manage` + `outbound.confirm`（全部仓库）。
    staff: String,
    /// 只有 `order.view`：拒收/验收都必须 403。
    staff_readonly: String,
    /// `outbound.confirm` 但仓库范围不含本用例仓库：验收必须 403。
    staff_other_warehouse: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
    task_no: String,
}

impl Fixture {
    async fn seed_task(&self, suffix: &str, payable_cent: i64) -> SeededOrder {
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
             VALUES ($1, $2, $3,
                     (SELECT user_id FROM identities WHERE id =
                        (SELECT identity_id FROM customers WHERE id = $3)),
                     'self', $4, 'cod', 'delivering', $5, $5, 0,
                     '丁老板', '13900003333', '上海市浦东新区 M8 路 8 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .bind(payable_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        let (unit_id, unit_name, factor, unit_price) = (self.box_unit_id, "箱", 12_i64, 4_800_i64);
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3 拒收测试品', '500ml×12', $4, $5, 10, 10 * $5,
                     $6, 'base', 10 * $6, 10 * $6, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(unit_id)
        .bind(unit_name)
        .bind(factor)
        .bind(unit_price)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");

        let task_no = format!("PS2026{suffix}");
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at)
             VALUES ($1, $2, $3, 'delivering', $4, now())",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.courier.courier_id)
        .execute(&self.pool)
        .await
        .expect("种配送任务");

        // 原销售出库（验收按此成本回补）：120 瓶 × 3.25 元 = 390 元。
        let outbound_id: i64 = sqlx::query_scalar(
            "INSERT INTO outbounds
               (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_at)
             VALUES ($1, $2, $3, 'sale', 'confirmed', 390, now())
             RETURNING id",
        )
        .bind(format!("CK2026{suffix}"))
        .bind(order_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种出库单");
        sqlx::query(
            "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
             VALUES ($1, $2, 120, 3.25, 390)",
        )
        .bind(outbound_id)
        .bind(self.sku_id)
        .execute(&self.pool)
        .await
        .expect("种出库明细");

        SeededOrder {
            order_no,
            order_id,
            order_item_id,
            task_no,
        }
    }

    /// 在既有订单/出库单上追加第二个 SKU 的明细（多 SKU 整单拒收用）。
    /// 第二个 SKU 的库存初始 100 瓶 / 200 元，出库成本 2.00 元/瓶。
    async fn add_second_line(&self, seeded: &SeededOrder) -> i64 {
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3 拒收测试品', '250ml×6', '件', 6, 5, 30,
                     1000, 'base', 5000, 5000, 0)
             RETURNING id",
        )
        .bind(seeded.order_id)
        .bind(self.second_sku_id)
        .bind(self.second_box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种第二订单行");
        sqlx::query(
            "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
             SELECT id, $2, 30, 2.00, 60 FROM outbounds WHERE order_id = $1",
        )
        .bind(seeded.order_id)
        .bind(self.second_sku_id)
        .execute(&self.pool)
        .await
        .expect("种第二出库明细");
        order_item_id
    }

    async fn task_row(
        &self,
        task_no: &str,
    ) -> (String, Option<i64>, bool, Option<String>, i64, i64) {
        sqlx::query_as(
            "SELECT status, courier_id, started_at IS NOT NULL, abnormal_reason,
                    delivery_fee_cent, collected_cent
               FROM delivery_tasks WHERE task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读任务")
    }

    async fn order_row(&self, order_no: &str) -> (String, Option<String>, i64, i64) {
        sqlx::query_as(
            "SELECT status, closed_reason, collected_cent, recovery_cent
               FROM orders WHERE order_no = $1",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读订单")
    }

    async fn rejected_inbound(&self, task_no: &str) -> (String, String, i64, i64) {
        sqlx::query_as(
            "SELECT r.inbound_no, r.status, ri.qty_expected, ri.qty_restock
               FROM return_inbounds r
               JOIN delivery_tasks t ON t.id = r.delivery_task_id
               JOIN return_inbound_items ri ON ri.inbound_id = r.id
              WHERE t.task_no = $1 AND r.source = 'delivery_rejected'",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读拒收退回单")
    }

    async fn inbound_count(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM return_inbounds r
               JOIN delivery_tasks t ON t.id = r.delivery_task_id
              WHERE t.task_no = $1 AND r.source = 'delivery_rejected'",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读退回单数")
    }

    async fn inbound_item_rows(&self, inbound_no: &str) -> Vec<(i64, i64, i64, i64)> {
        sqlx::query_as(
            "SELECT ri.order_item_id, ri.qty_expected, ri.qty_restock, ri.qty_damaged
               FROM return_inbound_items ri
               JOIN return_inbounds r ON r.id = ri.inbound_id
              WHERE r.inbound_no = $1
              ORDER BY ri.order_item_id",
        )
        .bind(inbound_no)
        .fetch_all(&self.pool)
        .await
        .expect("读退回明细")
    }

    async fn stock_row_for(&self, sku_id: i64) -> (i64, i64) {
        sqlx::query_as(
            "SELECT on_hand, cost_value::bigint FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("读库存")
    }

    async fn stock_row(&self) -> (i64, i64) {
        self.stock_row_for(self.sku_id).await
    }

    /// 返回 (拒收专用 kind 条数, 回补总条数, 回补金额合计)。
    async fn restock_movements(&self, inbound_no: &str) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT count(*) FILTER (WHERE m.kind = 'delivery_rejected_in'),
                    count(*),
                    COALESCE(sum(m.amount_delta), 0)::bigint
               FROM stock_movements m
               JOIN return_inbounds r ON r.id = m.ref_id
              WHERE r.inbound_no = $1 AND m.ref_type = 'return_inbound'",
        )
        .bind(inbound_no)
        .fetch_one(&self.pool)
        .await
        .expect("读回补流水")
    }

    async fn cash_rows(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM cash_collections c
               JOIN delivery_tasks t ON t.id = c.task_id
              WHERE t.task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读代收行数")
    }

    async fn order_log_count(&self, order_no: &str, event: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM order_status_logs l
               JOIN orders o ON o.id = l.order_id
              WHERE o.order_no = $1 AND l.event = $2",
        )
        .bind(order_no)
        .bind(event)
        .fetch_one(&self.pool)
        .await
        .expect("读状态流水")
    }

    async fn audit_count(&self, task_no: &str, action: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs a
               JOIN delivery_tasks t ON t.id = a.object_id
              WHERE a.action = $1 AND a.object_type = 'delivery_task' AND t.task_no = $2",
        )
        .bind(action)
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读审计")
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

fn reject_uri(task_no: &str) -> String {
    format!("/api/v1/delivery-tasks/{task_no}/reject")
}

fn accept_uri(inbound_no: &str) -> String {
    format!("/api/v1/return-inbounds/{inbound_no}/accept")
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

async fn add_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let token = format!("m3-reject-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_reject_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS8{tag}{index:03}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("拒收配送员{index}"))
    .bind(format!("139{tag}{index:04}"))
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

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    can_view_cost: bool,
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, $2, $3, 'all', 'all', $4, $5)
         RETURNING id",
    )
    .bind(format!("M3-reject-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");

    let login_name = format!("m3_reject_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_reject_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3RJ{suffix}{tag}"))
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

async fn fixture(tag: &str) -> Option<Fixture> {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            return None;
        }
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 拒收仓', false)
         RETURNING id",
    )
    .bind(format!("M3WH8{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3拒收分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 拒收测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PT8{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU8{tag}"))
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
    let second_sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '250ml×6', '瓶', 0.25, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU8{tag}B"))
    .fetch_one(&pool)
    .await
    .expect("种第二规格");
    let second_box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '件', 6, 2000) RETURNING id",
    )
    .bind(second_sku_id)
    .fetch_one(&pool)
    .await
    .expect("种第二单位");

    // 初始库存：1000 瓶 / 3250 元（3.25 元/瓶）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 1000, 0, 3250)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 100, 0, 200)",
    )
    .bind(warehouse_id)
    .bind(second_sku_id)
    .execute(&pool)
    .await
    .expect("种第二库存");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_reject_customer_{tag}"))
            .bind(format!("139{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3KH8{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M3 拒收客户{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier = add_courier(&pool, tag, 0).await;
    let other_courier = add_courier(&pool, tag, 1).await;
    let customer_token = format!("m3-reject-{tag}-customer");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(customer_user)
    .bind(session_token_hash(&customer_token))
    .bind(customer_identity)
    .execute(&pool)
    .await
    .expect("种客户会话");

    let manage_login = add_staff(
        &pool,
        tag,
        "manage",
        vec!["delivery.manage".to_owned(), "outbound.confirm".to_owned()],
        false,
        true,
        vec![],
    )
    .await;
    let readonly_login = add_staff(
        &pool,
        tag,
        "readonly",
        vec!["order.view".to_owned()],
        false,
        true,
        vec![],
    )
    .await;
    let other_warehouse_login = add_staff(
        &pool,
        tag,
        "otherwh",
        vec!["delivery.manage".to_owned(), "outbound.confirm".to_owned()],
        false,
        false,
        vec![999_999],
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &manage_login).await;
    let staff_readonly = staff_login(&router, &readonly_login).await;
    let staff_other_warehouse = staff_login(&router, &other_warehouse_login).await;

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        sku_id,
        box_unit_id,
        second_sku_id,
        second_box_unit_id,
        courier,
        other_courier,
        customer_token,
        staff,
        staff_readonly,
        staff_other_warehouse,
    })
}

/// 按本用例唯一 tag 清理（外键顺序；只追加的流水删不掉就靠 tag 隔离）。
async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!(
            "DELETE FROM stock_movements WHERE warehouse_id = (SELECT id FROM warehouses WHERE code = 'M3WH8{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id = (SELECT id FROM warehouses WHERE code = 'M3WH8{tag}')"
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
            "DELETE FROM cash_collections WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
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
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M3 拒收客户{tag}')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_reject\\_%{tag}%'"),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M3 拒收客户{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-reject-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M3SKU8{tag}%')"
        ),
        format!("DELETE FROM skus WHERE code LIKE 'M3SKU8{tag}%'"),
        format!("DELETE FROM products WHERE code = 'M3PT8{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3拒收分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M3WH8{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// U86：整单拒收 → 验收 → 订单 closed、库存回补一次、未收款。
#[tokio::test]
async fn u86_reject_then_accept_restocks_once_and_closes_order() {
    let tag = format!("u86{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx.seed_task("a", 48_000).await;

    let reject_key = format!("reject-{tag}");
    let (status, body) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &reject_key,
        json!({"reason": "客户整单拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收失败：{body}");
    assert_eq!(body["task"]["status"], "cancelled");
    let inbound_no = body["return_inbound_no"]
        .as_str()
        .expect("必须返回 return_inbound_no")
        .to_owned();
    assert!(inbound_no.starts_with("RT"), "退回单号前缀：{inbound_no}");

    // 同键同参重放：返回首次结果，不建第二张退回单。
    let (status, replay) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &reject_key,
        json!({"reason": "客户整单拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{replay}");
    assert_eq!(replay["return_inbound_no"], inbound_no.as_str());
    assert_eq!(
        fx.inbound_count(&seeded.task_no).await,
        1,
        "重放不得建第二张单"
    );

    let (task_status, courier_id, _, reason, fee, collected) = fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "cancelled");
    assert!(courier_id.is_none(), "拒收退回要清责任人");
    assert_eq!(reason.as_deref(), Some("客户整单拒收"));
    assert_eq!(fee, 0, "拒收不计配送费");
    assert_eq!(collected, 0, "未收款不得标记已收");

    let (order_status, closed_reason, order_collected, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "delivering", "验收前订单不得提前关闭");
    assert!(closed_reason.is_none());
    assert_eq!(order_collected, 0);

    let (inbound_no_read, inbound_status, qty_expected, qty_restock) =
        fx.rejected_inbound(&seeded.task_no).await;
    assert_eq!(inbound_no_read, inbound_no);
    assert_eq!(inbound_status, "pending");
    assert_eq!(qty_expected, 10, "整单退回 = 全部 10 箱");
    assert_eq!(qty_restock, 0);
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 0);

    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-{tag}"),
        json!({
            "items": [{
                "order_item_id": seeded.order_item_id,
                "qty_received": 10,
                "qty_restock": 10,
                "qty_damaged": 0
            }],
            "remark": "整单退回验收"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "验收失败：{body}");
    assert_eq!(body["status"], "accepted");
    assert_eq!(body["source"], "delivery_rejected");
    assert_eq!(body["items"][0]["qty_restock"], 10);

    let (order_status, closed_reason, order_collected, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("rejected"));
    assert_eq!(order_collected, 0, "未收款不得标记已收");
    assert_eq!(fx.order_log_count(&seeded.order_no, "rejected").await, 1);

    let (on_hand, cost_value) = fx.stock_row().await;
    assert_eq!(on_hand, 1_120, "1000 + 10 箱 × 12 瓶");
    assert_eq!(cost_value, 3_640, "3250 + 390 元（按原出库成本）");
    let (rejected_moves, moves, amount) = fx.restock_movements(&inbound_no).await;
    assert_eq!(rejected_moves, 1, "拒收回补使用专用 kind");
    assert_eq!(moves, 1, "同一入库单同一 SKU 只回补一次");
    assert_eq!(amount, 390, "回补流水金额 = 390 元");
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 0, "拒收不产生代收");
    assert_eq!(
        fx.audit_count(&seeded.task_no, "delivery.task.rejected")
            .await,
        1
    );

    // 不同幂等键重复验收：返回首次结果，不再回补。
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-again-{tag}"),
        json!({
            "items": [{
                "order_item_id": seeded.order_item_id,
                "qty_received": 10,
                "qty_restock": 10,
                "qty_damaged": 0
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复验收必须 200：{body}");
    assert_eq!(body["status"], "accepted");
    let (on_hand, cost_value) = fx.stock_row().await;
    assert_eq!(on_hand, 1_120, "重复验收不得二次回补");
    assert_eq!(cost_value, 3_640, "成本不得二次回补");
    assert_eq!(fx.restock_movements(&inbound_no).await.1, 1);
}

/// U86e：多 SKU 整单拒收 → 验收按 SKU 逐行回补，各写一条专用流水。
#[tokio::test]
async fn u86e_multi_sku_reject_accept_restocks_each_sku() {
    let tag = format!("u86e{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx.seed_task("m", 48_000).await;
    let second_item_id = fx.add_second_line(&seeded).await;

    let (status, body) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("reject-{tag}"),
        json!({"reason": "两个规格都拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收失败：{body}");
    let inbound_no = body["return_inbound_no"].as_str().unwrap().to_owned();

    let rows = fx.inbound_item_rows(&inbound_no).await;
    assert_eq!(rows.len(), 2, "退回单必须包含两个 SKU 的明细");
    assert_eq!(rows[0].1, 10);
    assert_eq!(rows[1].1, 5);

    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-{tag}"),
        json!({"items": [
            {"order_item_id": seeded.order_item_id,
             "qty_received": 10, "qty_restock": 10, "qty_damaged": 0},
            {"order_item_id": second_item_id,
             "qty_received": 5, "qty_restock": 5, "qty_damaged": 0}
        ]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "多 SKU 验收失败：{body}");
    assert_eq!(body["status"], "accepted");
    assert_eq!(body["items"].as_array().map(Vec::len), Some(2));

    assert_eq!(fx.order_row(&seeded.order_no).await.0, "closed");
    assert_eq!(fx.stock_row().await, (1_120, 3_640), "第一个 SKU");
    assert_eq!(
        fx.stock_row_for(fx.second_sku_id).await,
        (130, 260),
        "第二个 SKU：100 + 5 × 6 瓶，200 + 60 元"
    );
    let (rejected_moves, moves, amount) = fx.restock_movements(&inbound_no).await;
    assert_eq!(rejected_moves, 2, "每个 SKU 一条专用 kind");
    assert_eq!(moves, 2);
    assert_eq!(amount, 450, "390 + 60 元");
}

/// U86b：D10 异常重派，不新建任务、不计费、订单回待配送。
#[tokio::test]
async fn u86b_retry_returns_task_and_order_to_pending_delivery() {
    let tag = format!("u86b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx.seed_task("b", 48_000).await;

    let (status, body) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("retry-{tag}"),
        json!({"reason": "收货人临时不在", "action": "retry"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重派失败：{body}");
    assert_eq!(body["task"]["status"], "pending_delivery");
    assert!(body["return_inbound_no"].is_null());

    let (task_status, courier_id, started_at, reason, fee, collected) =
        fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(courier_id, Some(fx.courier.courier_id), "重派保留责任人");
    assert!(!started_at, "重派必须清 started_at");
    assert_eq!(reason.as_deref(), Some("收货人临时不在"));
    assert_eq!(fee, 0);
    assert_eq!(collected, 0);

    let (order_status, closed_reason, _, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "pending_delivery");
    assert!(closed_reason.is_none());
    assert_eq!(fx.inbound_count(&seeded.task_no).await, 0, "重派不建退回单");
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 0);
}

/// 越权：非责任人、客户、无 `delivery.manage` 员工都不得拒收；无 `outbound.confirm` 不得验收。
#[tokio::test]
async fn u86c_reject_and_accept_permissions() {
    let tag = format!("u86c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx.seed_task("c", 48_000).await;

    for (index, (token, label)) in [
        (fx.other_courier.token.as_str(), "非责任人"),
        (fx.customer_token.as_str(), "客户"),
        (fx.staff_readonly.as_str(), "无 delivery.manage"),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, body) = post(
            &fx.router,
            &reject_uri(&seeded.task_no),
            token,
            &format!("deny-{index}-{tag}"),
            json!({"reason": "无权限", "action": "retry"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label} 必须 403：{body}");
    }
    assert_eq!(fx.task_row(&seeded.task_no).await.0, "delivering");

    // 正面：后台 `delivery.manage` 可代替配送员登记重派。
    let staff_seeded = fx.seed_task("c2", 48_000).await;
    let (status, body) = post(
        &fx.router,
        &reject_uri(&staff_seeded.task_no),
        &fx.staff,
        &format!("staff-reject-{tag}"),
        json!({"reason": "后台登记异常", "action": "retry"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "delivery.manage 拒收必须成功：{body}"
    );
    assert_eq!(
        fx.task_row(&staff_seeded.task_no).await.0,
        "pending_delivery"
    );

    let (status, body) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("return-{tag}"),
        json!({"reason": "整单拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收失败：{body}");
    let inbound_no = body["return_inbound_no"].as_str().unwrap();

    // 客户身份不得验收。
    let (status, body) = post(
        &fx.router,
        &accept_uri(inbound_no),
        &fx.customer_token,
        &format!("accept-customer-{tag}"),
        json!({"items": [{
            "order_item_id": seeded.order_item_id,
            "qty_received": 10, "qty_restock": 10, "qty_damaged": 0
        }]}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客户身份验收必须 403：{body}"
    );

    // 有 outbound.confirm 但仓库范围不含本仓：403。
    let (status, body) = post(
        &fx.router,
        &accept_uri(inbound_no),
        &fx.staff_other_warehouse,
        &format!("accept-scope-{tag}"),
        json!({"items": [{
            "order_item_id": seeded.order_item_id,
            "qty_received": 10, "qty_restock": 10, "qty_damaged": 0
        }]}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仓库范围越权必须 403：{body}"
    );

    let (status, body) = post(
        &fx.router,
        &accept_uri(inbound_no),
        &fx.staff_readonly,
        &format!("accept-deny-{tag}"),
        json!({"items": [{
            "order_item_id": seeded.order_item_id,
            "qty_received": 10, "qty_restock": 10, "qty_damaged": 0
        }]}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 outbound.confirm 必须 403：{body}"
    );
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "delivering");
}

/// 已签收后不得拒收（409 顶层状态）；已代收重派 409 且 `allowed_actions` 不含 `reject`；
/// 整单拒收验收数量不等于应退 422 且失败后仍可正常验收。
#[tokio::test]
async fn u86d_state_and_quantity_guards() {
    let tag = format!("u86d{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx.seed_task("d", 48_000).await;
    sqlx::query(
        "UPDATE delivery_tasks SET status = 'completed', signed_at = now() WHERE task_no = $1",
    )
    .bind(&seeded.task_no)
    .execute(&fx.pool)
    .await
    .expect("置为已签收");
    sqlx::query("UPDATE orders SET status = 'completed' WHERE id = $1")
        .bind(seeded.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单置为已完成");

    let (status, body) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("completed-{tag}"),
        json!({"reason": "已签收后再拒收", "action": "retry"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["current_status"], "completed");
    assert!(body["allowed_actions"].is_array());

    // 已代收（collected_cent > 0）的任务：重派 409，且 allowed_actions 不得再引导 reject。
    let collected = fx.seed_task("f", 48_000).await;
    sqlx::query("UPDATE delivery_tasks SET collected_cent = 100 WHERE task_no = $1")
        .bind(&collected.task_no)
        .execute(&fx.pool)
        .await
        .expect("置已代收");
    let (status, body) = post(
        &fx.router,
        &reject_uri(&collected.task_no),
        &fx.courier.token,
        &format!("collected-retry-{tag}"),
        json!({"reason": "已代收后重派", "action": "retry"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已代收重派必须 409：{body}");
    assert_eq!(body["current_status"], "delivering");
    let actions = body["allowed_actions"].as_array().expect("allowed_actions");
    assert!(
        !actions
            .iter()
            .any(|action| action.as_str() == Some("reject")),
        "已代收时 allowed_actions 不得包含 reject：{body}"
    );

    // 另起一单，验证验收数量越界与失败后可重试。
    let seeded = fx.seed_task("e", 48_000).await;
    let (status, body) = post(
        &fx.router,
        &reject_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("return-e-{tag}"),
        json!({"reason": "整单拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收失败：{body}");
    let inbound_no = body["return_inbound_no"].as_str().unwrap();

    // 整单拒收语义：实收必须等于应退，少收（9/10）、零收（0/10）、超收（11/10）一律 422。
    for (index, (received, restock, damaged)) in
        [(9, 9, 0), (0, 0, 0), (11, 11, 0)].into_iter().enumerate()
    {
        let (status, body) = post(
            &fx.router,
            &accept_uri(inbound_no),
            &fx.staff,
            &format!("received-{index}-{tag}"),
            json!({"items": [{
                "order_item_id": seeded.order_item_id,
                "qty_received": received,
                "qty_restock": restock,
                "qty_damaged": damaged
            }]}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "实收 {received}/10 必须 422：{body}"
        );
        assert_eq!(body["code"], "RETURN_QTY_EXCEEDS");
        assert!(
            body["details"]
                .as_array()
                .is_some_and(|items| !items.is_empty()),
            "422 必须带 details：{body}"
        );
        assert_eq!(fx.order_row(&seeded.order_no).await.0, "delivering");
        assert_eq!(fx.stock_row().await.0, 1_000, "实收不等于应退不得回补");
    }

    // 实收等于应退但可回库 + 破损不等于应退：422，不得关单。
    let (status, body) = post(
        &fx.router,
        &accept_uri(inbound_no),
        &fx.staff,
        &format!("sum-{tag}"),
        json!({"items": [{
            "order_item_id": seeded.order_item_id,
            "qty_received": 10, "qty_restock": 9, "qty_damaged": 0
        }]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "RETURN_QTY_EXCEEDS");
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "delivering");
    assert_eq!(fx.stock_row().await.0, 1_000, "数量不平不得回补");

    let (status, body) = post(
        &fx.router,
        &accept_uri(inbound_no),
        &fx.staff,
        &format!("ok-{tag}"),
        json!({"items": [{
            "order_item_id": seeded.order_item_id,
            "qty_received": 10, "qty_restock": 10, "qty_damaged": 0
        }]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "失败回滚后仍应可验收：{body}");
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "closed");
}
