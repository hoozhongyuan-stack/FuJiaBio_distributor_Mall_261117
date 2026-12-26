//! M3-10 代收交款 + 纸质回单（§8.3.3 / §8.3.4 / U82 / U83 / U98 / U106 / U118 / U119 / U123）。
//!
//! 运行方式（CI 的 sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_10_finance -- --include-ignored --nocapture
//! ```
//! 必须设置 `B2B_TEST_DATABASE_URL`；未设置直接 panic（fail-closed，不得静默跳过）。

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

const PASSWORD: &str = "M3-fin-pass";

struct CourierFixture {
    courier_id: i64,
    name: String,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    sku_id: i64,
    box_unit_id: i64,
    courier: CourierFixture,
    other_courier: CourierFixture,
    customer_token: String,
    /// 全部权限（打印/订单/财务）且全部仓库。
    staff: String,
    /// 财务两权限：collection.confirm + receipt.confirm。
    finance: String,
    /// 只有 collection.confirm。
    collection_only: String,
    /// 只有 receipt.confirm。
    receipt_only: String,
    /// 只有 order.view（无财务权限）。
    no_finance: String,
    /// 财务两权限，但仅可见另一个仓库（跨仓应被挡）。
    restricted: String,
    /// 财务两权限，但仓库集合为空（fail-closed 空页/403）。
    empty_scope: String,
    /// 财务两权限，全部仓库，但客户归属仅本人（own）。
    owner_only: String,
    /// 财务两权限，全部仓库，但仅近 1 个月。
    recent_only: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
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
                     '丁老板', '13900005555', '上海市浦东新区 M10 路 10 号')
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
        sqlx::query(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M10 财务测试品', '500ml×12', '箱', 12, 10, 120,
                     4800, 'base', 48000, 48000, 300)",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .execute(&self.pool)
        .await
        .expect("种订单行");
        SeededOrder { order_no, order_id }
    }

    /// 给订单种一条已完成任务（签收时间/配送费/代收/回收）。
    #[allow(clippy::too_many_arguments)]
    async fn seed_completed_task(
        &self,
        order_id: i64,
        task_no: &str,
        courier_id: i64,
        signed_at: DateTime<Utc>,
        delivery_fee_cent: i64,
        collected_cent: i64,
        recovery_cent: i64,
    ) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at,
                delivery_fee_cent, collected_cent, recovery_cent)
             VALUES ($1, $2, $3, 'completed', $4, $5, $5, $6, $7, $8)
             RETURNING id",
        )
        .bind(task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(courier_id)
        .bind(signed_at)
        .bind(delivery_fee_cent)
        .bind(collected_cent)
        .bind(recovery_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种已完成任务")
    }

    async fn seed_cash_collection(&self, task_no: &str, receivable_cent: i64) {
        let task_id: i64 = sqlx::query_scalar("SELECT id FROM delivery_tasks WHERE task_no = $1")
            .bind(task_no)
            .fetch_one(&self.pool)
            .await
            .expect("读任务 id");
        sqlx::query(
            "INSERT INTO cash_collections (task_id, receivable_cent, status)
             VALUES ($1, $2, 'pending')",
        )
        .bind(task_id)
        .bind(receivable_cent)
        .execute(&self.pool)
        .await
        .expect("种代收行");
    }

    /// 种送货单 + active 版本（page_total）+ 打印任务。
    async fn seed_note(
        &self,
        order_id: i64,
        suffix: &str,
        page_total: i32,
        job_status: &str,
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
            "INSERT INTO delivery_note_versions (note_id, version_no, status, snapshot, page_total)
             VALUES ($1, 1, 'active', '{}'::jsonb, $2) RETURNING id",
        )
        .bind(note_id)
        .bind(page_total)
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
        (note_no, version_id, job_id)
    }

    async fn seed_file(&self, suffix: &str, created_by: Option<i64>) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO files
               (storage_key, visibility, mime, size_bytes, sha256, created_by)
             VALUES ($1, 'private', 'image/jpeg', 1024, $2, $3)
             RETURNING id",
        )
        .bind(format!("m3-fin-{}{suffix}", self.tag))
        .bind(format!("sha-{}{suffix}", self.tag))
        .bind(created_by)
        .fetch_one(&self.pool)
        .await
        .expect("种文件")
    }

    async fn order_row(&self, order_no: &str) -> (String, i64, i64, i64) {
        sqlx::query_as(
            "SELECT status, collected_cent, recovery_cent, refunded_cent
               FROM orders WHERE order_no = $1",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读订单")
    }

    async fn task_row(&self, task_no: &str) -> (String, Option<DateTime<Utc>>, i64, i64, i64) {
        sqlx::query_as(
            "SELECT status, signed_at, delivery_fee_cent, collected_cent, recovery_cent
               FROM delivery_tasks WHERE task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读任务")
    }

    async fn collection_row(&self, task_no: &str) -> (i64, i64, String) {
        sqlx::query_as(
            "SELECT c.receivable_cent, c.confirmed_cent, c.status
               FROM cash_collections c
               JOIN delivery_tasks t ON t.id = c.task_id
              WHERE t.task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读代收行")
    }

    async fn order_log_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM order_status_logs WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读状态流水")
    }

    async fn payment_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM payments WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读支付单数")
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

    async fn receipt_rows(&self, note_no: &str) -> Vec<(i64, String, i32, String, Option<i64>)> {
        sqlx::query_as(
            "SELECT r.id, r.copy_kind, r.page_no, r.status, r.note_version_id
               FROM paper_receipts r
               JOIN delivery_notes n ON n.id = r.note_id
              WHERE n.note_no = $1
              ORDER BY r.copy_kind, r.page_no, r.id",
        )
        .bind(note_no)
        .fetch_all(&self.pool)
        .await
        .expect("读回单行")
    }

    async fn receipt_received_at(&self, receipt_id: i64) -> Option<DateTime<Utc>> {
        sqlx::query_scalar("SELECT received_at FROM paper_receipts WHERE id = $1")
            .bind(receipt_id)
            .fetch_one(&self.pool)
            .await
            .expect("读 received_at")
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

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

async fn add_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let token = format!("m3-fin-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_fin_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS10{tag}C{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let name = format!("财务配送员{index}");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(&name)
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
    CourierFixture { courier_id, name }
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
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
    customer_scope: &str,
    months_limit: Option<i32>,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, 'all', $4, $5, false, $6)
         RETURNING id",
    )
    .bind(format!("M3-fin-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(customer_scope)
    .bind(permissions)
    .bind(months_limit)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_fin_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_fin_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3F10{suffix}{tag}"))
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

async fn add_staff_scoped(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    all_warehouses: bool,
    salesperson_scope: &str,
    customer_scope: &str,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, '{}', $3, $4, $5, false, NULL)
         RETURNING id",
    )
    .bind(format!("M3-fin-scope-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种范围权限组");
    let login_name = format!("m3_fin_scope_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_fin_scope_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3FS{suffix}{tag}"))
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
    (login_name, identity_id)
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m3_10_finance 必须设置 B2B_TEST_DATABASE_URL（fail-closed，不得静默跳过）"),
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M10 财务仓', false)
         RETURNING id",
    )
    .bind(format!("M10WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M10 财务二仓', false)
         RETURNING id",
    )
    .bind(format!("M10WH{tag}B"))
    .fetch_one(&pool)
    .await
    .expect("种二仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M10财务分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M10 财务测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M10PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M10SKU{tag}"))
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
    .expect("种库存");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_fin_customer_{tag}"))
            .bind(format!("137{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M10KH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M10 财务客户{tag}"))
    .bind(format!("137{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier = add_courier(&pool, tag, 0).await;
    let other_courier = add_courier(&pool, tag, 1).await;
    let customer_token = format!("m3-fin-{tag}-customer");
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

    let full = add_staff(
        &pool,
        tag,
        "full",
        vec![
            "print.execute".to_owned(),
            "order.edit".to_owned(),
            "order.view".to_owned(),
            "delivery.manage".to_owned(),
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
        ],
        true,
        Vec::new(),
        "all",
        None,
    )
    .await;
    let finance = add_staff(
        &pool,
        tag,
        "finance",
        vec![
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
        ],
        true,
        Vec::new(),
        "all",
        None,
    )
    .await;
    let collection_only = add_staff(
        &pool,
        tag,
        "coll",
        vec!["collection.confirm".to_owned()],
        true,
        Vec::new(),
        "all",
        None,
    )
    .await;
    let receipt_only = add_staff(
        &pool,
        tag,
        "recv",
        vec!["receipt.confirm".to_owned()],
        true,
        Vec::new(),
        "all",
        None,
    )
    .await;
    let no_finance = add_staff(
        &pool,
        tag,
        "none",
        vec!["order.view".to_owned()],
        true,
        Vec::new(),
        "all",
        None,
    )
    .await;
    let restricted = add_staff(
        &pool,
        tag,
        "restrict",
        vec![
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
        ],
        false,
        vec![other_warehouse_id],
        "all",
        None,
    )
    .await;
    let empty_scope = add_staff(
        &pool,
        tag,
        "empty",
        vec![
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
        ],
        false,
        Vec::new(),
        "all",
        None,
    )
    .await;
    let owner_only = add_staff(
        &pool,
        tag,
        "owner",
        vec![
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
        ],
        true,
        Vec::new(),
        "own",
        None,
    )
    .await;
    let recent_only = add_staff(
        &pool,
        tag,
        "recent",
        vec![
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
        ],
        true,
        Vec::new(),
        "all",
        Some(1),
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &full).await;
    let finance = staff_login(&router, &finance).await;
    let collection_only = staff_login(&router, &collection_only).await;
    let receipt_only = staff_login(&router, &receipt_only).await;
    let no_finance = staff_login(&router, &no_finance).await;
    let restricted = staff_login(&router, &restricted).await;
    let empty_scope = staff_login(&router, &empty_scope).await;
    let owner_only = staff_login(&router, &owner_only).await;
    let recent_only = staff_login(&router, &recent_only).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        sku_id,
        box_unit_id,
        courier,
        other_courier,
        customer_token,
        staff,
        finance,
        collection_only,
        receipt_only,
        no_finance,
        restricted,
        empty_scope,
        owner_only,
        recent_only,
    }
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!(
            "DELETE FROM stock_movements WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M10WH{tag}')"
        ),
        format!(
            "DELETE FROM stock_balances WHERE warehouse_id =
               (SELECT id FROM warehouses WHERE code = 'M10WH{tag}')"
        ),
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
            "DELETE FROM cash_collections WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM payments WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M10 财务客户{tag}')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM audit_logs WHERE actor_user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_fin\\_%{tag}%'"),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M10 财务客户{tag}'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-fin-group-%{tag}%'"),
        format!("DELETE FROM files WHERE storage_key LIKE 'm3-fin-{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M10SKU{tag}%')"
        ),
        format!("DELETE FROM skus WHERE code LIKE 'M10SKU{tag}%'"),
        format!("DELETE FROM products WHERE code = 'M10PT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M10财务分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code LIKE 'M10WH{tag}%'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// U82 / U98 / U118 / U123：代收交款累加、超额 422、同键不重复累加、三轴隔离与列表。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u82_u98_u118_u123_cash_collection_confirm_and_list() {
    let tag = format!("u82{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order("a", "completed", "cod", 48_000, 0).await;
    let signed_at = Utc::now();
    let task_no = format!("PS2026{tag}a");
    fx.seed_completed_task(
        order.order_id,
        &task_no,
        fx.courier.courier_id,
        signed_at,
        3_000,
        28_000,
        20_000,
    )
    .await;
    fx.seed_cash_collection(&task_no, 28_000).await;
    sqlx::query("UPDATE orders SET collected_cent = 28000, recovery_cent = 20000 WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单代收");

    let order_before = fx.order_row(&order.order_no).await;
    let task_before = fx.task_row(&task_no).await;
    let collection_id: i64 = sqlx::query_scalar(
        "SELECT c.id FROM cash_collections c JOIN delivery_tasks t ON t.id = c.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收 id");
    assert_eq!(fx.order_log_count(order.order_id).await, 0);
    assert_eq!(fx.payment_count(order.order_id).await, 0);

    // U98：300 元 > 待上交 280 元 → 422，details 含应收与已确认。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.collection_only,
        &format!("over-{tag}"),
        json!({"amount_cent": 30_000}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超额应 422：{body}"
    );
    assert_eq!(body["code"], "COLLECTION_EXCEEDS_RECEIVABLE");
    assert_eq!(body["details"][0]["field"], "amount_cent");
    let reason = body["details"][0]["reason"].as_str().unwrap_or_default();
    assert_eq!(
        reason, "应收 28000 分，已确认 0 分，本次 30000 分超过待上交 28000 分",
        "details 必须明确给出应收与已确认"
    );
    assert_eq!(
        fx.collection_row(&task_no).await,
        (28_000, 0, "pending".to_owned())
    );
    assert_eq!(
        fx.audit_count("collection.confirmed", "cash_collection", collection_id)
            .await,
        0,
        "超额 422 不得写审计"
    );

    // U118：同键重复登记 100 元 3 次，只累加一次、审计 1 条。
    let key_100 = format!("pay100-{tag}");
    for _ in 0..3 {
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/cash-collections/{task_no}/confirm"),
            &fx.collection_only,
            &key_100,
            json!({"amount_cent": 10_000}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "登记 100 元失败：{body}");
        assert_eq!(body["confirmed_cent"], 10_000);
        assert_eq!(body["status"], "partial");
    }
    assert_eq!(
        fx.collection_row(&task_no).await,
        (28_000, 10_000, "partial".to_owned())
    );

    // U82：再登记 180 元 → cleared 28000。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.collection_only,
        &format!("pay180-{tag}"),
        json!({"amount_cent": 18_000}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "登记 180 元失败：{body}");
    assert_eq!(body["confirmed_cent"], 28_000);
    assert_eq!(body["status"], "cleared");
    assert_eq!(
        fx.collection_row(&task_no).await,
        (28_000, 28_000, "cleared".to_owned())
    );
    assert_eq!(
        fx.audit_count("collection.confirmed", "cash_collection", collection_id)
            .await,
        2,
        "100 元 3 次同键只 1 条审计，加 180 元共 2 条"
    );

    // 已交清后再登记 → 422；同键不同参数 → 409 IDEMPOTENCY_KEY_REUSED。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.collection_only,
        &format!("pay-more-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已交清应 422：{body}"
    );
    assert_eq!(body["code"], "COLLECTION_EXCEEDS_RECEIVABLE");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.collection_only,
        &key_100,
        json!({"amount_cent": 20_000}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键不同参数应 409：{body}");
    assert_eq!(body["code"], "IDEMPOTENCY_KEY_REUSED");

    // U123：订单与任务字段完全不变、无状态流水、无支付单。
    assert_eq!(fx.order_row(&order.order_no).await, order_before);
    assert_eq!(fx.task_row(&task_no).await, task_before);
    assert_eq!(fx.order_log_count(order.order_id).await, 0);
    assert_eq!(fx.payment_count(order.order_id).await, 0);

    // 第二单（另一配送员，待上交 100 元）用于列表筛选与待上交合计。
    let order2 = fx.seed_order("b", "completed", "cod", 10_000, 0).await;
    let task_no2 = format!("PS2026{tag}b");
    fx.seed_completed_task(
        order2.order_id,
        &task_no2,
        fx.other_courier.courier_id,
        Utc::now(),
        1_000,
        10_000,
        0,
    )
    .await;
    fx.seed_cash_collection(&task_no2, 10_000).await;

    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}&page=1&page_size=20",
            fx.other_courier.courier_id
        ),
        &fx.finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "列表失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["outstanding_total_cent"], 10_000);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let first = &items[0];
    assert_eq!(first["task_no"], task_no2.as_str());
    assert_eq!(first["order_no"], order2.order_no.as_str());
    assert_eq!(first["courier_name"], fx.other_courier.name.as_str());
    assert_eq!(first["receivable_cent"], 10_000);
    assert_eq!(first["confirmed_cent"], 0);
    assert_eq!(first["outstanding_cent"], 10_000);
    assert_eq!(first["status"], "pending");

    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?status=pending&courier_id={}",
            fx.other_courier.courier_id
        ),
        &fx.collection_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "筛选列表失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["items"][0]["task_no"], task_no2.as_str());
    assert_eq!(body["outstanding_total_cent"], 10_000);

    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}",
            fx.courier.courier_id
        ),
        &fx.collection_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员筛选失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["items"][0]["task_no"], task_no.as_str());
    assert_eq!(body["outstanding_total_cent"], 0);

    let today = Utc::now().date_naive();
    let from = today
        .pred_opt()
        .expect("昨天")
        .format("%Y-%m-%d")
        .to_string();
    let to = today
        .succ_opt()
        .expect("明天")
        .format("%Y-%m-%d")
        .to_string();
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?from={from}&to={to}&courier_id={}",
            fx.other_courier.courier_id
        ),
        &fx.collection_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "日期筛选失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["items"][0]["task_no"], task_no2.as_str());

    // 凭证校验：不存在 422；有效凭证（created_by NULL）可登记。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no2}/confirm"),
        &fx.collection_only,
        &format!("voucher-bad-{tag}"),
        json!({"amount_cent": 10_000, "voucher_file_id": 999_999}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "无效凭证应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let file_id = fx.seed_file("voucher", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no2}/confirm"),
        &fx.collection_only,
        &format!("voucher-ok-{tag}"),
        json!({"amount_cent": 10_000, "voucher_file_id": file_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "带凭证登记失败：{body}");
    assert_eq!(body["status"], "cleared");

    // 未知任务 404；任务存在但无代收行（在线已付）→ 409 STATE_CONFLICT。
    let (status, body) = post(
        &fx.router,
        "/api/v1/cash-collections/PS202612199999/confirm",
        &fx.collection_only,
        &format!("unknown-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知任务应 404：{body}");
    let paid_order = fx
        .seed_order("c", "completed", "online", 48_000, 48_000)
        .await;
    let task_no3 = format!("PS2026{tag}c");
    fx.seed_completed_task(
        paid_order.order_id,
        &task_no3,
        fx.courier.courier_id,
        Utc::now(),
        3_000,
        0,
        0,
    )
    .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no3}/confirm"),
        &fx.collection_only,
        &format!("no-row-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "无代收行应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "completed");

    // U106：无 collection.confirm → 403（列表与确认）。
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/cash-collections",
        &fx.receipt_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 collection.confirm 列表应 403"
    );
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no2}/confirm"),
        &fx.receipt_only,
        &format!("no-perm-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 collection.confirm 确认应 403"
    );
    let (status, _) = get(&fx.router, "/api/v1/admin/cash-collections", &fx.no_finance).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限列表应 403");
}

/// U83 / U119 / U123：PJ2 回单应交行生成、逐页登记、聚合/明细与三轴隔离。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u83_u119_u123_paper_receipts_generate_receive_and_list() {
    let tag = format!("u83{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx.seed_order("p", "pending_print", "cod", 48_000, 0).await;
    let (note_no, version_id, job_id) = fx.seed_note(order.order_id, "p", 2, "pending").await;

    // PJ2：确认出纸生成 2 页 × 2 联 = 4 行；客户联不计应交。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{job_id}/confirm"),
        &fx.staff,
        &format!("print-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出纸失败：{body}");
    let rows = fx.receipt_rows(&note_no).await;
    assert_eq!(rows.len(), 4, "2 页 × 财务联/回单联 = 4 行");
    assert!(
        rows.iter()
            .all(|(_, _, _, status, v)| status.as_str() == "pending" && *v == Some(version_id))
    );
    let kinds = rows
        .iter()
        .map(|(_, kind, _, _, _)| kind.as_str())
        .collect::<Vec<_>>();
    assert_eq!(kinds, vec!["finance", "finance", "returned", "returned"]);
    assert_eq!(
        rows.iter()
            .map(|(_, _, page, _, _)| *page)
            .collect::<Vec<_>>(),
        vec![1, 2, 1, 2]
    );

    // U90：补打不增加应交页数（幂等 ON CONFLICT DO NOTHING）。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-notes/{note_no}/print-jobs"),
        &fx.staff,
        &format!("reprint-{tag}"),
        json!({"pages": 1, "is_reprint": true, "reprint_reason": "第 2 页卡纸"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "补打建任务失败：{body}");
    let reprint_job_id = body["job_id"].as_i64().expect("job_id");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{reprint_job_id}/confirm"),
        &fx.staff,
        &format!("reprint-confirm-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "补打确认失败：{body}");
    assert_eq!(fx.receipt_rows(&note_no).await.len(), 4, "补打不增加应交行");

    // 模拟 U79 已签收：挂已完成任务与待上交 280 元；订单转 completed。
    let task_no = format!("PS2026{tag}p");
    fx.seed_completed_task(
        order.order_id,
        &task_no,
        fx.courier.courier_id,
        Utc::now(),
        3_000,
        28_000,
        20_000,
    )
    .await;
    fx.seed_cash_collection(&task_no, 28_000).await;
    sqlx::query(
        "UPDATE orders SET status = 'completed', collected_cent = 28000, recovery_cent = 20000
          WHERE id = $1",
    )
    .bind(order.order_id)
    .execute(&fx.pool)
    .await
    .expect("置订单完成");
    let order_before = fx.order_row(&order.order_no).await;
    let task_before = fx.task_row(&task_no).await;
    // 确认出纸推进订单会写一条 pending_print → pending_outbound 流水；之后回单/交款不得再新增。
    let log_count_before = fx.order_log_count(order.order_id).await;
    assert!(log_count_before >= 1);

    // 聚合列表：按送货单一行，缺联 4 页。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?status=pending&note_no={note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    let summary = &body["items"][0];
    assert_eq!(summary["note_no"], note_no.as_str());
    assert_eq!(summary["order_no"], order.order_no.as_str());
    assert_eq!(summary["courier_name"], fx.courier.name.as_str());
    assert_eq!(summary["expected_pages"], 2);
    assert_eq!(summary["finance_received_pages"], 0);
    assert_eq!(summary["returned_received_pages"], 0);
    // 待交回（pending）行不计入缺联清单，聚合与明细同口径（评审 LEO 定稿）。
    assert!(summary["missing"].as_array().expect("missing").is_empty());
    assert_eq!(summary["receivable_cent"], 28_000);
    assert_eq!(summary["confirmed_cent"], 0);
    assert_eq!(summary["diff_cent"], 28_000);
    assert_eq!(summary["status"], "pending");

    // P1-1：receipt_ids 只含 active 版本待收（pending）行。4 行全 pending → 4 个 id。
    let pending_ids: Vec<i64> = rows.iter().map(|(id, _, _, _, _)| *id).collect();
    let mut summary_ids: Vec<i64> = summary["receipt_ids"]
        .as_array()
        .expect("receipt_ids 为数组")
        .iter()
        .map(|v| v.as_i64().expect("receipt_id 为整数"))
        .collect();
    summary_ids.sort();
    let mut expect_ids = pending_ids.clone();
    expect_ids.sort();
    assert_eq!(
        summary_ids, expect_ids,
        "全 pending 时 receipt_ids 应等于全部 4 行 id"
    );

    // 明细：summary + 4 页，版本归属正确。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回单明细失败：{body}");
    let pages = body["pages"].as_array().expect("pages");
    assert_eq!(pages.len(), 4);
    assert!(
        pages
            .iter()
            .all(|page| page["note_version_id"].as_i64() == Some(version_id)
                && page["status"] == "pending"
                && page["received_at"].is_null())
    );
    let receipt_id = |copy_kind: &str, page_no: i64| -> i64 {
        rows.iter()
            .find(|(_, kind, page, _, _)| kind.as_str() == copy_kind && i64::from(*page) == page_no)
            .map(|(id, _, _, _, _)| *id)
            .expect("回单行存在")
    };
    let finance_1 = receipt_id("finance", 1);
    let finance_2 = receipt_id("finance", 2);
    let returned_1 = receipt_id("returned", 1);
    let returned_2 = receipt_id("returned", 2);

    // 登记财务联第 1 页 → partial（其余页仍 pending，不计入 missing）。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{finance_1}/receive"),
        &fx.receipt_only,
        &format!("recv-f1-{tag}"),
        json!({"archived_location": "A-01", "remark": "齐全"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "登记回单失败：{body}");
    assert_eq!(body["finance_received_pages"], 1);
    assert_eq!(body["returned_received_pages"], 0);
    assert!(body["missing"].as_array().expect("missing").is_empty());
    assert_eq!(body["status"], "partial");
    let received_at = fx.receipt_received_at(finance_1).await;
    assert!(received_at.is_some());

    // P1-1：部分交回后 receipt_ids 剔除已收到的 finance_1（不重复计入）。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?note_no={note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "部分交回后列表失败：{body}");
    let mut partial_ids: Vec<i64> = body["items"][0]["receipt_ids"]
        .as_array()
        .expect("receipt_ids 为数组")
        .iter()
        .map(|v| v.as_i64().expect("receipt_id 为整数"))
        .collect();
    partial_ids.sort();
    let mut expect_partial = vec![finance_2, returned_1, returned_2];
    expect_partial.sort();
    assert_eq!(
        partial_ids, expect_partial,
        "部分交回后 receipt_ids 应剔除 finance_1，只剩 3 个待收 id"
    );

    // U119：同一 receipt_id 重复登记（不同键）→ 200 首次结果、received_at 不被覆盖。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{finance_1}/receive"),
        &fx.receipt_only,
        &format!("recv-f1-again-{tag}"),
        json!({"archived_location": "B-02", "remark": "重复"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复登记应 200：{body}");
    assert_eq!(body["finance_received_pages"], 1);
    assert_eq!(body["status"], "partial");
    assert_eq!(fx.receipt_received_at(finance_1).await, received_at);
    // 同键重放同样 200。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{finance_1}/receive"),
        &fx.receipt_only,
        &format!("recv-f1-{tag}"),
        json!({"archived_location": "A-01", "remark": "齐全"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{body}");
    assert_eq!(body["finance_received_pages"], 1);
    // 评审 P2 #6：同键改 body（archived_location/remark）必须 409，不得静默重放。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{finance_1}/receive"),
        &fx.receipt_only,
        &format!("recv-f1-{tag}"),
        json!({"archived_location": "C-03", "remark": "改了内容"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键改 body 应 409：{body}");
    assert_eq!(body["code"], "IDEMPOTENCY_KEY_REUSED");

    // 登记回单联第 1 页 → partial；再登记两联第 2 页 → received。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{returned_1}/receive"),
        &fx.receipt_only,
        &format!("recv-r1-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "登记回单联失败：{body}");
    assert_eq!(body["finance_received_pages"], 1);
    assert_eq!(body["returned_received_pages"], 1);
    assert!(body["missing"].as_array().expect("missing").is_empty());
    assert_eq!(body["status"], "partial");
    for (receipt, copy_kind) in [(finance_2, "finance"), (returned_2, "returned")] {
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/paper-receipts/{receipt}/receive"),
            &fx.receipt_only,
            &format!("recv-{copy_kind}2-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "登记第 2 页失败：{body}");
    }
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "收齐后明细失败：{body}");
    assert_eq!(body["summary"]["finance_received_pages"], 2);
    assert_eq!(body["summary"]["returned_received_pages"], 2);
    assert!(
        body["summary"]["missing"]
            .as_array()
            .expect("missing")
            .is_empty()
    );
    assert_eq!(body["summary"]["status"], "received");
    assert!(
        body["pages"]
            .as_array()
            .expect("pages")
            .iter()
            .all(|page| page["status"] == "received" && !page["received_at"].is_null())
    );
    // P1-1：全部收齐后 receipt_ids 为空（无待收行可核销）。
    assert!(
        body["summary"]["receipt_ids"]
            .as_array()
            .expect("receipt_ids 为数组")
            .is_empty(),
        "全部收齐后 receipt_ids 应为空"
    );
    assert_eq!(
        fx.audit_count("receipt.received", "paper_receipt", finance_1)
            .await,
        1,
        "重复登记不重复写审计"
    );

    // 筛选与兼容数组接口。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/paper-receipts?status=received&courier_id={}&note_no={note_no}",
            fx.courier.courier_id
        ),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "收齐筛选失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["items"][0]["status"], "received");
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?status=pending&note_no={note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["meta"]["total"], 0);
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/paper-receipts?receipt_status=received&courier_id={}",
            fx.courier.courier_id
        ),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "兼容列表失败：{body}");
    assert_eq!(body.as_array().expect("array").len(), 1);

    // U123：回单登记与交款确认均不改订单/任务/状态流水。
    assert_eq!(fx.order_row(&order.order_no).await, order_before);
    assert_eq!(fx.task_row(&task_no).await, task_before);
    assert_eq!(fx.order_log_count(order.order_id).await, log_count_before);
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.collection_only,
        &format!("pay-{tag}"),
        json!({"amount_cent": 28_000}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "交款确认失败：{body}");
    assert_eq!(body["status"], "cleared");
    assert_eq!(fx.order_row(&order.order_no).await, order_before);
    assert_eq!(fx.task_row(&task_no).await, task_before);
    assert_eq!(fx.order_log_count(order.order_id).await, log_count_before);
    assert_eq!(fx.payment_count(order.order_id).await, 0);

    // 收齐后交款 280 元：聚合差异归零。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["summary"]["confirmed_cent"], 28_000);
    assert_eq!(body["summary"]["diff_cent"], 0);

    // U106：无 receipt.confirm → 403（列表/明细/登记）；无 collection.confirm → 403。
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/paper-receipts",
        &fx.collection_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 receipt.confirm 列表应 403"
    );
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.collection_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 receipt.confirm 明细应 403"
    );
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{finance_1}/receive"),
        &fx.collection_only,
        &format!("no-perm-recv-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 receipt.confirm 登记应 403"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/paper-receipts",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户访问回单列表应 403");

    // 未知回单 404；已作废（missing）回单 409。
    let (status, body) = post(
        &fx.router,
        "/api/v1/paper-receipts/999999999/receive",
        &fx.receipt_only,
        &format!("unknown-receipt-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知回单应 404：{body}");
    sqlx::query("UPDATE paper_receipts SET status = 'missing' WHERE id = $1")
        .bind(returned_2)
        .execute(&fx.pool)
        .await
        .expect("置 missing");
    // 缺联清单与明细同口径：行 missing → 聚合 missing[] 指向该页，不再出现「聚合缺联、明细待收」。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{note_no}"),
        &fx.receipt_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "missing 后明细失败：{body}");
    assert_eq!(body["summary"]["status"], "partial");
    assert_eq!(
        body["summary"]["missing"]
            .as_array()
            .expect("missing")
            .len(),
        1
    );
    assert_eq!(body["summary"]["missing"][0]["copy_kind"], "returned");
    assert_eq!(body["summary"]["missing"][0]["page_no"], 2);
    assert_eq!(
        body["pages"]
            .as_array()
            .expect("pages")
            .iter()
            .find(|page| page["receipt_id"] == returned_2)
            .expect("missing 页存在")["status"],
        "missing"
    );
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{returned_2}/receive"),
        &fx.receipt_only,
        &format!("recv-missing-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "missing 回单应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "missing");
}

/// 评审 LEO #1 + P2 #4 + P1 #3：财务四维数据范围（仓库/客户归属/月份）与店铺时区业务日筛选。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn finance_data_scope_and_business_day() {
    let tag = format!("scope{}", run_suffix());
    let fx = fixture(&tag).await;

    // 主单：本仓、当前时间、配送员 A；通过打印确认生成回单行。
    let main = fx.seed_order("m", "pending_print", "cod", 48_000, 0).await;
    let (main_note, _main_version, main_job) = fx.seed_note(main.order_id, "m", 1, "pending").await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{main_job}/confirm"),
        &fx.staff,
        &format!("print-main-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出纸失败：{body}");
    let main_task = format!("PS2026{tag}m");
    fx.seed_completed_task(
        main.order_id,
        &main_task,
        fx.courier.courier_id,
        Utc::now(),
        3_000,
        28_000,
        20_000,
    )
    .await;
    fx.seed_cash_collection(&main_task, 28_000).await;
    sqlx::query(
        "UPDATE orders SET status = 'completed', collected_cent = 28000, recovery_cent = 20000
          WHERE id = $1",
    )
    .bind(main.order_id)
    .execute(&fx.pool)
    .await
    .expect("置主单完成");
    let main_receipt: i64 = sqlx::query_scalar(
        "SELECT r.id FROM paper_receipts r JOIN delivery_notes n ON n.id = r.note_id
          WHERE n.note_no = $1 ORDER BY r.id LIMIT 1",
    )
    .bind(&main_note)
    .fetch_one(&fx.pool)
    .await
    .expect("读主单回单 id");

    // 旧单：60 天前签收/下单，配送员 B；用于月份范围过滤。
    let old = fx.seed_order("o", "pending_print", "cod", 10_000, 0).await;
    let (old_note, _old_version, old_job) = fx.seed_note(old.order_id, "o", 1, "pending").await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{old_job}/confirm"),
        &fx.staff,
        &format!("print-old-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认旧单出纸失败：{body}");
    let old_at = Utc::now() - chrono::Duration::days(60);
    let old_task = format!("PS2026{tag}o");
    fx.seed_completed_task(
        old.order_id,
        &old_task,
        fx.other_courier.courier_id,
        old_at,
        1_000,
        10_000,
        0,
    )
    .await;
    fx.seed_cash_collection(&old_task, 10_000).await;
    sqlx::query("UPDATE orders SET status = 'completed', placed_at = $2 WHERE id = $1")
        .bind(old.order_id)
        .bind(old_at)
        .execute(&fx.pool)
        .await
        .expect("置旧单时间");

    // 边界单：UTC 2026-01-15 16:30 = 上海业务日 2026-01-16 00:30。
    let boundary = fx.seed_order("b", "completed", "cod", 10_000, 0).await;
    let boundary_at = DateTime::parse_from_rfc3339("2026-01-15T16:30:00Z")
        .expect("合法时间")
        .with_timezone(&Utc);
    let boundary_task = format!("PS2026{tag}b");
    fx.seed_completed_task(
        boundary.order_id,
        &boundary_task,
        fx.courier.courier_id,
        boundary_at,
        1_000,
        10_000,
        0,
    )
    .await;
    fx.seed_cash_collection(&boundary_task, 10_000).await;
    sqlx::query("UPDATE orders SET placed_at = $2 WHERE id = $1")
        .bind(boundary.order_id)
        .bind(boundary_at)
        .execute(&fx.pool)
        .await
        .expect("置边界单时间");

    // 受限账号（仅可见另一仓库）：列表空页、单条 403。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}",
            fx.courier.courier_id
        ),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    assert_eq!(body["outstanding_total_cent"], 0);
    assert!(body["items"].as_array().expect("items").is_empty());
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?note_no={main_note}"),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限回单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/paper-receipts?courier_id={}",
            fx.courier.courier_id
        ),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限兼容列表失败：{body}");
    assert!(body.as_array().expect("array").is_empty());
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{main_task}/confirm"),
        &fx.restricted,
        &format!("restrict-confirm-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓确认应 403");
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{main_note}"),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓回单明细应 403");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/paper-receipts/{main_receipt}/receive"),
        &fx.restricted,
        &format!("restrict-recv-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓回单登记应 403");

    // 空仓库集合：fail-closed 返回空页 / 空数组，单条 403。
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/cash-collections",
        &fx.empty_scope,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "空范围列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    assert_eq!(body["outstanding_total_cent"], 0);
    assert!(body["items"].as_array().expect("items").is_empty());
    let (status, body) = get(&fx.router, "/api/v1/admin/paper-receipts", &fx.empty_scope).await;
    assert_eq!(status, StatusCode::OK, "空范围回单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    let (status, body) = get(&fx.router, "/api/v1/paper-receipts", &fx.empty_scope).await;
    assert_eq!(status, StatusCode::OK, "空范围兼容列表失败：{body}");
    assert!(body.as_array().expect("array").is_empty());
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{main_task}/confirm"),
        &fx.empty_scope,
        &format!("empty-confirm-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "空范围确认应 403");
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{main_note}"),
        &fx.empty_scope,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "空范围回单明细应 403");

    // 客户归属 own（客户未归属该业务员）：列表不可见、单条 403。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}",
            fx.courier.courier_id
        ),
        &fx.owner_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "own 列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?note_no={main_note}"),
        &fx.owner_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "own 回单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{main_task}/confirm"),
        &fx.owner_only,
        &format!("owner-confirm-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非本人归属确认应 403");
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{main_note}"),
        &fx.owner_only,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非本人归属回单明细应 403");

    // 近 1 月：旧单不可见 / 403；当月主单可确认。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}",
            fx.other_courier.courier_id
        ),
        &fx.recent_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "月份范围列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?note_no={old_note}"),
        &fx.recent_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "月份范围回单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 0);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/paper-receipts/{old_note}"),
        &fx.recent_only,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "超月份回单明细应 403");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{old_task}/confirm"),
        &fx.recent_only,
        &format!("recent-old-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "超月份确认应 403");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{main_task}/confirm"),
        &fx.recent_only,
        &format!("recent-main-{tag}"),
        json!({"amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "当月确认应 200：{body}");

    // 全范围财务可见旧单与主单（证明上面是范围过滤而非无数据）。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}",
            fx.other_courier.courier_id
        ),
        &fx.finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全范围旧单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/paper-receipts?note_no={old_note}"),
        &fx.finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全范围旧单回单失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}",
            fx.courier.courier_id
        ),
        &fx.finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全范围主单列表失败：{body}");
    assert_eq!(body["meta"]["total"], 2, "主单 + 边界单");

    // 店铺时区业务日：UTC 01-15 16:30 归上海 01-16，不归 01-15。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}&from=2026-01-16&to=2026-01-16",
            fx.courier.courier_id
        ),
        &fx.collection_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务日筛选失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert_eq!(body["items"][0]["task_no"], boundary_task.as_str());
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/cash-collections?courier_id={}&from=2026-01-15&to=2026-01-15",
            fx.courier.courier_id
        ),
        &fx.collection_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务日前一日筛选失败：{body}");
    assert_eq!(body["meta"]["total"], 0);

    // 非法筛选 422（契约三个列表端点均声明 422）。
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/cash-collections?status=bogus",
        &fx.collection_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法状态应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/cash-collections?from=bad-date",
        &fx.collection_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法日期应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "from");
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/cash-collections?from=2026-12-18&to=2026-12-17",
        &fx.collection_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "倒序日期应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "to");
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/paper-receipts?status=bogus",
        &fx.receipt_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法回单状态应 422"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/paper-receipts?receipt_status=bogus",
        &fx.receipt_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法兼容状态应 422"
    );
}

/// 第五轮安全返工：回单两端点（单据详情 / 回单登记）的 `self`、`assigned`、`all`
/// 三种 `salesperson_scope` 在归属 + 快照匹配时正向通过；跨归属/快照不符 403；
/// 空仓库范围 fail-closed 403。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn finance_scope_self_assigned_all_paper_receipts() {
    let tag = format!("m310fs{}", run_suffix());
    let fx = fixture(&tag).await;
    let (empty_login, _) = add_staff_scoped(
        &fx.pool,
        &tag,
        "empty",
        vec!["receipt.confirm".to_owned()],
        false,
        "all",
        "all",
    )
    .await;
    let empty_token = staff_login(&fx.router, &empty_login).await;
    let (other_login, other_identity) = add_staff_scoped(
        &fx.pool,
        &tag,
        "other",
        vec!["receipt.confirm".to_owned()],
        true,
        "self",
        "all",
    )
    .await;
    let other_token = staff_login(&fx.router, &other_login).await;

    for (index, scope) in ["self", "assigned", "all"].iter().enumerate() {
        let (login, identity_id) = add_staff_scoped(
            &fx.pool,
            &tag,
            &format!("{scope}{index}"),
            vec!["receipt.confirm".to_owned()],
            true,
            scope,
            "all",
        )
        .await;
        let token = staff_login(&fx.router, &login).await;
        sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
            .bind(identity_id)
            .bind(fx.customer_id)
            .execute(&fx.pool)
            .await
            .expect("客户归属范围员工");
        let order = fx
            .seed_order(&format!("fs{scope}"), "pending_print", "cod", 48_000, 0)
            .await;
        sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
            .bind(identity_id)
            .bind(order.order_id)
            .execute(&fx.pool)
            .await
            .expect("订单快照归属范围员工");
        let (note_no, _vid, job_id) = fx
            .seed_note(order.order_id, &format!("fs{scope}"), 1, "pending")
            .await;
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/print-jobs/{job_id}/confirm"),
            &fx.staff,
            &format!("print-fs-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "确认出纸失败：{body}");
        let rows = fx.receipt_rows(&note_no).await;
        let receipt_id = rows.first().expect("回单行").0;

        // 正向：单据详情 200 + 回单登记 200。
        let (status, detail) = get(
            &fx.router,
            &format!("/api/v1/paper-receipts/{note_no}"),
            &token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{scope} 回单详情失败：{detail}");
        assert_eq!(detail["summary"]["note_no"], note_no.as_str());
        let (status, received) = post(
            &fx.router,
            &format!("/api/v1/paper-receipts/{receipt_id}/receive"),
            &token,
            &format!("recv-fs-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{scope} 回单登记失败：{received}");

        // 空仓库范围 fail-closed 403。
        let (status, _) = get(
            &fx.router,
            &format!("/api/v1/paper-receipts/{note_no}"),
            &empty_token,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围回单详情应 403");
        let (status, _) = post(
            &fx.router,
            &format!("/api/v1/paper-receipts/{receipt_id}/receive"),
            &empty_token,
            &format!("recv-empty-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围回单登记应 403");

        // 跨归属 403（他人 self 范围）。
        let (status, _) = get(
            &fx.router,
            &format!("/api/v1/paper-receipts/{note_no}"),
            &other_token,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属详情应 403");
        let (status, _) = post(
            &fx.router,
            &format!("/api/v1/paper-receipts/{receipt_id}/receive"),
            &other_token,
            &format!("recv-cross-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属登记应 403");

        // 快照不符：self/assigned 403；all 仍可见。
        sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
            .bind(other_identity)
            .bind(order.order_id)
            .execute(&fx.pool)
            .await
            .expect("订单快照改为他人");
        let expected = if *scope == "all" {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        let (status, body) = get(
            &fx.router,
            &format!("/api/v1/paper-receipts/{note_no}"),
            &token,
        )
        .await;
        assert_eq!(status, expected, "{scope} 快照不符详情状态不符：{body}");
        if *scope != "all" {
            let (status, _) = post(
                &fx.router,
                &format!("/api/v1/paper-receipts/{receipt_id}/receive"),
                &token,
                &format!("recv-snap-{scope}-{tag}"),
                json!({}),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 快照不符登记应 403");
        }
    }
}
