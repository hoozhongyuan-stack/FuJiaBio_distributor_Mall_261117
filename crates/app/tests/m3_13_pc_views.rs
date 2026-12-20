//! M3-13 PC 后台接口（真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_13_pc_views -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖评审 P1/P2/P3：
//! - 打印设置 `GET/PUT /admin/print-settings`、`POST /admin/print-settings/test`：
//!   403 / 422、审计、连续保存同值不写审计、不改已打印版本、样张不落库；
//! - `GET /admin/delivery-tasks/{task_no}`：403/404、成本双条件裁剪、三轴角标、
//!   交接历史与签收明细、`failed` 打印轴；
//! - 订单详情 `delivery/documents/after_sale_deadline_at`（含 `can_force_transfer` 与 `failed`）；
//! - `/admin/orders?print_status`：pending/printed/failed/reprint/void，含「note 已作废」不算未打印。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::hash_password;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M3-views-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    sku_id: i64,
    unit_id: i64,
    courier_id: i64,
    other_courier_id: i64,
    courier_name: String,
    courier_phone: String,
    /// 全部权限 + `cost.view` + `can_view_cost=true`。
    full: String,
    /// 只有 `order.view` + `delivery.manage`（无 `print.execute`）。
    no_print: String,
    /// `print.execute` + `order.view`（无 `delivery.manage`）。
    no_delivery: String,
    /// `delivery.manage` + `cost.view`，但 `can_view_cost=false`。
    cost_denied: String,
    /// `delivery.manage` + `can_view_cost=true`，但无 `cost.view`。
    cost_perm_missing: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

impl Fixture {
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
                     '丁老板', '13900006666', '上海市浦东新区 M13 路 13 号')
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
             VALUES ($1, $2, $3, 'M13 页面测试品', '500ml×12', '箱', 12, 10, 120,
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

    async fn seed_note(
        &self,
        order_id: i64,
        suffix: &str,
        page_total: i32,
        version_status: &str,
    ) -> (String, i64, i64) {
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
            "INSERT INTO delivery_note_versions
               (note_id, version_no, status, snapshot, page_total, void_reason)
             VALUES ($1, 1, $2, $3, $4, CASE WHEN $2 = 'void' THEN '测试作废' ELSE NULL END)
             RETURNING id",
        )
        .bind(note_id)
        .bind(version_status)
        .bind(json!({
            "shop_name": "M13 快照门店",
            "shop_phone": "021-13000000",
            "warehouse_name": "M13 视图仓",
            "customer_company": "M13 视图客户",
            "receiver": "丁老板",
            "receiver_phone": "13900006666",
            "receiver_address": "上海市浦东新区 M13 路 13 号",
            "payment_method": "cod",
            "goods_amount_cent": 48000,
            "discount_cent": 0,
            "payable_cent": 48000,
            "paid_cent": 0,
            "receivable_cent": 48000,
            "lines_per_page": 12,
            "page_total": page_total,
            "lines": []
        }))
        .bind(page_total)
        .fetch_one(&self.pool)
        .await
        .expect("种版本");
        (note_no, note_id, version_id)
    }

    async fn seed_job(
        &self,
        version_id: i64,
        status: &str,
        is_reprint: bool,
        printed_at: Option<DateTime<Utc>>,
    ) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO print_jobs
               (note_version_id, status, pages, attempt_no, is_reprint, reprint_reason,
                printed_at)
             VALUES ($1, $2, 1, 1, $3, CASE WHEN $3 THEN '补打' ELSE NULL END, $4)
             RETURNING id",
        )
        .bind(version_id)
        .bind(status)
        .bind(is_reprint)
        .bind(printed_at)
        .fetch_one(&self.pool)
        .await
        .expect("种打印任务")
    }

    async fn seed_pending_receipts(&self, note_id: i64, version_id: i64, page_total: i32) {
        for copy_kind in ["finance", "returned"] {
            for page_no in 1..=page_total {
                sqlx::query(
                    "INSERT INTO paper_receipts (note_id, copy_kind, page_no, status, note_version_id)
                     VALUES ($1, $2, $3, 'pending', $4)",
                )
                .bind(note_id)
                .bind(copy_kind)
                .bind(page_no)
                .bind(version_id)
                .execute(&self.pool)
                .await
                .expect("种回单待交回行");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn seed_task(
        &self,
        order_id: i64,
        suffix: &str,
        status: &str,
        started_at: Option<DateTime<Utc>>,
        signed_at: Option<DateTime<Utc>>,
        delivery_fee_cent: i64,
        collected_cent: i64,
        recovery_cent: i64,
    ) -> (String, i64) {
        let task_no = format!("PS2026{}{suffix}", self.tag);
        let task_id: i64 = sqlx::query_scalar(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at,
                delivery_fee_cent, collected_cent, recovery_cent)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             RETURNING id",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(status)
        .bind(self.courier_id)
        .bind(started_at)
        .bind(signed_at)
        .bind(delivery_fee_cent)
        .bind(collected_cent)
        .bind(recovery_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种配送任务");
        (task_no, task_id)
    }

    async fn seed_collection(&self, task_id: i64, receivable_cent: i64, confirmed_cent: i64) {
        sqlx::query(
            "INSERT INTO cash_collections (task_id, receivable_cent, confirmed_cent, status)
             VALUES ($1, $2, $3, CASE WHEN $3 = 0 THEN 'pending' WHEN $3 < $2 THEN 'partial'
                                       ELSE 'cleared' END)",
        )
        .bind(task_id)
        .bind(receivable_cent)
        .bind(confirmed_cent)
        .execute(&self.pool)
        .await
        .expect("种代收行");
    }

    async fn seed_sign(&self, task_id: i64, order_item_id: i64, signed_at: DateTime<Utc>) {
        let sign_id: i64 = sqlx::query_scalar(
            "INSERT INTO sign_records
               (task_id, signer_name, courier_id, pay_channel, actual_collected_cent, signed_at)
             VALUES ($1, '签收人甲', $2, 'cash', 3800, $3)
             RETURNING id",
        )
        .bind(task_id)
        .bind(self.courier_id)
        .bind(signed_at)
        .fetch_one(&self.pool)
        .await
        .expect("种签收记录");
        sqlx::query(
            "INSERT INTO sign_items (sign_id, order_item_id, qty_received)
             VALUES ($1, $2, 10)",
        )
        .bind(sign_id)
        .bind(order_item_id)
        .execute(&self.pool)
        .await
        .expect("种签收明细");
    }

    async fn seed_transfer(&self, task_id: i64, from_courier_id: i64, to_courier_id: i64) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO transfer_requests
               (task_id, from_courier_id, to_courier_id, initiated_by, status, reason)
             VALUES ($1, $2, $3, 'staff', 'accepted', 'M13 强制转单')
             RETURNING id",
        )
        .bind(task_id)
        .bind(from_courier_id)
        .bind(to_courier_id)
        .fetch_one(&self.pool)
        .await
        .expect("种转单申请")
    }

    async fn audit_count_by_shop_name(&self, shop_name: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs
              WHERE action = 'print.settings.updated'
                AND object_type = 'print_settings'
                AND object_id = 1
                AND after_data ->> 'shop_name' = $1",
        )
        .bind(shop_name)
        .fetch_one(&self.pool)
        .await
        .expect("读打印设置审计")
    }

    async fn current_settings(&self) -> (String, String, i32, i32, String) {
        sqlx::query_as(
            "SELECT shop_name, service_phone, print_lines_per_page, print_margin_mm,
                    print_footer_note
               FROM shop_settings WHERE id = 1",
        )
        .fetch_one(&self.pool)
        .await
        .expect("读打印设置")
    }

    async fn restore_settings(&self, original: &(String, String, i32, i32, String)) {
        let _ = sqlx::query(
            "UPDATE shop_settings
                SET shop_name = $1, service_phone = $2, print_lines_per_page = $3,
                    print_margin_mm = $4, print_footer_note = $5
              WHERE id = 1",
        )
        .bind(&original.0)
        .bind(&original.1)
        .bind(original.2)
        .bind(original.3)
        .bind(&original.4)
        .execute(&self.pool)
        .await;
    }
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

async fn put(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::PUT)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post_empty(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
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

#[allow(clippy::too_many_arguments)]
async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    can_view_cost: bool,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, ARRAY[]::bigint[], 'all', 'all', $2, $3, NULL)
         RETURNING id",
    )
    .bind(format!("M3-views-group-{suffix}-{tag}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_views_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_views_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3V13{suffix}{tag}"))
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
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M13 视图仓', false)
         RETURNING id",
    )
    .bind(format!("M13WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M13视图分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M13 页面测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M13PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M13SKU{tag}"))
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
    .expect("种销售单位");

    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_views_customer_{tag}"))
            .bind(format!("136{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M13KH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M13 视图客户{tag}"))
    .bind(format!("136{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_views_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("PS13{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_name = format!("视图配送员{tag}");
    let courier_phone = format!("138{tag}");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(&courier_name)
    .bind(&courier_phone)
    .fetch_one(&pool)
    .await
    .expect("种配送员档案");
    let other_courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_views_courier2_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种第二配送员用户");
    let other_courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(other_courier_user_id)
    .bind(format!("PS13B{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种第二配送员身份");
    let other_courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(other_courier_identity_id)
    .bind(format!("视图配送员B{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种第二配送员档案");

    let full = add_staff(
        &pool,
        tag,
        "full",
        vec![
            "print.execute".to_owned(),
            "order.view".to_owned(),
            "order.edit".to_owned(),
            "delivery.manage".to_owned(),
            "outbound.confirm".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
    )
    .await;
    let no_print = add_staff(
        &pool,
        tag,
        "noprint",
        vec!["order.view".to_owned(), "delivery.manage".to_owned()],
        false,
    )
    .await;
    let no_delivery = add_staff(
        &pool,
        tag,
        "nodelivery",
        vec!["print.execute".to_owned(), "order.view".to_owned()],
        false,
    )
    .await;
    let cost_denied = add_staff(
        &pool,
        tag,
        "costdeny",
        vec![
            "order.view".to_owned(),
            "delivery.manage".to_owned(),
            "cost.view".to_owned(),
        ],
        false,
    )
    .await;
    let cost_perm_missing = add_staff(
        &pool,
        tag,
        "costperm",
        vec!["order.view".to_owned(), "delivery.manage".to_owned()],
        true,
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let full = staff_login(&router, &full).await;
    let no_print = staff_login(&router, &no_print).await;
    let no_delivery = staff_login(&router, &no_delivery).await;
    let cost_denied = staff_login(&router, &cost_denied).await;
    let cost_perm_missing = staff_login(&router, &cost_perm_missing).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_user_id,
        sku_id,
        unit_id,
        courier_id,
        other_courier_id,
        courier_name,
        courier_phone,
        full,
        no_print,
        no_delivery,
        cost_denied,
        cost_perm_missing,
    }
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!(
            "DELETE FROM print_jobs WHERE note_version_id IN
               (SELECT v.id FROM delivery_note_versions v
                  JOIN delivery_notes n ON n.id = v.note_id
                 WHERE n.order_id IN (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM paper_receipts WHERE note_id IN
               (SELECT id FROM delivery_notes WHERE order_id IN
                  (SELECT id FROM orders WHERE {order_filter}))"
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
               (SELECT id FROM customers WHERE company_name = 'M13 视图客户{tag}')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3_views_%{tag}%'"),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M13 视图客户{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-views-group-%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M13SKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M13SKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M13PT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M13视图分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M13WH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

fn parse_time(value: &Value) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value.as_str().expect("时间字符串"))
        .expect("合法时间")
        .with_timezone(&Utc)
}

/// 打印设置：403 / 422 / 审计 / 同值不写审计 / 不改已打印版本 / 样张不落库。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn print_settings_permissions_validation_audit_and_version_isolation() {
    let tag = format!("ps{}", run_suffix());
    let fx = fixture(&tag).await;
    let original = fx.current_settings().await;

    // 403：无 print.execute 的账号三类入口全部 403。
    let (status, body) = get(&fx.router, "/api/v1/admin/print-settings", &fx.no_print).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "GET 打印设置应 403：{body}");
    let (status, body) = put(
        &fx.router,
        "/api/v1/admin/print-settings",
        &fx.no_print,
        json!({
            "shop_name": "无权限",
            "shop_phone": "021-00000000",
            "lines_per_page": 12,
            "margin_mm": 12,
            "footer_note": "",
            "paper_size": "A4"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "PUT 打印设置应 403：{body}");
    let (status, body) = post_empty(
        &fx.router,
        "/api/v1/admin/print-settings/test",
        &fx.no_print,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "测试打印应 403：{body}");

    // 422：字段级校验（不改库）。
    let before_invalid = fx.current_settings().await;
    let (status, body) = put(
        &fx.router,
        "/api/v1/admin/print-settings",
        &fx.full,
        json!({
            "shop_name": " ",
            "shop_phone": " ",
            "lines_per_page": 0,
            "margin_mm": 31,
            "footer_note": "x".repeat(201),
            "paper_size": "A4"
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法设置应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let fields: Vec<&str> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .filter_map(|item| item["field"].as_str())
        .collect();
    for field in [
        "shop_name",
        "shop_phone",
        "lines_per_page",
        "margin_mm",
        "footer_note",
    ] {
        assert!(fields.contains(&field), "422 缺少字段 {field}：{body}");
    }
    assert_eq!(fx.current_settings().await, before_invalid, "422 不得改库");

    // GET：返回当前值与只读纸型 A4。
    let (status, body) = get(&fx.router, "/api/v1/admin/print-settings", &fx.full).await;
    assert_eq!(status, StatusCode::OK, "GET 打印设置失败：{body}");
    assert_eq!(body["paper_size"], "A4");
    assert_eq!(body["lines_per_page"], original.2);
    assert_eq!(body["margin_mm"], original.3);

    // 已打印版本快照不受后续打印设置影响。
    let order = fx.seed_order("ps", "pending_outbound", "cod", 0).await;
    let (_, _, version_id) = fx.seed_note(order.order_id, "ps", 1, "active").await;
    let job_id = fx
        .seed_job(version_id, "printed", false, Some(Utc::now()))
        .await;
    let version_snapshot: Value =
        sqlx::query_scalar("SELECT snapshot FROM delivery_note_versions WHERE id = $1")
            .bind(version_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读版本快照");
    let printed_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT printed_at FROM print_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读打印时间");

    let new_shop = format!("M13 新门店{tag}");
    let new_body = json!({
        "shop_name": new_shop,
        "shop_phone": "021-13999999",
        "lines_per_page": 20,
        "margin_mm": 8,
        "footer_note": "请核对纸单",
        "paper_size": "A4"
    });
    let (status, saved) = put(
        &fx.router,
        "/api/v1/admin/print-settings",
        &fx.full,
        new_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保存打印设置失败：{saved}");
    assert_eq!(saved["shop_name"], new_shop);
    assert_eq!(saved["lines_per_page"], 20);
    assert_eq!(saved["margin_mm"], 8);
    assert_eq!(saved["paper_size"], "A4");
    assert_eq!(fx.current_settings().await.0, new_shop);
    assert_eq!(
        fx.audit_count_by_shop_name(&new_shop).await,
        1,
        "首次保存写 1 条 print.settings.updated 审计"
    );

    // 连续保存同值：不改库、不写审计。
    let (status, replay) = put(
        &fx.router,
        "/api/v1/admin/print-settings",
        &fx.full,
        new_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同值保存应 200：{replay}");
    assert_eq!(replay["shop_name"], new_shop);
    assert_eq!(
        fx.audit_count_by_shop_name(&new_shop).await,
        1,
        "同值保存不得新增审计"
    );

    // 已打印版本：快照与出纸时间均不变，订单主状态不变。
    let version_snapshot_after: Value =
        sqlx::query_scalar("SELECT snapshot FROM delivery_note_versions WHERE id = $1")
            .bind(version_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读版本快照");
    assert_eq!(
        version_snapshot_after, version_snapshot,
        "打印设置不得改已打印版本快照"
    );
    let printed_at_after: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT printed_at FROM print_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读打印时间");
    assert_eq!(printed_at_after, printed_at, "打印设置不得改已打印任务时间");
    let (status, view) = get(
        &fx.router,
        &format!("/api/v1/orders/{}/delivery-note", order.order_no),
        &fx.full,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读打印视图失败：{view}");
    assert_eq!(view["shop_name"], "M13 快照门店", "旧版本仍按快照重现");
    assert_eq!(view["lines_per_page"], 12, "旧版本行数来自快照而非新设置");
    assert_eq!(view["printed"], true);
    let order_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单状态");
    assert_eq!(order_status, "pending_outbound", "改打印设置不得推进订单");

    // 测试样张：返回 PrintView，不落 delivery_notes / print_jobs，不改订单。
    // 计数按本单过滤：m3_13 四个用例并行共享库，全局 count 会被并行夹具插入干扰。
    let note_count_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM delivery_notes WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读送货单数");
    let job_count_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM print_jobs pj
           JOIN delivery_note_versions v ON v.id = pj.note_version_id
           JOIN delivery_notes n ON n.id = v.note_id
          WHERE n.order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读打印任务数");
    let (status, sample) =
        post_empty(&fx.router, "/api/v1/admin/print-settings/test", &fx.full).await;
    assert_eq!(status, StatusCode::OK, "测试打印失败：{sample}");
    assert_eq!(sample["note_no"], "SH-TEST");
    assert_eq!(sample["order_no"], "");
    assert_eq!(sample["printed"], false);
    assert_eq!(sample["lines_per_page"], 20);
    assert_eq!(sample["copies"].as_array().map(Vec::len), Some(3));
    assert!(sample.get("total_cost").is_none(), "样张不得含成本");
    let note_count_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM delivery_notes WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读送货单数");
    let job_count_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM print_jobs pj
           JOIN delivery_note_versions v ON v.id = pj.note_version_id
           JOIN delivery_notes n ON n.id = v.note_id
          WHERE n.order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读打印任务数");
    assert_eq!(
        note_count_after, note_count_before,
        "样张不得落 delivery_notes"
    );
    assert_eq!(job_count_after, job_count_before, "样张不得落 print_jobs");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM orders WHERE id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单状态"),
        "pending_outbound"
    );
    fx.restore_settings(&original).await;
    cleanup(&fx.pool, &tag).await;
}

/// 任务详情：403/404、成本双条件裁剪、三轴角标、交接历史/签收与 failed 打印轴。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn delivery_task_detail_permissions_cost_and_three_axes() {
    let tag = format!("td{}", run_suffix());
    let fx = fixture(&tag).await;
    let signed_at = DateTime::parse_from_rfc3339("2026-12-19T02:00:00Z")
        .expect("固定时间")
        .with_timezone(&Utc);
    let order = fx.seed_order("td", "delivering", "cod", 0).await;
    let (task_no, task_id) = fx
        .seed_task(
            order.order_id,
            "td",
            "pending_delivery",
            None,
            None,
            3000,
            0,
            0,
        )
        .await;
    let (note_no, note_id, version_id) = fx.seed_note(order.order_id, "td", 2, "active").await;
    fx.seed_job(version_id, "printed", false, Some(signed_at))
        .await;
    fx.seed_pending_receipts(note_id, version_id, 2).await;
    fx.seed_collection(task_id, 4800, 1000).await;
    fx.seed_sign(task_id, order.order_item_id, signed_at).await;
    let transfer_id = fx
        .seed_transfer(task_id, fx.courier_id, fx.other_courier_id)
        .await;

    // 403：无 delivery.manage。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/delivery-tasks/{task_no}"),
        &fx.no_delivery,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 delivery.manage 应 403：{body}"
    );

    // 404：不存在的任务。
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/delivery-tasks/PS_NOT_EXISTS",
        &fx.full,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在任务应 404：{body}");

    // 成本双条件满足：返回预估配送费与实计配送费。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/delivery-tasks/{task_no}"),
        &fx.full,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{detail}");
    assert_eq!(detail["task_no"], task_no);
    assert_eq!(detail["order_no"], order.order_no);
    assert_eq!(detail["status"], "pending_delivery");
    assert_eq!(detail["can_force_transfer"], true);
    assert_eq!(detail["estimated_delivery_fee_cent"], 3000);
    assert_eq!(detail["delivery_fee_cent"], 3000);
    assert_eq!(detail["allowed_actions"], json!(["start", "transfer"]));
    assert_eq!(detail["transfers"][0]["request_id"], transfer_id);
    assert_eq!(detail["transfers"][0]["reason"], "M13 强制转单");
    assert_eq!(detail["sign"]["signer_name"], "签收人甲");
    assert_eq!(detail["sign"]["items"][0]["qty_received"], 10);
    let docs = &detail["documents"];
    assert_eq!(docs["note_no"], note_no);
    assert_eq!(docs["version_no"], 1);
    assert_eq!(docs["print_status"], "printed");
    assert_eq!(docs["print_count"], 1);
    assert_eq!(docs["reprint_count"], 0);
    assert_eq!(docs["receipt_status"], "pending");
    assert_eq!(docs["receipt_expected_pages"], 2);
    assert_eq!(docs["receipt_finance_received_pages"], 0);
    assert_eq!(docs["receipt_returned_received_pages"], 0);
    assert_eq!(docs["collection_status"], "partial");
    assert_eq!(docs["collection_receivable_cent"], 4800);
    assert_eq!(docs["collection_confirmed_cent"], 1000);
    assert_eq!(docs["collection_outstanding_cent"], 3800);

    // 成本双条件缺一：can_view_cost=false 不返回费用字段。
    let (status, denied) = get(
        &fx.router,
        &format!("/api/v1/admin/delivery-tasks/{task_no}"),
        &fx.cost_denied,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        denied.get("estimated_delivery_fee_cent").is_none(),
        "can_view_cost=false 不得返回预估配送费：{denied}"
    );
    assert!(
        denied.get("delivery_fee_cent").is_none(),
        "can_view_cost=false 不得返回实计配送费：{denied}"
    );

    // 成本双条件缺一：无 cost.view 授权项不返回费用字段。
    let (status, missing_perm) = get(
        &fx.router,
        &format!("/api/v1/admin/delivery-tasks/{task_no}"),
        &fx.cost_perm_missing,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        missing_perm.get("estimated_delivery_fee_cent").is_none(),
        "无 cost.view 不得返回预估配送费：{missing_perm}"
    );
    assert!(
        missing_perm.get("delivery_fee_cent").is_none(),
        "无 cost.view 不得返回实计配送费：{missing_perm}"
    );

    // failed 打印轴：active 版本存在 failed 任务且未出纸 → failed。
    let order_failed = fx.seed_order("tdf", "pending_print", "cod", 0).await;
    let (task_failed, _) = fx
        .seed_task(
            order_failed.order_id,
            "tdf",
            "pending_assign",
            None,
            None,
            0,
            0,
            0,
        )
        .await;
    let (_, _, version_failed) = fx
        .seed_note(order_failed.order_id, "tdf", 1, "active")
        .await;
    fx.seed_job(version_failed, "failed", false, None).await;
    let (status, failed_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/delivery-tasks/{task_failed}"),
        &fx.full,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "failed 任务详情失败：{failed_detail}"
    );
    assert_eq!(failed_detail["documents"]["print_status"], "failed");

    cleanup(&fx.pool, &tag).await;
}

/// 订单详情履约段：delivery / documents / after_sale_deadline_at（含 can_force_transfer 与 failed）。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn order_detail_fulfillment_segments_and_after_sale_deadline() {
    let tag = format!("od{}", run_suffix());
    let fx = fixture(&tag).await;
    let signed_at = DateTime::parse_from_rfc3339("2026-12-19T02:00:00Z")
        .expect("固定时间")
        .with_timezone(&Utc);
    let order = fx.seed_order("od", "completed", "cod", 0).await;
    let (task_no, task_id) = fx
        .seed_task(
            order.order_id,
            "od",
            "completed",
            Some(signed_at),
            Some(signed_at),
            3000,
            4800,
            500,
        )
        .await;
    let (note_no, note_id, version_id) = fx.seed_note(order.order_id, "od", 1, "active").await;
    fx.seed_job(version_id, "printed", false, Some(signed_at))
        .await;
    fx.seed_pending_receipts(note_id, version_id, 1).await;
    fx.seed_collection(task_id, 4800, 1000).await;

    let after_sale_days: i32 =
        sqlx::query_scalar("SELECT after_sale_days FROM shop_settings WHERE id = 1")
            .fetch_one(&fx.pool)
            .await
            .expect("读售后天数");
    let expected_deadline = signed_at + ChronoDuration::days(i64::from(after_sale_days));

    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order.order_no),
        &fx.full,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "订单详情失败：{detail}");
    assert_eq!(detail["delivery"]["task_no"], task_no);
    assert_eq!(detail["delivery"]["task_status"], "completed");
    assert_eq!(detail["delivery"]["courier_name"], fx.courier_name);
    assert_eq!(detail["delivery"]["courier_phone"], fx.courier_phone);
    assert_eq!(parse_time(&detail["delivery"]["signed_at"]), signed_at);
    assert_eq!(detail["delivery"]["can_force_transfer"], false);
    assert_eq!(detail["documents"]["note_no"], note_no);
    assert_eq!(detail["documents"]["version_no"], 1);
    assert_eq!(detail["documents"]["print_status"], "printed");
    assert_eq!(detail["documents"]["receipt_status"], "pending");
    assert_eq!(detail["documents"]["collection_status"], "partial");
    assert_eq!(
        parse_time(&detail["after_sale_deadline_at"]),
        expected_deadline,
        "售后截止日 = signed_at + after_sale_days"
    );

    // 待配送且未开始：can_force_transfer = true（由后端派生，前端不按状态推断）。
    let order_pd = fx.seed_order("odp", "pending_delivery", "cod", 0).await;
    let (task_pd, _) = fx
        .seed_task(
            order_pd.order_id,
            "odp",
            "pending_delivery",
            None,
            None,
            0,
            0,
            0,
        )
        .await;
    let (status, detail_pd) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order_pd.order_no),
        &fx.full,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待配送订单详情失败：{detail_pd}");
    assert_eq!(detail_pd["delivery"]["task_no"], task_pd);
    assert_eq!(detail_pd["delivery"]["can_force_transfer"], true);
    assert_eq!(detail_pd["documents"]["print_status"], Value::Null);
    assert_eq!(detail_pd["after_sale_deadline_at"], Value::Null);

    // 打印轴 failed：active 版本有 failed 任务且未出纸。
    let order_failed = fx.seed_order("odf", "pending_print", "cod", 0).await;
    let (_, _, version_failed) = fx
        .seed_note(order_failed.order_id, "odf", 1, "active")
        .await;
    fx.seed_job(version_failed, "failed", false, None).await;
    let (status, detail_failed) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order_failed.order_no),
        &fx.full,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "failed 订单详情失败：{detail_failed}"
    );
    assert_eq!(detail_failed["documents"]["print_status"], "failed");

    // 无送货单/无任务：三段均为空值（不报错）。
    let order_empty = fx.seed_order("ode", "pending_payment", "online", 0).await;
    let (status, detail_empty) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order_empty.order_no),
        &fx.full,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "空履约订单详情失败：{detail_empty}");
    assert_eq!(detail_empty["delivery"], Value::Null);
    assert_eq!(detail_empty["documents"]["note_no"], Value::Null);
    assert_eq!(detail_empty["documents"]["version_no"], Value::Null);
    assert_eq!(detail_empty["documents"]["print_status"], Value::Null);
    assert_eq!(detail_empty["documents"]["receipt_status"], Value::Null);
    assert_eq!(detail_empty["documents"]["collection_status"], Value::Null);
    assert_eq!(detail_empty["after_sale_deadline_at"], Value::Null);

    cleanup(&fx.pool, &tag).await;
}

/// 后台订单列表 `print_status` 筛选：pending/printed/failed/reprint/void（作废不算未打印）。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn admin_orders_print_status_filter_including_void_note() {
    let tag = format!("pf{}", run_suffix());
    let fx = fixture(&tag).await;

    // pending：active 版本、无已出纸/失败任务。
    let pending_order = fx.seed_order("pfp", "pending_print", "cod", 0).await;
    fx.seed_note(pending_order.order_id, "pfp", 1, "active")
        .await;

    // printed + reprint：active 版本有已出纸补打任务。
    let printed_order = fx.seed_order("pfq", "pending_outbound", "cod", 0).await;
    let (_, _, printed_version) = fx
        .seed_note(printed_order.order_id, "pfq", 1, "active")
        .await;
    fx.seed_job(printed_version, "printed", true, Some(Utc::now()))
        .await;

    // failed：active 版本只有失败任务。
    let failed_order = fx.seed_order("pff", "pending_print", "cod", 0).await;
    let (_, _, failed_version) = fx
        .seed_note(failed_order.order_id, "pff", 1, "active")
        .await;
    fx.seed_job(failed_version, "failed", false, None).await;

    // void：送货单存在但版本全部作废（无 active 版本）→ 不得算未打印。
    let void_order = fx.seed_order("pfv", "pending_print", "cod", 0).await;
    fx.seed_note(void_order.order_id, "pfv", 1, "void").await;

    // 无送货单：print_status 为 null。
    let none_order = fx.seed_order("pfn", "pending_print", "cod", 0).await;

    let fetch = |order_no: String, filter: &'static str| {
        let router = fx.router.clone();
        let token = fx.full.clone();
        async move {
            let (status, body) = get(
                &router,
                &format!("/api/v1/admin/orders?order_no={order_no}&print_status={filter}"),
                &token,
            )
            .await;
            (status, body)
        }
    };

    for (order, filter, expected) in [
        (&pending_order, "pending", true),
        (&pending_order, "printed", false),
        (&printed_order, "printed", true),
        (&printed_order, "reprint", true),
        (&printed_order, "pending", false),
        (&failed_order, "failed", true),
        (&failed_order, "pending", false),
        (&void_order, "void", true),
        (&void_order, "pending", false),
        (&none_order, "pending", false),
        (&none_order, "void", false),
    ] {
        let (status, body) = fetch(order.order_no.clone(), filter).await;
        assert_eq!(status, StatusCode::OK, "订单筛选失败：{body}");
        let items = body["items"].as_array().expect("items");
        let found = items.iter().any(|item| item["order_no"] == order.order_no);
        assert_eq!(
            found, expected,
            "print_status={filter} 对订单 {} 的命中应为 {expected}：{body}",
            order.order_no
        );
        if expected && filter != "reprint" {
            assert_eq!(items[0]["print_status"], filter);
        }
    }

    // 汇总字段：商品种数/总件数/版次/打印次数/最近打印时间。
    let (status, body) = fetch(printed_order.order_no.clone(), "printed").await;
    assert_eq!(status, StatusCode::OK);
    let item = &body["items"][0];
    assert_eq!(item["item_kind_count"], 1);
    assert_eq!(item["total_qty"], 10);
    assert_eq!(item["version_no"], 1);
    assert_eq!(item["print_count"], 1);
    assert!(item["last_printed_at"].as_str().is_some());
    let (status, body) = fetch(void_order.order_no.clone(), "void").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["print_status"], "void");
    assert_eq!(body["items"][0]["version_no"], Value::Null);
    let (status, body) = fetch(none_order.order_no.clone(), "pending").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().is_some_and(Vec::is_empty));
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/orders?order_no={}&print_status=unknown",
            none_order.order_no
        ),
        &fx.full,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法筛选值应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");

    cleanup(&fx.pool, &tag).await;
}
