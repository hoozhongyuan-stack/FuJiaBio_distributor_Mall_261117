//! B3/S13 手工入库单（真实数据库，迁移 0028）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_ci' \
//! B2B_TEST_MIGRATOR_DATABASE_URL='postgres://b2b_migrator:local_migrator@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test b3_manual_stock_in -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//!
//! 覆盖：
//! 1) 建单成功（前缀 SG）→ 确认同事务写库存余额与流水、成本等于录入单价×数量、
//!    供应商往来与 purchase_receipts 零变化；
//! 2) 成本必填 422（缺失/0/负数）字段级；金额一律分；
//! 3) 成本红线四组合（`can_view_cost` × `cost.view`）详情/列表/建单响应缺一为 null；
//! 4) 幂等重放（不重复写审计/库存/取号）与同键异体 409；重复确认 409 平铺 current_status；
//! 5) 权限 403 + `access.denied`、引导账号真实 PUT 授予、非 Staff 双层守卫；
//! 6) 审计经统一脱敏、成本键被保护集覆盖（不用 amount_cent 绕过）、无其它敏感项。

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

const PASSWORD: &str = "B3-manual-stock-in-pass";
const BUSINESS_DATE: &str = "2026-12-25";

static MANUAL_STOCK_IN_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn cleanup_database_url() -> String {
    for key in [
        "B2B_TEST_MIGRATOR_DATABASE_URL",
        "B2B_TEST_OWNER_DATABASE_URL",
    ] {
        if let Ok(url) = std::env::var(key) {
            if !url.trim().is_empty() {
                return url;
            }
        }
    }
    panic!(
        "必须设置 B2B_TEST_MIGRATOR_DATABASE_URL（迁移器/owner 连接）用于清理：\
         b2b_login 无 stock_movements/audit_logs DELETE 权限，清理会静默失败"
    );
}

fn run_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(SEQ.fetch_add(1, Ordering::Relaxed));
    let pid = u128::from(std::process::id());
    let mixed = nanos
        .wrapping_add(pid.wrapping_mul(1_000_003))
        .wrapping_add(seq.wrapping_mul(97_409));
    format!("{:012}", mixed % 1_000_000_000_000)
}

async fn send_full(
    router: &Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("路由可用");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call_with_key(router, method, uri, token, body, None).await
}

async fn call_with_key(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
    idempotency_key: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
    }
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("构造请求"),
        None => builder.body(Body::empty()).expect("构造请求"),
    };
    let (status, _headers, bytes) = send_full(router, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    role: &str,
    permissions: &[&str],
    can_view_cost: bool,
) -> (i64, i64, i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, $3, NULL) RETURNING id",
    )
    .bind(format!("B3-msi-group-{tag}-{role}"))
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("b3_msi_{tag}_{role}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b3_msi_staff_{tag}_{role}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B3MSI{tag}{role}"))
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
    (group_id, user_id, identity_id, login_name)
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let (status, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        Some(json!({"login_name": login_name, "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn denied_count(
    pool: &PgPool,
    actor_user_id: i64,
    permission: &str,
    endpoint_template: Option<&str>,
) -> i64 {
    match endpoint_template {
        Some(endpoint_template) => sqlx::query_scalar(
            "SELECT count(*)::bigint FROM audit_logs
              WHERE action = 'access.denied' AND actor_user_id = $1
                AND after_data->>'permission_code' = $2 AND after_data->>'endpoint_template' = $3",
        )
        .bind(actor_user_id)
        .bind(permission)
        .bind(endpoint_template)
        .fetch_one(pool)
        .await
        .expect("查越权审计"),
        None => sqlx::query_scalar(
            "SELECT count(*)::bigint FROM audit_logs
              WHERE action = 'access.denied' AND actor_user_id = $1
                AND after_data->>'permission_code' = $2",
        )
        .bind(actor_user_id)
        .bind(permission)
        .fetch_one(pool)
        .await
        .expect("查越权审计"),
    }
}

struct CatalogFixture {
    warehouse_id: i64,
    sku1_id: i64,
    unit1_id: i64,
    sku2_id: i64,
    unit2_id: i64,
}

async fn seed_catalog(pool: &PgPool, tag: &str) -> CatalogFixture {
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'B3 手工入库仓', false) RETURNING id",
    )
    .bind(format!("M28W{tag}"))
    .fetch_one(pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("B3手工入库分类{tag}"))
            .fetch_one(pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'B3 手工入库测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M28P{tag}"))
    .bind(category_id)
    .fetch_one(pool)
    .await
    .expect("种商品");
    let sku1_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '330ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M28S1{tag}"))
    .fetch_one(pool)
    .await
    .expect("种规格1");
    let unit1_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable, status)
         VALUES ($1, '箱', 6, 1200, true, 'on') RETURNING id",
    )
    .bind(sku1_id)
    .fetch_one(pool)
    .await
    .expect("种单位1");
    let sku2_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M28S2{tag}"))
    .fetch_one(pool)
    .await
    .expect("种规格2");
    let unit2_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable, status)
         VALUES ($1, '瓶', 1, 300, true, 'on') RETURNING id",
    )
    .bind(sku2_id)
    .fetch_one(pool)
    .await
    .expect("种单位2");
    CatalogFixture {
        warehouse_id,
        sku1_id,
        unit1_id,
        sku2_id,
        unit2_id,
    }
}

async fn cleanup(tag: &str) {
    let url = cleanup_database_url();
    let pool = PgPool::connect(&url).await.expect("连接清理库");
    let like = format!("%{tag}%");
    let warehouse_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT w.id FROM warehouses w
           LEFT JOIN manual_stock_in_orders o ON o.warehouse_id = w.id
          WHERE w.code LIKE $1 OR o.doc_no LIKE 'SG20261225%'",
    )
    .bind(&like)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();
    if !warehouse_ids.is_empty() {
        for sql in [
            "DELETE FROM stock_movements WHERE warehouse_id = ANY($1)",
            "DELETE FROM stock_balances WHERE warehouse_id = ANY($1)",
            "DELETE FROM report_daily_stock WHERE warehouse_id = ANY($1)",
            "DELETE FROM manual_stock_in_orders WHERE warehouse_id = ANY($1)",
        ] {
            sqlx::query(sql)
                .bind(&warehouse_ids)
                .execute(&pool)
                .await
                .unwrap_or_else(|err| panic!("清理夹具失败（{sql}）：{err}"));
        }
    }
    for sql in [
        "DELETE FROM idempotency_keys WHERE key LIKE $1",
        "DELETE FROM audit_logs WHERE actor_user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM sessions WHERE user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM principal_auth_version WHERE identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1 OR user_id IN
              (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1))",
        "DELETE FROM staff_credentials WHERE login_name LIKE $1",
        "DELETE FROM identities WHERE code LIKE $1 OR user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM users WHERE openid LIKE $1 OR phone LIKE $1",
        "DELETE FROM permission_groups WHERE name LIKE $1",
        "DELETE FROM sku_units WHERE sku_id IN
           (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM skus WHERE code LIKE $1",
        "DELETE FROM products WHERE code LIKE $1",
        "DELETE FROM categories WHERE name LIKE $1",
        "DELETE FROM warehouses WHERE code LIKE $1",
    ] {
        sqlx::query(sql)
            .bind(&like)
            .execute(&pool)
            .await
            .unwrap_or_else(|err| panic!("清理夹具失败（{sql}）：{err}"));
    }
    sqlx::query("DELETE FROM document_sequence WHERE prefix = 'SG' AND business_date = $1::date")
        .bind(BUSINESS_DATE)
        .execute(&pool)
        .await
        .unwrap_or_else(|err| panic!("清理取号序列失败：{err}"));
    pool.close().await;
}

async fn build_router(url: &str) -> Router {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    let adapter = Arc::new(PgAdapter::connect(url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    b2b_app::build_router(state)
}

fn create_body(
    warehouse_id: i64,
    unit1_id: i64,
    qty1: i64,
    cost1: Option<i64>,
    unit2_id: Option<(i64, i64, Option<i64>)>,
) -> Value {
    let mut items = vec![json!({
        "sku_unit_id": unit1_id,
        "qty_base": qty1,
        "unit_cost_cent": cost1,
    })];
    if let Some((unit2, qty2, cost2)) = unit2_id {
        items.push(json!({
            "sku_unit_id": unit2,
            "qty_base": qty2,
            "unit_cost_cent": cost2,
        }));
    }
    json!({
        "warehouse_id": warehouse_id,
        "business_date": BUSINESS_DATE,
        "remark": "手工入库测试",
        "items": items,
    })
}

async fn create_order(router: &Router, token: &str, key: &str, body: Value) -> (StatusCode, Value) {
    call_with_key(
        router,
        Method::POST,
        "/api/v1/admin/manual-stock-ins",
        Some(token),
        Some(body),
        Some(key),
    )
    .await
}

async fn confirm_order(
    router: &Router,
    token: &str,
    doc_no: &str,
    key: &str,
) -> (StatusCode, Value) {
    call_with_key(
        router,
        Method::POST,
        &format!("/api/v1/admin/manual-stock-ins/{doc_no}/confirm"),
        Some(token),
        None,
        Some(key),
    )
    .await
}

async fn stock_state(pool: &PgPool, warehouse_id: i64, sku_id: i64) -> (i64, String) {
    sqlx::query_as(
        "SELECT on_hand, cost_value::text FROM stock_balances
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("查库存余额")
}

async fn movement_rows(
    pool: &PgPool,
    warehouse_id: i64,
) -> Vec<(String, i64, String, String, String, i64, String, String)> {
    sqlx::query_as(
        "SELECT kind, qty_delta, unit_cost::text, amount_delta::text, ref_type, ref_id,
                ref_no, created_by::text
           FROM stock_movements
          WHERE warehouse_id = $1
          ORDER BY id",
    )
    .bind(warehouse_id)
    .fetch_all(pool)
    .await
    .expect("查库存流水")
}

async fn audit_count(pool: &PgPool, actor_user_id: i64, action: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs WHERE actor_user_id = $1 AND action = $2",
    )
    .bind(actor_user_id)
    .bind(action)
    .fetch_one(pool)
    .await
    .expect("查审计条数")
}

#[tokio::test]
#[ignore]
async fn manual_stock_in_lifecycle_stock_cost_required_idempotency_and_audit() {
    let _guard = MANUAL_STOCK_IN_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let router = build_router(&url).await;
    let fx = seed_catalog(&pool, tag).await;

    let (_group, manager_user, _identity, manager_login) = add_staff(
        &pool,
        tag,
        "manager",
        &["stock.operate", "purchase.view", "cost.view"],
        true,
    )
    .await;
    let manager_token = staff_login(&router, &manager_login).await;

    // ---- 1) 成本必填 422（缺失 / 0 / 负数，字段级）与幂等键必填 ----
    for (label, cost) in [("missing", None), ("zero", Some(0)), ("negative", Some(-1))] {
        let (status, body) = create_order(
            &router,
            &manager_token,
            &format!("msi-cost-{label}-{tag}"),
            create_body(fx.warehouse_id, fx.unit1_id, 12, cost, None),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "成本{label}应 422：{body}"
        );
        assert_eq!(body["code"], "VALIDATION_FAILED");
        assert_eq!(body["details"][0]["field"], "unit_cost_cent");
        assert_eq!(body["details"][0]["index"], 0);
    }
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/manual-stock-ins",
        Some(&manager_token),
        Some(create_body(
            fx.warehouse_id,
            fx.unit1_id,
            12,
            Some(300),
            None,
        )),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺幂等键应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "Idempotency-Key");

    // P2：remark 含 U+0000 → 422 field=remark；非法 doc_no 格式（含 %00）→ 404 且不落 SQL。
    let (status, body) = create_order(
        &router,
        &manager_token,
        &format!("msi-remark-nul-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "business_date": BUSINESS_DATE,
            "remark": "bad\u{0000}remark",
            "items": [{"sku_unit_id": fx.unit1_id, "qty_base": 1, "unit_cost_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "remark 含 NUL 应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "remark");
    for (label, method, uri) in [
        (
            "detail_nul_suffix",
            Method::GET,
            "/api/v1/admin/manual-stock-ins/SG202612250001%00".to_owned(),
        ),
        (
            "detail_nul_only",
            Method::GET,
            "/api/v1/admin/manual-stock-ins/%00".to_owned(),
        ),
        (
            "detail_bad_format",
            Method::GET,
            "/api/v1/admin/manual-stock-ins/not-a-doc".to_owned(),
        ),
        (
            "confirm_nul_suffix",
            Method::POST,
            "/api/v1/admin/manual-stock-ins/SG202612250001%00/confirm".to_owned(),
        ),
        (
            "confirm_nul_only",
            Method::POST,
            "/api/v1/admin/manual-stock-ins/%00/confirm".to_owned(),
        ),
    ] {
        let (status, body) = call_with_key(
            &router,
            method,
            &uri,
            Some(&manager_token),
            None,
            Some(&format!("msi-invalid-{label}-{tag}")),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{label} 应 404 而非 500：{body}"
        );
        assert_eq!(body["code"], "NOT_FOUND", "{label} 错误码：{body}");
    }

    // ---- 2) 基线：库存/流水/供应商往来/采购入库均为空 ----
    let ledger_before: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM supplier_ledger_entries")
            .fetch_one(&pool)
            .await
            .expect("查供应商往来基线");
    let receipts_before: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM purchase_receipts")
        .fetch_one(&pool)
        .await
        .expect("查采购入库单基线");
    let balances_before: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM stock_balances WHERE warehouse_id = $1")
            .bind(fx.warehouse_id)
            .fetch_one(&pool)
            .await
            .expect("查库存余额基线");
    assert_eq!(balances_before, 0);
    assert!(movement_rows(&pool, fx.warehouse_id).await.is_empty());

    // ---- 3) 建单成功：前缀 SG、金额一律分、草稿不写库存 ----
    let create_key = format!("msi-create-{tag}");
    let body = create_body(
        fx.warehouse_id,
        fx.unit1_id,
        12,
        Some(300),
        Some((fx.unit2_id, 5, Some(200))),
    );
    let (status, created) = create_order(&router, &manager_token, &create_key, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{created}");
    let doc_no = created["doc_no"].as_str().expect("doc_no").to_owned();
    assert!(
        doc_no.starts_with("SG20261225"),
        "单号前缀与业务日应为 SG20261225：{doc_no}"
    );
    assert_eq!(created["status"], "draft");
    assert_eq!(created["total_qty_base"], 17);
    assert_eq!(created["total_cost_cent"], 4600);
    assert_eq!(created["items"].as_array().expect("items").len(), 2);
    assert_eq!(created["items"][0]["unit_cost_cent"], 300);
    assert_eq!(created["items"][0]["amount_cent"], 3600);
    assert_eq!(created["items"][1]["unit_cost_cent"], 200);
    assert_eq!(created["items"][1]["amount_cent"], 1000);
    assert!(created["confirmed_by"].is_null());
    assert!(created["confirmed_at"].is_null());

    let db_order: (String, i64, i64, Option<i64>, Option<String>) = sqlx::query_as(
        "SELECT status, total_qty_base, total_cost_cent, confirmed_by, confirmed_at::text
           FROM manual_stock_in_orders WHERE doc_no = $1",
    )
    .bind(&doc_no)
    .fetch_one(&pool)
    .await
    .expect("直查手工入库单");
    assert_eq!(db_order.0, "draft");
    assert_eq!(db_order.1, 17);
    assert_eq!(db_order.2, 4600);
    assert_eq!(db_order.3, None);
    assert_eq!(db_order.4, None);
    // S13：建单只落草稿；确认才同事务写库存与流水。
    let balances_after_create: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM stock_balances WHERE warehouse_id = $1")
            .bind(fx.warehouse_id)
            .fetch_one(&pool)
            .await
            .expect("查建单后库存余额");
    assert_eq!(balances_after_create, 0);
    assert!(movement_rows(&pool, fx.warehouse_id).await.is_empty());

    // ---- 4) 建单幂等：同键同体重放 200 不重复写审计/取号；同键异体 409 ----
    let (status, replayed) = create_order(&router, &manager_token, &create_key, body).await;
    assert_eq!(status, StatusCode::OK, "同键同体重放应 200：{replayed}");
    assert_eq!(replayed["doc_no"], doc_no);
    let order_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM manual_stock_in_orders WHERE warehouse_id = $1",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("查手工入库单数");
    assert_eq!(order_count, 1, "重放不得新增单据");
    assert_eq!(
        audit_count(&pool, manager_user, "manual_stock_in.created").await,
        1,
        "重放不得重复写审计"
    );
    let serial: i32 = sqlx::query_scalar(
        "SELECT last_serial FROM document_sequence WHERE prefix = 'SG' AND business_date = $1::date",
    )
    .bind(BUSINESS_DATE)
    .fetch_one(&pool)
    .await
    .expect("查取号序列");
    assert_eq!(serial, 1, "重放不得二次取号");
    let (status, conflict) = create_order(
        &router,
        &manager_token,
        &create_key,
        create_body(fx.warehouse_id, fx.unit1_id, 1, Some(300), None),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异体应 409：{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // ---- 5) 确认：同事务写库存与流水，成本=录入单价×数量；不进供应商往来 ----
    let confirm_key = format!("msi-confirm-{tag}");
    let (status, confirmed) = confirm_order(&router, &manager_token, &doc_no, &confirm_key).await;
    assert_eq!(status, StatusCode::OK, "确认失败：{confirmed}");
    assert_eq!(confirmed["status"], "confirmed");
    assert_eq!(confirmed["confirmed_by"], manager_user);
    assert!(confirmed["confirmed_at"].is_string());
    assert_eq!(confirmed["total_qty_base"], 17);
    assert_eq!(confirmed["total_cost_cent"], 4600);

    let (on_hand1, cost1) = stock_state(&pool, fx.warehouse_id, fx.sku1_id).await;
    assert_eq!(on_hand1, 12);
    assert_eq!(cost1, "36.00000000", "12 × 300 分 = 36.00 元");
    let (on_hand2, cost2) = stock_state(&pool, fx.warehouse_id, fx.sku2_id).await;
    assert_eq!(on_hand2, 5);
    assert_eq!(cost2, "10.00000000", "5 × 200 分 = 10.00 元");

    let movements = movement_rows(&pool, fx.warehouse_id).await;
    assert_eq!(movements.len(), 2, "两行明细各一条流水：{movements:?}");
    assert_eq!(movements[0].0, "adjust_in");
    assert_eq!(movements[0].1, 12);
    assert_eq!(movements[0].2, "3.00000000");
    assert_eq!(movements[0].3, "36.00000000");
    assert_eq!(movements[0].4, "manual_stock_in_item");
    assert_eq!(movements[0].6, doc_no);
    assert_eq!(movements[0].7, manager_user.to_string());
    assert_eq!(movements[1].0, "adjust_in");
    assert_eq!(movements[1].1, 5);
    assert_eq!(movements[1].2, "2.00000000");
    assert_eq!(movements[1].3, "10.00000000");
    assert_eq!(movements[1].6, doc_no);

    let ledger_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM supplier_ledger_entries")
            .fetch_one(&pool)
            .await
            .expect("查供应商往来");
    let receipts_after: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM purchase_receipts")
        .fetch_one(&pool)
        .await
        .expect("查采购入库单");
    assert_eq!(ledger_after, ledger_before, "手工入库不进供应商往来");
    assert_eq!(
        receipts_after, receipts_before,
        "手工入库不生成 purchase_receipts"
    );

    let db_confirmed: (String, Option<i64>, Option<String>, i64) = sqlx::query_as(
        "SELECT status, confirmed_by, confirmed_at::text, version
           FROM manual_stock_in_orders WHERE doc_no = $1",
    )
    .bind(&doc_no)
    .fetch_one(&pool)
    .await
    .expect("直查确认后单据");
    assert_eq!(db_confirmed.0, "confirmed");
    assert_eq!(db_confirmed.1, Some(manager_user));
    assert!(db_confirmed.2.is_some());
    assert_eq!(db_confirmed.3, 2);

    // ---- 6) 确认幂等重放与同键异体 409 ----
    let (status, confirm_replay) =
        confirm_order(&router, &manager_token, &doc_no, &confirm_key).await;
    assert_eq!(status, StatusCode::OK, "确认重放应 200：{confirm_replay}");
    assert_eq!(confirm_replay["doc_no"], doc_no);
    assert_eq!(confirm_replay["status"], "confirmed");
    assert_eq!(
        movement_rows(&pool, fx.warehouse_id).await.len(),
        2,
        "重放不得重复入库"
    );
    assert_eq!(
        audit_count(&pool, manager_user, "manual_stock_in.confirmed").await,
        1,
        "重放不得重复写确认审计"
    );
    assert_eq!(
        stock_state(&pool, fx.warehouse_id, fx.sku1_id).await,
        (12, "36.00000000".to_owned())
    );

    // 第二张单：同确认键异体 → 409；重复确认（换新键）→ 409 平铺 current_status
    let (status, created2) = create_order(
        &router,
        &manager_token,
        &format!("msi-create2-{tag}"),
        create_body(fx.warehouse_id, fx.unit2_id, 3, Some(200), None),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建第二张单失败：{created2}");
    let doc_no2 = created2["doc_no"].as_str().expect("doc_no2").to_owned();
    let (status, conflict) = confirm_order(&router, &manager_token, &doc_no2, &confirm_key).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同键异单确认应 409：{conflict}"
    );
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");
    let (status, confirmed2) = confirm_order(
        &router,
        &manager_token,
        &doc_no2,
        &format!("msi-confirm2-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认第二张单失败：{confirmed2}");
    let (status, repeat) = confirm_order(
        &router,
        &manager_token,
        &doc_no2,
        &format!("msi-confirm2-again-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认应 409：{repeat}");
    assert_eq!(repeat["code"], "RECEIPT_ALREADY_CONFIRMED");
    assert_eq!(repeat["current_status"], "confirmed");
    assert_eq!(repeat["allowed_actions"], json!([]));
    assert!(
        repeat.get("details").is_none(),
        "409 不得带 details：{repeat}"
    );
    assert_eq!(
        movement_rows(&pool, fx.warehouse_id).await.len(),
        3,
        "重复确认不得二次入库"
    );
    assert_eq!(
        audit_count(&pool, manager_user, "manual_stock_in.confirmed").await,
        2,
        "重复确认（409）不得写确认审计"
    );

    // ---- 7) 列表 / 详情 / 状态筛选 / 404 ----
    let (status, list) = call(
        &router,
        Method::GET,
        &format!(
            "/api/v1/admin/manual-stock-ins?warehouse_id={}",
            fx.warehouse_id
        ),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "列表失败：{list}");
    assert_eq!(list["page"]["total"], 2);
    assert_eq!(list["items"].as_array().expect("items").len(), 2);
    let (status, filtered) = call(
        &router,
        Method::GET,
        "/api/v1/admin/manual-stock-ins?status=confirmed",
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "状态筛选失败：{filtered}");
    assert!(
        filtered["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|item| item["status"] == "confirmed")
    );
    let (status, bad_status) = call(
        &router,
        Method::GET,
        "/api/v1/admin/manual-stock-ins?status=voided",
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法状态应 422：{bad_status}"
    );
    assert_eq!(bad_status["details"][0]["field"], "status");
    let (status, detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/manual-stock-ins/{doc_no}"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["doc_no"], doc_no);
    assert_eq!(detail["items"].as_array().expect("items").len(), 2);
    let (status, missing) = call(
        &router,
        Method::GET,
        "/api/v1/admin/manual-stock-ins/SG209912319999",
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在单号应 404：{missing}");

    // ---- 8) 审计：动作齐全、成本键走保护集、无其它敏感项 ----
    let audits: Vec<(String, Value)> = sqlx::query_as(
        "SELECT action, after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action LIKE 'manual_stock_in.%' ORDER BY id",
    )
    .bind(manager_user)
    .fetch_all(&pool)
    .await
    .expect("查手工入库审计");
    assert_eq!(audits.len(), 4, "两单各 created+confirmed：{audits:?}");
    let created_audit = audits
        .iter()
        .find(|(action, _)| action == "manual_stock_in.created")
        .expect("created 审计");
    let payload = &created_audit.1;
    assert_eq!(payload["total_cost_cent"], 4600);
    assert_eq!(payload["items"][0]["unit_cost_cent"], 300);
    assert_eq!(payload["items"][0]["line_cost_cent"], 3600);
    assert!(
        payload["items"][0].get("amount_cent").is_none(),
        "审计不得用 amount_cent 绕过成本保护集：{payload}"
    );
    assert!(payload.get("remark").is_none(), "审计不记备注：{payload}");
    let raw = payload.to_string();
    for forbidden in [
        "password",
        "token",
        "secret",
        "phone",
        "Authorization",
        "http://",
        "https://",
    ] {
        assert!(
            !raw.to_ascii_lowercase()
                .contains(&forbidden.to_ascii_lowercase()),
            "审计不得含敏感项 {forbidden}：{raw}"
        );
    }

    // ---- 9) S13 日库存报表覆盖：adjust_in 进 report_daily_stock；跨日确认按确认日记账 ----
    let (today, day_before): (String, String) = sqlx::query_as(
        "SELECT to_char((now() AT TIME ZONE 'Asia/Shanghai')::date, 'YYYY-MM-DD'),
                to_char((now() AT TIME ZONE 'Asia/Shanghai')::date - 1, 'YYYY-MM-DD')",
    )
    .fetch_one(&pool)
    .await
    .expect("取店铺时区业务日");
    let (status, cross_created) = create_order(
        &router,
        &manager_token,
        &format!("msi-crossday-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "business_date": day_before,
            "remark": "跨日确认",
            "items": [{"sku_unit_id": fx.unit2_id, "qty_base": 4, "unit_cost_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "跨日单建单失败：{cross_created}"
    );
    let cross_doc = cross_created["doc_no"].as_str().expect("cross doc_no");
    let (status, cross_confirmed) = confirm_order(
        &router,
        &manager_token,
        cross_doc,
        &format!("msi-crossday-confirm-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跨日单确认失败：{cross_confirmed}");

    let (_report_group, _report_user, _report_identity, report_login) = add_staff(
        &pool,
        tag,
        "report",
        &["report.manage", "report.view", "cost.view"],
        true,
    )
    .await;
    let report_token = staff_login(&router, &report_login).await;
    let (status, rebuilt) = call_with_key(
        &router,
        Method::POST,
        "/api/v1/admin/reports/rebuild",
        Some(&report_token),
        Some(json!({
            "report_type": "daily_stock",
            "date_from": day_before,
            "date_to": today
        })),
        Some(&format!("msi-report-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "日库存报表重建失败：{rebuilt}");
    let (status, report) = call(
        &router,
        Method::GET,
        &format!(
            "/api/v1/admin/reports/daily-stock?date_from={day_before}&date_to={today}&warehouse_id={}",
            fx.warehouse_id
        ),
        Some(&report_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "日库存报表查询失败：{report}");
    let rows = report["items"].as_array().expect("report items");
    let today_row = rows
        .iter()
        .find(|row| row["business_date"] == today.as_str())
        .unwrap_or_else(|| panic!("日库存报表应含确认日行：{report}"));
    assert_eq!(
        today_row["in_qty"], 24,
        "adjust_in 应计入 in_qty：{today_row}"
    );
    assert_eq!(today_row["out_qty"], 0);
    assert_eq!(today_row["net_qty"], 24);
    assert_eq!(
        today_row["closing_qty"], 24,
        "期末数量应覆盖手工入库：{today_row}"
    );
    assert_eq!(
        today_row["closing_cost_value"], "56.00000000",
        "期末成本应覆盖手工入库成本：{today_row}"
    );
    assert!(
        rows.iter()
            .all(|row| row["business_date"] != day_before.as_str()),
        "跨日确认必须按确认日记账，不得记在 business_date 当天：{report}"
    );

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn manual_stock_in_cost_redline_permissions_bootstrap_and_nonstaff() {
    let _guard = MANUAL_STOCK_IN_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let router = build_router(&url).await;
    let fx = seed_catalog(&pool, tag).await;
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'B3 手工入库仓乙', false) RETURNING id",
    )
    .bind(format!("M28W2{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种第二仓库");

    let (_manager_group, manager_user, _manager_identity, manager_login) = add_staff(
        &pool,
        tag,
        "manager",
        &["stock.operate", "purchase.view", "cost.view"],
        true,
    )
    .await;
    let manager_token = staff_login(&router, &manager_login).await;

    // 管理账号建单并确认，作为成本红线与审计查看的样本。
    let (status, created) = create_order(
        &router,
        &manager_token,
        &format!("msi-red-create-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 6, Some(250), None),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{created}");
    let doc_no = created["doc_no"].as_str().expect("doc_no").to_owned();
    let (status, confirmed) = confirm_order(
        &router,
        &manager_token,
        &doc_no,
        &format!("msi-red-confirm-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认失败：{confirmed}");

    // ---- 1) 成本红线四组合（详情 + 列表 + 建单响应） ----
    let combos: [(&str, bool, &[&str], bool); 4] = [
        ("both_yes", true, &["purchase.view", "cost.view"], true),
        ("view_cost_no_perm", true, &["purchase.view"], false),
        (
            "perm_no_view_cost",
            false,
            &["purchase.view", "cost.view"],
            false,
        ),
        ("both_no", false, &["purchase.view"], false),
    ];
    for (role, can_view_cost, permissions, visible) in combos {
        let (_group, _user, _identity, login) =
            add_staff(&pool, tag, role, permissions, can_view_cost).await;
        let token = staff_login(&router, &login).await;
        let (status, detail) = call(
            &router,
            Method::GET,
            &format!("/api/v1/admin/manual-stock-ins/{doc_no}"),
            Some(&token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "详情失败（{role}）：{detail}");
        let (status, list) = call(
            &router,
            Method::GET,
            &format!(
                "/api/v1/admin/manual-stock-ins?warehouse_id={}",
                fx.warehouse_id
            ),
            Some(&token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "列表失败（{role}）：{list}");
        let row = list["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["doc_no"] == doc_no)
            .expect("列表应含样本单");
        for (label, body) in [("detail", &detail), ("list", row)] {
            if visible {
                assert_eq!(body["total_cost_cent"], 1500, "{role} {label} 应可见总成本");
                assert_eq!(
                    body["items"][0]["unit_cost_cent"], 250,
                    "{role} {label} 应可见单位成本"
                );
                assert_eq!(
                    body["items"][0]["amount_cent"], 1500,
                    "{role} {label} 应可见行成本"
                );
            } else {
                assert!(
                    body["total_cost_cent"].is_null(),
                    "{role} {label} 缺条件时 total_cost_cent 必须 null：{body}"
                );
                assert!(
                    body["items"][0]["unit_cost_cent"].is_null(),
                    "{role} {label} 缺条件时 unit_cost_cent 必须 null：{body}"
                );
                assert!(
                    body["items"][0]["amount_cent"].is_null(),
                    "{role} {label} 缺条件时 amount_cent 必须 null：{body}"
                );
                assert_eq!(body["total_qty_base"], 6, "{role} 非成本字段仍可见");
            }
        }
    }
    // 建单响应同样走成本双条件：仅 stock.operate 且 can_view_cost=false 的账号建单返回成本 null。
    let (_no_cost_group, _no_cost_user, _no_cost_identity, no_cost_login) =
        add_staff(&pool, tag, "creator_no_cost", &["stock.operate"], false).await;
    let no_cost_token = staff_login(&router, &no_cost_login).await;
    let (status, created_hidden) = create_order(
        &router,
        &no_cost_token,
        &format!("msi-red-hidden-{tag}"),
        create_body(fx.warehouse_id, fx.unit2_id, 2, Some(200), None),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{created_hidden}");
    assert!(
        created_hidden["total_cost_cent"].is_null()
            && created_hidden["items"][0]["unit_cost_cent"].is_null()
            && created_hidden["items"][0]["amount_cent"].is_null(),
        "建单响应成本字段必须按双条件置 null：{created_hidden}"
    );
    // 仅 stock.operate 不能查列表/详情（查询复用 purchase.view）。
    let (status, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/manual-stock-ins/{doc_no}"),
        Some(&no_cost_token),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅 stock.operate 查详情应 403：{body}"
    );

    // ---- 2) 权限 403 + access.denied（列表 list / 其余 detail） ----
    let (_noperm_group, noperm_user, _noperm_identity, noperm_login) =
        add_staff(&pool, tag, "noperm", &["order.view"], false).await;
    let noperm_token = staff_login(&router, &noperm_login).await;
    let (status, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/manual-stock-ins",
        Some(&noperm_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限列表应 403：{body}");
    assert_eq!(
        denied_count(
            &pool,
            noperm_user,
            "purchase.view",
            Some("/api/v1/admin/manual-stock-ins"),
        )
        .await,
        1
    );
    let (status, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/manual-stock-ins/{doc_no}"),
        Some(&noperm_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限详情应 403：{body}");
    assert_eq!(
        denied_count(
            &pool,
            noperm_user,
            "purchase.view",
            Some("/api/v1/admin/manual-stock-ins/{doc_no}"),
        )
        .await,
        1
    );
    let (status, body) = create_order(
        &router,
        &noperm_token,
        &format!("msi-deny-create-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 1, Some(100), None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限建单应 403：{body}");
    assert_eq!(
        denied_count(
            &pool,
            noperm_user,
            "stock.operate",
            Some("/api/v1/admin/manual-stock-ins"),
        )
        .await,
        1
    );
    let (status, body) = confirm_order(
        &router,
        &noperm_token,
        &doc_no,
        &format!("msi-deny-confirm-{tag}"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限确认应 403：{body}");
    assert_eq!(
        denied_count(
            &pool,
            noperm_user,
            "stock.operate",
            Some("/api/v1/admin/manual-stock-ins/{doc_no}/confirm"),
        )
        .await,
        1
    );

    // ---- 3) 引导账号真实 PUT 授予 stock.operate + purchase.view ----
    let (_boot_group, _boot_user, _boot_identity, boot_login) = add_staff(
        &pool,
        tag,
        "boot",
        &[
            "admin.identity",
            "admin.permission",
            "stock.operate",
            "purchase.view",
        ],
        false,
    )
    .await;
    let boot_token = staff_login(&router, &boot_login).await;
    let (target_group_id, _target_user, _target_identity, target_login) =
        add_staff(&pool, tag, "target", &[], true).await;
    let target_token_before = staff_login(&router, &target_login).await;
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group_id}/permissions"),
        Some(&boot_token),
        Some(json!({"permissions": ["stock.operate", "purchase.view"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "引导账号授予 stock.operate/purchase.view 失败：{body}"
    );
    let perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target_group_id)
            .fetch_one(&pool)
            .await
            .expect("查目标组授权");
    let mut expected = vec!["purchase.view".to_owned(), "stock.operate".to_owned()];
    expected.sort();
    assert_eq!(perms, expected);
    let (status, _) = call(
        &router,
        Method::GET,
        "/api/v1/admin/manual-stock-ins",
        Some(&target_token_before),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "授权变更后旧会话应失效");
    let target_token = staff_login(&router, &target_login).await;
    let (status, list) = call(
        &router,
        Method::GET,
        "/api/v1/admin/manual-stock-ins",
        Some(&target_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "引导授予后目标组应可列表：{list}");
    let (status, target_created) = create_order(
        &router,
        &target_token,
        &format!("msi-target-create-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 1, Some(100), None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "引导授予后目标组应可建单：{target_created}"
    );
    // 目标组 can_view_cost=true 但无 cost.view：响应成本仍为 null。
    assert!(target_created["total_cost_cent"].is_null());

    // ---- 4) 非 Staff 身份 + 持码组：四端点全 403、access.denied 逐次 +1、库内无变化 ----
    let (_ns_group, ns_user, ns_identity, ns_login) = add_staff(
        &pool,
        tag,
        "nonstaff",
        &["stock.operate", "purchase.view"],
        true,
    )
    .await;
    sqlx::query("UPDATE identities SET kind = 'salesperson' WHERE id = $1")
        .bind(ns_identity)
        .execute(&pool)
        .await
        .expect("把夹具身份改为非 Staff");
    let ns_token = staff_login(&router, &ns_login).await;
    let orders_before: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM manual_stock_in_orders WHERE warehouse_id = $1",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("查订单数");
    let movements_before = movement_rows(&pool, fx.warehouse_id).await.len();
    struct NonStaffCase {
        label: &'static str,
        method: Method,
        uri: String,
        body: Option<Value>,
        key: Option<&'static str>,
        permission: &'static str,
        endpoint_template: &'static str,
    }
    let ns_cases = [
        NonStaffCase {
            label: "list",
            method: Method::GET,
            uri: "/api/v1/admin/manual-stock-ins".to_owned(),
            body: None,
            key: None,
            permission: "purchase.view",
            endpoint_template: "/api/v1/admin/manual-stock-ins",
        },
        NonStaffCase {
            label: "detail",
            method: Method::GET,
            uri: format!("/api/v1/admin/manual-stock-ins/{doc_no}"),
            body: None,
            key: None,
            permission: "purchase.view",
            endpoint_template: "/api/v1/admin/manual-stock-ins/{doc_no}",
        },
        NonStaffCase {
            label: "create",
            method: Method::POST,
            uri: "/api/v1/admin/manual-stock-ins".to_owned(),
            body: Some(create_body(
                fx.warehouse_id,
                fx.unit1_id,
                1,
                Some(100),
                None,
            )),
            key: Some("msi-ns-create"),
            permission: "stock.operate",
            endpoint_template: "/api/v1/admin/manual-stock-ins",
        },
        NonStaffCase {
            label: "confirm",
            method: Method::POST,
            uri: format!("/api/v1/admin/manual-stock-ins/{doc_no}/confirm"),
            body: None,
            key: Some("msi-ns-confirm"),
            permission: "stock.operate",
            endpoint_template: "/api/v1/admin/manual-stock-ins/{doc_no}/confirm",
        },
    ];
    for case in ns_cases {
        let (status, resp) = call_with_key(
            &router,
            case.method,
            &case.uri,
            Some(&ns_token),
            case.body,
            case.key,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "非 Staff 调用 {} 应 403：{resp}",
            case.label
        );
        assert_eq!(
            denied_count(
                &pool,
                ns_user,
                case.permission,
                Some(case.endpoint_template),
            )
            .await,
            1,
            "非 Staff 每次被拒应写一条 access.denied（{}）",
            case.label
        );
    }
    let orders_after: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM manual_stock_in_orders WHERE warehouse_id = $1",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("查订单数");
    assert_eq!(orders_after, orders_before, "非 Staff 403 不得新建单据");
    assert_eq!(
        movement_rows(&pool, fx.warehouse_id).await.len(),
        movements_before,
        "非 Staff 403 不得写库存流水"
    );
    assert_eq!(
        audit_count(&pool, ns_user, "manual_stock_in.created").await,
        0,
        "非 Staff 403 不得写业务审计"
    );

    // ---- 5) 审计成本可见性：原始记录保留成本键，读面按 cost_visible 双条件遮蔽 ----
    let audit_id: i64 = sqlx::query_scalar(
        "SELECT id FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'manual_stock_in.created'
            AND after_data->>'doc_no' = $2
          ORDER BY id DESC LIMIT 1",
    )
    .bind(manager_user)
    .bind(&doc_no)
    .fetch_one(&pool)
    .await
    .expect("查建单审计 id");
    let raw_payload: Value = sqlx::query_scalar("SELECT after_data FROM audit_logs WHERE id = $1")
        .bind(audit_id)
        .fetch_one(&pool)
        .await
        .expect("直查审计原始载荷");
    assert_eq!(raw_payload["total_cost_cent"], 1500);
    assert_eq!(raw_payload["items"][0]["unit_cost_cent"], 250);
    assert_eq!(raw_payload["items"][0]["line_cost_cent"], 1500);
    assert!(raw_payload["items"][0].get("amount_cent").is_none());
    assert!(raw_payload.get("remark").is_none());
    let raw_text = raw_payload.to_string().to_ascii_lowercase();
    for forbidden in [
        "password",
        "token",
        "secret",
        "phone",
        "authorization",
        "http://",
        "https://",
    ] {
        assert!(
            !raw_text.contains(forbidden),
            "审计不得含敏感项 {forbidden}：{raw_payload}"
        );
    }

    let (_audit_plain_group, _audit_plain_user, _audit_plain_identity, audit_plain_login) =
        add_staff(&pool, tag, "audit_plain", &["audit.view"], true).await;
    let audit_plain_token = staff_login(&router, &audit_plain_login).await;
    let (status, hidden) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        Some(&audit_plain_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审计详情失败：{hidden}");
    assert!(
        hidden["after_data"]["total_cost_cent"].is_null(),
        "缺 cost.view 时审计必须遮蔽 total_cost_cent：{hidden}"
    );
    assert!(
        hidden["after_data"]["items"][0]["unit_cost_cent"].is_null()
            && hidden["after_data"]["items"][0]["line_cost_cent"].is_null(),
        "缺 cost.view 时审计必须遮蔽明细成本：{hidden}"
    );

    let (_audit_cost_group, _audit_cost_user, _audit_cost_identity, audit_cost_login) =
        add_staff(&pool, tag, "audit_cost", &["audit.view", "cost.view"], true).await;
    let audit_cost_token = staff_login(&router, &audit_cost_login).await;
    let (status, visible) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        Some(&audit_cost_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审计详情失败：{visible}");
    assert_eq!(visible["after_data"]["total_cost_cent"], 1500);
    assert_eq!(visible["after_data"]["items"][0]["unit_cost_cent"], 250);
    assert_eq!(visible["after_data"]["items"][0]["line_cost_cent"], 1500);

    // ---- 6) 幂等重放不得绕过成本红线与当前仓库范围 ----
    let (replay_group_id, replay_user, _replay_identity, replay_login) = add_staff(
        &pool,
        tag,
        "replay",
        &["stock.operate", "purchase.view", "cost.view"],
        true,
    )
    .await;
    let replay_token = staff_login(&router, &replay_login).await;
    let replay_body = create_body(fx.warehouse_id, fx.unit1_id, 3, Some(200), None);
    let replay_create_key = format!("msi-replay-create-{tag}");
    let replay_confirm_key = format!("msi-replay-confirm-{tag}");
    let (status, replay_created) = create_order(
        &router,
        &replay_token,
        &replay_create_key,
        replay_body.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "重放夹具建单失败：{replay_created}"
    );
    let replay_doc = replay_created["doc_no"]
        .as_str()
        .expect("replay doc_no")
        .to_owned();
    let (status, replay_confirmed) =
        confirm_order(&router, &replay_token, &replay_doc, &replay_confirm_key).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "重放夹具确认失败：{replay_confirmed}"
    );
    assert_eq!(replay_confirmed["total_cost_cent"], 600);

    // 撤 cost.view 后重放 create / confirm：200 且成本字段置 null
    sqlx::query(
        "UPDATE permission_groups SET permissions = ARRAY['stock.operate','purchase.view'] WHERE id = $1",
    )
    .bind(replay_group_id)
    .execute(&pool)
    .await
    .expect("撤 cost.view");
    let (status, replayed_create) = create_order(
        &router,
        &replay_token,
        &replay_create_key,
        replay_body.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "撤 cost.view 后建单重放应 200：{replayed_create}"
    );
    assert_eq!(replayed_create["doc_no"], replay_doc);
    assert!(
        replayed_create["total_cost_cent"].is_null()
            && replayed_create["items"][0]["unit_cost_cent"].is_null()
            && replayed_create["items"][0]["amount_cent"].is_null(),
        "撤 cost.view 后重放不得回显成本：{replayed_create}"
    );
    let (status, replayed_confirm) =
        confirm_order(&router, &replay_token, &replay_doc, &replay_confirm_key).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "撤 cost.view 后确认重放应 200：{replayed_confirm}"
    );
    assert!(
        replayed_confirm["total_cost_cent"].is_null()
            && replayed_confirm["items"][0]["unit_cost_cent"].is_null()
            && replayed_confirm["items"][0]["amount_cent"].is_null(),
        "撤 cost.view 后确认重放不得回显成本：{replayed_confirm}"
    );

    // 仅把 can_view_cost 改 false（保留 cost.view）后重放：200 且成本字段置 null
    sqlx::query(
        "UPDATE permission_groups
            SET permissions = ARRAY['stock.operate','purchase.view','cost.view'],
                can_view_cost = false
          WHERE id = $1",
    )
    .bind(replay_group_id)
    .execute(&pool)
    .await
    .expect("改 can_view_cost=false");
    let (status, replayed_create_view_off) = create_order(
        &router,
        &replay_token,
        &replay_create_key,
        replay_body.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "can_view_cost=false 后建单重放应 200：{replayed_create_view_off}"
    );
    assert!(
        replayed_create_view_off["total_cost_cent"].is_null()
            && replayed_create_view_off["items"][0]["unit_cost_cent"].is_null()
            && replayed_create_view_off["items"][0]["amount_cent"].is_null(),
        "can_view_cost=false 后重放不得回显成本：{replayed_create_view_off}"
    );
    let (status, replayed_confirm_view_off) =
        confirm_order(&router, &replay_token, &replay_doc, &replay_confirm_key).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "can_view_cost=false 后确认重放应 200：{replayed_confirm_view_off}"
    );
    assert!(
        replayed_confirm_view_off["total_cost_cent"].is_null()
            && replayed_confirm_view_off["items"][0]["unit_cost_cent"].is_null()
            && replayed_confirm_view_off["items"][0]["amount_cent"].is_null(),
        "can_view_cost=false 后确认重放不得回显成本：{replayed_confirm_view_off}"
    );

    // 仓库范围由 [W1] 收窄为 [W2] 后重放旧单：403 且不带单据体
    sqlx::query(
        "UPDATE permission_groups
            SET permissions = ARRAY['stock.operate','purchase.view','cost.view'],
                can_view_cost = true,
                all_warehouses = false,
                warehouse_ids = ARRAY[$2]
          WHERE id = $1",
    )
    .bind(replay_group_id)
    .bind(other_warehouse_id)
    .execute(&pool)
    .await
    .expect("收窄仓库范围");
    for (label, replayed) in [
        (
            "create",
            create_order(
                &router,
                &replay_token,
                &replay_create_key,
                replay_body.clone(),
            )
            .await,
        ),
        (
            "confirm",
            confirm_order(&router, &replay_token, &replay_doc, &replay_confirm_key).await,
        ),
    ] {
        assert_eq!(
            replayed.0,
            StatusCode::FORBIDDEN,
            "收窄仓库范围后 {label} 重放应 403：{}",
            replayed.1
        );
        assert_eq!(replayed.1["code"], "FORBIDDEN");
        assert!(
            replayed.1.get("doc_no").is_none(),
            "403 不得携带单据体（{label}）：{}",
            replayed.1
        );
    }
    // 重放 403 不得重复写审计/流水
    assert_eq!(
        audit_count(&pool, replay_user, "manual_stock_in.created").await,
        1,
        "重放不得重复写创建审计"
    );
    assert_eq!(
        audit_count(&pool, replay_user, "manual_stock_in.confirmed").await,
        1,
        "重放不得重复写确认审计"
    );
    let replay_movements: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM stock_movements
          WHERE ref_type = 'manual_stock_in_item' AND ref_no = $1",
    )
    .bind(&replay_doc)
    .fetch_one(&pool)
    .await
    .expect("查重放单流水");
    assert_eq!(replay_movements, 1, "重放不得重复写库存流水");

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn manual_stock_in_bounds_concurrency_and_double_confirm() {
    let _guard = MANUAL_STOCK_IN_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let router = build_router(&url).await;
    let fx = seed_catalog(&pool, tag).await;
    let (_group, _user, _identity, manager_login) = add_staff(
        &pool,
        tag,
        "bounds",
        &["stock.operate", "purchase.view", "cost.view"],
        true,
    )
    .await;
    let token = staff_login(&router, &manager_login).await;

    // ---- 1) 顶界值拒绝（422 精确 field）与顶界值本身可用 ----
    let (status, body) = create_order(
        &router,
        &token,
        &format!("msi-max-qty-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 100_000_001, Some(1), None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "qty_base 超限应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "qty_base");
    assert_eq!(body["details"][0]["index"], 0);
    let (status, body) = create_order(
        &router,
        &token,
        &format!("msi-max-cost-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 1, Some(100_000_001), None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "unit_cost_cent 超限应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "unit_cost_cent");
    assert_eq!(body["details"][0]["index"], 0);

    let (status, max_qty) = create_order(
        &router,
        &token,
        &format!("msi-max-qty-ok-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 100_000_000, Some(1), None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "qty_base 顶界值应可建单：{max_qty}"
    );
    let max_qty_doc = max_qty["doc_no"].as_str().expect("max qty doc").to_owned();
    let (status, confirmed) = confirm_order(
        &router,
        &token,
        &max_qty_doc,
        &format!("msi-max-qty-ok-c-{tag}"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "qty_base 顶界值应可确认：{confirmed}"
    );
    assert_eq!(
        stock_state(&pool, fx.warehouse_id, fx.sku1_id).await,
        (100_000_000, "1000000.00000000".to_owned())
    );
    let (status, max_cost) = create_order(
        &router,
        &token,
        &format!("msi-max-cost-ok-{tag}"),
        create_body(fx.warehouse_id, fx.unit1_id, 1, Some(100_000_000), None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "unit_cost_cent 顶界值应可建单：{max_cost}"
    );
    let max_cost_doc = max_cost["doc_no"]
        .as_str()
        .expect("max cost doc")
        .to_owned();
    let (status, confirmed) = confirm_order(
        &router,
        &token,
        &max_cost_doc,
        &format!("msi-max-cost-ok-c-{tag}"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "unit_cost_cent 顶界值应可确认：{confirmed}"
    );
    assert_eq!(
        stock_state(&pool, fx.warehouse_id, fx.sku1_id).await,
        (100_000_001, "2000000.00000000".to_owned())
    );

    // ---- 2) on_hand 接近上限：两笔各自合法但合计超限的并发确认 ----
    sqlx::query(
        "UPDATE stock_balances
            SET on_hand = 999_950_000_000, cost_value = 1000.00000000
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku1_id)
    .execute(&pool)
    .await
    .expect("设置接近上限库存");
    let near_body = create_body(fx.warehouse_id, fx.unit1_id, 40_000_000, Some(1), None);
    let (status, created_a) = create_order(
        &router,
        &token,
        &format!("msi-near-a-{tag}"),
        near_body.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "近上限单 A 建单失败：{created_a}"
    );
    let (status, created_b) =
        create_order(&router, &token, &format!("msi-near-b-{tag}"), near_body).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "近上限单 B 建单失败：{created_b}"
    );
    let doc_a = created_a["doc_no"].as_str().expect("doc_a").to_owned();
    let doc_b = created_b["doc_no"].as_str().expect("doc_b").to_owned();
    let key_near_a = format!("msi-near-ca-{tag}");
    let key_near_b = format!("msi-near-cb-{tag}");
    let (res_a, res_b) = tokio::join!(
        confirm_order(&router, &token, &doc_a, &key_near_a),
        confirm_order(&router, &token, &doc_b, &key_near_b),
    );
    let mut statuses = [res_a.0, res_b.0];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::UNPROCESSABLE_ENTITY],
        "并发超限应一成一败且败方受控 422（无 500）：a={res_a:?} b={res_b:?}"
    );
    let failed = if res_a.0 == StatusCode::UNPROCESSABLE_ENTITY {
        &res_a.1
    } else {
        &res_b.1
    };
    assert_eq!(failed["code"], "VALIDATION_FAILED");
    assert_eq!(failed["details"][0]["field"], "qty_base");
    assert_eq!(
        stock_state(&pool, fx.warehouse_id, fx.sku1_id).await,
        (999_990_000_000, "401000.00000000".to_owned()),
        "并发超限不得回绕或留半截库存"
    );
    let near_moves: Vec<String> = sqlx::query_scalar(
        "SELECT ref_no FROM stock_movements WHERE ref_no = ANY($1) ORDER BY ref_no",
    )
    .bind(vec![doc_a.clone(), doc_b.clone()])
    .fetch_all(&pool)
    .await
    .expect("查并发超限流水");
    assert_eq!(near_moves.len(), 1, "并发超限只能过账一笔：{near_moves:?}");
    let near_orders: Vec<(String, String)> = sqlx::query_as(
        "SELECT doc_no, status FROM manual_stock_in_orders
          WHERE doc_no = ANY($1) ORDER BY doc_no",
    )
    .bind(vec![doc_a.clone(), doc_b.clone()])
    .fetch_all(&pool)
    .await
    .expect("查并发超限单据状态");
    assert_eq!(
        near_orders
            .iter()
            .filter(|(_, status)| status == "confirmed")
            .count(),
        1
    );
    assert_eq!(
        near_orders
            .iter()
            .filter(|(_, status)| status == "draft")
            .count(),
        1
    );
    assert_eq!(
        near_moves[0],
        near_orders
            .iter()
            .find(|(_, status)| status == "confirmed")
            .expect("应有确认单")
            .0,
        "流水与确认单必须一致"
    );

    // ---- 3) 同一单并发双确认（tokio::join 同刻两路）：恰好一个成功、只过一次账 ----
    let (status, double_created) = create_order(
        &router,
        &token,
        &format!("msi-double-{tag}"),
        create_body(fx.warehouse_id, fx.unit2_id, 6, Some(250), None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "双确认夹具建单失败：{double_created}"
    );
    let double_doc = double_created["doc_no"]
        .as_str()
        .expect("double doc")
        .to_owned();
    let key_double_1 = format!("msi-double-c1-{tag}");
    let key_double_2 = format!("msi-double-c2-{tag}");
    let (d1, d2) = tokio::join!(
        confirm_order(&router, &token, &double_doc, &key_double_1),
        confirm_order(&router, &token, &double_doc, &key_double_2),
    );
    let mut statuses = [d1.0, d2.0];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "并发双确认应恰好一个成功：d1={d1:?} d2={d2:?}"
    );
    let conflict = if d1.0 == StatusCode::CONFLICT {
        &d1.1
    } else {
        &d2.1
    };
    assert_eq!(conflict["code"], "RECEIPT_ALREADY_CONFIRMED");
    assert_eq!(conflict["current_status"], "confirmed");
    assert_eq!(conflict["allowed_actions"], json!([]));
    assert_eq!(
        stock_state(&pool, fx.warehouse_id, fx.sku2_id).await,
        (6, "15.00000000".to_owned()),
        "并发双确认只过一次账"
    );
    let double_moves: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM stock_movements
          WHERE ref_type = 'manual_stock_in_item' AND ref_no = $1",
    )
    .bind(&double_doc)
    .fetch_one(&pool)
    .await
    .expect("查双确认流水");
    assert_eq!(double_moves, 1, "并发双确认不得重复写库存流水");
    let double_audits: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'manual_stock_in.confirmed' AND after_data->>'doc_no' = $1",
    )
    .bind(&double_doc)
    .fetch_one(&pool)
    .await
    .expect("查双确认审计");
    assert_eq!(double_audits, 1, "并发双确认不得重复写确认审计");

    cleanup(tag).await;
}
