//! M4-09 门禁 B1：G1 对账历史可复现 / G2 结算付款记录 / G3 台账接入（真库）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//! FILE_STORAGE_DIR=/tmp/b2b-files-m409 \
//!   cargo test -p b2b-app --test m4_09_finance_gates -- --nocapture
//! ```
//! 未设置 `B2B_TEST_DATABASE_URL` 时整条测试跳过；上传相关用例另需 `FILE_STORAGE_DIR`。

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

const PASSWORD: &str = "M4-09F-pass";

/// 上传用例串行（共享存储目录与 `files` 计数）。
static UPLOAD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    courier_id: i64,
    salesperson_id: i64,
    finance: String,
    finance_user_id: i64,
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

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("构造请求");
    send(router, request).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
) -> (String, i64, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("M4-09F-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_09f_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_09f_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST09F{suffix}{tag}"))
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
    (login_name, user_id, identity_id)
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/staff/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"login_name": login_name, "password": PASSWORD}).to_string(),
        ))
        .expect("构造请求");
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn fixture(tag: &str) -> Option<Fixture> {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            return None;
        }
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4-09F 仓', false) RETURNING id",
    )
    .bind(format!("M4W9F{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    let (finance_login, finance_user_id, _finance_identity_id) = add_staff(
        &pool,
        tag,
        "fin",
        vec![
            "finance.reconcile".to_owned(),
            "commission.settle".to_owned(),
            "delivery_fee.settle".to_owned(),
            "export.execute".to_owned(),
            "collection.confirm".to_owned(),
            "refund.execute".to_owned(),
            "order.view".to_owned(),
            "file.upload".to_owned(),
        ],
    )
    .await;

    let level_id: i64 =
        sqlx::query_scalar("INSERT INTO customer_levels (name) VALUES ($1) RETURNING id")
            .bind(format!("M4-09F 等级{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种等级");
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_09f_customer_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("KH09F{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
         VALUES ($1, $2, $3, '客户甲', '13900009999', 'approved') RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(level_id)
    .bind(format!("M4-09F 公司{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_09f_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("PS09F{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(format!("M4-09F 配送员{tag}"))
    .bind(format!("138{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员档案");

    // 业务员身份（提成结算对象；独立用户，避免与财务员工的 (user_id, kind) 唯一键冲突）。
    let salesperson_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_09f_sales_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种业务员用户");
    let salesperson_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(salesperson_user_id)
    .bind(format!("YW09F{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种业务员身份");

    let finance = staff_login(&router, &finance_login).await;

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        courier_id,
        salesperson_id,
        finance,
        finance_user_id,
    })
}

/// 种一张已完成订单 + 配送任务（不建代收行），返回（订单 id、任务 id、任务号）。
async fn seed_order_with_task(fx: &Fixture, suffix: &str) -> (i64, i64, String) {
    let order_no = format!("XS2026{}{suffix}", fx.tag);
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 52000, 52000, now() + interval '1 day') RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent, collected_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3,
                 (SELECT user_id FROM identities WHERE id =
                    (SELECT identity_id FROM customers WHERE id = $3)),
                 'self', $4, 'cod', 'completed', 52000, 52000, 0, 52000,
                 '客户甲', '13900009999', 'M4-09F 地址')
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单");
    let task_no = format!("PS2026{}{suffix}", fx.tag);
    let task_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks
           (task_no, order_id, warehouse_id, status, courier_id, signed_at,
            delivery_fee_cent, collected_cent)
         VALUES ($1, $2, $3, 'completed', $4, now(), 3000, 52000) RETURNING id",
    )
    .bind(&task_no)
    .bind(order_id)
    .bind(fx.warehouse_id)
    .bind(fx.courier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种配送任务");
    (order_id, task_id, task_no)
}

/// G1：同一历史期间连续两次对账结果一致；期间外新增流水不影响历史期间；响应带台账覆盖起点。
#[tokio::test]
async fn g1_historical_period_reconciliation_is_stable_and_states_coverage() {
    let tag = format!("m409fg1{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_id, task_id, task_no) = seed_order_with_task(&fx, "g1").await;

    // 历史期间（2026-11）的台账行 + 一条今天的新流水（不得影响历史期间）。
    sqlx::query(
        "INSERT INTO cash_ledger_entries
           (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
            business_date, occurred_at, kind, direction, amount_cent,
            source_type, source_no, event_key, note)
         VALUES
           ('courier', $1, $2, $3, $4, $5, DATE '2026-11-05', TIMESTAMPTZ '2026-11-05 10:00:00+08',
            'collected', 'in', 52000, 'cash_collection', $6, $7, 'G1 夹具：签收代收'),
           ('courier', $1, $2, $3, $4, $5, DATE '2026-11-06', TIMESTAMPTZ '2026-11-06 10:00:00+08',
            'remitted', 'out', -30000, 'cash_collection', $6, $8, 'G1 夹具：已确认交款'),
           ('customer', NULL, $2, $3, NULL, $5, DATE '2026-11-05', TIMESTAMPTZ '2026-11-05 09:00:00+08',
            'payment', 'in', 9000, 'payment', $9, $10, 'G1 夹具：在线收款'),
           ('customer', NULL, $2, $3, NULL, $5, CURRENT_DATE, now(),
            'payment', 'in', 1000, 'payment', $9, $11, 'G1 夹具：今天的新收款')",
    )
    .bind(fx.courier_id)
    .bind(fx.customer_id)
    .bind(order_id)
    .bind(task_id)
    .bind(fx.warehouse_id)
    .bind(&task_no)
    .bind(format!("g1:collected:{tag}"))
    .bind(format!("g1:remitted:{tag}"))
    .bind(format!("ZF2026{tag}"))
    .bind(format!("g1:payment:{tag}"))
    .bind(format!("g1:payment-today:{tag}"))
    .execute(&fx.pool)
    .await
    .expect("种台账行");

    let customers_uri = format!(
        "/api/v1/admin/reconciliations/customers?subject_id={}&period_start=2026-11-01&period_end=2026-11-30",
        fx.customer_id
    );
    let couriers_uri = format!(
        "/api/v1/admin/reconciliations/couriers?subject_id={}&period_start=2026-11-01&period_end=2026-11-30",
        fx.courier_id
    );

    let (status, first) = call(
        &fx.router,
        Method::GET,
        &customers_uri,
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户对账失败：{first}");
    let (status, second) = call(
        &fx.router,
        Method::GET,
        &customers_uri,
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        first["items"], second["items"],
        "同一历史期间两次对账必须一致"
    );
    assert_eq!(first["items"][0]["paid_cent"], 39_000);
    assert_eq!(first["items"][0]["refunded_cent"], 0);
    assert_eq!(first["items"][0]["net_paid_cent"], 39_000);
    assert_eq!(
        first["ledger"]["backfilled"], true,
        "响应必须说明台账覆盖起点"
    );
    assert!(
        first["ledger"]["covered_from"].is_string(),
        "覆盖起点必须可见：{}",
        first["ledger"]
    );
    // 复评 P2：显式布尔——历史期间早于覆盖起点，period_covered=false（覆盖起点外明确标识）。
    assert_eq!(first["ledger"]["period_covered"], false);
    // 期间起点取覆盖起点所在业务日的次日（起点晚于覆盖起点）→ period_covered=true。
    let covered_from = chrono::DateTime::parse_from_rfc3339(
        first["ledger"]["covered_from"].as_str().expect("覆盖起点"),
    )
    .expect("解析覆盖起点")
    .with_timezone(&chrono::Utc);
    let next_day = (covered_from.date_naive() + chrono::Duration::days(2))
        .format("%Y-%m-%d")
        .to_string();
    let (status, covered) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/reconciliations/customers?subject_id={}&period_start={next_day}&period_end={next_day}",
            fx.customer_id
        ),
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "覆盖起点之后的期间对账失败：{covered}"
    );
    assert_eq!(
        covered["ledger"]["period_covered"], true,
        "期间起点不早于覆盖起点时必须为 true"
    );

    let (status, courier_first) = call(
        &fx.router,
        Method::GET,
        &couriers_uri,
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员对账失败：{courier_first}");
    let (status, courier_second) = call(
        &fx.router,
        Method::GET,
        &couriers_uri,
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        courier_first["items"], courier_second["items"],
        "同一历史期间两次对账必须一致"
    );
    let row = &courier_first["items"][0];
    assert_eq!(row["collected_cent"], 52_000);
    assert_eq!(row["remitted_cent"], 30_000);
    assert_eq!(row["refund_offset_cent"], 0);
    assert_eq!(row["settlement_paid_cent"], 0);
    assert_eq!(row["outstanding_cent"], 22_000);

    // 期间外再新增一条流水：历史期间结果不得变化。
    sqlx::query(
        "INSERT INTO cash_ledger_entries
           (subject_type, customer_id, order_id, warehouse_id, business_date, occurred_at,
            kind, direction, amount_cent, source_type, source_no, event_key, note)
         VALUES ('customer', $1, $2, $3, CURRENT_DATE, now(), 'payment', 'in', 700,
                 'payment', $4, $5, 'G1 夹具：期间外新增')",
    )
    .bind(fx.customer_id)
    .bind(order_id)
    .bind(fx.warehouse_id)
    .bind(format!("ZF2026{tag}b"))
    .bind(format!("g1:payment-today2:{tag}"))
    .execute(&fx.pool)
    .await
    .expect("补种台账行");

    let (status, third) = call(
        &fx.router,
        Method::GET,
        &customers_uri,
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        first["items"], third["items"],
        "历史期间重跑结果必须稳定（不受期间外新流水影响）"
    );
}

/// G3：台账写入与业务写入同事务——台账追加失败时，业务写入必须一并回滚。
#[tokio::test]
async fn g3_ledger_write_rolls_back_with_business_write() {
    let tag = format!("m409fg3a{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_id, task_id, task_no) = seed_order_with_task(&fx, "g3a").await;
    let collection_id: i64 = sqlx::query_scalar(
        "INSERT INTO cash_collections (task_id, receivable_cent, confirmed_cent, status)
         VALUES ($1, 52000, 0, 'pending') RETURNING id",
    )
    .bind(task_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种代收行");

    // 预置一条占位台账行，事件键与本次交款确认将要追加的完全一致 → 唯一索引冲突。
    let key = format!("confirm-rollback-{tag}");
    let event_key = format!("collection:{collection_id}:{key}");
    sqlx::query(
        "INSERT INTO cash_ledger_entries
           (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
            business_date, occurred_at, kind, direction, amount_cent,
            source_type, source_no, event_key, note)
         VALUES ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(),
                 'adjustment', 'out', -1, 'manual', $6, $7, 'G3 夹具：占用事件键')",
    )
    .bind(fx.courier_id)
    .bind(fx.customer_id)
    .bind(order_id)
    .bind(task_id)
    .bind(fx.warehouse_id)
    .bind(&task_no)
    .bind(&event_key)
    .execute(&fx.pool)
    .await
    .expect("预置冲突台账行");

    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.finance,
        Some(&key),
        Some(json!({"amount_cent": 10_000})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "台账唯一索引冲突应让整个资金事务失败：{body}"
    );

    let confirmed: i64 =
        sqlx::query_scalar("SELECT confirmed_cent FROM cash_collections WHERE id = $1")
            .bind(collection_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读代收行");
    assert_eq!(confirmed, 0, "业务写入必须随台账失败一并回滚");
    let rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cash_ledger_entries WHERE event_key = $1")
            .bind(&event_key)
            .fetch_one(&fx.pool)
            .await
            .expect("读台账行数");
    assert_eq!(rows, 1, "不得留下第二条台账行");
}

/// G3：交款确认成功后，台账行可追溯到源单据（`source_type` / `source_id` / `source_no`）。
#[tokio::test]
async fn g3_ledger_rows_are_traceable_to_source_documents() {
    let tag = format!("m409fg3b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_id, task_id, task_no) = seed_order_with_task(&fx, "g3b").await;
    let collection_id: i64 = sqlx::query_scalar(
        "INSERT INTO cash_collections (task_id, receivable_cent, confirmed_cent, status)
         VALUES ($1, 52000, 0, 'pending') RETURNING id",
    )
    .bind(task_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种代收行");

    let key = format!("confirm-trace-{tag}");
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.finance,
        Some(&key),
        Some(json!({"amount_cent": 12_000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "交款确认失败：{body}");
    assert_eq!(body["confirmed_cent"], 12_000);

    // 台账行：主体=配送员、方向 out、金额 -12000，且能 join 回源单据。
    let row: (String, String, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT e.source_type, e.source_no, e.amount_cent, e.courier_id, e.order_id, c.id
           FROM cash_ledger_entries e
           JOIN cash_collections c ON c.id = e.source_id
          WHERE e.kind = 'remitted' AND e.source_type = 'cash_collection' AND c.id = $1",
    )
    .bind(collection_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读台账行");
    assert_eq!(row.0, "cash_collection");
    assert_eq!(row.1, task_no);
    assert_eq!(row.2, -12_000);
    assert_eq!(row.3, fx.courier_id);
    assert_eq!(row.4, order_id);
    assert_eq!(row.5, collection_id);

    // 同键重放不追加第二条。
    let (status, replay) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.finance,
        Some(&key),
        Some(json!({"amount_cent": 12_000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{replay}");
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_ledger_entries WHERE kind = 'remitted' AND source_id = $1",
    )
    .bind(collection_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读台账行数");
    assert_eq!(rows, 1, "重放不得二次追加台账行");
}

/// G2：结算付款记录——多次部分付款、方式/账户/凭证、幂等、重复付款提示、Σ 恒等。
#[tokio::test]
async fn g2_settlement_payments_partial_idempotent_and_duplicate_hint() {
    let tag = format!("m409fg2{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let settlement_no = format!("JS2026{tag}");
    let settlement_id: i64 = sqlx::query_scalar(
        "INSERT INTO commission_settlements
           (settlement_no, salesperson_id, period_start, period_end, status,
            accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent)
         VALUES ($1, $2, DATE '2026-11-01', DATE '2026-11-30', 'draft', 5000, 0, 0, 0, 5000)
         RETURNING id",
    )
    .bind(&settlement_no)
    .bind(fx.salesperson_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种结算单");

    let (status, confirmed) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{settlement_no}/confirm"),
        &fx.finance,
        Some(&format!("confirm-g2-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认结算失败：{confirmed}");

    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 2048, $2, $3) RETURNING id",
    )
    .bind(format!("upload/test/g2-{tag}.pdf"))
    .bind(format!("g2sha{tag}"))
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种付款凭证");

    // 复评 P2：0 元付款必须 422（接口 + 库层 CHECK amount_cent > 0）。
    let (status, zero) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{settlement_no}/pay"),
        &fx.finance,
        Some(&format!("pay-g2-zero-{tag}")),
        Some(json!({"amount_cent": 0, "method": "bank"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "0 元付款必须 422：{zero}"
    );

    // 1) 第一次部分付款（方式/账户/凭证入账）。
    let pay_uri = format!("/api/v1/admin/commission/settlements/{settlement_no}/pay");
    let body = json!({
        "amount_cent": 2000,
        "method": "bank",
        "account": "6222***0001",
        "voucher_file_id": file_id,
        "note": "第一次部分付款",
    });
    let (status, paid) = call(
        &fx.router,
        Method::POST,
        &pay_uri,
        &fx.finance,
        Some(&format!("pay-g2-a-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "付款失败：{paid}");
    assert_eq!(paid["paid_cent"], 2000);
    assert_eq!(paid["closing_unpaid_cent"], 3000);
    assert_eq!(paid["payment"]["amount_cent"], 2000);
    assert_eq!(paid["payment"]["method"], "bank");
    assert_eq!(paid["payment"]["account"], "6222***0001");
    assert_eq!(paid["payment"]["voucher_file_id"], file_id);
    assert_eq!(paid["payment"]["duplicate_suspect"], false);
    let first_payment_no = paid["payment"]["payment_no"]
        .as_str()
        .expect("付款单号")
        .to_owned();
    assert!(
        first_payment_no.starts_with("JF"),
        "付款单号前缀：{first_payment_no}"
    );
    assert_eq!(paid["payments"].as_array().map(Vec::len), Some(1));

    // 2) 同键重放：返回首次结果，不产生第二笔。
    let (status, replay) = call(
        &fx.router,
        Method::POST,
        &pay_uri,
        &fx.finance,
        Some(&format!("pay-g2-a-{tag}")),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{replay}");
    assert_eq!(replay["payment"]["payment_no"], first_payment_no.as_str());
    assert_eq!(replay["payments"].as_array().map(Vec::len), Some(1));

    // 3) 第二次部分付款：同方式 + 同金额 + 同业务日 → 重复付款提示。
    let (status, second) = call(
        &fx.router,
        Method::POST,
        &pay_uri,
        &fx.finance,
        Some(&format!("pay-g2-b-{tag}")),
        Some(json!({
            "amount_cent": 2000,
            "method": "bank",
            "account": "6222***0001",
            "voucher_file_id": file_id,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二次部分付款失败：{second}");
    assert_eq!(
        second["payment"]["duplicate_suspect"], true,
        "应提示重复付款"
    );
    assert_eq!(second["paid_cent"], 4000);
    assert_eq!(second["payments"].as_array().map(Vec::len), Some(2));

    // 4) 结清尾款。
    let (status, last) = call(
        &fx.router,
        Method::POST,
        &pay_uri,
        &fx.finance,
        Some(&format!("pay-g2-c-{tag}")),
        Some(json!({"amount_cent": 1000, "method": "cash"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "结清失败：{last}");
    assert_eq!(last["status"], "paid");
    assert_eq!(last["paid_cent"], 5000);
    assert_eq!(last["closing_unpaid_cent"], 0);

    // 5) Σ 付款记录 = paid_cent；台账 settlement_paid 合计 = -5000。
    let sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cent), 0)::bigint FROM settlement_payments
          WHERE object_type = 'commission_settlement' AND settlement_id = $1",
    )
    .bind(settlement_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读付款记录合计");
    assert_eq!(sum, 5000, "Σ 付款记录必须等于 paid_cent");
    let ledger_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cent), 0)::bigint FROM cash_ledger_entries
          WHERE kind = 'settlement_paid' AND source_type = 'commission_settlement'
            AND source_id = $1",
    )
    .bind(settlement_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读台账合计");
    assert_eq!(ledger_sum, -5000, "结算付款必须同事务追加台账");

    // 6) 已结清再付款 → 409；非法方式 → 422。
    let (status, conflict) = call(
        &fx.router,
        Method::POST,
        &pay_uri,
        &fx.finance,
        Some(&format!("pay-g2-d-{tag}")),
        Some(json!({"amount_cent": 100, "method": "bank"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复付款必须 409：{conflict}");

    let (status, invalid) = call(
        &fx.router,
        Method::POST,
        &pay_uri,
        &fx.finance,
        Some(&format!("pay-g2-e-{tag}")),
        Some(json!({"amount_cent": 100, "method": "crypto"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法付款方式必须 422：{invalid}"
    );
}

/// 同批修：上传 >6 MiB 返回 413；幂等键重放不重复落库；rename 失败不留库行与孤儿文件。
#[tokio::test]
async fn upload_413_idempotency_and_rename_failure() {
    let Ok(storage_dir) = std::env::var("FILE_STORAGE_DIR") else {
        eprintln!("跳过：未设置 FILE_STORAGE_DIR");
        return;
    };
    let _guard = UPLOAD_LOCK.lock().await;
    let tag = format!("m409fup{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let upload = |bytes: Vec<u8>, key: Option<&str>| {
        let router = fx.router.clone();
        let token = fx.finance.clone();
        let key = key.map(str::to_owned);
        async move {
            let mut builder = Request::builder()
                .method(Method::POST)
                .uri("/api/v1/files")
                .header("content-type", "application/pdf")
                .header("authorization", format!("Bearer {token}"));
            if let Some(key) = key.as_deref() {
                builder = builder.header("idempotency-key", key);
            }
            let request = builder.body(Body::from(bytes)).expect("构造上传请求");
            send(&router, request).await
        }
    };

    // 1) >6 MiB → 413（路由 body limit），不落库不落盘。
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .expect("读文件数");
    let (status, _) = upload(vec![b'%'; 7 * 1024 * 1024], None).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "超过 6 MiB 必须 413");
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .expect("读文件数");
    assert_eq!(after, before, "413 不得落库");

    // 2) 幂等键：同键同参重放首次结果；同键异参 409。
    let mut pdf = b"%PDF-1.4\n".to_vec();
    pdf.extend_from_slice(tag.as_bytes());
    let key = format!("upload-idem-{tag}");
    let (status, first) = upload(pdf.clone(), Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "上传失败：{first}");
    let (status, replay) = upload(pdf.clone(), Some(&key)).await;
    assert_eq!(status, StatusCode::CREATED, "同键重放必须成功：{replay}");
    assert_eq!(replay["id"], first["id"], "重放必须返回首次文件");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE sha256 = $1")
        .bind(first["sha256"].as_str().expect("sha256"))
        .fetch_one(&fx.pool)
        .await
        .expect("读文件行数");
    assert_eq!(rows, 1, "重放不得重复落库");

    let mut other = b"%PDF-1.4\nother".to_vec();
    other.extend_from_slice(tag.as_bytes());
    let (status, conflict) = upload(other, Some(&key)).await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参必须 409：{conflict}");

    // 3) rename 失败：把最终目录占成文件 → 入库后 promote 失败 → 回滚且不留孤儿。
    let date_dir = std::path::Path::new(&storage_dir)
        .join("upload")
        .join(chrono::Utc::now().format("%Y%m%d").to_string());
    let _ = std::fs::remove_dir_all(&date_dir);
    std::fs::create_dir_all(date_dir.parent().expect("父目录")).expect("建 upload 目录");
    std::fs::write(&date_dir, b"blocker").expect("把日期目录占成文件");

    let mut pdf2 = b"%PDF-1.4\nrename".to_vec();
    pdf2.extend_from_slice(tag.as_bytes());
    let files_before: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .expect("读文件数");
    let (status, body) = upload(pdf2, None).await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "rename 失败必须报错：{body}"
    );
    let files_after: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(&fx.pool)
        .await
        .expect("读文件数");
    assert_eq!(files_after, files_before, "rename 失败不得留库行");

    let tmp_dir = std::path::Path::new(&storage_dir).join("upload/tmp");
    let leftovers: Vec<String> = std::fs::read_dir(&tmp_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "失败后不得留临时文件：{leftovers:?}");
    let _ = std::fs::remove_file(&date_dir);
}

/// 复评 P2：`outstanding` 纳入 `opening` / `adjustment`（待上交 = 代收 − 已交 − 退款抵扣 + 期初 + 调整）。
#[tokio::test]
async fn p2_outstanding_includes_opening_and_adjustment() {
    let tag = format!("m409fout{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_id, task_id, task_no) = seed_order_with_task(&fx, "out").await;
    sqlx::query(
        "INSERT INTO cash_ledger_entries
           (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
            business_date, occurred_at, kind, direction, amount_cent,
            source_type, source_no, event_key, note)
         VALUES
           ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(), 'collected', 'in', 52000,
            'cash_collection', $6, $7, 'outstanding 夹具：代收'),
           ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(), 'remitted', 'out', -30000,
            'cash_collection', $6, $8, 'outstanding 夹具：已交'),
           ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(), 'refund_offset', 'out', -2000,
            'refund', $6, $9, 'outstanding 夹具：退款抵扣'),
           ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(), 'opening', 'in', 1000,
            'manual', $6, $10, 'outstanding 夹具：期初'),
           ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(), 'adjustment', 'out', -500,
            'manual', $6, $11, 'outstanding 夹具：调整'),
           ('courier', $1, $2, $3, $4, $5, CURRENT_DATE, now(), 'settlement_paid', 'out', -9000,
            'delivery_fee_settlement', $6, $12, 'outstanding 夹具：结算付款（不抵减）')",
    )
    .bind(fx.courier_id)
    .bind(fx.customer_id)
    .bind(order_id)
    .bind(task_id)
    .bind(fx.warehouse_id)
    .bind(&task_no)
    .bind(format!("out:collected:{tag}"))
    .bind(format!("out:remitted:{tag}"))
    .bind(format!("out:refund:{tag}"))
    .bind(format!("out:opening:{tag}"))
    .bind(format!("out:adjust:{tag}"))
    .bind(format!("out:settled:{tag}"))
    .execute(&fx.pool)
    .await
    .expect("种台账行");

    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/reconciliations/couriers?subject_id={}",
            fx.courier_id
        ),
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员对账失败：{body}");
    let row = &body["items"][0];
    assert_eq!(row["collected_cent"], 52_000);
    assert_eq!(row["remitted_cent"], 30_000);
    assert_eq!(row["refund_offset_cent"], 2_000);
    assert_eq!(
        row["settlement_paid_cent"], 9_000,
        "结算付款单列，不抵减待上交"
    );
    // 52000 − 30000 − 2000 + 1000 − 500 = 20500
    assert_eq!(row["outstanding_cent"], 20_500, "待上交必须含期初与调整");
}

/// 复评 P2：配额咨询锁——并发上传不得超配额（199 个已用 → 并发两笔只成功一笔）。
#[tokio::test]
async fn p2_upload_quota_lock_prevents_concurrent_overflow() {
    let Ok(storage_dir) = std::env::var("FILE_STORAGE_DIR") else {
        eprintln!("跳过：未设置 FILE_STORAGE_DIR");
        return;
    };
    let _guard = UPLOAD_LOCK.lock().await;
    std::fs::create_dir_all(std::path::Path::new(&storage_dir).join("upload")).expect("建存储目录");
    let tag = format!("m409fquota{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 预置 199 个 24h 内的文件（配额上限 200）。
    sqlx::query(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by, created_at)
         SELECT 'upload/seed/' || $1 || '-' || g, 'private', 'application/pdf', 1024,
                md5($1 || g), $2, now()
           FROM generate_series(1, 199) AS g",
    )
    .bind(&tag)
    .bind(fx.finance_user_id)
    .execute(&fx.pool)
    .await
    .expect("预置配额文件");

    let upload = |suffix: &str| {
        let router = fx.router.clone();
        let token = fx.finance.clone();
        let mut bytes = b"%PDF-1.4\nquota".to_vec();
        bytes.extend_from_slice(suffix.as_bytes());
        async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri("/api/v1/files")
                .header("content-type", "application/pdf")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(bytes))
                .expect("构造上传请求");
            send(&router, request).await
        }
    };

    let first = tokio::spawn(upload("a"));
    let second = tokio::spawn(upload("b"));
    let (s1, b1) = first.await.expect("并发上传 A");
    let (s2, b2) = second.await.expect("并发上传 B");
    let mut statuses = vec![s1, s2];
    statuses.sort();
    assert_eq!(
        statuses,
        vec![StatusCode::CREATED, StatusCode::UNPROCESSABLE_ENTITY],
        "并发上传必须恰好一笔成功、一笔配额拒绝：{b1} / {b2}"
    );

    let used: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM files
          WHERE created_by = $1 AND created_at >= now() - interval '24 hours'",
    )
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读配额占用");
    assert_eq!(used, 200, "24h 内文件数不得超过配额 200");
}
