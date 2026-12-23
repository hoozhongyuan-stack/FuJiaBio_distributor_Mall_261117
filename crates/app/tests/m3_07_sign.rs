//! M3-07 签收（真实数据库）。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_07_sign -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-07 DoD）：
//! - U79 COD 签收：回收抵扣、实收现金、配送费按实收计提、代收行、COD 券核销；
//! - U80 在线已付：实收必须为 0、不生成代收行、不要求支付渠道；
//! - U81 部分签收：自动生成 `delivery_shortage` 退货入库单（差额为销售单位）；
//! - U91 全额抵扣：回收 = 原应收、实收 0、不建代收行；
//! - U92 回收超应收 422；U92b 在线/零元携带回收 422 `RECOVERY_NOT_ALLOWED`；
//! - U93 实收超订单量 422（`details[].index`）；U93b 全部为 0 拒绝；U93c `items` 缺失 422；
//! - U94 未配置收益规则时配送员收益返回 null（不按箱折算，也不拿成本值顶替），后台成本口径仍为 0；
//! - U99 非责任人签收 403；U99b 停用身份 403；U99c 客户身份 403；
//! - U79b `order.signed` / `delivery.signed` 与 `delivery.task.signed` 审计各 1 条；
//! - U111 10 个并发签收只落 1 条签收记录、1 行代收，配送费/outbox/审计只写一次；
//! - U122 重复签收返回首次结果，不再新增代收/费用/少货单；
//! - U124 试算按行入参（实收 8 箱）与正式签收同为 24 元、`billable_qty` 一致；
//!   U124b 10 箱全量用例作为补充。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::session_token_hash;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use tower::ServiceExt;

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
    bottle_unit_id: i64,
    recovery_on_id: i64,
    recovery_off_id: i64,
    courier: CourierFixture,
    other_courier: CourierFixture,
    /// 客户身份令牌（验证非配送员身份不得签收）。
    customer_token: String,
}

impl Fixture {
    /// 种一张订单 + 一行明细 + 配送任务；`payment_method` 与实收金额由用例指定。
    #[allow(clippy::too_many_arguments)]
    async fn seed_task(
        &self,
        suffix: &str,
        payment_method: &str,
        payable_cent: i64,
        paid_cent: i64,
        qty: i64,
        unit: Unit,
        unit_fee_cent: i64,
        task_status: &str,
        courier_id: i64,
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
             VALUES ($1, $2, $3,
                     (SELECT user_id FROM identities WHERE id =
                        (SELECT identity_id FROM customers WHERE id = $3)),
                     'self', $4, $5, $6, $7, $7, $8,
                     '丁老板', '13900002222', '上海市浦东新区 M7 路 7 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .bind(payment_method)
        .bind(task_status)
        .bind(payable_cent)
        .bind(paid_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        let (unit_id, unit_name, factor, unit_price) = match unit {
            Unit::Box => (self.box_unit_id, "箱", 12_i64, 4_800_i64),
            Unit::Bottle => (self.bottle_unit_id, "瓶", 1, 500),
        };
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3 签收测试品', '500ml×12', $4, $5, $6, $6 * $5,
                     $7, 'base', $6 * $7, $6 * $7, $8)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(unit_id)
        .bind(unit_name)
        .bind(factor)
        .bind(qty)
        .bind(unit_price)
        .bind(unit_fee_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");

        let task_no = format!("PS2026{suffix}");
        let courier_fee_cent = (unit_fee_cent > 0).then_some(unit_fee_cent * qty);
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at, courier_fee_cent)
             VALUES ($1, $2, $3, $4, $5,
                     CASE WHEN $4 IN ('delivering', 'completed') THEN now() ELSE NULL END,
                     $6)",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(task_status)
        .bind(courier_id)
        .bind(courier_fee_cent)
        .execute(&self.pool)
        .await
        .expect("种配送任务");

        SeededOrder {
            order_no,
            order_id,
            order_item_id,
            task_no,
        }
    }

    /// 给订单挂一张「占用中」的券（COD 签收时 occupied → used）。
    async fn attach_occupied_coupon(&self, order_id: i64) {
        let coupon_id: i64 = sqlx::query_scalar(
            "INSERT INTO coupons
               (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
                per_user_limit, valid_from, valid_to, status)
             VALUES ($1, 'no_threshold', 500, 0, 10, 9, 1, 1,
                     now() - interval '1 day', now() + interval '30 days', 'active')
             RETURNING id",
        )
        .bind(format!("M3签收券{}", self.tag))
        .fetch_one(&self.pool)
        .await
        .expect("种券");
        let instance_id: i64 = sqlx::query_scalar(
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
             VALUES ($1, $2, $3, 500, 500, 1)",
        )
        .bind(order_id)
        .bind(instance_id)
        .bind(coupon_id)
        .execute(&self.pool)
        .await
        .expect("种订单券");
    }

    async fn task_row(&self, task_no: &str) -> TaskSnapshot {
        sqlx::query_as(
            "SELECT status, delivery_fee_cent, collected_cent, recovery_cent,
                    signed_at IS NOT NULL
               FROM delivery_tasks WHERE task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读任务")
    }

    async fn order_row(&self, order_no: &str) -> OrderSnapshotRow {
        sqlx::query_as(
            "SELECT status, collected_cent, recovery_cent FROM orders WHERE order_no = $1",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读订单")
    }

    async fn sign_count(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM sign_records s
               JOIN delivery_tasks t ON t.id = s.task_id
              WHERE t.task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读签收数")
    }

    async fn sign_item_qty(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT COALESCE(sum(si.qty_received), 0)::bigint
               FROM sign_items si
               JOIN sign_records s ON s.id = si.sign_id
               JOIN delivery_tasks t ON t.id = s.task_id
              WHERE t.task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读签收明细")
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

    async fn cash_receivable(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT c.receivable_cent FROM cash_collections c
               JOIN delivery_tasks t ON t.id = c.task_id
              WHERE t.task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读代收应收")
    }

    async fn shortage_row(&self, task_no: &str) -> Option<(String, String, i64)> {
        sqlx::query_as(
            "SELECT r.inbound_no, r.status, ri.qty_expected
               FROM return_inbounds r
               JOIN delivery_tasks t ON t.id = r.delivery_task_id
               JOIN return_inbound_items ri ON ri.inbound_id = r.id
              WHERE t.task_no = $1 AND r.source = 'delivery_shortage'",
        )
        .bind(task_no)
        .fetch_optional(&self.pool)
        .await
        .expect("读少货入库单")
    }

    async fn shortage_count(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM return_inbounds r
               JOIN delivery_tasks t ON t.id = r.delivery_task_id
              WHERE t.task_no = $1 AND r.source = 'delivery_shortage'",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读少货入库单数")
    }

    async fn coupon_status(&self) -> (String, bool) {
        sqlx::query_as(
            "SELECT status, used_at IS NOT NULL
               FROM coupon_instances
              WHERE coupon_id = (SELECT id FROM coupons WHERE name = $1)",
        )
        .bind(format!("M3签收券{}", self.tag))
        .fetch_one(&self.pool)
        .await
        .expect("读券状态")
    }

    async fn signed_order_logs(&self, order_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM order_status_logs l
               JOIN orders o ON o.id = l.order_id
              WHERE o.order_no = $1 AND l.event = 'signed'",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读状态流水")
    }

    async fn unit_fee_snapshot(&self, order_item_id: i64) -> i64 {
        sqlx::query_scalar("SELECT delivery_fee_cent FROM order_items WHERE id = $1")
            .bind(order_item_id)
            .fetch_one(&self.pool)
            .await
            .expect("读单位配送费快照")
    }

    /// outbox 事件条数（`dedupe_key = "<event_type>:<单号>"`）。
    async fn outbox_count(&self, event_type: &str, no: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE dedupe_key = $1")
            .bind(format!("{event_type}:{no}"))
            .fetch_one(&self.pool)
            .await
            .expect("读 outbox 条数")
    }

    /// 审计条数（`action` + 任务对象）。
    async fn audit_count(&self, action: &str, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs a
               JOIN delivery_tasks t ON t.id = a.object_id
              WHERE a.action = $1 AND a.object_type = 'delivery_task' AND t.task_no = $2",
        )
        .bind(action)
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读审计条数")
    }
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
    task_no: String,
}

/// `(status, delivery_fee_cent, collected_cent, recovery_cent, signed)`。
type TaskSnapshot = (String, i64, i64, i64, bool);
/// `(status, collected_cent, recovery_cent)`。
type OrderSnapshotRow = (String, i64, i64);

#[derive(Clone, Copy)]
enum Unit {
    Box,
    Bottle,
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

async fn preview(router: &Router, task_no: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(preview_uri(task_no))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造试算请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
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
        .expect("构造签收请求");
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

async fn add_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let token = format!("m3-sign-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_sign_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS{tag}{index:03}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("签收配送员{index}"))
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
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 签收仓', false)
         RETURNING id",
    )
    .bind(format!("M3WH7{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3签收分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 签收测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PT7{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU7{tag}"))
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
    let bottle_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '瓶', 1, 500) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种瓶");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_sign_customer_{tag}"))
            .bind(format!("139{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3KH7{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M3 签收客户{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let recovery_on_id: i64 = sqlx::query_scalar(
        "INSERT INTO recovery_products (name, unit_name, unit_price_cent, status)
         VALUES ($1, '个', 1000, 'on') RETURNING id",
    )
    .bind(format!("周转箱{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种回收商品");
    let recovery_off_id: i64 = sqlx::query_scalar(
        "INSERT INTO recovery_products (name, unit_name, unit_price_cent, status)
         VALUES ($1, '个', 500, 'off') RETURNING id",
    )
    .bind(format!("旧筐{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种停用回收商品");

    let courier = add_courier(&pool, tag, 0).await;
    let other_courier = add_courier(&pool, tag, 1).await;
    let customer_token = format!("m3-sign-{tag}-customer");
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

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        sku_id,
        box_unit_id,
        bottle_unit_id,
        recovery_on_id,
        recovery_off_id,
        courier,
        other_courier,
        customer_token,
    })
}

/// 按本用例唯一 tag 清理（外键顺序；订单流水只追加，删不掉的靠 tag 隔离）。
async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!("DELETE FROM outbox_events WHERE dedupe_key LIKE '%{tag}%'"),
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
            "DELETE FROM coupon_instances WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M3 签收客户{tag}')"
        ),
        format!("DELETE FROM coupons WHERE name = 'M3签收券{tag}'"),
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
               (SELECT id FROM customers WHERE company_name = 'M3 签收客户{tag}')"
        ),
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
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M3 签收客户{tag}'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!("DELETE FROM recovery_products WHERE name IN ('周转箱{tag}', '旧筐{tag}')"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M3SKU7{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M3SKU7{tag}'"),
        format!("DELETE FROM products WHERE code = 'M3PT7{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3签收分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M3WH7{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

fn sign_uri(task_no: &str) -> String {
    format!("/api/v1/delivery-tasks/{task_no}/sign")
}

fn preview_uri(task_no: &str) -> String {
    format!("/api/v1/delivery-tasks/{task_no}/sign-preview")
}

/// U79：COD 签收含回收抵扣、代收行与券核销。
#[tokio::test]
async fn u79_cod_sign_with_recovery_creates_cash_and_consumes_coupon() {
    let tag = format!("u79{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;
    fx.attach_occupied_coupon(seeded.order_id).await;

    let (status, preview) =
        preview(&fx.router, &seeded.task_no, &fx.courier.token, json!({})).await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview}");
    assert_eq!(preview["receivable_cent"], 48_000);
    assert_eq!(
        preview["courier_fee_cent"], 3_000,
        "配送员收益取任务独立快照（3 元/箱 × 10 箱）"
    );
    assert!(preview.get("delivery_fee_cent").is_none());
    let candidates = preview["recovery_candidates"].as_array().unwrap();
    assert!(
        candidates
            .iter()
            .any(|item| item["recovery_product_id"] == fx.recovery_on_id),
        "启用回收商品必须在候选里"
    );
    assert!(
        !candidates
            .iter()
            .any(|item| item["recovery_product_id"] == fx.recovery_off_id),
        "停用回收商品不得出现在候选里"
    );

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u79"),
        json!({
            "signer_name": "张三",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": fx.recovery_on_id, "qty": 20}],
            "actual_collected_cent": 28_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{body}");
    assert_eq!(body["order_status"], "completed");
    assert_eq!(body["recovery_cent"], 20_000);
    assert_eq!(body["actual_collected_cent"], 28_000);
    assert_eq!(body["courier_fee_cent"], 3_000);
    assert!(body.get("delivery_fee_cent").is_none());
    assert!(body["shortage_inbound_no"].is_null(), "无少货不得建入库单");

    let (task_status, task_fee, task_collected, task_recovery, task_signed) =
        fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "completed");
    assert!(task_signed);
    assert_eq!(task_fee, 3_000);
    assert_eq!(task_collected, 28_000);
    assert_eq!(task_recovery, 20_000);

    let (order_status, order_collected, order_recovery) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "completed");
    assert_eq!(order_collected, 28_000);
    assert_eq!(order_recovery, 20_000);
    assert_eq!(fx.sign_count(&seeded.task_no).await, 1);
    assert_eq!(fx.sign_item_qty(&seeded.task_no).await, 10);
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 1);
    assert_eq!(fx.cash_receivable(&seeded.task_no).await, 28_000);
    assert_eq!(fx.signed_order_logs(&seeded.order_no).await, 1);

    let (coupon_status, used_at_set) = fx.coupon_status().await;
    assert_eq!(coupon_status, "used", "COD 签收必须核销占用中的券");
    assert!(used_at_set);
}

/// U80：在线已付订单实收必须为 0，不建代收行。
#[tokio::test]
async fn u80_online_sign_requires_zero_cash() {
    let tag = format!("u80{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "online",
            46_800,
            46_800,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u80"),
        json!({
            "signer_name": "李四",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 0,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "在线订单签收失败：{body}");
    assert_eq!(body["courier_fee_cent"], 3_000);
    assert_eq!(body["actual_collected_cent"], 0);
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 0, "无代收不得建行");
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "completed");
}

/// U81：部分签收自动建少货入库单（差额为销售单位）。
#[tokio::test]
async fn u81_partial_sign_creates_shortage_inbound() {
    let tag = format!("u81{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u81"),
        json!({
            "signer_name": "王五",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 8}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "部分签收失败：{body}");
    assert_eq!(
        body["courier_fee_cent"], 3_000,
        "配送员收益取任务快照（不按部分签收重算）"
    );
    assert_eq!(
        fx.task_row(&seeded.task_no).await.1,
        2_400,
        "后台成本口径仍按实收 8 箱计提"
    );
    let inbound_no = body["shortage_inbound_no"]
        .as_str()
        .expect("少货必须回入库单号");
    assert!(inbound_no.starts_with("RT"));

    let (inbound, status, qty) = fx
        .shortage_row(&seeded.task_no)
        .await
        .expect("少货入库单必须存在");
    assert_eq!(inbound, inbound_no);
    assert_eq!(status, "pending");
    assert_eq!(qty, 2, "差额按销售单位（箱）");
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "completed");
}

/// U91：回收刚好等于原应收 → 实收 0、不建代收行、券仍核销。
#[tokio::test]
async fn u91_full_recovery_needs_no_cash_collection() {
    let tag = format!("u91{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;
    fx.attach_occupied_coupon(seeded.order_id).await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u91"),
        json!({
            "signer_name": "赵六",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": fx.recovery_on_id, "qty": 48}],
            "actual_collected_cent": 0,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全额抵扣失败：{body}");
    assert_eq!(body["recovery_cent"], 48_000);
    assert_eq!(body["actual_collected_cent"], 0);
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 0);
    let (coupon_status, _) = fx.coupon_status().await;
    assert_eq!(coupon_status, "used", "全额抵扣也必须核销券");
    assert_eq!(fx.task_row(&seeded.task_no).await.1, 3_000);
}

/// U92：回收超原应收 422，不写签收、不改订单。
#[tokio::test]
async fn u92_recovery_over_receivable_is_422() {
    let tag = format!("u92{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u92"),
        json!({
            "signer_name": "钱七",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": fx.recovery_on_id, "qty": 50}],
            "actual_collected_cent": 0,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "RECOVERY_EXCEEDS_PAYABLE");
    let details = body["details"].as_array().expect("422 必须带 details 数组");
    assert_eq!(details[0]["field"], "recovery_items");
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
    assert_eq!(fx.task_row(&seeded.task_no).await.0, "delivering");
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "delivering");
}

/// U93：实收超订单量 422，不生成签收/入库单。
#[tokio::test]
async fn u93_received_qty_above_order_is_422() {
    let tag = format!("u93{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u93"),
        json!({
            "signer_name": "孙八",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 11}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "SIGN_QTY_MISMATCH");
    let details = body["details"].as_array().expect("422 必须带 details 数组");
    assert_eq!(details[0]["field"], "items[0].qty_received");
    assert_eq!(
        details[0]["index"], 0,
        "设计 §3.4：details[].index 指向行号"
    );
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
    assert_eq!(fx.shortage_count(&seeded.task_no).await, 0);
    assert_eq!(fx.order_row(&seeded.order_no).await.0, "delivering");
}

/// U94：瓶未配置配送费 → 0，不按箱折算。
#[tokio::test]
async fn u94_unconfigured_unit_fee_is_zero() {
    let tag = format!("u94{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            1_500,
            0,
            3,
            Unit::Bottle,
            0,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, preview) =
        preview(&fx.router, &seeded.task_no, &fx.courier.token, json!({})).await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview}");
    assert!(
        preview["courier_fee_cent"].is_null(),
        "未配置收益规则必须返回 null（不得拿成本值顶替）"
    );
    assert!(preview.get("delivery_fee_cent").is_none());
    assert!(
        preview["billable_qty"][0]
            .get("delivery_fee_configured")
            .is_none()
    );
    assert!(
        preview["billable_qty"][0]
            .get("unit_delivery_fee_cent")
            .is_none()
    );

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u94"),
        json!({
            "signer_name": "周九",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 3}],
            "actual_collected_cent": 1_500,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{body}");
    assert!(body["courier_fee_cent"].is_null());
    assert_eq!(
        fx.task_row(&seeded.task_no).await.1,
        0,
        "后台成本口径未配置仍为 0"
    );
}

/// U99：非责任人签收 403，且不返回任务摘要。
#[tokio::test]
async fn u99_non_owner_cannot_sign() {
    let tag = format!("u99{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.other_courier.token,
        &format!("sign-{tag}-u99"),
        json!({
            "signer_name": "他人",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "FORBIDDEN");
    assert!(body.get("task_no").is_none(), "403 不得返回任务摘要");
    assert_eq!(fx.task_row(&seeded.task_no).await.0, "delivering");

    let (status, body) = preview(
        &fx.router,
        &seeded.task_no,
        &fx.other_courier.token,
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "试算也必须校验责任人：{body}"
    );
}

/// U111：10 个并发签收只落 1 条记录、1 行代收。
#[tokio::test]
async fn u111_concurrent_signs_are_serialized() {
    let tag = format!("u111{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let mut tasks = JoinSet::new();
    for index in 0..10 {
        let router = fx.router.clone();
        let token = fx.courier.token.clone();
        let uri = sign_uri(&seeded.task_no);
        let key = format!("sign-{tag}-u111-{index}");
        let item = seeded.order_item_id;
        tasks.spawn(async move {
            post(
                &router,
                &uri,
                &token,
                &key,
                json!({
                    "signer_name": "并发签收",
                    "items": [{"order_item_id": item, "qty_received": 10}],
                    "actual_collected_cent": 48_000,
                    "pay_channel": "cash",
                }),
            )
            .await
        });
    }
    let mut success = 0;
    while let Some(joined) = tasks.join_next().await {
        let (status, body) = joined.expect("并发任务不得 panic");
        assert_eq!(status, StatusCode::OK, "并发签收必须幂等返回 200：{body}");
        success += 1;
    }
    assert_eq!(success, 10);
    assert_eq!(fx.sign_count(&seeded.task_no).await, 1);
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 1);
    assert_eq!(fx.shortage_count(&seeded.task_no).await, 0);
    assert_eq!(fx.task_row(&seeded.task_no).await.2, 48_000);
    assert_eq!(
        fx.task_row(&seeded.task_no).await.1,
        3_000,
        "并发签收下配送费只写一次"
    );
    assert_eq!(
        fx.outbox_count("order.signed", &seeded.order_no).await,
        1,
        "order.signed 只发一次"
    );
    assert_eq!(
        fx.outbox_count("delivery.signed", &seeded.task_no).await,
        1,
        "delivery.signed 只发一次"
    );
    assert_eq!(
        fx.audit_count("delivery.task.signed", &seeded.task_no)
            .await,
        1,
        "审计只写一次"
    );
}

/// U122：重复签收返回首次结果，不再新增代收/费用/少货单。
#[tokio::test]
async fn u122_repeated_sign_returns_first_result() {
    let tag = format!("u122{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let body = json!({
        "signer_name": "重复签收",
        "items": [{"order_item_id": seeded.order_item_id, "qty_received": 8}],
        "actual_collected_cent": 48_000,
        "pay_channel": "cash",
    });
    let key = format!("sign-{tag}-u122");
    let (status, first) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &key,
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "首次签收失败：{first}");

    // 同键重放
    let (status, replay) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &key,
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay, first);

    // 不同键重复签收（幂等返回首次结果）
    let (status, second) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u122-retry"),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复签收必须 200：{second}");
    assert_eq!(second["courier_fee_cent"], first["courier_fee_cent"]);
    assert_eq!(
        second["actual_collected_cent"],
        first["actual_collected_cent"]
    );
    assert_eq!(
        second["shortage_inbound_no"], first["shortage_inbound_no"],
        "重复签收不得再建少货入库单"
    );
    assert_eq!(fx.sign_count(&seeded.task_no).await, 1);
    assert_eq!(fx.cash_rows(&seeded.task_no).await, 1);
    assert_eq!(fx.shortage_count(&seeded.task_no).await, 1);
    assert_eq!(
        fx.task_row(&seeded.task_no).await.1,
        2_400,
        "重复签收不得再计提配送费"
    );
    assert_eq!(
        fx.outbox_count("order.signed", &seeded.order_no).await,
        1,
        "order.signed 只发一次"
    );
    assert_eq!(
        fx.outbox_count("delivery.signed", &seeded.task_no).await,
        1,
        "delivery.signed 只发一次"
    );
    assert_eq!(
        fx.audit_count("delivery.task.signed", &seeded.task_no)
            .await,
        1,
        "审计只写一次"
    );
}

/// U124：实收 8 箱时，试算与正式签收的配送费都是 24 元、`billable_qty` 一致。
#[tokio::test]
async fn u124_preview_and_sign_share_the_same_fee_for_partial_qty() {
    let tag = format!("u124{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, preview_body) = preview(
        &fx.router,
        &seeded.task_no,
        &fx.courier.token,
        json!({"items": [{"order_item_id": seeded.order_item_id, "qty_received": 8}]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview_body}");
    assert_eq!(
        preview_body["courier_fee_cent"], 3_000,
        "配送员收益取任务独立快照（不随部分签收数量变化）"
    );
    assert_eq!(preview_body["billable_qty"][0]["qty"], 8);
    assert!(
        preview_body["billable_qty"][0]
            .get("unit_delivery_fee_cent")
            .is_none()
    );
    assert!(
        preview_body["billable_qty"][0]
            .get("delivery_fee_configured")
            .is_none()
    );
    assert!(
        preview_body["billable_qty"][0]
            .get("delivery_fee_cent")
            .is_none()
    );

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u124"),
        json!({
            "signer_name": "对账人",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 8}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{body}");
    assert_eq!(
        body["courier_fee_cent"], 3_000,
        "试算与签收收益必须同为任务快照 30 元"
    );
    assert_eq!(body["courier_fee_cent"], preview_body["courier_fee_cent"]);
    assert!(body.get("delivery_fee_cent").is_none());
    assert_eq!(
        billable_qty_of(&body),
        billable_qty_of(&preview_body),
        "试算与正式签收的 billable_qty 必须完全一致"
    );
    assert_eq!(
        fx.unit_fee_snapshot(seeded.order_item_id).await,
        300,
        "订单行的单位配送费快照不得被改写"
    );
    assert_eq!(
        fx.task_row(&seeded.task_no).await.1,
        2_400,
        "后台成本口径按实收 8 箱"
    );
    assert_eq!(fx.shortage_count(&seeded.task_no).await, 1, "少货 2 箱");
}

/// U124（补充）：10 箱全量签收时试算与签收同样一致。
#[tokio::test]
async fn u124b_preview_and_sign_share_the_same_fee_for_full_qty() {
    let tag = format!("u124b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, preview_body) =
        preview(&fx.router, &seeded.task_no, &fx.courier.token, json!({})).await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview_body}");
    assert_eq!(preview_body["courier_fee_cent"], 3_000, "10 箱全量收益快照");

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u124b"),
        json!({
            "signer_name": "对账人",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{body}");
    assert_eq!(body["courier_fee_cent"], 3_000);
    assert_eq!(billable_qty_of(&body), billable_qty_of(&preview_body));
    assert_eq!(fx.shortage_count(&seeded.task_no).await, 0);
}

/// 把 `billable_qty` 规整成 `[{order_item_id, qty}]`。
fn billable_qty_of(body: &Value) -> Vec<(i64, i64)> {
    body["billable_qty"]
        .as_array()
        .expect("billable_qty 必须是数组")
        .iter()
        .map(|line| {
            (
                line["order_item_id"].as_i64().expect("订单行 id"),
                line["qty"].as_i64().expect("数量"),
            )
        })
        .collect()
}

/// 全部行实收为 0：422 `SIGN_NO_RECEIVED_QTY`（整单拒收走 M3-08），不落任何单据。
#[tokio::test]
async fn u93b_all_zero_received_is_422() {
    let tag = format!("u93b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u93b"),
        json!({
            "signer_name": "全拒",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 0}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "全 0 必须 422：{body}"
    );
    assert_eq!(body["code"], "SIGN_NO_RECEIVED_QTY");
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
    assert_eq!(fx.shortage_count(&seeded.task_no).await, 0);
    assert_eq!(fx.task_row(&seeded.task_no).await.0, "delivering");
}

/// `items` 按契约必填：缺失即 422 `VALIDATION_FAILED`。
#[tokio::test]
async fn u93c_missing_items_is_422() {
    let tag = format!("u93c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u93c"),
        json!({
            "signer_name": "漏明细",
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺 items 必须 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let details = body["details"].as_array().expect("422 必须带 details 数组");
    assert_eq!(details[0]["field"], "items");
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
}

/// 在线已付订单携带回收：语义匹配的 422 `RECOVERY_NOT_ALLOWED`。
#[tokio::test]
async fn u92b_online_recovery_is_422() {
    let tag = format!("u92b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "online",
            46_800,
            46_800,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u92b"),
        json!({
            "signer_name": "在线回收",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": fx.recovery_on_id, "qty": 1}],
            "actual_collected_cent": 0,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "RECOVERY_NOT_ALLOWED");
    let details = body["details"].as_array().expect("422 必须带 details 数组");
    assert_eq!(details[0]["index"], 0);
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
}

/// 签收写入 outbox（order.signed / delivery.signed）与审计（delivery.task.signed）各一条。
#[tokio::test]
async fn u79b_sign_writes_outbox_and_audit_once() {
    let tag = format!("u79b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-u79b"),
        json!({
            "signer_name": "事件人",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{body}");

    assert_eq!(
        fx.outbox_count("order.signed", &seeded.order_no).await,
        1,
        "order.signed 必须恰好 1 条"
    );
    assert_eq!(
        fx.outbox_count("delivery.signed", &seeded.task_no).await,
        1,
        "delivery.signed 必须恰好 1 条"
    );
    assert_eq!(
        fx.audit_count("delivery.task.signed", &seeded.task_no)
            .await,
        1,
        "delivery.task.signed 审计必须恰好 1 条"
    );
}

/// 停用的配送员身份：403 `IDENTITY_DISABLED`（旧会话当次即失效），不落签收。
#[tokio::test]
async fn u99b_disabled_identity_cannot_sign() {
    let tag = format!("u99b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.other_courier.courier_id,
        )
        .await;
    sqlx::query(
        "UPDATE identities SET status = 'disabled'
          WHERE id = (SELECT identity_id FROM couriers WHERE id = $1)",
    )
    .bind(fx.other_courier.courier_id)
    .execute(&fx.pool)
    .await
    .expect("停用配送员身份");

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.other_courier.token,
        &format!("sign-{tag}-u99b"),
        json!({
            "signer_name": "停用配送员",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "停用配送员必须 403：{body}");
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
    assert_eq!(fx.task_row(&seeded.task_no).await.0, "delivering");
}

/// 客户身份不得签收：403 `FORBIDDEN`（配送员专用入口）。
#[tokio::test]
async fn u99c_customer_identity_cannot_sign() {
    let tag = format!("u99c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_task(
            "a",
            "cod",
            48_000,
            0,
            10,
            Unit::Box,
            300,
            "delivering",
            fx.courier.courier_id,
        )
        .await;

    let (status, body) = post(
        &fx.router,
        &sign_uri(&seeded.task_no),
        &fx.customer_token,
        &format!("sign-{tag}-u99c"),
        json!({
            "signer_name": "客户本人",
            "items": [{"order_item_id": seeded.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户身份必须 403：{body}");
    assert_eq!(body["code"], "FORBIDDEN");
    assert_eq!(fx.sign_count(&seeded.task_no).await, 0);
}
