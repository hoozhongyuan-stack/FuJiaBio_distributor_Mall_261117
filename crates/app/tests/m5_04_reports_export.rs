//! M5-04 经营报表与异步导出（真实数据库，U205–U207）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test m5_04_reports_export -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` / `FILE_STORAGE_DIR` 时显式失败（不得静默跳过）。
//!
//! 数据隔离：每个夹具用本次运行独有的历史业务日（`day_offset` 错开、互不重叠）与专属仓库，
//! 因此报表重建/快照期间/导出任务互不干扰，可安全并发/重复运行。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{Duration as ChronoDuration, NaiveDate};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M5-04-pass";

struct Fixture {
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    warehouse_id: i64,
    warehouse_code: String,
    warehouse_name: String,
    order_date: NaiveDate,
    opening_date: NaiveDate,
    viewer_cost: String,
    viewer_no_cost_perm: String,
    viewer_flag_false: String,
    manager: String,
    exporter: String,
    exporter_user_id: i64,
    exporter2: String,
    no_report: String,
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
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
    .bind(format!("M5-04-group-{suffix}-{tag}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_04_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_04_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST04{}{suffix}", short_tag(tag)))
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

fn short_tag(tag: &str) -> &str {
    &tag[tag.len().saturating_sub(8)..]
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

/// 报表口径夹具：按 M4 §15.1 退货场景构造（净收 384.00 元、销售成本 312.00 元、毛利 72.00 元）。
async fn fixture(tag: &str, day_offset: i64) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_04_reports_export 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let storage = match std::env::var("FILE_STORAGE_DIR") {
        Ok(dir) if !dir.trim().is_empty() => dir,
        _ => panic!("m5_04_reports_export 必须设置 FILE_STORAGE_DIR（不得静默跳过）"),
    };
    std::fs::create_dir_all(&storage).expect("创建文件存储目录");
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    // 本次运行独有的历史业务日：1900-01-01 + 纳秒余数，再按用例错开，避免与既有数据/快照冲突。
    let nanos: i64 = run_suffix().parse::<i64>().unwrap_or(0);
    let base = NaiveDate::from_ymd_opt(1900, 1, 1).expect("基准日")
        + ChronoDuration::days(nanos.rem_euclid(90_000));
    let order_date = base + ChronoDuration::days(day_offset);
    let opening_date = order_date - ChronoDuration::days(1);
    let tiny = short_tag(tag).to_owned();

    let warehouse_code = format!("M5R4W{tiny}");
    let warehouse_name = format!("0020仓,{tiny}东区");
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, $2, false) RETURNING id",
    )
    .bind(&warehouse_code)
    .bind(&warehouse_name)
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    // 客户 / 用户 / 身份
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5-04等级{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种等级");
    let customer_token = format!("m5-04-c-{tag}");
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_04_customer_{tiny}"))
            .bind(format!("1390{}", &nanos.to_string()))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M5KH04{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status, group_name,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '联系人', $4, 'approved', $5, true, true, now())
         RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(level_id)
    .bind(format!("M5-04客户{tiny}"))
    .bind(format!("1390{}", &nanos.to_string()))
    .bind(format!("M5-04分组{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO sessions
           (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(customer_user_id)
    .bind(session_token_hash(&customer_token))
    .bind(customer_identity_id)
    .execute(&pool)
    .await
    .expect("种客户会话");

    // 商品 / 规格 / 单位
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M5-04类别{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5-04测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M5P4{tiny}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M5S4{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 5760) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种销售单位");
    // 第二 SKU：用于库存与流水对账（覆盖入库/出库/退货回补/报损，且成本金额与 unit_cost×qty
    // 存在 1e-8 舍入差，验证期末成本取权威 amount_delta 而不是 unit_cost×qty_delta）。
    let sku_b_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12-B', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M5S4B{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种第二规格");

    // 订单：货款 576.00，优惠 96.00，实付 480.00，已退 96.00 → 净收 384.00 元
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 57600, 9600, 48000, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种报价");
    let order_no = format!("XS{}{tiny}", order_date.format("%Y%m%d"));
    let placed_at = format!("{order_date} 10:00:00+08");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, discount_cent, payable_cent,
            paid_cent, collected_cent, refunded_cent, receiver, receiver_phone,
            receiver_address, placed_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', 'completed',
                 57600, 9600, 48000, 48000, 0, 9600,
                 '收货人', '13800000000', '上海市 M5 报表路 4 号', $6::timestamptz)
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .bind(&placed_at)
    .fetch_one(&pool)
    .await
    .expect("种订单");
    let order_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, discount_share_cent, net_amount_cent, returned_qty, refunded_cent)
         VALUES ($1, $2, $3, 'M5-04测试品', '500ml×12', '箱', 12, 10, 120, 5760, 'base',
                 57600, 9600, 48000, 2, 9600)
         RETURNING id",
    )
    .bind(order_id)
    .bind(sku_id)
    .bind(sku_unit_id)
    .fetch_one(&pool)
    .await
    .expect("种订单行");

    // 销售出库成本 390.00 元
    let outbound_id: i64 = sqlx::query_scalar(
        "INSERT INTO outbounds
           (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_by, confirmed_at)
         VALUES ($1, $2, $3, 'sale', 'confirmed', 390.00, $4, now()) RETURNING id",
    )
    .bind(format!("CK{}{tiny}", order_date.format("%Y%m%d")))
    .bind(order_id)
    .bind(warehouse_id)
    .bind(customer_user_id)
    .fetch_one(&pool)
    .await
    .expect("种出库单");
    sqlx::query(
        "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
         VALUES ($1, $2, 120, 3.25, 390.00)",
    )
    .bind(outbound_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种出库明细");

    // 售后退货：已退款 96.00 元、回库 24 瓶、回库成本 78.00 元 → 销售成本 390 − 78 = 312.00 元
    let after_sale_id: i64 = sqlx::query_scalar(
        "INSERT INTO after_sales
           (after_sale_no, order_id, customer_id, kind, status, initiated_by, initiated_channel,
            reason, reviewed_by, reviewed_at, received_at, received_by, warehouse_id,
            received_mismatch)
         VALUES ($1, $2, $3, 'return_refund', 'refunded', 'customer', 'miniprogram',
                 'M5-04 退货', $4, now(), now(), $4, $5, false)
         RETURNING id",
    )
    .bind(format!("AS{}{tiny}", order_date.format("%Y%m%d")))
    .bind(order_id)
    .bind(customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种售后单");
    sqlx::query(
        "INSERT INTO after_sale_items
           (after_sale_id, order_item_id, qty, refund_cent, received_qty, restock_qty,
            damage_qty, restock_unit_cost, restock_value)
         VALUES ($1, $2, 24, 9600, 24, 24, 0, 3.25, 78.00)",
    )
    .bind(after_sale_id)
    .bind(order_item_id)
    .execute(&pool)
    .await
    .expect("种售后明细");

    // 库存与流水（与 stock_balances.cost_value = SUM(amount_delta) 恒等）：
    // - SKU A：前一日采购入库 100 瓶 @2.00 元（amount 200.00）、当日销售出库 10 瓶（amount -20.00）
    //   → 期末 90 瓶 / 180.00 元；
    // - SKU B：前一日入库 3 瓶（amount 100.00000000，unit_cost 33.33333333）、出库 1、退货回补 1、
    //   报损 1（各 amount ±33.33333333）→ 期末 2 瓶 / 66.66666667 元（unit_cost×qty 只有 66.66666666）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 90, 0, 180.00), ($1, $3, 2, 0, 66.66666667)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(sku_b_id)
    .execute(&pool)
    .await
    .expect("种库存余额");
    for (date, hour, kind, qty, amount) in [
        (opening_date, "09:00:00", "purchase_in", 100_i64, "200.00"),
        (order_date, "11:00:00", "sale_out", -10_i64, "-20.00"),
    ] {
        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, reserved_delta, unit_cost, amount_delta,
                created_by, created_at)
             VALUES ($1, $2, $3, $4, 0, 2.00, $5::numeric, $6, $7::timestamptz)",
        )
        .bind(warehouse_id)
        .bind(sku_id)
        .bind(kind)
        .bind(qty)
        .bind(amount)
        .bind(customer_user_id)
        .bind(format!("{date} {hour}+08"))
        .execute(&pool)
        .await
        .expect("种库存流水");
    }
    for (kind, qty, amount, reason, hour) in [
        ("purchase_in", 3_i64, "100.00000000", None, "09:10:00"),
        ("sale_out", -1_i64, "-33.33333333", None, "09:20:00"),
        ("return_in", 1_i64, "33.33333333", None, "09:30:00"),
        (
            "loss_out",
            -1_i64,
            "-33.33333333",
            Some("M5-04 报损"),
            "09:40:00",
        ),
    ] {
        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, reserved_delta, unit_cost, amount_delta,
                reason, created_by, created_at)
             VALUES ($1, $2, $3, $4, 0, 33.33333333, $5::numeric, $6, $7, $8::timestamptz)",
        )
        .bind(warehouse_id)
        .bind(sku_b_id)
        .bind(kind)
        .bind(qty)
        .bind(amount)
        .bind(reason)
        .bind(customer_user_id)
        .bind(format!("{opening_date} {hour}+08"))
        .execute(&pool)
        .await
        .expect("种第二条 SKU 的入/出/退货/报损流水");
    }

    // 权限组：成本双条件（cost.view + can_view_cost）与独立导出授权
    let (viewer_cost_login, _) = add_staff(
        &pool,
        tag,
        "vc",
        vec!["report.view".to_owned(), "cost.view".to_owned()],
        true,
    )
    .await;
    let (viewer_no_cost_perm_login, _) =
        add_staff(&pool, tag, "vn", vec!["report.view".to_owned()], true).await;
    let (viewer_flag_false_login, _) = add_staff(
        &pool,
        tag,
        "vf",
        vec!["report.view".to_owned(), "cost.view".to_owned()],
        false,
    )
    .await;
    let (manager_login, _) = add_staff(
        &pool,
        tag,
        "mg",
        vec![
            "report.view".to_owned(),
            "report.manage".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
    )
    .await;
    let (exporter_login, exporter_user_id) = add_staff(
        &pool,
        tag,
        "ex",
        vec![
            "export.execute".to_owned(),
            "report.view".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
    )
    .await;
    let (exporter2_login, _) = add_staff(
        &pool,
        tag,
        "e2",
        vec!["export.execute".to_owned(), "report.view".to_owned()],
        false,
    )
    .await;
    let (no_report_login, _) =
        add_staff(&pool, tag, "nr", vec!["order.view".to_owned()], false).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());
    let viewer_cost = staff_login(&router, &viewer_cost_login).await;
    let viewer_no_cost_perm = staff_login(&router, &viewer_no_cost_perm_login).await;
    let viewer_flag_false = staff_login(&router, &viewer_flag_false_login).await;
    let manager = staff_login(&router, &manager_login).await;
    let exporter = staff_login(&router, &exporter_login).await;
    let exporter2 = staff_login(&router, &exporter2_login).await;
    let no_report = staff_login(&router, &no_report_login).await;

    Fixture {
        pool,
        router,
        state,
        warehouse_id,
        warehouse_code,
        warehouse_name,
        order_date,
        opening_date,
        viewer_cost,
        viewer_no_cost_perm,
        viewer_flag_false,
        manager,
        exporter,
        exporter_user_id,
        exporter2,
        no_report,
    }
}

/// 规范化数值字符串：去掉小数尾零与多余小数点（用于比较 numeric(28,8) 文本）。
fn norm_decimal(value: &Value) -> String {
    let raw = value.as_str().expect("numeric 字段应为字符串");
    if !raw.contains('.') {
        return raw.trim_start_matches('+').to_owned();
    }
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 最小 RFC4180 行解析（支持逗号字段与双引号转义），验证 CSV 转义结果。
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

async fn process_exports(fx: &Fixture, job_nos: &[String]) {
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

async fn audit_count(fx: &Fixture, action: &str, key: &str, value: &str) -> i64 {
    sqlx::query_scalar(&format!(
        "SELECT count(*)::bigint FROM audit_logs WHERE action = $1 AND after_data->>'{key}' = $2"
    ))
    .bind(action)
    .bind(value)
    .fetch_one(&fx.pool)
    .await
    .expect("查询审计")
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u205_daily_reports_rebuild_and_cost_visibility() {
    let tag = format!("m504a{}", run_suffix());
    let fx = fixture(&tag, 0).await;
    let date = fx.order_date.to_string();
    let opening = fx.opening_date.to_string();
    let warehouse = fx.warehouse_id;

    // 报表读权限：无 report.view 403；空表查询 200
    let (status, _body) = get(
        &fx.router,
        &format!("/api/v1/admin/reports/daily-orders?date_from={date}&date_to={date}"),
        &fx.no_report,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 report.view 应 403");
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/admin/reports/daily-orders?date_from={date}&date_to={date}"),
        &fx.viewer_cost,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "查日订单失败：{body}");
    assert_eq!(body["cost_visible"], true);
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["page"]["total"], 0);

    // 重算缺幂等键 422；无 report.manage 403
    let rebuild_body = json!({"report_type": "daily_orders", "date_from": date, "date_to": date});
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        None,
        Some(rebuild_body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺 Idempotency-Key 应 422"
    );
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.viewer_cost,
        Some(&format!("rb-deny-{tag}")),
        Some(rebuild_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 report.manage 应 403");

    // 重算日订单：幂等（同键重放）、可重复重建（新键覆盖同结果）
    let key1 = format!("rb-orders-{tag}");
    let (status, created) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&key1),
        Some(rebuild_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重算日订单失败：{created}");
    assert_eq!(created["report_type"], "daily_orders");
    assert_eq!(created["row_count"], 1);
    let (status, replay) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&key1),
        Some(rebuild_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放失败：{replay}");
    assert_eq!(replay["row_count"], created["row_count"]);
    let (status, again) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-orders2-{tag}")),
        Some(rebuild_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复重建失败：{again}");
    assert_eq!(again["row_count"], 1);
    assert!(
        audit_count(&fx, "report.rebuilt", "date_from", &date).await >= 1,
        "应写 report.rebuilt 审计"
    );

    // 成本双条件：report.view + cost.view + can_view_cost 同时满足才返回成本/毛利
    let (status, visible) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/reports/daily-orders?date_from={date}&date_to={date}&warehouse_id={warehouse}"
        ),
        &fx.viewer_cost,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "查日订单失败：{visible}");
    assert_eq!(visible["cost_visible"], true);
    assert_eq!(visible["page"]["total"], 1);
    let row = &visible["items"][0];
    assert_eq!(row["business_date"], date);
    assert_eq!(row["warehouse_id"], warehouse);
    assert_eq!(row["warehouse_code"], fx.warehouse_code);
    assert_eq!(row["warehouse_name"], fx.warehouse_name);
    assert_eq!(row["order_count"], 1);
    assert_eq!(row["gross_amount_cent"], 57600);
    assert_eq!(row["discount_cent"], 9600);
    assert_eq!(row["net_received_cent"], 38400);
    assert_eq!(row["refund_cent"], 9600);
    assert_eq!(
        norm_decimal(&row["sale_cost"]),
        "312",
        "销售成本 = 390 − 78"
    );
    assert_eq!(norm_decimal(&row["gross_profit"]), "72", "毛利 = 384 − 312");

    for (label, token) in [
        ("缺 cost.view", &fx.viewer_no_cost_perm),
        ("can_view_cost=false", &fx.viewer_flag_false),
    ] {
        let (status, hidden) = get(
            &fx.router,
            &format!(
                "/api/v1/admin/reports/daily-orders?date_from={date}&date_to={date}&warehouse_id={warehouse}"
            ),
            token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{label} 查询失败：{hidden}");
        assert_eq!(hidden["cost_visible"], false, "{label}");
        let row = &hidden["items"][0];
        assert_eq!(row["net_received_cent"], 38400, "{label} 非成本字段仍返回");
        assert!(row["sale_cost"].is_null(), "{label} sale_cost 应为 null");
        assert!(
            row["gross_profit"].is_null(),
            "{label} gross_profit 应为 null"
        );
    }

    // 日库存重算：入库日与出库日两行，期末数量/金额按仓库累计
    let stock_body = json!({
        "report_type": "daily_stock",
        "date_from": opening,
        "date_to": date,
    });
    let (status, rebuilt) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-stock-{tag}")),
        Some(stock_body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重算日库存失败：{rebuilt}");
    assert_eq!(rebuilt["row_count"], 2);
    let (status, stock) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/reports/daily-stock?date_from={opening}&date_to={date}&warehouse_id={warehouse}"
        ),
        &fx.viewer_cost,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "查日库存失败：{stock}");
    assert_eq!(stock["cost_visible"], true);
    assert_eq!(stock["items"].as_array().expect("items").len(), 2);
    let latest = &stock["items"][0];
    assert_eq!(latest["business_date"], date);
    assert_eq!(latest["in_qty"], 0);
    assert_eq!(latest["out_qty"], 10);
    assert_eq!(latest["net_qty"], -10);
    assert_eq!(latest["closing_qty"], 92);
    assert_eq!(
        norm_decimal(&latest["closing_cost_value"]),
        "246.66666667",
        "期末成本取 amount_delta 累计（SKU A 180 + SKU B 66.66666667）"
    );
    let first = &stock["items"][1];
    assert_eq!(first["business_date"], opening);
    assert_eq!(first["in_qty"], 104);
    assert_eq!(first["out_qty"], 2);
    assert_eq!(first["net_qty"], 102);
    assert_eq!(first["closing_qty"], 102);
    assert_eq!(
        norm_decimal(&first["closing_cost_value"]),
        "266.66666667",
        "入库日期末成本 = 200 + 66.66666667（含退货回补与报损）"
    );

    // 对账断言：库存余额与流水恒等（cost_value = SUM(amount_delta)、on_hand = SUM(qty_delta)），
    // 覆盖 purchase_in / sale_out / return_in / loss_out 四类流水，且报表期末成本等于余额合计。
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT kind::text FROM stock_movements WHERE warehouse_id = $1 ORDER BY 1",
    )
    .bind(warehouse)
    .fetch_all(&fx.pool)
    .await
    .expect("查流水类型");
    for expected in ["purchase_in", "sale_out", "return_in", "loss_out"] {
        assert!(
            kinds.iter().any(|kind| kind == expected),
            "流水应覆盖 {expected}：{kinds:?}"
        );
    }
    let mismatches: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint
           FROM stock_balances b
           JOIN (SELECT warehouse_id, sku_id, SUM(qty_delta) AS qty, SUM(amount_delta) AS amt
                   FROM stock_movements
                  WHERE warehouse_id = $1
                  GROUP BY 1, 2) m
             ON m.warehouse_id = b.warehouse_id AND m.sku_id = b.sku_id
          WHERE b.on_hand <> m.qty OR b.cost_value <> m.amt",
    )
    .bind(warehouse)
    .fetch_one(&fx.pool)
    .await
    .expect("核对库存余额与流水");
    assert_eq!(
        mismatches, 0,
        "stock_balances.cost_value 应等于 SUM(amount_delta)"
    );
    let (balance_qty, balance_cost): (i64, String) = sqlx::query_as(
        "SELECT COALESCE(SUM(on_hand), 0)::bigint, COALESCE(SUM(cost_value), 0)::text
           FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(warehouse)
    .fetch_one(&fx.pool)
    .await
    .expect("汇总库存余额");
    assert_eq!(balance_qty, 92);
    assert_eq!(norm_decimal(&Value::String(balance_cost)), "246.66666667");
    assert_eq!(
        norm_decimal(&latest["closing_cost_value"]),
        "246.66666667",
        "报表期末成本应与 stock_balances.cost_value 合计一致"
    );

    for (label, token) in [
        ("缺 cost.view", &fx.viewer_no_cost_perm),
        ("can_view_cost=false", &fx.viewer_flag_false),
    ] {
        let (status, hidden) = get(
            &fx.router,
            &format!(
                "/api/v1/admin/reports/daily-stock?date_from={opening}&date_to={date}&warehouse_id={warehouse}"
            ),
            token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{label} 查询失败：{hidden}");
        assert_eq!(hidden["cost_visible"], false, "{label}");
        assert!(
            hidden["items"][0]["closing_cost_value"].is_null(),
            "{label}"
        );
        assert_eq!(hidden["items"][0]["closing_qty"], 92, "{label} 数量仍返回");
    }

    // 入参校验
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/admin/reports/daily-orders?date_from={date}&date_to={opening}"),
        &fx.viewer_cost,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "倒置日期应 422");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-bad-{tag}")),
        Some(json!({"report_type": "unknown", "date_from": date, "date_to": date})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "未知报表类型应 422"
    );
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u206_snapshots_unique_immutable_and_cost_filtered() {
    let tag = format!("m504b{}", run_suffix());
    let fx = fixture(&tag, 3).await;
    let date = fx.order_date.to_string();
    let opening = fx.opening_date.to_string();
    let warehouse = fx.warehouse_id;
    let key_base = json!({
        "report_type": "daily_orders",
        "period_start": date,
        "period_end": date,
        "warehouse_id": warehouse,
    });

    // 先重算对应日订单
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-{tag}")),
        Some(json!({"report_type": "daily_orders", "date_from": date, "date_to": date})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重算失败：{body}");

    // 确认快照：缺键 422 / 无权限 403
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        None,
        Some(key_base.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "缺幂等键应 422");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.viewer_cost,
        Some(&format!("snap-deny-{tag}")),
        Some(key_base.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 report.manage 应 403");

    // 确认成功：金额/成本/毛利与报表一致
    let snap_key = format!("snap-{tag}");
    let (status, snapshot) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&snap_key),
        Some(key_base.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认快照失败：{snapshot}");
    let snapshot_id = snapshot["snapshot_id"].as_i64().expect("snapshot_id");
    assert_eq!(snapshot["report_type"], "daily_orders");
    assert_eq!(snapshot["period_start"], date);
    assert_eq!(snapshot["period_end"], date);
    assert_eq!(snapshot["warehouse_id"], warehouse);
    assert_eq!(snapshot["row_count"], 1);
    assert_eq!(snapshot["total_net_received_cent"], 38400);
    assert_eq!(norm_decimal(&snapshot["total_sale_cost"]), "312");
    assert_eq!(norm_decimal(&snapshot["total_gross_profit"]), "72");
    assert_eq!(snapshot["payload"].as_array().expect("payload").len(), 1);
    assert_eq!(norm_decimal(&snapshot["payload"][0]["sale_cost"]), "312");
    assert_eq!(norm_decimal(&snapshot["payload"][0]["gross_profit"]), "72");
    assert!(snapshot["confirmed_by"].as_i64().is_some());
    assert!(
        audit_count(&fx, "report.snapshot_confirmed", "period_start", &date).await >= 1,
        "应写 report.snapshot_confirmed 审计"
    );

    // 同键重放：返回同一快照、不新增行
    let (status, replay) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&snap_key),
        Some(key_base.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放失败：{replay}");
    assert_eq!(replay["snapshot_id"], snapshot_id);

    // 换键重复确认同一期间：409 平铺 confirmed
    let (status, conflict) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-dup-{tag}")),
        Some(key_base.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认应 409：{conflict}");
    assert_eq!(conflict["current_status"], "confirmed");
    assert_eq!(conflict["allowed_actions"], json!([]));

    // 已确认期间不可变：重叠期间重算日订单 → 409
    let (status, rebuild_conflict) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-after-snap-{tag}")),
        Some(json!({"report_type": "daily_orders", "date_from": date, "date_to": date})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已确认期间重算应 409：{rebuild_conflict}"
    );
    assert_eq!(rebuild_conflict["current_status"], "confirmed");
    assert_eq!(rebuild_conflict["allowed_actions"], json!([]));

    // 重叠期间的另一个快照也 409；不同报表类型不受影响
    let next_date = (fx.order_date + ChronoDuration::days(1)).to_string();
    let (status, overlap) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-overlap-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": date,
            "period_end": next_date,
            "warehouse_id": warehouse,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "重叠期间快照应 409：{overlap}"
    );
    assert_eq!(overlap["current_status"], "confirmed");

    let (status, stock_rebuild) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-stock-{tag}")),
        Some(json!({"report_type": "daily_stock", "date_from": opening, "date_to": date})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "不同报表类型不应被拦截：{stock_rebuild}"
    );

    // 日库存快照：total_sale_cost 取期末成本合计 266.66666667 + 246.66666667 = 513.33333334
    let (status, stock_snap) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-stock-{tag}")),
        Some(json!({
            "report_type": "daily_stock",
            "period_start": opening,
            "period_end": date,
            "warehouse_id": warehouse,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认日库存快照失败：{stock_snap}");
    assert_eq!(stock_snap["row_count"], 2);
    assert_eq!(norm_decimal(&stock_snap["total_sale_cost"]), "513.33333334");
    assert_eq!(norm_decimal(&stock_snap["total_gross_profit"]), "0");
    assert_eq!(
        norm_decimal(&stock_snap["payload"][0]["closing_cost_value"]),
        "246.66666667"
    );
    let (status, stock_dup) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-stock-dup-{tag}")),
        Some(json!({
            "report_type": "daily_stock",
            "period_start": opening,
            "period_end": date,
            "warehouse_id": warehouse,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "日库存重复快照应 409：{stock_dup}"
    );

    // 非重叠期间可确认（无数据 → row_count 0）
    let far_date = (fx.order_date + ChronoDuration::days(10)).to_string();
    let (status, far_snap) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-far-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": far_date,
            "period_end": far_date,
            "warehouse_id": warehouse,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "非重叠期间应可确认：{far_snap}");
    assert_eq!(far_snap["row_count"], 0);
    assert_eq!(far_snap["total_net_received_cent"], 0);

    // 快照列表：成本可见者看到字符串；缺条件者 totals 与 payload 成本字段为 null
    let list_uri = format!(
        "/api/v1/admin/reports/snapshots?report_type=daily_orders&date_from={date}&date_to={date}"
    );
    let (status, listed) = get(&fx.router, &list_uri, &fx.manager).await;
    assert_eq!(status, StatusCode::OK, "快照列表失败：{listed}");
    assert_eq!(listed["page"]["total"], 1);
    assert_eq!(listed["items"][0]["snapshot_id"], snapshot_id);
    assert_eq!(norm_decimal(&listed["items"][0]["total_sale_cost"]), "312");

    for (label, token) in [
        ("缺 cost.view", &fx.viewer_no_cost_perm),
        ("can_view_cost=false", &fx.viewer_flag_false),
    ] {
        let (status, hidden) = get(&fx.router, &list_uri, token).await;
        assert_eq!(status, StatusCode::OK, "{label} 快照列表失败：{hidden}");
        let item = &hidden["items"][0];
        assert!(
            item["total_sale_cost"].is_null(),
            "{label} total_sale_cost 应为 null"
        );
        assert!(
            item["total_gross_profit"].is_null(),
            "{label} total_gross_profit 应为 null"
        );
        assert!(
            item["payload"][0]["sale_cost"].is_null(),
            "{label} payload.sale_cost 应为 null"
        );
        assert!(
            item["payload"][0]["gross_profit"].is_null(),
            "{label} payload.gross_profit 应为 null"
        );
        assert_eq!(
            item["total_net_received_cent"], 38400,
            "{label} 非成本字段仍返回"
        );
    }
    let (status, hidden_stock) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/reports/snapshots?report_type=daily_stock&date_from={opening}&date_to={date}"
        ),
        &fx.viewer_no_cost_perm,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "日库存快照列表失败：{hidden_stock}");
    assert!(hidden_stock["items"][0]["total_sale_cost"].is_null());
    assert!(hidden_stock["items"][0]["payload"][0]["closing_cost_value"].is_null());
    assert_eq!(hidden_stock["items"][0]["payload"][0]["closing_qty"], 92);

    // 维度统一（复评「同批」）：唯一索引与重叠检查都按「报表类型 + 仓库（NULL 为全店独立维度）+ 期间」；
    // 不同仓库同期间可各自确认快照，同仓库重叠期间 409。
    let second_warehouse: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M5-04第二仓', false) RETURNING id",
    )
    .bind(format!("M5R4W2{}", short_tag(&tag)))
    .fetch_one(&fx.pool)
    .await
    .expect("种第二仓库");
    let (status, second_snap) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-second-wh-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": date,
            "period_end": date,
            "warehouse_id": second_warehouse,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "不同仓库同期间应可各自确认快照：{second_snap}"
    );
    assert_eq!(second_snap["warehouse_id"], second_warehouse);
    assert_ne!(second_snap["snapshot_id"], snapshot_id);
    let (status, second_overlap) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-second-wh-overlap-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": date,
            "period_end": next_date,
            "warehouse_id": second_warehouse,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同仓库重叠期间应 409：{second_overlap}"
    );
    assert_eq!(second_overlap["current_status"], "confirmed");
    assert_eq!(second_overlap["allowed_actions"], json!([]));

    // 非法 warehouse_id：FK 23503 统一 422 + details[].field=warehouse_id，不落 500、不落快照
    let bad_date = (fx.order_date + ChronoDuration::days(5)).to_string();
    let (status, invalid_wh) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.manager,
        Some(&format!("snap-bad-wh-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": bad_date,
            "period_end": bad_date,
            "warehouse_id": 987_654_321_i64,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "不存在仓库应 422 而不是 500：{invalid_wh}"
    );
    assert_eq!(invalid_wh["code"], "VALIDATION_FAILED");
    assert!(
        invalid_wh["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|detail| detail["field"] == "warehouse_id"),
        "422 details 应定位 warehouse_id：{invalid_wh}"
    );
    let bad_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM report_snapshots
          WHERE period_start = $1::date AND period_end = $1::date",
    )
    .bind(&bad_date)
    .fetch_one(&fx.pool)
    .await
    .expect("统计非法仓库快照");
    assert_eq!(bad_count, 0, "非法仓库不得落快照");

    // 数据库层：同类型 + 期间 + 仓库 仅一行（主仓与第二仓各一份，互不阻塞）
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM report_snapshots
          WHERE report_type = 'daily_orders' AND period_start = $1::date AND period_end = $1::date
            AND warehouse_id = $2",
    )
    .bind(&date)
    .bind(warehouse)
    .fetch_one(&fx.pool)
    .await
    .expect("统计快照");
    assert_eq!(count, 1, "主仓同期间快照应仅 1 行");
    let second_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM report_snapshots
          WHERE report_type = 'daily_orders' AND period_start = $1::date AND period_end = $1::date
            AND warehouse_id = $2",
    )
    .bind(&date)
    .bind(second_warehouse)
    .fetch_one(&fx.pool)
    .await
    .expect("统计第二仓快照");
    assert_eq!(second_count, 1, "第二仓同期间快照应仅 1 行");
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn concurrent_overlapping_snapshots_exactly_one_wins() {
    let tag = format!("m504d{}", run_suffix());
    let fx = fixture(&tag, 9).await;
    let day1 = fx.order_date;
    let day2 = fx.order_date + ChronoDuration::days(1);
    let day3 = fx.order_date + ChronoDuration::days(2);
    let key1 = format!("snap-conc-a-{tag}");
    let key2 = format!("snap-conc-b-{tag}");
    let body1 = json!({
        "report_type": "daily_orders",
        "period_start": day1.to_string(),
        "period_end": day2.to_string(),
    });
    let body2 = json!({
        "report_type": "daily_orders",
        "period_start": day2.to_string(),
        "period_end": day3.to_string(),
    });

    // 两个不同但重叠期间并发确认：按 report_type 事务级咨询锁串行化 + 重叠检查，
    // 恰一 200、一 409（confirmed），不得靠唯一索引漏网叠加两份重叠快照。
    let (resp1, resp2) = tokio::join!(
        post(
            &fx.router,
            "/api/v1/admin/reports/snapshots",
            &fx.manager,
            Some(&key1),
            Some(body1),
        ),
        post(
            &fx.router,
            "/api/v1/admin/reports/snapshots",
            &fx.manager,
            Some(&key2),
            Some(body2),
        ),
    );
    let statuses = [resp1.0, resp2.0];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1,
        "并发重叠快照应恰一成功：{resp1:?} / {resp2:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CONFLICT)
            .count(),
        1,
        "并发重叠快照应恰一 409：{resp1:?} / {resp2:?}"
    );
    let conflict = if resp1.0 == StatusCode::CONFLICT {
        &resp1.1
    } else {
        &resp2.1
    };
    assert_eq!(conflict["current_status"], "confirmed");
    assert_eq!(conflict["allowed_actions"], json!([]));
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM report_snapshots
          WHERE report_type = 'daily_orders' AND period_start <= $2::date AND period_end >= $1::date",
    )
    .bind(day1)
    .bind(day3)
    .fetch_one(&fx.pool)
    .await
    .expect("统计重叠快照");
    assert_eq!(count, 1, "重叠期间只能落一份快照");
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u207_async_export_jobs_csv_auth_and_retry() {
    let tag = format!("m504c{}", run_suffix());
    let fx = fixture(&tag, 6).await;
    let date = fx.order_date.to_string();
    let opening = fx.opening_date.to_string();
    let warehouse = fx.warehouse_id;
    // CSV 公式注入负例：仓库编码首字符 `=`、名称首字符 `+` 且含逗号（管理员可维护字段）。
    let evil_code = format!("=1+1{}", short_tag(&tag));
    let evil_name = format!("+A1,{}东区", short_tag(&tag));
    sqlx::query("UPDATE warehouses SET code = $1, name = $2 WHERE id = $3")
        .bind(&evil_code)
        .bind(&evil_name)
        .bind(warehouse)
        .execute(&fx.pool)
        .await
        .expect("更新仓库为公式注入探针");

    // 准备报表数据
    for (report_type, from, to, key) in [
        (
            "daily_orders",
            date.as_str(),
            date.as_str(),
            format!("rb-o-{tag}"),
        ),
        (
            "daily_stock",
            opening.as_str(),
            date.as_str(),
            format!("rb-s-{tag}"),
        ),
    ] {
        let (status, body) = post(
            &fx.router,
            "/api/v1/admin/reports/rebuild",
            &fx.manager,
            Some(&key),
            Some(json!({"report_type": report_type, "date_from": from, "date_to": to})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "重算 {report_type} 失败：{body}");
    }

    let valid_filters = json!({
        "date_from": date,
        "date_to": date,
        "warehouse_id": warehouse,
    });

    // 无 export.execute：403 且不创建任务
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.viewer_cost,
        Some(&format!("ex-deny-{tag}")),
        Some(json!({"export_type": "daily_orders", "filters": valid_filters})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 export.execute 应 403");
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM export_jobs WHERE filters->>'date_to' = $1",
    )
    .bind(&date)
    .fetch_one(&fx.pool)
    .await
    .expect("统计导出任务");
    assert_eq!(leaked, 0, "403 不得创建导出任务");
    let (status, _) = get(&fx.router, "/api/v1/admin/export-jobs", &fx.viewer_cost).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 export.execute 列表应 403"
    );

    // 缺键 / 坏筛选 / 未知类型 → 422
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter,
        None,
        Some(json!({"export_type": "daily_orders", "filters": valid_filters})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "缺幂等键应 422");
    for (label, key_label, body) in [
        (
            "缺 date_to",
            "missing-date-to",
            json!({"export_type": "daily_orders", "filters": {"date_from": date}}),
        ),
        (
            "日期倒置",
            "reversed-range",
            json!({"export_type": "daily_orders", "filters": {"date_from": date, "date_to": opening}}),
        ),
        (
            "未知类型",
            "unknown-type",
            json!({"export_type": "unknown", "filters": valid_filters}),
        ),
        (
            "仓库非法",
            "bad-warehouse",
            json!({"export_type": "daily_orders", "filters": {"date_from": date, "date_to": date, "warehouse_id": 0}}),
        ),
    ] {
        let (status, resp) = post(
            &fx.router,
            "/api/v1/admin/export-jobs",
            &fx.exporter,
            Some(&format!("ex-bad-{key_label}-{tag}")),
            Some(body),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} 应 422：{resp}"
        );
    }

    // 创建导出（成本可见）→ 201 pending；同键重放 200 同一 job_no；同键异参 409
    let create_key = format!("ex-create-{tag}");
    let (status, job) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter,
        Some(&create_key),
        Some(json!({"export_type": "daily_orders", "filters": valid_filters})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建导出任务失败：{job}");
    let job_no = job["job_no"].as_str().expect("job_no").to_owned();
    assert!(job_no.starts_with("EX"), "job_no 应以 EX 开头：{job_no}");
    assert_eq!(job["export_type"], "daily_orders");
    assert_eq!(job["status"], "pending");
    assert!(job["file_id"].is_null());
    assert_eq!(job["row_count"], 0);
    assert_eq!(job["attempts"], 0);
    assert_eq!(job["filters"]["warehouse_id"], warehouse);
    assert_eq!(
        audit_count(&fx, "export.created", "job_no", &job_no).await,
        1,
        "应写 export.created 审计"
    );
    let (status, replay) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter,
        Some(&create_key),
        Some(json!({"export_type": "daily_orders", "filters": valid_filters})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replay}");
    assert_eq!(replay["job_no"], job_no);
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter,
        Some(&create_key),
        Some(
            json!({"export_type": "daily_orders", "filters": {"date_from": date, "date_to": date}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409");
    let jobs_with_no: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM export_jobs WHERE job_no = $1")
            .bind(&job_no)
            .fetch_one(&fx.pool)
            .await
            .expect("统计任务");
    assert_eq!(jobs_with_no, 1);

    // 无成本权限导出（daily_stock，cost_visible=false）
    let (status, job2) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter2,
        Some(&format!("ex-create2-{tag}")),
        Some(json!({
            "export_type": "daily_stock",
            "filters": {"date_from": opening, "date_to": date, "warehouse_id": warehouse},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建日库存导出失败：{job2}");
    let job2_no = job2["job_no"].as_str().expect("job2_no").to_owned();

    // 列表与详情：仅本人可见
    let (status, list) = get(
        &fx.router,
        "/api/v1/admin/export-jobs?export_type=daily_orders",
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "导出列表失败：{list}");
    assert!(
        list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["job_no"] == job_no.as_str()),
        "本人列表应包含自己的任务"
    );
    let (status, other_list) = get(
        &fx.router,
        "/api/v1/admin/export-jobs?export_type=daily_orders",
        &fx.exporter2,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "他人导出列表失败：{other_list}");
    assert!(
        !other_list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["job_no"] == job_no.as_str()),
        "列表仅显示本人创建的任务"
    );
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{detail}");
    assert_eq!(detail["status"], "pending");
    let (status, forbidden) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}"),
        &fx.exporter2,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "非创建人详情应 403：{forbidden}"
    );
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/EX-NOT-EXIST-{tag}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在任务应 404");
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/export-jobs?status=queued",
        &fx.exporter,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法状态筛选应 422"
    );

    // 未完成的 pending 任务不可重试（仅 failed 可重试）
    let (status, retry_pending) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}/retry"),
        &fx.exporter,
        Some(&format!("retry-pending-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "pending 重试应 409：{retry_pending}"
    );
    assert_eq!(retry_pending["current_status"], "pending");
    assert_eq!(retry_pending["allowed_actions"], json!([]));

    // worker 处理：两个任务成功，产物为私有文件
    process_exports(&fx, &[job_no.clone(), job2_no.clone()]).await;
    let (status, done) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "完成后详情失败：{done}");
    assert_eq!(done["status"], "succeeded");
    assert_eq!(done["row_count"], 1);
    assert_eq!(done["attempts"], 1);
    assert!(done["error"].is_null());
    assert!(done["started_at"].is_string());
    assert!(done["finished_at"].is_string());
    let file_id = done["file_id"].as_i64().expect("file_id");
    assert!(
        audit_count(&fx, "export.succeeded", "job_no", &job_no).await >= 1,
        "应写 export.succeeded 审计"
    );
    let (status, done2) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job2_no}"),
        &fx.exporter, // 非创建人即使有权限也 403
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非创建人详情应 403：{done2}");
    let (status, done2) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job2_no}"),
        &fx.exporter2,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建人查看日库存导出失败：{done2}");
    assert_eq!(done2["status"], "succeeded");
    assert_eq!(done2["row_count"], 2);
    let file2_id = done2["file_id"].as_i64().expect("file2_id");

    // 文件元信息：私有 + text/csv + 创建人
    let meta: (String, String, i64, String) =
        sqlx::query_as("SELECT visibility, mime, size_bytes, sha256 FROM files WHERE id = $1")
            .bind(file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查导出文件");
    assert_eq!(meta.0, "private");
    assert_eq!(meta.1, "text/csv");
    assert!(meta.2 > 0);
    assert_eq!(meta.3.len(), 64);

    // 下载鉴权：匿名 401 / 非创建人 403 / 创建人 200
    let (status, _, body) = download(&fx.router, file_id, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名下载应 401");
    assert!(
        !String::from_utf8_lossy(&body).contains("business_date,"),
        "匿名下载不得返回文件内容"
    );
    let (status, _, body) = download(&fx.router, file_id, Some(&fx.exporter2)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非创建人下载应 403");
    assert!(
        !String::from_utf8_lossy(&body).contains("business_date,"),
        "非创建人下载不得返回文件内容"
    );
    let (status, content_type, csv_bytes) = download(&fx.router, file_id, Some(&fx.exporter)).await;
    assert_eq!(status, StatusCode::OK, "创建人下载应 200");
    assert!(
        content_type
            .as_deref()
            .unwrap_or_default()
            .contains("text/csv"),
        "Content-Type 应为 text/csv：{content_type:?}"
    );
    let csv = String::from_utf8(csv_bytes).expect("CSV 应为 UTF-8");
    let mut lines = csv.lines();
    assert_eq!(
        lines.next(),
        Some(
            "business_date,warehouse_code,warehouse_name,order_count,gross_amount_cent,discount_cent,net_received_cent,refund_cent,sale_cost,gross_profit"
        )
    );
    let data_line = lines.next().expect("数据行");
    let expected_quoted_name = format!("\"'+A1,{}东区\"", short_tag(&tag));
    assert!(
        data_line.contains(&expected_quoted_name),
        "仓库名首字符 + 应前置 ' 且含逗号用引号包裹（不二次转义）：{data_line}"
    );
    assert!(
        !data_line.contains("\"\"'+A1"),
        "仓库名不得出现双重转义：{data_line}"
    );
    let fields = parse_csv_line(data_line);
    assert_eq!(fields.len(), 10);
    assert_eq!(fields[0], date);
    assert_eq!(
        fields[1],
        format!("'=1+1{}", short_tag(&tag)),
        "编码首字符 = 应前置 '"
    );
    assert_eq!(
        fields[2],
        format!("'+A1,{}东区", short_tag(&tag)),
        "名称首字符 + 应前置 '（含逗号仍为一个字段）"
    );
    assert_eq!(fields[3], "1");
    assert_eq!(fields[4], "57600");
    assert_eq!(fields[5], "9600");
    assert_eq!(fields[6], "38400");
    assert_eq!(fields[7], "9600");
    assert_eq!(
        norm_decimal(&Value::String(fields[8].clone())),
        "312",
        "CSV 销售成本"
    );
    assert_eq!(
        norm_decimal(&Value::String(fields[9].clone())),
        "72",
        "CSV 毛利"
    );
    assert!(lines.next().is_none(), "不应有多余数据行");

    // 无成本权限的导出：成本列为空
    let (status, _, stock_bytes) = download(&fx.router, file2_id, Some(&fx.exporter2)).await;
    assert_eq!(status, StatusCode::OK, "日库存导出下载失败");
    let (status, _, _) = download(&fx.router, file2_id, Some(&fx.exporter)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "他人导出文件不可下载");
    let stock_csv = String::from_utf8(stock_bytes).expect("CSV 应为 UTF-8");
    let mut stock_lines = stock_csv.lines();
    assert_eq!(
        stock_lines.next(),
        Some(
            "business_date,warehouse_code,warehouse_name,in_qty,out_qty,net_qty,closing_qty,closing_cost_value"
        )
    );
    let stock_latest = parse_csv_line(stock_lines.next().expect("日库存数据行 1"));
    assert_eq!(stock_latest.len(), 8);
    assert_eq!(stock_latest[0], date);
    assert_eq!(stock_latest[1], format!("'=1+1{}", short_tag(&tag)));
    assert_eq!(stock_latest[2], format!("'+A1,{}东区", short_tag(&tag)));
    assert_eq!(stock_latest[3], "0");
    assert_eq!(stock_latest[4], "10");
    assert_eq!(stock_latest[5], "-10", "数字列负值不得前置 '");
    assert_eq!(stock_latest[6], "92");
    assert_eq!(stock_latest[7], "", "无成本权限导出成本列应为空");
    let stock_first = parse_csv_line(stock_lines.next().expect("日库存数据行 2"));
    assert_eq!(stock_first[0], opening);
    assert_eq!(stock_first[1], format!("'=1+1{}", short_tag(&tag)));
    assert_eq!(stock_first[2], format!("'+A1,{}东区", short_tag(&tag)));
    assert_eq!(stock_first[3], "104");
    assert_eq!(stock_first[4], "2");
    assert_eq!(stock_first[5], "102");
    assert_eq!(stock_first[6], "102");
    assert_eq!(stock_first[7], "");
    assert!(stock_lines.next().is_none());

    // 已成功任务再重试：409 且不产生新产物
    let file_count_before: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key LIKE $1")
            .bind(format!("export/{job_no}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计导出文件");
    let (status, retry_done) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}/retry"),
        &fx.exporter,
        Some(&format!("retry-done-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "成功任务重试应 409：{retry_done}"
    );
    assert_eq!(retry_done["current_status"], "succeeded");
    assert_eq!(retry_done["allowed_actions"], json!([]));
    let file_count_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key LIKE $1")
            .bind(format!("export/{job_no}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计导出文件");
    assert_eq!(file_count_before, 1);
    assert_eq!(file_count_after, 1, "重试不得重复产物");

    // 失败重试：种一条 failed 任务（合法筛选）→ 缺键 422 → 非创建人 403 → 重试成功且仅一份产物
    let failed_no = format!("EXFAIL{}", short_tag(&tag));
    let failed_id: i64 = sqlx::query_scalar(
        "INSERT INTO export_jobs
           (job_no, export_type, filters, cost_visible, status, error, attempts, created_by,
            started_at, finished_at)
         VALUES ($1, 'daily_orders', $2, true, 'failed', '模拟导出失败', 1, $3, now(), now())
         RETURNING id",
    )
    .bind(&failed_no)
    .bind(&valid_filters)
    .bind(fx.exporter_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种失败任务");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{failed_no}/retry"),
        &fx.exporter,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重试缺幂等键应 422"
    );
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{failed_no}/retry"),
        &fx.exporter2,
        Some(&format!("retry-other-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非创建人重试应 403");
    let retry_key = format!("retry-failed-{tag}");
    let (status, retried) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{failed_no}/retry"),
        &fx.exporter,
        Some(&retry_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "失败任务重试失败：{retried}");
    assert_eq!(retried["job_no"], failed_no);
    assert_eq!(retried["status"], "pending");
    assert!(retried["error"].is_null());
    assert!(retried["finished_at"].is_null());
    assert_eq!(retried["attempts"], 1);
    assert_eq!(
        audit_count(&fx, "export.retried", "job_no", &failed_no).await,
        1,
        "应写 export.retried 审计"
    );
    let failed_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'export.retried' AND object_type = 'export_job' AND object_id = $1",
    )
    .bind(failed_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查重试审计");
    assert_eq!(failed_audit, 1);
    process_exports(&fx, &[failed_no.clone()]).await;
    let (status, retried_done) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{failed_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重试后详情失败：{retried_done}");
    assert_eq!(retried_done["status"], "succeeded");
    assert_eq!(retried_done["attempts"], 2);
    assert_eq!(retried_done["row_count"], 1);
    assert!(retried_done["file_id"].as_i64().is_some());
    let failed_files: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key LIKE $1")
            .bind(format!("export/{failed_no}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计重试产物");
    assert_eq!(failed_files, 1, "重试成功后仅一份产物");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{failed_no}/retry"),
        &fx.exporter,
        Some(&format!("retry-again-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "成功后再重试应 409");
    let failed_files_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key LIKE $1")
            .bind(format!("export/{failed_no}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计重试产物");
    assert_eq!(failed_files_after, 1, "重复重试不得新增产物");

    // 真实失败路径：worker 处理坏筛选任务 → failed（error 非空、无文件）；重试仍失败且不产生产物
    let bad_no = format!("EXBAD{}", short_tag(&tag));
    sqlx::query(
        "INSERT INTO export_jobs (job_no, export_type, filters, cost_visible, created_by)
         VALUES ($1, 'daily_orders', '{}'::jsonb, true, $2)",
    )
    .bind(&bad_no)
    .bind(fx.exporter_user_id)
    .execute(&fx.pool)
    .await
    .expect("种坏筛选任务");
    process_exports(&fx, &[bad_no.clone()]).await;
    let (status, bad_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{bad_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "失败任务详情失败：{bad_detail}");
    assert_eq!(bad_detail["status"], "failed");
    assert!(
        bad_detail["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "失败任务应带非空 error：{bad_detail}"
    );
    assert!(bad_detail["file_id"].is_null());
    assert_eq!(bad_detail["row_count"], 0);
    let (status, retried_bad) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{bad_no}/retry"),
        &fx.exporter,
        Some(&format!("retry-bad-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "坏筛选任务重试应进入 pending：{retried_bad}"
    );
    assert_eq!(retried_bad["status"], "pending");
    process_exports(&fx, &[bad_no.clone()]).await;
    let (status, bad_again) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{bad_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bad_again["status"], "failed");
    assert_eq!(bad_again["attempts"], 2);
    assert!(
        bad_again["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    let bad_files: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key LIKE $1")
            .bind(format!("export/{bad_no}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计坏任务产物");
    assert_eq!(bad_files, 0, "失败任务不得产生文件");

    // 导出任务文件 created_by 为任务创建人（用于下载鉴权）
    let owner: Option<i64> = sqlx::query_scalar("SELECT created_by FROM files WHERE id = $1")
        .bind(file_id)
        .fetch_one(&fx.pool)
        .await
        .expect("查文件创建人");
    assert_eq!(owner, Some(fx.exporter_user_id));
}

/// 种一条 `running` 导出任务（模拟认领后进程崩溃：`processing_at` 为 N 分钟前）。
async fn seed_running_export_job(
    fx: &Fixture,
    job_no: &str,
    filters: &Value,
    attempts: i32,
    minutes_ago: i32,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO export_jobs
           (job_no, export_type, filters, cost_visible, status, attempts, created_by,
            started_at, processing_at, updated_at, created_at)
         VALUES ($1, 'daily_orders', $2, true, 'running', $3, $4,
                 now() - ($5::int * interval '1 minute'),
                 now() - ($5::int * interval '1 minute'),
                 now() - ($5::int * interval '1 minute'),
                 now() - ($5::int * interval '1 minute'))
         RETURNING id",
    )
    .bind(job_no)
    .bind(filters)
    .bind(attempts)
    .bind(fx.exporter_user_id)
    .bind(minutes_ago)
    .fetch_one(&fx.pool)
    .await
    .expect("种 running 导出任务")
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u207b_export_stale_reclaim_attempts_cap_and_no_duplicate_artifacts() {
    let tag = format!("m504e{}", run_suffix());
    let fx = fixture(&tag, 12).await;
    let date = fx.order_date.to_string();
    let warehouse = fx.warehouse_id;
    let tiny = short_tag(&tag).to_owned();
    let (status, rebuilt) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.manager,
        Some(&format!("rb-stale-{tag}")),
        Some(json!({"report_type": "daily_orders", "date_from": date, "date_to": date})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "准备报表数据失败：{rebuilt}");
    let filters = json!({"date_from": date, "date_to": date, "warehouse_id": warehouse});

    // ① 认领后崩溃（attempts=1、20 分钟前）且磁盘留有上次未提交的孤儿产物；
    // ② 超限（attempts=3 已达上限、20 分钟前）；
    // ③ 处理中（5 分钟前，600 秒阈值内不应被回收，60 秒阈值下应被回收）。
    let recover_no = format!("EXRECOVER{tiny}");
    let limit_no = format!("EXLIMIT{tiny}");
    let fresh_no = format!("EXFRESH{tiny}");
    seed_running_export_job(&fx, &recover_no, &filters, 1, 20).await;
    seed_running_export_job(&fx, &limit_no, &filters, 3, 20).await;
    seed_running_export_job(&fx, &fresh_no, &filters, 1, 5).await;
    let storage = std::env::var("FILE_STORAGE_DIR").expect("FILE_STORAGE_DIR 必填");
    let orphan_path = std::path::Path::new(&storage).join(format!("export/{recover_no}.csv"));
    std::fs::create_dir_all(orphan_path.parent().expect("父目录")).expect("建导出目录");
    std::fs::write(&orphan_path, b"orphan-from-crashed-run\n").expect("写崩溃残留产物");

    // 长阈值（600 秒，同默认）：回收 20 分钟前的两条；5 分钟前的不回收。
    let long_policy = fx.state.report_workflow().with_export_policy(600, 3);
    let reclaimed = long_policy
        .reclaim_stale_export_jobs(20)
        .await
        .expect("超时回收");
    assert!(reclaimed >= 2, "应至少回收两条超时任务：{reclaimed}");
    let recover_status: String =
        sqlx::query_scalar("SELECT status FROM export_jobs WHERE job_no = $1")
            .bind(&recover_no)
            .fetch_one(&fx.pool)
            .await
            .expect("查恢复任务状态");
    assert_eq!(recover_status, "pending", "未达上限应回收为 pending");
    assert_eq!(
        audit_count(&fx, "export.reclaimed", "job_no", &recover_no).await,
        1,
        "回收为 pending 应写 export.reclaimed 审计"
    );
    let limit_status: String = sqlx::query_scalar(
        "SELECT status || '|' || COALESCE(error, '') || '|' || (finished_at IS NOT NULL)::text
           FROM export_jobs WHERE job_no = $1",
    )
    .bind(&limit_no)
    .fetch_one(&fx.pool)
    .await
    .expect("查超限任务状态");
    assert!(
        limit_status.starts_with("failed|") && limit_status.ends_with("|true"),
        "达到上限应回收为 failed 且写 error/finished_at：{limit_status}"
    );
    let limit_error = limit_status
        .split('|')
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    assert!(!limit_error.is_empty(), "failed 必须带非空 error");
    assert_eq!(
        audit_count(&fx, "export.failed", "job_no", &limit_no).await,
        1,
        "超限回收转 failed 应写终态审计 export.failed"
    );
    let fresh_status: String =
        sqlx::query_scalar("SELECT status FROM export_jobs WHERE job_no = $1")
            .bind(&fresh_no)
            .fetch_one(&fx.pool)
            .await
            .expect("查处理中任务状态");
    assert_eq!(fresh_status, "running", "600 秒阈值内不得回收 5 分钟前任务");

    // 超限终态：详情可查 failed（attempts=3、error 非空、无 file_id）；人工重试被 409 拒绝且不产生产物。
    let (status, limit_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{limit_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "超限任务详情失败：{limit_detail}");
    assert_eq!(limit_detail["status"], "failed");
    assert_eq!(limit_detail["attempts"], 3);
    assert!(
        limit_detail["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert!(limit_detail["file_id"].is_null());
    let (status, retry_limit) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{limit_no}/retry"),
        &fx.exporter,
        Some(&format!("retry-limit-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "达到最大尝试次数的 failed 任务重试应 409：{retry_limit}"
    );
    assert_eq!(retry_limit["current_status"], "failed");
    assert_eq!(retry_limit["allowed_actions"], json!([]));
    assert_eq!(
        audit_count(&fx, "export.retried", "job_no", &limit_no).await,
        0,
        "被拒绝的重试不得写 export.retried 审计"
    );
    let limit_files: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key LIKE $1")
            .bind(format!("export/{limit_no}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计超限任务产物");
    assert_eq!(limit_files, 0, "超限 failed 不得产生文件");

    // 短阈值（60 秒，N 可配）：5 分钟前任务此时视为超时并回收为 pending。
    let short_policy = fx.state.report_workflow().with_export_policy(60, 3);
    let reclaimed2 = short_policy
        .reclaim_stale_export_jobs(20)
        .await
        .expect("短阈值回收");
    assert!(reclaimed2 >= 1, "短阈值应回收处理中任务：{reclaimed2}");
    let fresh_after: String =
        sqlx::query_scalar("SELECT status FROM export_jobs WHERE job_no = $1")
            .bind(&fresh_no)
            .fetch_one(&fx.pool)
            .await
            .expect("查短阈值回收后状态");
    assert_eq!(fresh_after, "pending");
    assert_eq!(
        audit_count(&fx, "export.reclaimed", "job_no", &fresh_no).await,
        1
    );

    // 重启后 worker 认领 pending 并成功：恢复任务 attempts=2、生成产物并覆盖崩溃残留文件；
    // 再次回收/处理不重复生成产物。
    process_exports(&fx, &[recover_no.clone(), fresh_no.clone()]).await;
    let (status, recover_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{recover_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "恢复任务详情失败：{recover_detail}");
    assert_eq!(recover_detail["status"], "succeeded");
    assert_eq!(recover_detail["attempts"], 2);
    assert_eq!(recover_detail["row_count"], 1);
    let recovered_file_id = recover_detail["file_id"]
        .as_i64()
        .expect("恢复任务应生成文件");
    assert!(
        audit_count(&fx, "export.succeeded", "job_no", &recover_no).await >= 1,
        "恢复成功后应写 export.succeeded 审计"
    );
    let (status, fresh_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{fresh_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "处理中任务恢复详情失败：{fresh_detail}"
    );
    assert_eq!(fresh_detail["status"], "succeeded");
    assert_eq!(fresh_detail["attempts"], 2);
    let recover_files: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key = $1")
            .bind(format!("export/{recover_no}.csv"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计恢复任务产物行");
    assert_eq!(recover_files, 1, "回收恢复后仅一份库内产物");
    let disk = std::fs::read(&orphan_path).expect("读恢复后的产物文件");
    let disk_text = String::from_utf8(disk).expect("产物应为 UTF-8");
    assert!(
        disk_text.starts_with("business_date,warehouse_code,warehouse_name,"),
        "恢复后应覆盖崩溃残留为有效 CSV：{disk_text}"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT storage_key FROM files WHERE id = $1")
            .bind(recovered_file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查产物存储键"),
        format!("export/{recover_no}.csv")
    );

    let _ = long_policy
        .run_pending_export_jobs_once(20)
        .await
        .expect("重复 worker 批次");
    let _ = long_policy
        .reclaim_stale_export_jobs(20)
        .await
        .expect("重复回收");
    let (status, after_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{recover_no}"),
        &fx.exporter,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after_detail["status"], "succeeded");
    assert_eq!(after_detail["attempts"], 2, "终态任务不得被再次认领");
    assert_eq!(after_detail["file_id"], recovered_file_id);
    let recover_files_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE storage_key = $1")
            .bind(format!("export/{recover_no}.csv"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计重复处理后产物行");
    assert_eq!(recover_files_after, 1, "重复回收/处理不得重复生成产物");
}
