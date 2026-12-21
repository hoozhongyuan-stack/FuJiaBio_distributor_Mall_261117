//! M3-09 出库后取消与退货验收（Q01 / Q12 / state-machines §1.4）。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_09_cancellation -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-09 DoD）：
//! - U84/U85/U126：已出库订单创建取消单（不改订单/库存）→ 验收回补一次、订单 `closed`
//!   （`closed_reason='cancelled_after_outbound'`）、取消单 `completed`、任务 `cancelled`；
//! - U96：撤销取消，两单 `cancelled`，订单/库存/任务不变，撤回后可重新创建；
//! - U95：少货来源验收只补库存（破损不计），订单仍 `completed`、配送费不变、不写状态流水；
//! - U97/U117：重复验收（同键与不同键）返回首次结果，不二次回补、流水仍 1 条；
//! - U113：签收 vs 取消验收并发，只有一方成功推进订单，不得双回补；
//! - U114：出库 vs 创建取消单并发，库存与单据始终一致；
//! - 待打印/待出库 `/cancel` 接线：作废纸单/版本/打印任务、释放预留，已支付未出库只能退款；
//! - 越权（客户/缺权限/仓库范围）与 422/409 校验。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M3-cancel-pass";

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
    courier: CourierFixture,
    other_courier: CourierFixture,
    customer_token: String,
    /// `order.edit` + `order.view` + `outbound.confirm` + `delivery.manage` + `print.execute`（全部仓库）。
    staff: String,
    /// 只有 `order.view`：创建/撤销/验收必须 403，查询允许。
    staff_view: String,
    /// 只有 `order.edit`：创建允许，但查询（需 `order.view`）与验收（需 `outbound.confirm`）403。
    staff_edit_only: String,
    /// 权限齐全但仓库范围不含本仓：创建/查询/验收均 403。
    staff_other_warehouse: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
    task_no: String,
}

impl Fixture {
    #[allow(clippy::too_many_arguments)]
    async fn seed_order(
        &self,
        suffix: &str,
        status: &str,
        payment_method: &str,
        payable_cent: i64,
        paid_cent: i64,
        task_status: Option<&str>,
        with_outbound: bool,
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
                     '丁老板', '13900004444', '上海市浦东新区 M9 路 9 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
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
             VALUES ($1, $2, $3, 'M3 取消测试品', '500ml×12', '箱', 12, 10, 120,
                     4800, 'base', 48000, 48000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");

        let task_no = format!("PS2026{suffix}");
        if let Some(task_status) = task_status {
            let courier_id =
                if matches!(task_status, "pending_delivery" | "delivering" | "completed") {
                    Some(self.courier.courier_id)
                } else {
                    None
                };
            sqlx::query(
                "INSERT INTO delivery_tasks
                   (task_no, order_id, warehouse_id, status, courier_id, started_at,
                    delivery_fee_cent)
                 VALUES ($1, $2, $3, $4, $5,
                         CASE WHEN $4 IN ('delivering', 'completed') THEN now() ELSE NULL END,
                         CASE WHEN $4 = 'completed' THEN 2400 ELSE 0 END)",
            )
            .bind(&task_no)
            .bind(order_id)
            .bind(self.warehouse_id)
            .bind(task_status)
            .bind(courier_id)
            .execute(&self.pool)
            .await
            .expect("种配送任务");
        }

        if with_outbound {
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
        }

        SeededOrder {
            order_no,
            order_id,
            order_item_id,
            task_no,
        }
    }

    /// 给订单挂一笔活动预留，并把库存锁定数抬到 120（出库/取消释放用）。
    async fn seed_reservation(&self, order_id: i64) {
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
    }

    /// 种一张有效送货单 + v1 版本 + 一个打印任务。
    async fn seed_note(&self, order_id: i64, suffix: &str, job_status: &str) -> (String, i64) {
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
        let version_id: i64 = sqlx::query_scalar(
            "INSERT INTO delivery_note_versions (note_id, version_no, status, snapshot, page_total)
             VALUES ($1, 1, 'active', '{}'::jsonb, 1) RETURNING id",
        )
        .bind(note_id)
        .fetch_one(&self.pool)
        .await
        .expect("种版本");
        let job_id: i64 = sqlx::query_scalar(
            "INSERT INTO print_jobs (note_version_id, status, pages, attempt_no, is_reprint)
             VALUES ($1, $2, 1, 1, false) RETURNING id",
        )
        .bind(version_id)
        .bind(job_status)
        .fetch_one(&self.pool)
        .await
        .expect("种打印任务");
        (note_no, job_id)
    }

    /// 种一张少货退货入库单（签收用例同构）。
    async fn seed_shortage_inbound(
        &self,
        order_id: i64,
        task_no: &str,
        order_item_id: i64,
        inbound_no: &str,
        qty_expected: i64,
    ) {
        let task_id: i64 = sqlx::query_scalar("SELECT id FROM delivery_tasks WHERE task_no = $1")
            .bind(task_no)
            .fetch_one(&self.pool)
            .await
            .expect("读任务 id");
        let inbound_id: i64 = sqlx::query_scalar(
            "INSERT INTO return_inbounds
               (inbound_no, source, delivery_task_id, order_id, warehouse_id, status)
             VALUES ($1, 'delivery_shortage', $2, $3, $4, 'pending')
             RETURNING id",
        )
        .bind(inbound_no)
        .bind(task_id)
        .bind(order_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种少货入库单");
        sqlx::query(
            "INSERT INTO return_inbound_items (inbound_id, order_item_id, qty_expected)
             VALUES ($1, $2, $3)",
        )
        .bind(inbound_id)
        .bind(order_item_id)
        .bind(qty_expected)
        .execute(&self.pool)
        .await
        .expect("种少货明细");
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

    async fn stock_row(&self) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT on_hand, reserved, cost_value::bigint FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("读库存")
    }

    async fn task_row(&self, task_no: &str) -> (String, Option<i64>, i64, i64) {
        sqlx::query_as(
            "SELECT status, courier_id, delivery_fee_cent, collected_cent
               FROM delivery_tasks WHERE task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读任务")
    }

    async fn cancellation_row(
        &self,
        cancel_no: &str,
    ) -> (i64, String, Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
        sqlx::query_as(
            "SELECT id, status, completed_at, withdrawn_at
               FROM cancellations WHERE cancel_no = $1",
        )
        .bind(cancel_no)
        .fetch_one(&self.pool)
        .await
        .expect("读取消单")
    }

    async fn cancellation_count_for_order(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM cancellations WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读取消单数")
    }

    async fn inbound_row(&self, inbound_no: &str) -> (i64, String, String, Option<String>) {
        sqlx::query_as(
            "SELECT r.id, r.source, r.status, cn.cancel_no
               FROM return_inbounds r
               LEFT JOIN cancellations cn ON cn.id = r.cancellation_id
              WHERE r.inbound_no = $1",
        )
        .bind(inbound_no)
        .fetch_one(&self.pool)
        .await
        .expect("读退货入库单")
    }

    async fn inbound_item(&self, inbound_no: &str) -> (i64, i64, i64, i64) {
        sqlx::query_as(
            "SELECT rii.qty_expected, rii.qty_received, rii.qty_restock, rii.qty_damaged
               FROM return_inbound_items rii
               JOIN return_inbounds r ON r.id = rii.inbound_id
              WHERE r.inbound_no = $1",
        )
        .bind(inbound_no)
        .fetch_one(&self.pool)
        .await
        .expect("读入库明细")
    }

    /// 某入库单按指定 kind 的回补流水（条数, 金额合计）。
    async fn restock_movement(&self, inbound_no: &str, kind: &str) -> (i64, i64) {
        sqlx::query_as(
            "SELECT count(*), COALESCE(sum(m.amount_delta), 0)::bigint
               FROM stock_movements m
               JOIN return_inbounds r ON r.id = m.ref_id
              WHERE r.inbound_no = $1 AND m.ref_type = 'return_inbound' AND m.kind = $2",
        )
        .bind(inbound_no)
        .bind(kind)
        .fetch_one(&self.pool)
        .await
        .expect("读回补流水")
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

    async fn order_log_total(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM order_status_logs WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读状态流水总数")
    }

    async fn audit_count(&self, action: &str, object_type: &str, object_id: i64) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs
              WHERE action = $1 AND object_type = $2 AND object_id = $3",
        )
        .bind(action)
        .bind(object_type)
        .bind(object_id)
        .fetch_one(&self.pool)
        .await
        .expect("读审计")
    }

    async fn note_row(&self, note_no: &str) -> (String, String, Option<String>) {
        sqlx::query_as(
            "SELECT n.status, v.status, v.void_reason
               FROM delivery_notes n
               JOIN delivery_note_versions v ON v.note_id = n.id
              WHERE n.note_no = $1",
        )
        .bind(note_no)
        .fetch_one(&self.pool)
        .await
        .expect("读送货单")
    }

    async fn job_status(&self, job_id: i64) -> String {
        sqlx::query_scalar("SELECT status FROM print_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_one(&self.pool)
            .await
            .expect("读打印任务")
    }

    async fn reservation_status(&self, order_id: i64) -> Option<String> {
        sqlx::query_scalar(
            "SELECT status FROM reservations WHERE order_id = $1 ORDER BY id LIMIT 1",
        )
        .bind(order_id)
        .fetch_optional(&self.pool)
        .await
        .expect("读预留")
    }

    async fn task_count_for_order(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM delivery_tasks WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读任务数")
    }

    async fn outbound_count_for_order(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM outbounds WHERE order_id = $1 AND kind = 'sale'")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读出库单数")
    }

    async fn set_collected(&self, order_no: &str, cent: i64) {
        sqlx::query("UPDATE orders SET collected_cent = $2 WHERE order_no = $1")
            .bind(order_no)
            .bind(cent)
            .execute(&self.pool)
            .await
            .expect("置代收");
    }

    /// 种一张券与一个实例（`status` 为 occupied 时绑 `occupied_order_id`，used 时绑 `used_order_id`）。
    async fn seed_coupon_instance(&self, suffix: &str, order_id: i64, status: &str) -> (i64, i64) {
        let coupon_id: i64 = sqlx::query_scalar(
            "INSERT INTO coupons
               (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
                per_user_limit, valid_from, valid_to, status)
             VALUES ($1, 'no_threshold', 500, 0, 10, 9, 1, 1,
                     now() - interval '1 day', now() + interval '30 days', 'active')
             RETURNING id",
        )
        .bind(format!("M3取消券{}{suffix}", self.tag))
        .fetch_one(&self.pool)
        .await
        .expect("种券");
        let (occupied_order_id, used_order_id) = if status == "used" {
            (None, Some(order_id))
        } else if status == "occupied" {
            (Some(order_id), None)
        } else {
            (None, None)
        };
        let instance_id: i64 = sqlx::query_scalar(
            "INSERT INTO coupon_instances
               (coupon_id, customer_id, status, source, expires_at,
                occupied_order_id, used_order_id, used_at)
             VALUES ($1, $2, $3, 'self', now() + interval '30 days', $4, $5,
                     CASE WHEN $3 = 'used' THEN now() ELSE NULL END)
             RETURNING id",
        )
        .bind(coupon_id)
        .bind(self.customer_id)
        .bind(status)
        .bind(occupied_order_id)
        .bind(used_order_id)
        .fetch_one(&self.pool)
        .await
        .expect("种券实例");
        (coupon_id, instance_id)
    }

    async fn coupon_instance_row(
        &self,
        instance_id: i64,
    ) -> (String, Option<i64>, Option<i64>, bool) {
        sqlx::query_as(
            "SELECT status, occupied_order_id, used_order_id, used_at IS NOT NULL
               FROM coupon_instances WHERE id = $1",
        )
        .bind(instance_id)
        .fetch_one(&self.pool)
        .await
        .expect("读券实例")
    }

    /// 给任务种一条 pending 转单（用于验证 D8 任务作废时同步 `expired`）。
    async fn seed_pending_transfer(&self, task_no: &str) -> i64 {
        let task_id: i64 = sqlx::query_scalar("SELECT id FROM delivery_tasks WHERE task_no = $1")
            .bind(task_no)
            .fetch_one(&self.pool)
            .await
            .expect("读任务 id");
        sqlx::query_scalar(
            "INSERT INTO transfer_requests
               (task_id, from_courier_id, to_courier_id, initiated_by, reason, status)
             VALUES ($1, $2, $3, 'courier', '临时有事', 'pending')
             RETURNING id",
        )
        .bind(task_id)
        .bind(self.courier.courier_id)
        .bind(self.other_courier.courier_id)
        .fetch_one(&self.pool)
        .await
        .expect("种转单申请")
    }

    async fn transfer_status(&self, request_id: i64) -> (String, bool) {
        sqlx::query_as("SELECT status, decided_at IS NOT NULL FROM transfer_requests WHERE id = $1")
            .bind(request_id)
            .fetch_one(&self.pool)
            .await
            .expect("读转单申请")
    }

    async fn pending_inbound_count_for_order(&self, order_id: i64) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM return_inbounds WHERE order_id = $1 AND status = 'pending'",
        )
        .bind(order_id)
        .fetch_one(&self.pool)
        .await
        .expect("读待验收单数")
    }

    async fn refund_rows_for_order(
        &self,
        order_id: i64,
    ) -> Vec<(String, String, i64, String, String)> {
        sqlx::query_as(
            "SELECT refund_no, status, amount_cent, channel, out_refund_no
               FROM refunds WHERE order_id = $1 ORDER BY id",
        )
        .bind(order_id)
        .fetch_all(&self.pool)
        .await
        .expect("读退款待办")
    }

    /// 给订单追加一条「瓶」单位明细（两行订单用，验证整单取消缺行 422）。
    async fn add_bottle_line(&self, order_id: i64) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3 取消测试品', '500ml×12', '瓶', 1, 20, 20,
                     500, 'base', 10000, 10000, 0)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.bottle_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种第二订单行")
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

/// 供 `tokio::spawn` 使用的自有参数 POST（Router 可 Clone，请求体与令牌 move 进任务）。
async fn post_owned(
    router: Router,
    uri: String,
    token: String,
    key: String,
    body: Value,
) -> (StatusCode, Value) {
    post(&router, &uri, &token, &key, body).await
}

fn create_uri(order_no: &str) -> String {
    format!("/api/v1/orders/{order_no}/cancellations")
}

fn cancel_uri(cancel_no: &str) -> String {
    format!("/api/v1/cancellations/{cancel_no}")
}

fn withdraw_uri(cancel_no: &str) -> String {
    format!("/api/v1/cancellations/{cancel_no}/withdraw")
}

fn inbound_uri(inbound_no: &str) -> String {
    format!("/api/v1/return-inbounds/{inbound_no}")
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
    let token = format!("m3-cancel-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_cancel_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS9{tag}C{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("取消配送员{index}"))
    .bind(format!("139{tag}{index}"))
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
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, $2, $3, 'all', 'all', $4, false)
         RETURNING id",
    )
    .bind(format!("M3-cancel-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");

    let login_name = format!("m3_cancel_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_cancel_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3C9{suffix}{tag}"))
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
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 取消仓', false)
         RETURNING id",
    )
    .bind(format!("M3WH9{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3取消分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 取消测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PT9{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU9{tag}"))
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

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_cancel_customer_{tag}"))
            .bind(format!("139{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3KH9{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M3 取消客户{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier = add_courier(&pool, tag, 0).await;
    let other_courier = add_courier(&pool, tag, 1).await;
    let customer_token = format!("m3-cancel-{tag}-customer");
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

    let full_permissions = vec![
        "order.edit".to_owned(),
        "order.view".to_owned(),
        "outbound.confirm".to_owned(),
        "delivery.manage".to_owned(),
        "print.execute".to_owned(),
    ];
    let staff_login_name =
        add_staff(&pool, tag, "full", full_permissions.clone(), true, vec![]).await;
    let view_login = add_staff(
        &pool,
        tag,
        "view",
        vec!["order.view".to_owned()],
        true,
        vec![],
    )
    .await;
    let edit_login = add_staff(
        &pool,
        tag,
        "edit",
        vec!["order.edit".to_owned()],
        true,
        vec![],
    )
    .await;
    let other_wh_login =
        add_staff(&pool, tag, "other", full_permissions, false, vec![999_999]).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &staff_login_name).await;
    let staff_view = staff_login(&router, &view_login).await;
    let staff_edit_only = staff_login(&router, &edit_login).await;
    let staff_other_warehouse = staff_login(&router, &other_wh_login).await;

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        sku_id,
        box_unit_id,
        bottle_unit_id,
        courier,
        other_courier,
        customer_token,
        staff,
        staff_view,
        staff_edit_only,
        staff_other_warehouse,
    })
}

/// 按本用例唯一 tag 清理（外键顺序；只追加流水能删就删，删不掉靠 tag 隔离）。
async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!(
            "DELETE FROM stock_movements WHERE warehouse_id = (SELECT id FROM warehouses WHERE code = 'M3WH9{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id = (SELECT id FROM warehouses WHERE code = 'M3WH9{tag}')"
        ),
        format!(
            "DELETE FROM print_jobs WHERE note_version_id IN
               (SELECT v.id FROM delivery_note_versions v
                  JOIN delivery_notes n ON n.id = v.note_id
                 WHERE n.order_id IN (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM delivery_note_versions WHERE note_id IN
               (SELECT id FROM delivery_notes WHERE order_id IN
                  (SELECT id FROM orders WHERE {order_filter}))"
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
            "DELETE FROM cash_collections WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM reservations WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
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
               (SELECT id FROM customers WHERE company_name = 'M3 取消客户{tag}')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM audit_logs WHERE actor_user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_cancel\\_%{tag}%'"),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM coupon_instances WHERE coupon_id IN
               (SELECT id FROM coupons WHERE name LIKE 'M3取消券{tag}%')"
        ),
        format!("DELETE FROM coupons WHERE name LIKE 'M3取消券{tag}%'"),
        format!("DELETE FROM customers WHERE company_name = 'M3 取消客户{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-cancel-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M3SKU9{tag}%')"
        ),
        format!("DELETE FROM skus WHERE code LIKE 'M3SKU9{tag}%'"),
        format!("DELETE FROM products WHERE code = 'M3PT9{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3取消分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M3WH9{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

fn cancel_body(order_item_id: i64, qty: i64) -> Value {
    json!({
        "reason": "客户临时取消",
        "items": [{"order_item_id": order_item_id, "qty": qty}],
        "collected_handling": null,
    })
}

fn accept_body(order_item_id: i64, received: i64, restock: i64, damaged: i64) -> Value {
    json!({
        "items": [{
            "order_item_id": order_item_id,
            "qty_received": received,
            "qty_restock": restock,
            "qty_damaged": damaged,
        }],
        "remark": "仓库验收",
    })
}

/// U84/U85/U97/U117/U126：创建取消单不改订单与库存；验收唯一回补、订单 closed、幂等不二次回补。
#[tokio::test]
async fn u84_u85_cancel_after_outbound_then_accept_restocks_once() {
    let tag = format!("u84{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order(
            "a",
            "pending_delivery",
            "cod",
            48_000,
            0,
            Some("pending_delivery"),
            true,
        )
        .await;
    let stock_before = fx.stock_row().await;
    assert_eq!(stock_before, (1_000, 0, 3_250));
    let transfer_id = fx.seed_pending_transfer(&seeded.task_no).await;

    // U84：创建取消单。
    let create_key = format!("create-{tag}");
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &create_key,
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    assert_eq!(body["status"], "awaiting_return");
    assert_eq!(body["order_status"], "pending_delivery");
    assert_eq!(body["items"][0]["qty"], 10);
    let cancel_no = body["cancel_no"].as_str().expect("cancel_no").to_owned();
    let inbound_no = body["return_inbound_no"]
        .as_str()
        .expect("return_inbound_no")
        .to_owned();
    assert!(cancel_no.starts_with("QX"), "取消单号前缀：{cancel_no}");
    assert!(inbound_no.starts_with("RT"), "退货单号前缀：{inbound_no}");

    // U126：创建前后订单主状态与库存不变；任务仍可继续配送。
    let (order_status, closed_reason, _, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "pending_delivery", "创建取消单不得改订单状态");
    assert!(closed_reason.is_none());
    assert_eq!(fx.stock_row().await, stock_before, "创建取消单不得动库存");
    let (task_status, _, _, _) = fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(
        fx.transfer_status(transfer_id).await,
        ("pending".to_owned(), false),
        "创建取消单不得动转单申请"
    );
    let (inbound_id, source, inbound_status, cancel_no_of_inbound) =
        fx.inbound_row(&inbound_no).await;
    assert_eq!(source, "cancel_after_outbound");
    assert_eq!(inbound_status, "pending");
    assert_eq!(cancel_no_of_inbound.as_deref(), Some(cancel_no.as_str()));
    assert_eq!(fx.inbound_item(&inbound_no).await, (10, 0, 0, 0));

    // 客户侧仍「配送中」。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", seeded.order_no),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户详情失败：{detail}");
    assert_eq!(detail["customer_status"], "shipping");

    // 同键同参重放：200 + 同一取消单，不建第二张。
    let (status, replay) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &create_key,
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{replay}");
    assert_eq!(replay["cancel_no"], cancel_no.as_str());
    assert_eq!(fx.cancellation_count_for_order(seeded.order_id).await, 1);

    // GET 取消单与退货入库单。
    let (status, got) = get(&fx.router, &cancel_uri(&cancel_no), &fx.staff).await;
    assert_eq!(status, StatusCode::OK, "查取消单失败：{got}");
    assert_eq!(got["status"], "awaiting_return");
    assert_eq!(got["return_inbound_no"], inbound_no.as_str());
    let (status, got) = get(&fx.router, &inbound_uri(&inbound_no), &fx.staff).await;
    assert_eq!(status, StatusCode::OK, "查退货入库单失败：{got}");
    assert_eq!(got["source"], "cancel_after_outbound");
    assert_eq!(got["cancel_no"], cancel_no.as_str());
    assert_eq!(got["items"][0]["qty_expected"], 10);

    // U85：仓库验收（实收 10、可回库 10、破损 0）。
    let accept_key = format!("accept-{tag}");
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &accept_key,
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "验收失败：{body}");
    assert_eq!(body["status"], "accepted");
    assert_eq!(body["source"], "cancel_after_outbound");
    assert_eq!(body["cancel_no"], cancel_no.as_str());
    assert_eq!(body["order_status"], "closed");
    assert_eq!(body["items"][0]["qty_restock"], 10);

    let (order_status, closed_reason, _, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));
    let (cancellation_id, cancellation_status, completed_at, withdrawn_at) =
        fx.cancellation_row(&cancel_no).await;
    assert_eq!(cancellation_status, "completed");
    assert!(completed_at.is_some());
    assert!(withdrawn_at.is_none());
    let (task_status, courier_id, _, _) = fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "cancelled", "验收后任务作废");
    assert!(courier_id.is_none());
    assert_eq!(
        fx.transfer_status(transfer_id).await,
        ("expired".to_owned(), true),
        "D8：任务作废时 pending 转单同步 expired"
    );
    let stock_after = fx.stock_row().await;
    assert_eq!(stock_after.0, stock_before.0 + 120, "on_hand +10 箱");
    assert_eq!(stock_after.1, 0);
    assert_eq!(stock_after.2, stock_before.2 + 390, "cost_value +390 元");
    let (moves, amount) = fx.restock_movement(&inbound_no, "cancel_return_in").await;
    assert_eq!(moves, 1, "取消回补流水一条");
    assert_eq!(amount, 390);
    assert_eq!(
        fx.restock_movement(&inbound_no, "delivery_rejected_in")
            .await
            .0,
        0
    );
    assert_eq!(
        fx.restock_movement(&inbound_no, "shortage_return_in")
            .await
            .0,
        0
    );
    assert_eq!(
        fx.order_log_count(&seeded.order_no, "cancelled_after_outbound")
            .await,
        1
    );
    assert_eq!(
        fx.audit_count("cancellation.created", "cancellation", cancellation_id)
            .await,
        1
    );
    assert_eq!(
        fx.audit_count("return.accepted", "return_inbound", inbound_id)
            .await,
        1
    );

    // U97/U117：同键重放与不同键重复验收均返回首次结果，不二次回补。
    let (status, again) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &accept_key,
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{again}");
    assert_eq!(again["status"], "accepted");
    let (status, again) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-again-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "不同键重复验收也必须 200：{again}");
    assert_eq!(again["status"], "accepted");
    assert_eq!(fx.stock_row().await, stock_after, "重复验收不得二次回补");
    assert_eq!(
        fx.restock_movement(&inbound_no, "cancel_return_in").await,
        (1, 390)
    );
    assert_eq!(
        fx.order_log_count(&seeded.order_no, "cancelled_after_outbound")
            .await,
        1
    );

    // 终态订单详情：allowed_actions 为空。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", seeded.order_no),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["status"], "closed");
    assert!(
        detail["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .is_empty()
    );
}

/// U96：撤销取消，两单 cancelled，订单/库存/任务不变，撤回后可重新创建。
#[tokio::test]
async fn u96_withdraw_cancellation_keeps_order_stock_and_task() {
    let tag = format!("u96{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order(
            "a",
            "pending_delivery",
            "cod",
            48_000,
            0,
            Some("pending_delivery"),
            true,
        )
        .await;
    let stock_before = fx.stock_row().await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("create-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let cancel_no = body["cancel_no"].as_str().unwrap().to_owned();
    let inbound_no = body["return_inbound_no"].as_str().unwrap().to_owned();

    let withdraw_key = format!("withdraw-{tag}");
    let (status, body) = post(
        &fx.router,
        &withdraw_uri(&cancel_no),
        &fx.staff,
        &withdraw_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤销失败：{body}");
    assert_eq!(body["status"], "cancelled");
    assert_eq!(body["return_inbound_no"], inbound_no.as_str());
    assert_eq!(body["order_status"], "pending_delivery");

    let (order_status, closed_reason, _, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "pending_delivery", "撤销不得改订单状态");
    assert!(closed_reason.is_none());
    assert_eq!(fx.stock_row().await, stock_before, "撤销不得动库存");
    let (_, cancellation_status, completed_at, withdrawn_at) =
        fx.cancellation_row(&cancel_no).await;
    assert_eq!(cancellation_status, "cancelled");
    assert!(withdrawn_at.is_some());
    assert!(completed_at.is_none());
    let (_, _, inbound_status, _) = fx.inbound_row(&inbound_no).await;
    assert_eq!(inbound_status, "cancelled");
    let (task_status, courier_id, _, _) = fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "pending_delivery", "撤销后任务可继续配送");
    assert_eq!(courier_id, Some(fx.courier.courier_id));

    // 同键重放 200；不同键再撤销 409；已作废入库单验收 409。
    let (status, replay) = post(
        &fx.router,
        &withdraw_uri(&cancel_no),
        &fx.staff,
        &withdraw_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{replay}");
    assert_eq!(replay["status"], "cancelled");
    let (status, conflict) = post(
        &fx.router,
        &withdraw_uri(&cancel_no),
        &fx.staff,
        &format!("withdraw-again-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复撤销应 409：{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "cancelled");
    let (status, conflict) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-cancelled-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已作废入库单不得验收：{conflict}"
    );
    assert_eq!(conflict["code"], "STATE_CONFLICT");

    // 撤回后可重新创建（ux_cancellations_active 仅约束非 cancelled）。
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("create-again-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "撤回后应可重新创建：{body}");
    assert_eq!(body["status"], "awaiting_return");
    assert_ne!(body["cancel_no"].as_str().unwrap(), cancel_no.as_str());
}

/// U95：少货验收只补库存（破损不计），订单仍 completed、配送费不变、不写状态流水。
#[tokio::test]
async fn u95_shortage_accept_restocks_once_without_touching_order() {
    let tag = format!("u95{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order("s", "completed", "cod", 48_000, 0, Some("completed"), true)
        .await;
    let stock_before = fx.stock_row().await;
    let inbound_no = format!("RT2026{tag}s");
    fx.seed_shortage_inbound(
        seeded.order_id,
        &seeded.task_no,
        seeded.order_item_id,
        &inbound_no,
        2,
    )
    .await;

    // 实收超应退 / 可回库+破损超实收均 422。
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("short-over-{tag}"),
        accept_body(seeded.order_item_id, 3, 3, 0),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "实收超应退应 422：{body}"
    );
    assert_eq!(body["code"], "RETURN_QTY_EXCEEDS");
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("short-dmg-{tag}"),
        accept_body(seeded.order_item_id, 2, 2, 1),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "可回库+破损超实收应 422：{body}"
    );
    assert_eq!(body["code"], "RETURN_QTY_EXCEEDS");
    assert_eq!(fx.stock_row().await, stock_before, "422 不得动库存");

    // 实收 2 箱、可回库 1、破损 1 → 只回补 1 箱（12 瓶 / 39 元）。
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("short-ok-{tag}"),
        accept_body(seeded.order_item_id, 2, 1, 1),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "少货验收失败：{body}");
    assert_eq!(body["status"], "accepted");
    assert_eq!(body["source"], "delivery_shortage");
    assert_eq!(body["order_status"], "completed");
    assert_eq!(body["items"][0]["qty_restock"], 1);
    assert_eq!(body["items"][0]["qty_damaged"], 1);

    let (order_status, closed_reason, collected, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "completed", "少货验收不得改订单主状态");
    assert!(closed_reason.is_none());
    assert_eq!(collected, 0);
    let (task_status, _, fee, _) = fx.task_row(&seeded.task_no).await;
    assert_eq!(task_status, "completed", "少货验收不得改任务状态");
    assert_eq!(fee, 2_400, "配送费不得回冲");
    assert_eq!(
        fx.order_log_total(seeded.order_id).await,
        0,
        "不得写状态流水"
    );
    let stock_after = fx.stock_row().await;
    assert_eq!(stock_after.0, stock_before.0 + 12, "只回补可回库 1 箱");
    assert_eq!(stock_after.1, 0);
    assert_eq!(
        stock_after.2,
        stock_before.2 + 39,
        "按原出库成本 3.25 元/瓶"
    );
    let (moves, amount) = fx.restock_movement(&inbound_no, "shortage_return_in").await;
    assert_eq!(moves, 1);
    assert_eq!(amount, 39);
    assert_eq!(
        fx.restock_movement(&inbound_no, "cancel_return_in").await.0,
        0
    );

    // 重复验收不二次回补。
    let (status, again) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("short-again-{tag}"),
        accept_body(seeded.order_item_id, 2, 1, 1),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复验收必须 200：{again}");
    assert_eq!(fx.stock_row().await, stock_after);
    assert_eq!(
        fx.restock_movement(&inbound_no, "shortage_return_in").await,
        (1, 39)
    );
}

/// U113：签收与取消验收并发（多线程 spawn + 交换启动顺序跑两轮，两条分支都真执行）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn u113_sign_vs_accept_only_one_wins() {
    let tag = format!("u113{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let stock_before = fx.stock_row().await;

    // 第 1 轮：签收先启动 → 签收胜出（订单 completed；验收 409；取消单与 pending RT 同事务作废）。
    let sign_order = fx
        .seed_order(
            "a",
            "delivering",
            "cod",
            48_000,
            0,
            Some("delivering"),
            true,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&sign_order.order_no),
        &fx.staff,
        &format!("create-a-{tag}"),
        cancel_body(sign_order.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let cancel_no_a = body["cancel_no"].as_str().unwrap().to_owned();
    let inbound_a = body["return_inbound_no"].as_str().unwrap().to_owned();
    let sign_body = json!({
        "signer_name": "丁老板",
        "items": [{"order_item_id": sign_order.order_item_id, "qty_received": 10}],
        "recovery_items": [],
        "actual_collected_cent": 48_000,
        "pay_channel": "cash",
    });
    let sign_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        format!("/api/v1/delivery-tasks/{}/sign", sign_order.task_no),
        fx.courier.token.clone(),
        format!("sign-a-{tag}"),
        sign_body.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let accept_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        accept_uri(&inbound_a),
        fx.staff.clone(),
        format!("accept-a-{tag}"),
        accept_body(sign_order.order_item_id, 10, 10, 0),
    ));
    let sign_res = sign_handle.await.expect("签收任务");
    let accept_res = accept_handle.await.expect("验收任务");
    assert_eq!(
        sign_res.0,
        StatusCode::OK,
        "第 1 轮应签收胜出：{:?}",
        sign_res
    );
    assert_eq!(
        accept_res.0,
        StatusCode::CONFLICT,
        "签收赢则验收 409：{:?}",
        accept_res
    );
    assert!(accept_res.1["current_status"].is_string());
    assert!(accept_res.1["allowed_actions"].is_array());
    let (order_status, closed_reason, _, _) = fx.order_row(&sign_order.order_no).await;
    assert_eq!(order_status, "completed");
    assert!(closed_reason.is_none());
    assert_eq!(fx.stock_row().await, stock_before, "签收赢不得回补库存");
    assert_eq!(
        fx.restock_movement(&inbound_a, "cancel_return_in").await.0,
        0
    );
    let (_, cancellation_status, _, withdrawn_at) = fx.cancellation_row(&cancel_no_a).await;
    assert_eq!(
        cancellation_status, "cancelled",
        "签收胜出同事务作废 awaiting_return 取消单"
    );
    assert!(withdrawn_at.is_some());
    let (_, _, inbound_status_a, _) = fx.inbound_row(&inbound_a).await;
    assert_eq!(
        inbound_status_a, "cancelled",
        "签收胜出同事务作废 pending RT"
    );
    let (task_status, _, _, _) = fx.task_row(&sign_order.task_no).await;
    assert_eq!(task_status, "completed");

    // 第 2 轮：验收先启动 → 验收胜出（订单 closed；签收 409；库存只回补一次）。
    let accept_order = fx
        .seed_order(
            "b",
            "delivering",
            "cod",
            48_000,
            0,
            Some("delivering"),
            true,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&accept_order.order_no),
        &fx.staff,
        &format!("create-b-{tag}"),
        cancel_body(accept_order.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let cancel_no_b = body["cancel_no"].as_str().unwrap().to_owned();
    let inbound_b = body["return_inbound_no"].as_str().unwrap().to_owned();
    let accept_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        accept_uri(&inbound_b),
        fx.staff.clone(),
        format!("accept-b-{tag}"),
        accept_body(accept_order.order_item_id, 10, 10, 0),
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let sign_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        format!("/api/v1/delivery-tasks/{}/sign", accept_order.task_no),
        fx.courier.token.clone(),
        format!("sign-b-{tag}"),
        sign_body,
    ));
    let accept_res = accept_handle.await.expect("验收任务");
    let sign_res = sign_handle.await.expect("签收任务");
    assert_eq!(
        accept_res.0,
        StatusCode::OK,
        "第 2 轮应验收胜出：{:?}",
        accept_res
    );
    assert_eq!(
        sign_res.0,
        StatusCode::CONFLICT,
        "验收赢则签收 409：{:?}",
        sign_res
    );
    assert!(sign_res.1["current_status"].is_string());
    assert!(sign_res.1["allowed_actions"].is_array());
    let (order_status, closed_reason, _, _) = fx.order_row(&accept_order.order_no).await;
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));
    let stock_after = fx.stock_row().await;
    assert_eq!(stock_after.0, stock_before.0 + 120, "验收回补一次");
    assert_eq!(stock_after.2, stock_before.2 + 390);
    assert_eq!(
        fx.restock_movement(&inbound_b, "cancel_return_in").await,
        (1, 390)
    );
    let (_, cancellation_status_b, completed_at_b, _) = fx.cancellation_row(&cancel_no_b).await;
    assert_eq!(cancellation_status_b, "completed");
    assert!(completed_at_b.is_some());
    let (task_status, courier_id, _, _) = fx.task_row(&accept_order.task_no).await;
    assert_eq!(task_status, "cancelled");
    assert!(courier_id.is_none());
}

/// U114：出库与创建取消单并发（多线程 spawn + 交换启动顺序跑两轮，两条分支都真执行）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn u114_outbound_vs_cancel_create_stays_consistent() {
    let tag = format!("u114{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 第 1 轮：出库先启动 → 出库 200 后创建取消单 201（出库成功则取消单可创建）。
    let order_a = fx
        .seed_order("a", "pending_outbound", "cod", 48_000, 0, None, false)
        .await;
    fx.seed_reservation(order_a.order_id).await;
    assert_eq!(fx.stock_row().await, (1_000, 120, 3_250));
    let outbound_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        format!("/api/v1/orders/{}/outbound", order_a.order_no),
        fx.staff.clone(),
        format!("out-a-{tag}"),
        json!({}),
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let cancel_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        create_uri(&order_a.order_no),
        fx.staff.clone(),
        format!("cancel-a-{tag}"),
        cancel_body(order_a.order_item_id, 10),
    ));
    let outbound_res = outbound_handle.await.expect("出库任务");
    let cancel_res = cancel_handle.await.expect("取消任务");
    assert_eq!(
        outbound_res.0,
        StatusCode::OK,
        "出库失败：{:?}",
        outbound_res
    );
    assert_eq!(
        cancel_res.0,
        StatusCode::CREATED,
        "出库后创建取消单应 201：{:?}",
        cancel_res
    );
    let cancel_no_a = cancel_res.1["cancel_no"].as_str().unwrap().to_owned();
    let inbound_a = cancel_res.1["return_inbound_no"]
        .as_str()
        .unwrap()
        .to_owned();
    let (order_status, _, _, _) = fx.order_row(&order_a.order_no).await;
    assert_eq!(order_status, "pending_assign");
    assert_eq!(fx.outbound_count_for_order(order_a.order_id).await, 1);
    assert_eq!(fx.task_count_for_order(order_a.order_id).await, 1);
    assert_eq!(fx.stock_row().await, (880, 0, 2_860), "出库只扣一次");
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_a),
        &fx.staff,
        &format!("accept-a-{tag}"),
        accept_body(order_a.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第 1 轮验收失败：{body}");
    assert_eq!(body["cancel_no"], cancel_no_a.as_str());
    let (order_status, closed_reason, _, _) = fx.order_row(&order_a.order_no).await;
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));
    assert_eq!(fx.stock_row().await, (1_000, 0, 3_250));
    assert_eq!(
        fx.restock_movement(&inbound_a, "cancel_return_in").await,
        (1, 390)
    );

    // 第 2 轮：创建取消单先启动 → 未出库 409；随后出库 200；重试创建取消单 201。
    let order_b = fx
        .seed_order("b", "pending_outbound", "cod", 48_000, 0, None, false)
        .await;
    fx.seed_reservation(order_b.order_id).await;
    assert_eq!(fx.stock_row().await, (1_000, 120, 3_250));
    let cancel_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        create_uri(&order_b.order_no),
        fx.staff.clone(),
        format!("cancel-b-{tag}"),
        cancel_body(order_b.order_item_id, 10),
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let outbound_handle = tokio::spawn(post_owned(
        fx.router.clone(),
        format!("/api/v1/orders/{}/outbound", order_b.order_no),
        fx.staff.clone(),
        format!("out-b-{tag}"),
        json!({}),
    ));
    let cancel_res = cancel_handle.await.expect("取消任务");
    let outbound_res = outbound_handle.await.expect("出库任务");
    assert_eq!(
        outbound_res.0,
        StatusCode::OK,
        "出库失败：{:?}",
        outbound_res
    );
    assert_eq!(
        cancel_res.0,
        StatusCode::CONFLICT,
        "未出库时创建取消单应 409：{:?}",
        cancel_res
    );
    assert_eq!(cancel_res.1["code"], "CANCELLATION_NOT_ALLOWED");
    assert_eq!(cancel_res.1["current_status"], "pending_outbound");
    assert_eq!(
        cancel_res.1["allowed_actions"],
        json!(["cancel"]),
        "未出库订单应引导 /cancel"
    );
    assert_eq!(fx.cancellation_count_for_order(order_b.order_id).await, 0);
    let (order_status, _, _, _) = fx.order_row(&order_b.order_no).await;
    assert_eq!(order_status, "pending_assign");
    assert_eq!(fx.outbound_count_for_order(order_b.order_id).await, 1);
    assert_eq!(fx.task_count_for_order(order_b.order_id).await, 1);
    assert_eq!(fx.stock_row().await, (880, 0, 2_860));
    let (status, body) = post(
        &fx.router,
        &create_uri(&order_b.order_no),
        &fx.staff,
        &format!("cancel-b-retry-{tag}"),
        cancel_body(order_b.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "出库后重试创建应 201：{body}");
    let inbound_b = body["return_inbound_no"].as_str().unwrap().to_owned();
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_b),
        &fx.staff,
        &format!("accept-b-{tag}"),
        accept_body(order_b.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第 2 轮验收失败：{body}");
    let (order_status, closed_reason, _, _) = fx.order_row(&order_b.order_no).await;
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));
    assert_eq!(fx.stock_row().await, (1_000, 0, 3_250));
    assert_eq!(
        fx.restock_movement(&inbound_b, "cancel_return_in").await,
        (1, 390)
    );
}

/// 待打印/待出库 `/cancel` 接线：作废纸单/版本/打印任务、释放预留；已支付未出库只能退款。
#[tokio::test]
async fn pending_print_and_outbound_cancel_wires_documents_and_reservations() {
    let tag = format!("pp{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // A) 待打印 COD：作废送货单/版本/失败任务，释放预留与 occupied 券。
    let pending_print = fx
        .seed_order("p1", "pending_print", "cod", 48_000, 0, None, false)
        .await;
    fx.seed_reservation(pending_print.order_id).await;
    let (note_no, job_id) = fx.seed_note(pending_print.order_id, "p1", "failed").await;
    let (_, coupon_a) = fx
        .seed_coupon_instance("p1", pending_print.order_id, "occupied")
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", pending_print.order_no),
        &fx.staff,
        &format!("cancel-p1-{tag}"),
        json!({"reason": "商家取消待打印单"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待打印取消失败：{body}");
    assert_eq!(body["status"], "cancelled");
    let (order_status, closed_reason, _, _) = fx.order_row(&pending_print.order_no).await;
    assert_eq!(order_status, "cancelled");
    assert_eq!(closed_reason.as_deref(), Some("商家取消待打印单"));
    let (note_status, version_status, void_reason) = fx.note_row(&note_no).await;
    assert_eq!(note_status, "void", "取消作废送货单");
    assert_eq!(version_status, "void", "取消作废当前版本");
    assert_eq!(void_reason.as_deref(), Some("商家取消待打印单"));
    assert_eq!(
        fx.job_status(job_id).await,
        "void",
        "取消作废 failed 打印任务"
    );
    assert_eq!(
        fx.reservation_status(pending_print.order_id)
            .await
            .as_deref(),
        Some("released")
    );
    assert_eq!(
        fx.coupon_instance_row(coupon_a).await,
        ("available".to_owned(), None, None, false),
        "待打印取消释放 occupied 券"
    );
    let stock = fx.stock_row().await;
    assert_eq!(stock.0, 1_000, "待打印取消不动 on_hand");
    assert_eq!(stock.1, 0, "释放锁定");

    // B) 待出库 COD：作废纸单、释放 occupied 券，已出纸任务保留 printed 事实（PJ4）。
    let pending_outbound = fx
        .seed_order("p2", "pending_outbound", "cod", 48_000, 0, None, false)
        .await;
    let (note_no, job_id) = fx
        .seed_note(pending_outbound.order_id, "p2", "printed")
        .await;
    let (_, coupon_b) = fx
        .seed_coupon_instance("p2", pending_outbound.order_id, "occupied")
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", pending_outbound.order_no),
        &fx.staff,
        &format!("cancel-p2-{tag}"),
        json!({"reason": "商家取消待出库单"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待出库取消失败：{body}");
    assert_eq!(
        fx.order_row(&pending_outbound.order_no).await.0,
        "cancelled"
    );
    let (note_status, version_status, _) = fx.note_row(&note_no).await;
    assert_eq!(note_status, "void");
    assert_eq!(version_status, "void");
    assert_eq!(
        fx.job_status(job_id).await,
        "printed",
        "已出纸任务保留 printed"
    );
    assert_eq!(
        fx.coupon_instance_row(coupon_b).await,
        ("available".to_owned(), None, None, false),
        "待出库取消释放 occupied 券"
    );

    // C) 已支付待出库：不得取消，只能走退款（M4）。
    let paid = fx
        .seed_order(
            "p3",
            "pending_outbound",
            "online",
            48_000,
            48_000,
            None,
            false,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", paid.order_no),
        &fx.staff,
        &format!("cancel-p3-{tag}"),
        json!({"reason": "已支付"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已支付待出库应 409：{body}");
    assert_eq!(body["code"], "CANCELLATION_NOT_ALLOWED");
    assert_eq!(body["current_status"], "pending_outbound");
    // M4-09 复评 P1-1：已收款未出库订单的取消被拒必须指向能收口的动作。
    assert_eq!(body["allowed_actions"], json!(["refund-and-close"]));
    assert_eq!(fx.order_row(&paid.order_no).await.0, "pending_outbound");

    // D) 已出库订单调 `/cancel`：409 CANCELLATION_NOT_ALLOWED，引导创建取消单。
    let outbound = fx
        .seed_order(
            "p4",
            "pending_delivery",
            "cod",
            48_000,
            0,
            Some("pending_delivery"),
            true,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", outbound.order_no),
        &fx.staff,
        &format!("cancel-p4-{tag}"),
        json!({"reason": "已出库直接取消"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已出库 /cancel 应 409：{body}"
    );
    assert_eq!(body["code"], "CANCELLATION_NOT_ALLOWED");
    assert_eq!(body["current_status"], "pending_delivery");
    assert_eq!(body["allowed_actions"], json!(["create_cancellation"]));
    assert_eq!(fx.order_row(&outbound.order_no).await.0, "pending_delivery");
    let (task_status, _, _, _) = fx.task_row(&outbound.task_no).await;
    assert_eq!(task_status, "pending_delivery", "被拒的取消不得改任务");

    // E) 未出库订单调 `/cancellations`：409 CANCELLATION_NOT_ALLOWED，引导 `/cancel`。
    let pre = fx
        .seed_order("p5", "pending_print", "cod", 48_000, 0, None, false)
        .await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&pre.order_no),
        &fx.staff,
        &format!("create-p5-{tag}"),
        cancel_body(pre.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "未出库调取消单应 409：{body}");
    assert_eq!(body["code"], "CANCELLATION_NOT_ALLOWED");
    assert_eq!(body["current_status"], "pending_print");
    assert_eq!(body["allowed_actions"], json!(["cancel"]));

    // F) 已有有效取消单再创建：409 STATE_CONFLICT + 顶层动作集。
    let (status, body) = post(
        &fx.router,
        &create_uri(&outbound.order_no),
        &fx.staff,
        &format!("create-p4-{tag}"),
        cancel_body(outbound.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let (status, body) = post(
        &fx.router,
        &create_uri(&outbound.order_no),
        &fx.staff,
        &format!("create-p4-again-{tag}"),
        cancel_body(outbound.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复创建应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "pending_delivery");
    assert_eq!(
        body["allowed_actions"],
        json!(["withdraw_cancellation", "accept_return"])
    );
}

/// 越权与校验：客户/缺权限/仓库范围 403；422 参数校验；代收处置方式必填。
#[tokio::test]
async fn permissions_and_validation() {
    let tag = format!("perm{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order(
            "p",
            "pending_delivery",
            "cod",
            48_000,
            0,
            Some("pending_delivery"),
            true,
        )
        .await;

    // 客户身份：创建/查询/撤销均 403。
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.customer_token,
        &format!("cust-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客户创建取消单应 403：{body}"
    );

    // 只有 order.view：创建 403。
    let (status, _) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff_view,
        &format!("view-create-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 order.edit 创建应 403");

    // 仓库范围不含本仓：创建 403。
    let (status, _) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff_other_warehouse,
        &format!("other-create-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仓库范围外创建应 403");

    // 校验：空原因 / 空明细 / 数量 0 / 越界行 / 超量 / 重复行 / 非法处置方式 → 422。
    let bad_bodies = vec![
        json!({"reason": "", "items": [{"order_item_id": seeded.order_item_id, "qty": 1}]}),
        json!({"reason": "空明细", "items": []}),
        json!({"reason": "零数量", "items": [{"order_item_id": seeded.order_item_id, "qty": 0}]}),
        json!({"reason": "越界行", "items": [{"order_item_id": 999_999, "qty": 1}]}),
        json!({"reason": "超量", "items": [{"order_item_id": seeded.order_item_id, "qty": 11}]}),
        json!({"reason": "部分数量", "items": [{"order_item_id": seeded.order_item_id, "qty": 5}]}),
        json!({"reason": "重复行", "items": [
            {"order_item_id": seeded.order_item_id, "qty": 1},
            {"order_item_id": seeded.order_item_id, "qty": 1}
        ]}),
        json!({"reason": "坏处置", "items": [{"order_item_id": seeded.order_item_id, "qty": 1}], "collected_handling": "refund"}),
    ];
    for (index, body) in bad_bodies.into_iter().enumerate() {
        let (status, response) = post(
            &fx.router,
            &create_uri(&seeded.order_no),
            &fx.staff,
            &format!("bad-{index}-{tag}"),
            body,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "第 {index} 个坏请求应 422：{response}"
        );
        assert_eq!(response["code"], "VALIDATION_FAILED");
    }
    assert_eq!(fx.cancellation_count_for_order(seeded.order_id).await, 0);

    // 有代收（collected_cent > 0）必须登记处置方式。
    let collected = fx
        .seed_order(
            "h",
            "pending_delivery",
            "cod",
            48_000,
            0,
            Some("pending_delivery"),
            true,
        )
        .await;
    fx.set_collected(&collected.order_no, 5_000).await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&collected.order_no),
        &fx.staff,
        &format!("collected-missing-{tag}"),
        cancel_body(collected.order_item_id, 10),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺处置方式应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let (status, body) = post(
        &fx.router,
        &create_uri(&collected.order_no),
        &fx.staff,
        &format!("collected-ok-{tag}"),
        json!({
            "reason": "已代收需登记处置",
            "items": [{"order_item_id": collected.order_item_id, "qty": 10}],
            "collected_handling": "keep",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "带处置方式应 201：{body}");
    assert_eq!(body["collected_handling"], "keep");

    // 正常创建一单用于查询/验收权限与 422 校验。
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("ok-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let cancel_no = body["cancel_no"].as_str().unwrap().to_owned();
    let inbound_no = body["return_inbound_no"].as_str().unwrap().to_owned();

    // 客户身份查已存在的取消单/入库单：403（不泄露单据内容）。
    let (status, _) = get(&fx.router, &cancel_uri(&cancel_no), &fx.customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户查取消单应 403");
    let (status, _) = get(&fx.router, &inbound_uri(&inbound_no), &fx.customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户查退货入库单应 403");

    // 查询权限：staff_view（order.view）200；staff_edit_only（无 order.view）403；
    // 仓库范围外 403。
    let (status, _) = get(&fx.router, &cancel_uri(&cancel_no), &fx.staff_view).await;
    assert_eq!(status, StatusCode::OK, "order.view 可查取消单");
    let (status, _) = get(&fx.router, &inbound_uri(&inbound_no), &fx.staff_view).await;
    assert_eq!(status, StatusCode::OK, "order.view 可查退货入库单");
    let (status, _) = get(&fx.router, &cancel_uri(&cancel_no), &fx.staff_edit_only).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 order.view 查取消单应 403"
    );
    let (status, _) = get(&fx.router, &inbound_uri(&inbound_no), &fx.staff_edit_only).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 order.view 查入库单应 403"
    );
    let (status, _) = get(
        &fx.router,
        &cancel_uri(&cancel_no),
        &fx.staff_other_warehouse,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仓库范围外查取消单应 403");
    let (status, _) = get(
        &fx.router,
        &inbound_uri(&inbound_no),
        &fx.staff_other_warehouse,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仓库范围外查入库单应 403");

    // 撤销权限：staff_view 403；仓库范围外 403。
    let (status, _) = post(
        &fx.router,
        &withdraw_uri(&cancel_no),
        &fx.staff_view,
        &format!("withdraw-view-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 order.edit 撤销应 403");
    let (status, _) = post(
        &fx.router,
        &withdraw_uri(&cancel_no),
        &fx.staff_other_warehouse,
        &format!("withdraw-other-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仓库范围外撤销应 403");

    // 验收权限：无 outbound.confirm 403；仓库范围外 403。
    let (status, _) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff_edit_only,
        &format!("accept-no-confirm-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 outbound.confirm 验收应 403"
    );
    let (status, _) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff_other_warehouse,
        &format!("accept-other-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仓库范围外验收应 403");

    // 不存在的单据：404。
    let (status, body) = get(&fx.router, &cancel_uri("QX202612199999"), &fx.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知取消单应 404：{body}");
    let (status, body) = get(&fx.router, &inbound_uri("RT202612199999"), &fx.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知入库单应 404：{body}");
    let (status, body) = post(
        &fx.router,
        &accept_uri("RT202612199999"),
        &fx.staff,
        &format!("accept-404-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "未知入库单验收应 404：{body}"
    );

    // 验收数量校验（取消来源 R2）：实收超应退 / 可回库+破损超实收 → 422。
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-over-{tag}"),
        accept_body(seeded.order_item_id, 11, 11, 0),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "实收超应退应 422：{body}"
    );
    assert_eq!(body["code"], "RETURN_QTY_EXCEEDS");
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-dmg-{tag}"),
        accept_body(seeded.order_item_id, 10, 9, 2),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "可回库+破损超实收应 422：{body}"
    );
    assert_eq!(body["code"], "RETURN_QTY_EXCEEDS");

    // 校验失败后仍可正常验收。
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-ok-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "校验失败后应可正常验收：{body}");
    assert_eq!(body["status"], "accepted");
}

/// LEO 定稿 2：出库后取消必须整单（缺行 / 部分数量 422；全部行足量才 201）。
#[tokio::test]
async fn cancel_requires_all_order_lines() {
    let tag = format!("full{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order(
            "a",
            "pending_delivery",
            "cod",
            48_000,
            0,
            Some("pending_delivery"),
            true,
        )
        .await;
    let bottle_item_id = fx.add_bottle_line(seeded.order_id).await;

    // 只传第一行 → 缺行 422。
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("missing-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺行应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(fx.cancellation_count_for_order(seeded.order_id).await, 0);

    // 两行都传但第二行数量不足 → 422。
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("partial-{tag}"),
        json!({
            "reason": "客户临时取消",
            "items": [
                {"order_item_id": seeded.order_item_id, "qty": 10},
                {"order_item_id": bottle_item_id, "qty": 19}
            ],
            "collected_handling": null,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "部分数量应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(fx.cancellation_count_for_order(seeded.order_id).await, 0);

    // 全部行足量 → 201，应退明细两行。
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("full-{tag}"),
        json!({
            "reason": "客户临时取消",
            "items": [
                {"order_item_id": seeded.order_item_id, "qty": 10},
                {"order_item_id": bottle_item_id, "qty": 20}
            ],
            "collected_handling": null,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "整单取消失败：{body}");
    assert_eq!(body["items"].as_array().expect("items").len(), 2);
    let inbound_no = body["return_inbound_no"].as_str().unwrap().to_owned();
    let (_, _, inbound_status, _) = fx.inbound_row(&inbound_no).await;
    assert_eq!(inbound_status, "pending");
}

/// LEO 定稿 1：零元单未出库取消，已核销（used）的券退回 available 并清空 used_order_id。
#[tokio::test]
async fn zero_payable_cancel_returns_used_coupon_to_available() {
    let tag = format!("zero{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order("z", "pending_print", "cod", 0, 0, None, false)
        .await;
    let (_, instance_id) = fx.seed_coupon_instance("z", seeded.order_id, "used").await;
    assert_eq!(
        fx.coupon_instance_row(instance_id).await,
        ("used".to_owned(), None, Some(seeded.order_id), true)
    );

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", seeded.order_no),
        &fx.staff,
        &format!("cancel-zero-{tag}"),
        json!({"reason": "零元单取消"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "零元单取消失败：{body}");
    assert_eq!(body["status"], "cancelled");
    assert_eq!(
        fx.coupon_instance_row(instance_id).await,
        ("available".to_owned(), None, None, false),
        "已核销券退回 available，used_order_id / used_at 清空"
    );
}

/// P2-4：已支付订单出库后取消，验收关闭时同事务落 pending 退款待办与审计。
#[tokio::test]
async fn paid_cancel_accept_creates_pending_refund() {
    let tag = format!("paid{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let seeded = fx
        .seed_order(
            "p",
            "pending_delivery",
            "online",
            48_000,
            48_000,
            Some("pending_delivery"),
            true,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&seeded.order_no),
        &fx.staff,
        &format!("create-{tag}"),
        cancel_body(seeded.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let inbound_no = body["return_inbound_no"].as_str().unwrap().to_owned();

    let accept_key = format!("accept-{tag}");
    let (status, body) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &accept_key,
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "验收失败：{body}");
    let (order_status, closed_reason, _, _) = fx.order_row(&seeded.order_no).await;
    assert_eq!(order_status, "closed");
    assert_eq!(closed_reason.as_deref(), Some("cancelled_after_outbound"));

    let refunds = fx.refund_rows_for_order(seeded.order_id).await;
    assert_eq!(refunds.len(), 1, "已实付订单关闭必须落一条退款待办");
    let (refund_no, refund_status, amount_cent, channel, out_refund_no) = &refunds[0];
    assert!(refund_no.starts_with("TK"), "退款单号前缀：{refund_no}");
    assert_eq!(refund_status.as_str(), "pending");
    assert_eq!(*amount_cent, 48_000);
    assert_eq!(channel.as_str(), "wechat");
    assert!(
        out_refund_no.starts_with("B2B"),
        "out_refund_no：{out_refund_no}"
    );
    let refund_id: i64 = sqlx::query_scalar("SELECT id FROM refunds WHERE order_id = $1")
        .bind(seeded.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读退款单 id");
    assert_eq!(
        fx.audit_count("refund.pending", "refund", refund_id).await,
        1,
        "退款待办落审计"
    );

    // 重复验收不重复生成退款待办。
    let (status, _) = post(
        &fx.router,
        &accept_uri(&inbound_no),
        &fx.staff,
        &format!("accept-again-{tag}"),
        accept_body(seeded.order_item_id, 10, 10, 0),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fx.refund_rows_for_order(seeded.order_id).await.len(), 1);
}

/// P2-5/P2-6：拒收退回与创建取消单互斥，同一订单只留一张待验收 RT。
#[tokio::test]
async fn reject_and_cancel_only_one_pending_rt() {
    let tag = format!("dual{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 先创建取消单，再拒收退回 → 旧取消单与旧 RT 作废，只留拒收 RT。
    let first = fx
        .seed_order(
            "a",
            "delivering",
            "cod",
            48_000,
            0,
            Some("delivering"),
            true,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &create_uri(&first.order_no),
        &fx.staff,
        &format!("create-a-{tag}"),
        cancel_body(first.order_item_id, 10),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建取消单失败：{body}");
    let cancel_no = body["cancel_no"].as_str().unwrap().to_owned();
    let old_inbound = body["return_inbound_no"].as_str().unwrap().to_owned();

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{}/reject", first.task_no),
        &fx.courier.token,
        &format!("reject-a-{tag}"),
        json!({"reason": "客户整单拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收登记失败：{body}");
    let new_inbound = body["return_inbound_no"].as_str().unwrap().to_owned();
    assert_ne!(new_inbound, old_inbound);
    assert_eq!(fx.pending_inbound_count_for_order(first.order_id).await, 1);
    let (_, cancellation_status, _, withdrawn_at) = fx.cancellation_row(&cancel_no).await;
    assert_eq!(cancellation_status, "cancelled", "拒收胜出作废取消单");
    assert!(withdrawn_at.is_some());
    let (_, _, old_status, _) = fx.inbound_row(&old_inbound).await;
    assert_eq!(old_status, "cancelled", "旧取消 RT 作废");
    let (_, source, new_status, _) = fx.inbound_row(&new_inbound).await;
    assert_eq!(source, "delivery_rejected");
    assert_eq!(new_status, "pending");

    // 先拒收退回（pending RT），再创建取消单 → 409，二者不能并存。
    let second = fx
        .seed_order(
            "b",
            "delivering",
            "cod",
            48_000,
            0,
            Some("delivering"),
            true,
        )
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{}/reject", second.task_no),
        &fx.courier.token,
        &format!("reject-b-{tag}"),
        json!({"reason": "客户整单拒收", "action": "return"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒收登记失败：{body}");
    let (status, body) = post(
        &fx.router,
        &create_uri(&second.order_no),
        &fx.staff,
        &format!("create-b-{tag}"),
        cancel_body(second.order_item_id, 10),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "存在待验收拒收 RT 时创建取消单应 409：{body}"
    );
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "delivering");
    assert_eq!(body["allowed_actions"], json!(["accept_return"]));
    assert_eq!(fx.cancellation_count_for_order(second.order_id).await, 0);
    assert_eq!(fx.pending_inbound_count_for_order(second.order_id).await, 1);
}
