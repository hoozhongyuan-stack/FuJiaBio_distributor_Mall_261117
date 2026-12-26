//! B3/S17 导出类型扩集（真实数据库，迁移 0029）。
//!
//! 覆盖：9 类导出任务创建 → worker 轮询 → 私有 CSV 下载；来源端点字段/顺序原样映射；
//! `order_selected` 的 `filters.ids[]` 上限 200（超限 422 `field=ids`）；建任务域权限
//! （`export.execute` + `report.view` / `order.view` / `finance.reconcile`）；非创建人 403；
//! 成本列按建任务时固化的 `cost_visible`（`can_view_cost && cost.view`）裁剪且审计不落成本明文。
//!
//! 运行方式（CI sqlx integration 套件注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test b3_export_job_types -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` / `FILE_STORAGE_DIR` 时显式失败（不得静默跳过）。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::hash_password;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "B3-0029-pass";

struct Fixture {
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    order_id: i64,
    order_no: String,
    customer_id: i64,
    supplier_id: i64,
    supplier_code: String,
    supplier_name: String,
    transfer_no: String,
    recovery_product_name: String,
    exporter: String,
    exporter_user_id: i64,
    exporter_nocost: String,
    exporter_no_domain: String,
    no_export: String,
    other: String,
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

fn short_tag(tag: &str) -> &str {
    &tag[tag.len().saturating_sub(8)..]
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn send_raw(
    router: &Router,
    request: Request<Body>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes()
        .to_vec();
    (status, content_type, bytes)
}

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("构造请求"),
        None => builder.body(Body::empty()).expect("构造请求"),
    };
    send(router, request).await
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, Some(token), None, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, Some(token), key, body).await
}

async fn download(
    router: &Router,
    file_id: i64,
    token: Option<&str>,
) -> (StatusCode, Option<String>, Vec<u8>) {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"));
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    send_raw(router, builder.body(Body::empty()).expect("构造下载请求")).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    can_view_cost: bool,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, $3, NULL) RETURNING id",
    )
    .bind(format!("B3-0029-group-{suffix}-{tag}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("b3_0029_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b3_0029_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B3T{}{suffix}", short_tag(tag)))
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
    (login_name, user_id)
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
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            '"' if current.is_empty() => in_quotes = true,
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

static EXPORT_PROCESS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn process_exports(fx: &Fixture, job_nos: &[String]) {
    // 同一测试进程内两个导出用例共享数据库与 worker，串行驱动避免互相认领后在途竞态。
    let _guard = EXPORT_PROCESS_LOCK.lock().await;
    let workflow = fx.state.report_workflow();
    for _ in 0..40 {
        let mut all_done = true;
        for job_no in job_nos {
            let status: String =
                sqlx::query_scalar("SELECT status FROM export_jobs WHERE job_no = $1")
                    .bind(job_no)
                    .fetch_one(&fx.pool)
                    .await
                    .expect("查询导出任务状态");
            if status == "pending" || status == "running" {
                all_done = false;
            }
        }
        if all_done {
            return;
        }
        workflow
            .run_pending_export_jobs_once(20)
            .await
            .expect("导出 worker 批次");
    }
    panic!("导出任务未在预期轮次内处理完成：{job_nos:?}");
}

async fn create_job(
    fx: &Fixture,
    token: &str,
    export_type: &str,
    filters: Value,
    key_suffix: &str,
    tag: &str,
) -> String {
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        token,
        Some(&format!("{key_suffix}-{tag}")),
        Some(json!({"export_type": export_type, "filters": filters})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建 {export_type} 任务失败：{body}"
    );
    body["job_no"].as_str().expect("job_no").to_owned()
}

async fn run_and_download(fx: &Fixture, job_no: &str, token: &str) -> String {
    process_exports(fx, &[job_no.to_owned()]).await;
    let (status, done) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}"),
        token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{done}");
    assert_eq!(done["status"], "succeeded", "任务未成功：{done}");
    let file_id = done["file_id"].as_i64().expect("file_id");
    let (status, content_type, bytes) = download(&fx.router, file_id, Some(token)).await;
    assert_eq!(status, StatusCode::OK, "下载导出文件失败");
    assert!(
        content_type
            .as_deref()
            .unwrap_or_default()
            .contains("text/csv"),
        "Content-Type 应为 text/csv：{content_type:?}"
    );
    String::from_utf8(bytes).expect("CSV 应为 UTF-8")
}

fn csv_data_line(csv: &str, header: &str) -> Vec<String> {
    let mut lines = csv.lines();
    assert_eq!(lines.next(), Some(header), "CSV 表头不符：{csv}");
    parse_csv_line(lines.next().expect("应有数据行"))
}

fn column_index(header: &str, column: &str) -> usize {
    header
        .split(',')
        .position(|item| item == column)
        .unwrap_or_else(|| panic!("表头缺少列 {column}：{header}"))
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("b3_export_job_types 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let storage = match std::env::var("FILE_STORAGE_DIR") {
        Ok(dir) if !dir.trim().is_empty() => dir,
        _ => panic!("b3_export_job_types 必须设置 FILE_STORAGE_DIR（不得静默跳过）"),
    };
    std::fs::create_dir_all(&storage).expect("创建文件存储目录");
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let tiny = short_tag(tag).to_owned();
    let nanos: i64 = run_suffix().parse::<i64>().unwrap_or(0);

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, $2, false) RETURNING id",
    )
    .bind(format!("B29W{tiny}"))
    .bind(format!("B3-0029 仓 {tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let warehouse2_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, $2, false) RETURNING id",
    )
    .bind(format!("B29V{tiny}"))
    .bind(format!("B3-0029 目标仓 {tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种目标仓");

    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("B3-0029等级{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种等级");
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("b3_0029_customer_{tiny}"))
            .bind(format!("13929{}", &nanos.to_string()))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("B29KH{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '联系人', $4, 'approved', true, true, now())
         RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(level_id)
    .bind(format!("B3-0029客户{tiny}"))
    .bind(format!("13929{}", &nanos.to_string()))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("b3_0029_courier_{tiny}"))
            .bind(format!("13928{}", &nanos.to_string()))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("B29PS{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(format!("B3-0029配送员{tiny}"))
    .bind(format!("13928{}", &nanos.to_string()))
    .fetch_one(&pool)
    .await
    .expect("种配送员");

    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("B3-0029分类{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, $2, $3, 'on') RETURNING id",
    )
    .bind(format!("B29P{tiny}"))
    .bind(format!("B3-0029商品{tiny}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("B29S{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 1200) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种销售单位");

    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 1200, 0, 1200, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种报价");
    let order_no = format!("XS{}{tiny}", chrono::Utc::now().format("%Y%m%d%H%M%S"));
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, discount_cent, payable_cent,
            paid_cent, collected_cent, refunded_cent, receiver, receiver_phone,
            receiver_address, placed_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', 'completed',
                 1200, 0, 1200, 1200, 0, 0, '收货人', '13800000000', 'B3-0029 地址', now())
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种订单");
    sqlx::query(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, discount_share_cent, net_amount_cent)
         VALUES ($1, $2, $3, $4, '500ml×12', '箱', 12, 2, 24, 600, 'base',
                 1200, 0, 1200)",
    )
    .bind(order_id)
    .bind(sku_id)
    .bind(sku_unit_id)
    .bind(format!("B3-0029商品{tiny}"))
    .execute(&pool)
    .await
    .expect("种订单行");

    let task_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks
           (task_no, order_id, warehouse_id, status, courier_id, signed_at,
            delivery_fee_cent, collected_cent)
         VALUES ($1, $2, $3, 'completed', $4, now(), 100, 0)
         RETURNING id",
    )
    .bind(format!(
        "PS{}{tiny}",
        chrono::Utc::now().format("%Y%m%d%H%M%S")
    ))
    .bind(order_id)
    .bind(warehouse_id)
    .bind(courier_id)
    .fetch_one(&pool)
    .await
    .expect("种配送任务");
    let sign_id: i64 = sqlx::query_scalar(
        "INSERT INTO sign_records (task_id, signer_name, courier_id, signed_at)
         VALUES ($1, '签收人', $2, now()) RETURNING id",
    )
    .bind(task_id)
    .bind(courier_id)
    .fetch_one(&pool)
    .await
    .expect("种签收记录");
    let recovery_product_name = format!("B3-0029回收品{tiny}");
    let recovery_product_id: i64 = sqlx::query_scalar(
        "INSERT INTO recovery_products (name, unit_name, unit_price_cent)
         VALUES ($1, '个', 50) RETURNING id",
    )
    .bind(&recovery_product_name)
    .fetch_one(&pool)
    .await
    .expect("种回收商品");
    sqlx::query(
        "INSERT INTO recovery_items
           (sign_id, recovery_product_id, product_name, unit_price_cent, qty, amount_cent)
         VALUES ($1, $2, $3, 50, 2, 100)",
    )
    .bind(sign_id)
    .bind(recovery_product_id)
    .bind(&recovery_product_name)
    .execute(&pool)
    .await
    .expect("种回收明细");

    sqlx::query(
        "INSERT INTO cash_ledger_entries
           (subject_type, customer_id, order_id, warehouse_id, business_date, occurred_at,
            kind, direction, amount_cent, source_type, source_no, note)
         VALUES ('customer', $1, $2, $3, CURRENT_DATE, now(),
                 'payment', 'in', 10000, 'payment', $4, 'B3-0029 收款')",
    )
    .bind(customer_id)
    .bind(order_id)
    .bind(warehouse_id)
    .bind(format!("ZF{tiny}"))
    .execute(&pool)
    .await
    .expect("种资金台账");

    let supplier_code = format!("B29SUP{tiny}");
    let supplier_name = format!("B3-0029供应商{tiny}");
    let supplier_id: i64 =
        sqlx::query_scalar("INSERT INTO suppliers (code, name) VALUES ($1, $2) RETURNING id")
            .bind(&supplier_code)
            .bind(&supplier_name)
            .fetch_one(&pool)
            .await
            .expect("种供应商");

    let transfer_no = format!("DB{}{tiny}", chrono::Utc::now().format("%Y%m%d%H%M%S"));
    let transfer_id: i64 = sqlx::query_scalar(
        "INSERT INTO transfers
           (transfer_no, from_warehouse_id, to_warehouse_id, business_date, status,
            out_confirmed_at, variance_closed_at)
         VALUES ($1, $2, $3, CURRENT_DATE, 'closed', now(), now()) RETURNING id",
    )
    .bind(&transfer_no)
    .bind(warehouse_id)
    .bind(warehouse2_id)
    .fetch_one(&pool)
    .await
    .expect("种调拨单");
    let transfer_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO transfer_items
           (transfer_id, line_no, sku_id, qty, unit_cost, amount, qty_received, qty_variance)
         VALUES ($1, 1, $2, 5, 10, 50, 4, 1) RETURNING id",
    )
    .bind(transfer_id)
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种调拨明细");
    sqlx::query(
        "INSERT INTO transfer_variances
           (transfer_id, transfer_item_id, kind, qty, amount, reason, created_by, created_at)
         VALUES ($1, $2, 'loss', 1, 12.34, 'B3-0029 差异', $3, now())",
    )
    .bind(transfer_id)
    .bind(transfer_item_id)
    .bind(customer_user_id)
    .execute(&pool)
    .await
    .expect("种调拨差异");

    // 权限组：完整域权限 + 成本双条件；无成本；只有 export.execute；无 export.execute；同权他人。
    let (exporter_login, exporter_user_id) = add_staff(
        &pool,
        tag,
        "ex",
        vec![
            "export.execute".to_owned(),
            "report.view".to_owned(),
            "order.view".to_owned(),
            "finance.reconcile".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
    )
    .await;
    let (exporter_nocost_login, _) = add_staff(
        &pool,
        tag,
        "nc",
        vec![
            "export.execute".to_owned(),
            "report.view".to_owned(),
            "order.view".to_owned(),
            "finance.reconcile".to_owned(),
        ],
        false,
    )
    .await;
    let (exporter_no_domain_login, _) =
        add_staff(&pool, tag, "nd", vec!["export.execute".to_owned()], false).await;
    let (no_export_login, _) = add_staff(
        &pool,
        tag,
        "ne",
        vec![
            "report.view".to_owned(),
            "order.view".to_owned(),
            "finance.reconcile".to_owned(),
        ],
        false,
    )
    .await;
    let (other_login, _) = add_staff(
        &pool,
        tag,
        "ot",
        vec![
            "export.execute".to_owned(),
            "report.view".to_owned(),
            "order.view".to_owned(),
            "finance.reconcile".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());
    let exporter = staff_login(&router, &exporter_login).await;
    let exporter_nocost = staff_login(&router, &exporter_nocost_login).await;
    let exporter_no_domain = staff_login(&router, &exporter_no_domain_login).await;
    let no_export = staff_login(&router, &no_export_login).await;
    let other = staff_login(&router, &other_login).await;

    Fixture {
        pool,
        router,
        state,
        order_id,
        order_no,
        customer_id,
        supplier_id,
        supplier_code,
        supplier_name,
        transfer_no,
        recovery_product_name,
        exporter,
        exporter_user_id,
        exporter_nocost,
        exporter_no_domain,
        no_export,
        other,
    }
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn b3_0029_export_types_create_poll_download_and_permissions() {
    let tag = format!("b30029{}", run_suffix());
    let fx = fixture(&tag).await;

    // 1) 域权限：建任务需 export.execute + 来源端点域权限（worker 不重判）。
    for (label, token, export_type, filters) in [
        (
            "无 export.execute（daily_orders）",
            &fx.no_export,
            "daily_orders",
            json!({"date_from": "2026-01-01", "date_to": "2026-01-01"}),
        ),
        (
            "缺 report.view",
            &fx.exporter_no_domain,
            "daily_orders",
            json!({"date_from": "2026-01-01", "date_to": "2026-01-01"}),
        ),
        ("缺 order.view", &fx.exporter_no_domain, "order", json!({})),
        (
            "缺 finance.reconcile（客户对账）",
            &fx.exporter_no_domain,
            "reconciliation_customers",
            json!({}),
        ),
        (
            "缺 finance.reconcile（销售收款）",
            &fx.exporter_no_domain,
            "sales_receipts",
            json!({}),
        ),
    ] {
        let (status, body) = post(
            &fx.router,
            "/api/v1/admin/export-jobs",
            token,
            Some(&format!("deny-{tag}")),
            Some(json!({"export_type": export_type, "filters": filters})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label} 应 403：{body}");
    }

    // 2) order_selected 的 ids[] 上限 200：超限 422 field=ids；空数组 422 field=ids。
    let too_many: Vec<i64> = (1..=201).collect();
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter,
        Some(&format!("ids-over-{tag}")),
        Some(json!({"export_type": "order_selected", "filters": {"ids": too_many}})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ids 超限应 422：{body}"
    );
    assert_eq!(
        body["details"][0]["field"], "ids",
        "ids 超限字段定位：{body}"
    );
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter,
        Some(&format!("ids-empty-{tag}")),
        Some(json!({"export_type": "order_selected", "filters": {"ids": []}})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ids 空数组应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "ids");

    // 3) order（订单列表字段与顺序原样映射）
    let order_job = create_job(
        &fx,
        &fx.exporter,
        "order",
        json!({"order_no": fx.order_no.clone()}),
        "order",
        &tag,
    )
    .await;
    let order_csv = run_and_download(&fx, &order_job, &fx.exporter).await;
    let order_header = "order_no,status,customer_status,channel,company_name,customer_id,salesperson_id,warehouse_id,warehouse_name,payment_method,goods_amount_cent,discount_cent,payable_cent,paid_cent,cod_overdue,pay_deadline_at,placed_at,item_kind_count,total_qty,print_status,note_no,version_no,print_count,last_printed_at,allowed_actions";
    let order_fields = csv_data_line(&order_csv, order_header);
    assert_eq!(order_fields.len(), 25);
    assert_eq!(
        order_fields[column_index(order_header, "order_no")],
        fx.order_no
    );
    assert_eq!(
        order_fields[column_index(order_header, "status")],
        "completed"
    );
    assert_eq!(
        order_fields[column_index(order_header, "customer_status")],
        "completed"
    );
    assert_eq!(
        order_fields[column_index(order_header, "customer_id")],
        fx.customer_id.to_string()
    );
    assert_eq!(
        order_fields[column_index(order_header, "goods_amount_cent")],
        "1200"
    );
    assert_eq!(
        order_fields[column_index(order_header, "cod_overdue")],
        "false"
    );
    assert_eq!(order_fields[column_index(order_header, "total_qty")], "2");
    assert!(
        order_fields[column_index(order_header, "allowed_actions")].contains('['),
        "allowed_actions 应以 JSON 数组文本输出"
    );
    assert!(
        order_csv.lines().count() == 2,
        "按 order_no 过滤应只导出一行：{order_csv}"
    );

    // 非创建人详情/下载 403
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{order_job}"),
        &fx.other,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非创建人详情应 403");

    // 2b) 下载审计 export.downloaded：成功与失败都留痕（job_no/file_id/actor/result）
    let order_file_id: i64 =
        sqlx::query_scalar("SELECT file_id FROM export_jobs WHERE job_no = $1")
            .bind(&order_job)
            .fetch_one(&fx.pool)
            .await
            .expect("取导出文件 id");
    let download_ok: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'export.downloaded' AND result = 'ok'
            AND after_data->>'job_no' = $1 AND after_data->>'file_id' = $2
            AND actor_user_id IS NOT NULL AND actor_identity LIKE 'staff:%'",
    )
    .bind(&order_job)
    .bind(order_file_id.to_string())
    .fetch_one(&fx.pool)
    .await
    .expect("查下载成功审计");
    assert!(
        download_ok >= 1,
        "导出文件成功下载应写 export.downloaded 审计"
    );
    let (status, _, _) = download(&fx.router, order_file_id, Some(&fx.other)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非创建人下载应 403");
    let download_failed: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'export.downloaded' AND result = 'failed'
            AND after_data->>'job_no' = $1 AND after_data->>'file_id' = $2
            AND actor_user_id IS NOT NULL",
    )
    .bind(&order_job)
    .bind(order_file_id.to_string())
    .fetch_one(&fx.pool)
    .await
    .expect("查下载失败审计");
    assert!(
        download_failed >= 1,
        "导出文件失败下载也应留 export.downloaded 审计"
    );

    // 2c) NUL / 极端日期 / 非法 payment_method：进 SQL 前 422 精确 field；job_no 预检 404
    for (label, key_suffix, export_type, filters, expected_field) in [
        (
            "filters 字符串含 NUL",
            "nul-filter",
            "order",
            json!({"order_no": "XS\u{0000}1"}),
            "filters.order_no",
        ),
        (
            "ids 字符串含 NUL",
            "nul-ids",
            "order_selected",
            json!({"ids": ["XS\u{0000}1"]}),
            "ids",
        ),
        (
            "日期年份越界",
            "date-over",
            "daily_orders",
            json!({"date_from": "+262142-12-31", "date_to": "+262142-12-31"}),
            "filters.date_from",
        ),
        (
            "payment_method 非法",
            "payment-method",
            "order",
            json!({"payment_method": "cash"}),
            "filters.payment_method",
        ),
    ] {
        let (status, body) = post(
            &fx.router,
            "/api/v1/admin/export-jobs",
            &fx.exporter,
            Some(&format!("bad-input-{key_suffix}-{tag}")),
            Some(json!({"export_type": export_type, "filters": filters})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} 应 422：{body}"
        );
        assert_eq!(
            body["details"][0]["field"], expected_field,
            "{label} 字段定位：{body}"
        );
    }
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/export-jobs/EX%0001",
        &fx.exporter,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "job_no 含 NUL 应 404：{body}"
    );
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/export-jobs/EX%0001/retry",
        &fx.exporter,
        Some(&format!("bad-job-no-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "retry job_no 含 NUL 应 404：{body}"
    );

    // 4) order_selected（同一列口径；ids 选中本单）
    let selected_job = create_job(
        &fx,
        &fx.exporter,
        "order_selected",
        json!({"ids": [fx.order_id]}),
        "selected",
        &tag,
    )
    .await;
    let selected_csv = run_and_download(&fx, &selected_job, &fx.exporter).await;
    let selected_fields = csv_data_line(&selected_csv, order_header);
    assert_eq!(selected_fields[0], fx.order_no);
    assert_eq!(selected_csv.lines().count(), 2);

    // 4b) order_selected 也接受列表行可得的订单号（OrderSummary 未返回内部 id）
    let selected_by_no_job = create_job(
        &fx,
        &fx.exporter,
        "order_selected",
        json!({"ids": [fx.order_no.clone()]}),
        "selected-no",
        &tag,
    )
    .await;
    let selected_by_no_csv = run_and_download(&fx, &selected_by_no_job, &fx.exporter).await;
    let selected_by_no_fields = csv_data_line(&selected_by_no_csv, order_header);
    assert_eq!(selected_by_no_fields[0], fx.order_no);
    assert_eq!(selected_by_no_csv.lines().count(), 2);

    // 5) reconciliation_customers
    let customer_recon_job = create_job(
        &fx,
        &fx.exporter,
        "reconciliation_customers",
        json!({"subject_id": fx.customer_id}),
        "crecon",
        &tag,
    )
    .await;
    let customer_recon_csv = run_and_download(&fx, &customer_recon_job, &fx.exporter).await;
    let customer_recon_header =
        "order_id,order_no,customer_id,paid_cent,refunded_cent,net_paid_cent";
    let customer_recon_fields = csv_data_line(&customer_recon_csv, customer_recon_header);
    assert_eq!(customer_recon_fields.len(), 6);
    assert_eq!(customer_recon_fields[0], fx.order_id.to_string());
    assert_eq!(customer_recon_fields[1], fx.order_no);
    assert_eq!(customer_recon_fields[2], fx.customer_id.to_string());
    assert_eq!(customer_recon_fields[3], "10000");
    assert_eq!(customer_recon_fields[5], "10000");

    // 6) reconciliation_suppliers
    let supplier_job = create_job(
        &fx,
        &fx.exporter,
        "reconciliation_suppliers",
        json!({"supplier_id": fx.supplier_id}),
        "srecon",
        &tag,
    )
    .await;
    let supplier_csv = run_and_download(&fx, &supplier_job, &fx.exporter).await;
    let supplier_header = "supplier_id,code,name,balance_cent,receipt_cent,return_cent,payment_cent,supplier_refund_cent";
    let supplier_fields = csv_data_line(&supplier_csv, supplier_header);
    assert_eq!(supplier_fields.len(), 8);
    assert_eq!(supplier_fields[0], fx.supplier_id.to_string());
    assert_eq!(supplier_fields[1], fx.supplier_code);
    assert_eq!(supplier_fields[2], fx.supplier_name);

    // 7) variance_register：成本可见 → amount 有值；审计只记固化标记不落成本明文
    let variance_job = create_job(
        &fx,
        &fx.exporter,
        "variance_register",
        json!({"transfer_no": fx.transfer_no.clone()}),
        "variance",
        &tag,
    )
    .await;
    let variance_csv = run_and_download(&fx, &variance_job, &fx.exporter).await;
    let variance_header = "variance_id,transfer_id,transfer_no,transfer_item_id,kind,qty,amount,reason,reverse_transfer_id,reverse_transfer_no,outbound_id,outbound_no,from_warehouse_id,to_warehouse_id,sku_id,sku_code,product_name,created_by,created_at";
    let variance_fields = csv_data_line(&variance_csv, variance_header);
    assert_eq!(variance_fields.len(), 19);
    assert_eq!(variance_fields[2], fx.transfer_no);
    assert_eq!(variance_fields[4], "loss");
    assert_eq!(variance_fields[5], "1");
    assert!(
        variance_fields[6].starts_with("12.34"),
        "成本可见时 amount 应有值：{}",
        variance_fields[6]
    );
    let created_cost_flag: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'cost_visible' FROM audit_logs
          WHERE action = 'export.created' AND after_data->>'job_no' = $1
          LIMIT 1",
    )
    .bind(&variance_job)
    .fetch_one(&fx.pool)
    .await
    .expect("查 export.created 审计");
    assert_eq!(created_cost_flag.as_deref(), Some("true"));
    let created_audit: String = sqlx::query_scalar(
        "SELECT after_data::text FROM audit_logs
          WHERE action = 'export.created' AND after_data->>'job_no' = $1
          LIMIT 1",
    )
    .bind(&variance_job)
    .fetch_one(&fx.pool)
    .await
    .expect("查 export.created 审计");
    assert!(
        !created_audit.contains("12.34"),
        "审计不得落成本明文：{created_audit}"
    );

    // 8) variance_register：无成本权限 → 固化 cost_visible=false，amount 列留空
    let variance_nocost_job = create_job(
        &fx,
        &fx.exporter_nocost,
        "variance_register",
        json!({"transfer_no": fx.transfer_no.clone()}),
        "variance-nc",
        &tag,
    )
    .await;
    let variance_nocost_csv =
        run_and_download(&fx, &variance_nocost_job, &fx.exporter_nocost).await;
    let variance_nocost_fields = csv_data_line(&variance_nocost_csv, variance_header);
    assert_eq!(variance_nocost_fields[6], "", "无成本权限时 amount 应为空");
    let nocost_flag: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'cost_visible' FROM audit_logs
          WHERE action = 'export.created' AND after_data->>'job_no' = $1
          LIMIT 1",
    )
    .bind(&variance_nocost_job)
    .fetch_one(&fx.pool)
    .await
    .expect("查 export.created 审计");
    assert_eq!(nocost_flag.as_deref(), Some("false"));

    // 9) sales_receipts
    let receipts_job = create_job(
        &fx,
        &fx.exporter,
        "sales_receipts",
        json!({"order_id": fx.order_id}),
        "receipts",
        &tag,
    )
    .await;
    let receipts_csv = run_and_download(&fx, &receipts_job, &fx.exporter).await;
    let receipts_header = "entry_id,kind,method,direction,amount_cent,occurred_at,order_id,order_no,customer_id,customer_name,task_no,source_type,source_no,note";
    let receipts_fields = csv_data_line(&receipts_csv, receipts_header);
    assert_eq!(receipts_fields.len(), 14);
    assert_eq!(receipts_fields[1], "payment");
    assert_eq!(receipts_fields[2], "online");
    assert_eq!(receipts_fields[3], "in");
    assert_eq!(receipts_fields[4], "10000");
    assert_eq!(receipts_fields[6], fx.order_id.to_string());
    assert_eq!(receipts_fields[7], fx.order_no);

    // 10) recovery_records
    let recovery_job = create_job(
        &fx,
        &fx.exporter,
        "recovery_records",
        json!({"order_id": fx.order_id}),
        "recovery",
        &tag,
    )
    .await;
    let recovery_csv = run_and_download(&fx, &recovery_job, &fx.exporter).await;
    let recovery_header = "recovery_item_id,sign_id,order_id,order_no,order_status,task_no,customer_id,customer_name,recovery_product_id,product_name,unit_name,unit_price_cent,qty,amount_cent,signed_at,warehouse_id";
    let recovery_fields = csv_data_line(&recovery_csv, recovery_header);
    assert_eq!(recovery_fields.len(), 16);
    assert_eq!(recovery_fields[2], fx.order_id.to_string());
    assert_eq!(recovery_fields[3], fx.order_no);
    assert_eq!(recovery_fields[9], fx.recovery_product_name);
    assert_eq!(recovery_fields[11], "50");
    assert_eq!(recovery_fields[12], "2");
    assert_eq!(recovery_fields[13], "100");

    // 11) daily_* 仍可创建/下载（保留既有口径，且创建者需 report.view）
    let daily_job = create_job(
        &fx,
        &fx.exporter,
        "daily_orders",
        json!({"date_from": "2026-01-01", "date_to": "2026-01-01"}),
        "daily",
        &tag,
    )
    .await;
    let daily_csv = run_and_download(&fx, &daily_job, &fx.exporter).await;
    assert_eq!(
        daily_csv.lines().next(),
        Some(
            "business_date,warehouse_code,warehouse_name,order_count,gross_amount_cent,discount_cent,net_received_cent,refund_cent,sale_cost,gross_profit"
        )
    );

    // 12) 创建者审计存在（actor_user_id = 创建者）；任务记录固化标记
    let created_by: Option<i64> =
        sqlx::query_scalar("SELECT created_by FROM export_jobs WHERE job_no = $1")
            .bind(&variance_job)
            .fetch_one(&fx.pool)
            .await
            .expect("查任务创建人");
    assert_eq!(created_by, Some(fx.exporter_user_id));
}

/// P2-1：客户对账异步导出跨页真库断言——`EXPORT_PAGE_SIZE=500` 翻页时
/// page=2 必须按 500 偏移，三页（500+500+2）行集不重不漏。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn p2_customer_reconciliation_export_paginates_across_500_rows_true_db() {
    let tag = format!("b3reconpg{}", run_suffix());
    let fx = fixture(&tag).await;
    let bulk = run_suffix();

    let customer_user_id: i64 = sqlx::query_scalar(
        "SELECT i.user_id FROM customers c JOIN identities i ON i.id = c.identity_id WHERE c.id = $1",
    )
    .bind(fx.customer_id)
    .fetch_one(&fx.pool)
    .await
    .expect("客户用户 id");
    let warehouse_id: i64 = sqlx::query_scalar("SELECT warehouse_id FROM orders WHERE id = $1")
        .bind(fx.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("订单仓库 id");

    // 夹具已有 1 笔支付台账，再补 1001 笔，共 1002 行 → 500/500/2 三页。
    sqlx::query(
        r#"
        WITH q AS (
            INSERT INTO quotes
              (customer_id, acting_user_id, channel, warehouse_id,
               goods_amount_cent, discount_cent, payable_cent, price_snapshot, expires_at)
            SELECT $1, $2, 'self', $3, 10000, 0, 10000, '{}'::jsonb, now() + interval '1 hour'
              FROM generate_series(1, 1001)
            RETURNING id
        ), qn AS (
            SELECT id, row_number() OVER (ORDER BY id) AS rn FROM q
        ), o AS (
            INSERT INTO orders
              (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
               payment_method, status, goods_amount_cent, discount_cent, payable_cent,
               receiver, receiver_phone, receiver_address)
            SELECT 'B3-RPG-' || $4 || '-' || lpad(rn::text, 4, '0'),
                   qn.id, $1, $2, 'self', $3, 'online', 'completed',
                   10000, 0, 10000, '分页收货人', '13800000000', '分页地址'
              FROM qn
            RETURNING id, order_no
        )
        INSERT INTO cash_ledger_entries
          (subject_type, customer_id, order_id, warehouse_id, business_date,
           kind, amount_cent, direction, source_type, note, event_key)
        SELECT 'customer', $1, o.id, $3, current_date, 'payment', 10000, 'in',
               'manual', 'B3 pg ' || $4, 'b3rpg:' || $4 || ':' || o.order_no
          FROM o
        "#,
    )
    .bind(fx.customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .bind(&bulk)
    .execute(&fx.pool)
    .await
    .expect("批量种对账订单与台账");

    let expected_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT o.id FROM cash_ledger_entries e JOIN orders o ON o.id = e.order_id
          WHERE e.customer_id = $1
            AND e.kind IN ('payment','remitted','refund_offset')
          ORDER BY o.id DESC",
    )
    .bind(fx.customer_id)
    .fetch_all(&fx.pool)
    .await
    .expect("直查客户对账全量期望 id");
    assert_eq!(expected_ids.len(), 1002, "应为夹具 1 条 + 批量 1001 条");

    let job_no = create_job(
        &fx,
        &fx.exporter,
        "reconciliation_customers",
        json!({"subject_id": fx.customer_id}),
        "reconpg",
        &tag,
    )
    .await;
    let csv = run_and_download(&fx, &job_no, &fx.exporter).await;
    let lines: Vec<&str> = csv.lines().filter(|line| !line.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1003, "表头 + 1002 行（500/500/2 三页）");
    assert_eq!(
        lines[0],
        "order_id,order_no,customer_id,paid_cent,refunded_cent,net_paid_cent"
    );
    let actual_ids: Vec<i64> = lines[1..]
        .iter()
        .map(|line| {
            line.split(',')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .parse::<i64>()
                .unwrap_or_else(|_| panic!("无法解析导出行：{line}"))
        })
        .collect();
    assert_eq!(
        actual_ids, expected_ids,
        "500 翻页的跨页行集必须与 SQL ORDER BY id DESC 一致，不得重复/遗漏"
    );
}

/// MP-B3 安全返工：订单导出接入 salesperson_scope 与订单归属快照。
/// `customer_scope=all + salesperson_scope=self` 时导出不得包含他人订单（含客户划转历史快照）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn mp_b3_order_export_respects_salesperson_scope_and_order_snapshot() {
    let tag = format!("mpb3exp{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag);

    let phone = format!("13927{}", &tag[tag.len().saturating_sub(8)..]);
    let sp_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("mpb3_sp_{tiny}"))
            .bind(&phone)
            .fetch_one(&fx.pool)
            .await
            .expect("种导出业务员用户");
    // 导出 worker 的 `load_staff_data_scope` 只认 `kind='staff'` 登录身份；
    // 业务员范围通过客户/订单的 `salesperson_id` 快照与 `salesperson_scope=self` 验证。
    let sp_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(sp_user_id)
    .bind(format!("MPB3SP{tiny}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种导出业务员范围员工身份");
    // 同一用户同一种 kind 只能有一个身份（identities_user_id_kind_key），他人业务员需独立用户。
    let other_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("mpb3_other_{tiny}"))
            .fetch_one(&fx.pool)
            .await
            .expect("种他人业务员用户");
    let other_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'salesperson', $2) RETURNING id",
    )
    .bind(other_user_id)
    .bind(format!("MPB3OT{tiny}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种他人业务员身份");
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'self', 'all',
                 ARRAY['export.execute','order.view'], false, NULL)
         RETURNING id",
    )
    .bind(format!("MPB3PG{tiny}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种导出权限组");
    let login_name = format!("mpb3_{tiny}");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(sp_identity_id)
    .bind(&login_name)
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(&fx.pool)
    .await
    .expect("种导出业务员凭据");

    // 客户当前归属该业务员；fixture 的现成订单快照归属该业务员（应导出）。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(sp_identity_id)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属 sp");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(sp_identity_id)
        .bind(fx.order_id)
        .execute(&fx.pool)
        .await
        .expect("fixture 订单快照归属 sp");

    let warehouse_id: i64 = sqlx::query_scalar("SELECT warehouse_id FROM orders WHERE id = $1")
        .bind(fx.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读取 fixture 订单仓库");
    let mut new_order_nos = Vec::new();
    for (label, salesperson) in [("own", sp_identity_id), ("other", other_identity_id)] {
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent,
                payable_cent, expires_at)
             VALUES ($1, 'self', $2, 1200, 0, 1200, now() + interval '1 day') RETURNING id",
        )
        .bind(fx.customer_id)
        .bind(warehouse_id)
        .fetch_one(&fx.pool)
        .await
        .expect("种导出订单报价");
        let order_no = format!("XS{}EXP{label}{tiny}", chrono::Utc::now().format("%H%M%S"));
        sqlx::query(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, discount_cent, payable_cent,
                paid_cent, collected_cent, refunded_cent, receiver, receiver_phone,
                receiver_address, placed_at, salesperson_id)
             VALUES ($1, $2, $3, $4, 'self', $5,
                     'online', 'completed', 1200, 0, 1200,
                     1200, 0, 0, '收货人', '13800000000', 'B3-0029 地址', now(), $6)",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(fx.customer_id)
        .bind(fx.exporter_user_id)
        .bind(warehouse_id)
        .bind(salesperson)
        .execute(&fx.pool)
        .await
        .expect("种导出订单");
        new_order_nos.push(order_no);
    }

    let token = staff_login(&fx.router, &login_name).await;
    let job_no = create_job(&fx, &token, "order", json!({}), "mpb3-order", &tag).await;
    let csv = run_and_download(&fx, &job_no, &token).await;
    let rows: Vec<&str> = csv.lines().collect();
    assert_eq!(rows.len(), 3, "导出应含 fixture 订单 + 本人快照订单：{csv}");
    assert!(
        csv.contains(&fx.order_no),
        "缺少快照归属本人的 fixture 订单：{csv}"
    );
    assert!(
        csv.contains(&new_order_nos[0]),
        "缺少快照归属本人的新订单：{csv}"
    );
    assert!(
        !csv.contains(&new_order_nos[1]),
        "customer_scope=all + salesperson_scope=self 不得导出他人快照订单：{csv}"
    );
}
