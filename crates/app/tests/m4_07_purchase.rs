//! M4-07 采购与供应商真库用例（U161–U170 / U183 / U184 / U185 / U186 / U190）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_07_purchase -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖：采购单建单/提交/校验（C30 采购单位、金额恒等式、供应商停用、幂等）、
//! 分批入库与超收/重复确认、取消与关闭剩余、采购退货价差快照与超退、
//! 供应商付款/收回退款往来、供应商期间对账与同期唯一、权限与数据范围、并发只入账一次。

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

const PASSWORD: &str = "M4-07-pass";

struct Fixture {
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    other_warehouse_id: i64,
    sku_code: String,
    supplier_id: i64,
    disabled_supplier_id: i64,
    buyer: String,
    buyer_cost: String,
    finance: String,
    no_export: String,
    viewer: String,
    restricted: String,
    outsider: String,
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

async fn get_text(router: &Router, uri: &str, token: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[allow(clippy::too_many_arguments)]
async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
    can_view_cost: bool,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, 'all', 'all', $4, $5, NULL) RETURNING id",
    )
    .bind(format!("M4-07-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_07_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_07_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST07{suffix}{tag}"))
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

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 采购仓', false) RETURNING id",
    )
    .bind(format!("M4W7A{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 采购仓乙', false) RETURNING id",
    )
    .bind(format!("M4W7B{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库乙");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4采购分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 采购测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4P7{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_code = format!("M4S7{tag}");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '330ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(&sku_code)
    .fetch_one(&pool)
    .await
    .expect("种规格");
    sqlx::query(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable)
         VALUES ($1, '箱', 12, 5200, true), ($1, '瓶', 1, 450, false)",
    )
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种单位");

    let supplier_id: i64 = sqlx::query_scalar(
        "INSERT INTO suppliers (code, name, contact_name, phone) VALUES ($1, '供应商甲', '王经理', '13900007777') RETURNING id",
    )
    .bind(format!("SUP7A{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种供应商");
    let disabled_supplier_id: i64 = sqlx::query_scalar(
        "INSERT INTO suppliers (code, name, status) VALUES ($1, '停用供应商', 'disabled') RETURNING id",
    )
    .bind(format!("SUP7D{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种停用供应商");

    let buyer_login = add_staff(
        &pool,
        tag,
        "buyer",
        vec![
            "purchase.view".to_owned(),
            "purchase.manage".to_owned(),
            "purchase.pay".to_owned(),
        ],
        true,
        Vec::new(),
        false,
    )
    .await;
    let buyer_cost_login = add_staff(
        &pool,
        tag,
        "cost",
        vec![
            "purchase.view".to_owned(),
            "purchase.manage".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
        Vec::new(),
        true,
    )
    .await;
    let finance_login = add_staff(
        &pool,
        tag,
        "fin",
        vec![
            "finance.reconcile".to_owned(),
            "purchase.view".to_owned(),
            "export.execute".to_owned(),
        ],
        true,
        Vec::new(),
        false,
    )
    .await;
    let no_export_login = add_staff(
        &pool,
        tag,
        "noexp",
        vec!["finance.reconcile".to_owned(), "purchase.view".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let viewer_login = add_staff(
        &pool,
        tag,
        "view",
        vec!["purchase.view".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let restricted_login = add_staff(
        &pool,
        tag,
        "restr",
        vec!["purchase.view".to_owned(), "purchase.manage".to_owned()],
        false,
        vec![other_warehouse_id],
        false,
    )
    .await;
    let outsider_login = add_staff(
        &pool,
        tag,
        "out",
        vec!["order.view".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let buyer = staff_login(&router, &buyer_login).await;
    let buyer_cost = staff_login(&router, &buyer_cost_login).await;
    let finance = staff_login(&router, &finance_login).await;
    let no_export = staff_login(&router, &no_export_login).await;
    let viewer = staff_login(&router, &viewer_login).await;
    let restricted = staff_login(&router, &restricted_login).await;
    let outsider = staff_login(&router, &outsider_login).await;

    Some(Fixture {
        pool,
        router,
        warehouse_id,
        other_warehouse_id,
        sku_code,
        supplier_id,
        disabled_supplier_id,
        buyer,
        buyer_cost,
        finance,
        no_export,
        viewer,
        restricted,
        outsider,
    })
}

/// 建采购单草稿（100 箱 × 3600 分 = 360000 分），返回 `(po_no, 响应)`。
async fn create_po(
    fx: &Fixture,
    token: &str,
    key: &str,
    qty_boxes: i64,
    unit_price_cent: i64,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-orders",
        token,
        Some(key),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "sku_code": fx.sku_code,
                "unit_name": "箱",
                "qty_ordered": qty_boxes,
                "unit_price_cent": unit_price_cent,
            }],
        })),
    )
    .await
}

async fn submit_po(fx: &Fixture, token: &str, key: &str, po_no: &str) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/purchase-orders/{po_no}/submit"),
        token,
        Some(key),
        None,
    )
    .await
}

/// 建入库草稿（按箱数折基础单位），返回 `(status, body)`。
async fn create_receipt(
    fx: &Fixture,
    token: &str,
    key: &str,
    po_no: &str,
    po_item_id: i64,
    qty_base: i64,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-receipts",
        token,
        Some(key),
        Some(json!({
            "po_no": po_no,
            "items": [{"po_item_id": po_item_id, "qty_base": qty_base}],
        })),
    )
    .await
}

async fn confirm_doc(fx: &Fixture, token: &str, key: &str, uri: &str) -> (StatusCode, Value) {
    call(&fx.router, Method::POST, uri, token, Some(key), None).await
}

async fn stock_cent(fx: &Fixture, warehouse_id: i64) -> (i64, i64) {
    let row: (i64, i64) = sqlx::query_as(
        "SELECT on_hand, (cost_value * 100)::bigint FROM stock_balances
          WHERE warehouse_id = $1 AND sku_id = (SELECT id FROM skus WHERE code = $2)",
    )
    .bind(warehouse_id)
    .bind(&fx.sku_code)
    .fetch_one(&fx.pool)
    .await
    .expect("读库存余额");
    row
}

async fn ledger_balance(fx: &Fixture, supplier_id: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cent), 0)::bigint FROM supplier_ledger_entries
          WHERE supplier_id = $1",
    )
    .bind(supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读往来余额")
}

async fn movement_count(fx: &Fixture, kind: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM stock_movements
          WHERE warehouse_id = $1 AND kind = $2
            AND sku_id = (SELECT id FROM skus WHERE code = $3)",
    )
    .bind(fx.warehouse_id)
    .bind(kind)
    .bind(&fx.sku_code)
    .fetch_one(&fx.pool)
    .await
    .expect("读流水条数")
}

/// 店铺时区（+08:00）下的业务日（可偏移天数），与 `ShopTimeZone::default_cn()` 对齐。
///
/// 用例里的「今天」必须按**店铺时区**取：应用侧业务日来自 `ShopTimeZone`，与数据库会话时区
/// 可能差一天，直接用 `CURRENT_DATE` 会让封账 / 期间断言错位。
async fn shop_date(pool: &PgPool, offset_days: i64) -> String {
    sqlx::query_scalar(&format!(
        "SELECT to_char(((now() AT TIME ZONE 'Asia/Shanghai')::date + ({offset_days})), 'YYYY-MM-DD')"
    ))
    .fetch_one(pool)
    .await
    .expect("读业务日")
}

/// 店铺时区下当月 1 日。
async fn shop_month_start(pool: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT to_char(date_trunc('month', (now() AT TIME ZONE 'Asia/Shanghai')::date), 'YYYY-MM-DD')",
    )
    .fetch_one(pool)
    .await
    .expect("读月初")
}

// ---------------------------------------------------------------------------
// U163 / U185：建采购单、提交、校验与幂等
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u163_purchase_order_create_submit_validation_and_idempotency() {
    let tag = format!("m407a{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // U163：100 箱 × 36 元 = 360000 分；1 箱 = 12 瓶 → qty_base_ordered = 1200
    let (status, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 100, 3600).await;
    assert_eq!(status, StatusCode::CREATED, "建采购单失败：{created}");
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    assert!(po_no.starts_with("CG"), "单号前缀必须是 CG：{po_no}");
    assert_eq!(created["status"], "draft");
    assert_eq!(created["total_amount_cent"], 360000);
    assert_eq!(created["items"][0]["qty_base_ordered"], 1200);
    assert_eq!(created["items"][0]["factor_snapshot"], 12);
    assert_eq!(created["items"][0]["amount_cent"], 360000);
    assert_eq!(created["items"][0]["base_unit_price_cent"], 300);
    assert_eq!(created["open_base"], 1200);
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");

    // U185：同键同参重放 200；同键异参 409
    let (status, replay) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 100, 3600).await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replay}");
    assert_eq!(replay["po_no"], po_no.as_str());
    let (status, conflict) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 101, 3600).await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参必须 409：{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM purchase_orders WHERE po_no = $1")
        .bind(&po_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读采购单数");
    assert_eq!(count, 1, "重放不得产生第二张单");

    // 提交 → submitted；再次提交 409 且平铺 current_status / allowed_actions
    let (status, submitted) = submit_po(&fx, &fx.buyer, &format!("po-sub-{tag}"), &po_no).await;
    assert_eq!(status, StatusCode::OK, "提交失败：{submitted}");
    assert_eq!(submitted["status"], "submitted");
    let (status, again) = submit_po(&fx, &fx.buyer, &format!("po-sub2-{tag}"), &po_no).await;
    assert_eq!(status, StatusCode::CONFLICT, "重复提交必须 409：{again}");
    assert_eq!(again["code"], "STATE_CONFLICT");
    assert_eq!(again["current_status"], "submitted");
    assert!(
        again["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .iter()
            .any(|action| action == "receive_purchase"),
        "409 必须平铺 allowed_actions：{again}"
    );

    // 供应商停用 422 SUPPLIER_DISABLED
    let (status, disabled) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-orders",
        &fx.buyer,
        Some(&format!("po-dis-{tag}")),
        Some(json!({
            "supplier_id": fx.disabled_supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{"sku_code": fx.sku_code, "unit_name": "箱", "qty_ordered": 1, "unit_price_cent": 3600}],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用供应商必须 422：{disabled}"
    );
    assert_eq!(disabled["code"], "SUPPLIER_DISABLED");

    // C30：采购单位必须引用该规格已有单位
    let (status, bad_unit) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-orders",
        &fx.buyer,
        Some(&format!("po-unit-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{"sku_code": fx.sku_code, "unit_name": "提", "qty_ordered": 1, "unit_price_cent": 3600}],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "未知采购单位必须 422：{bad_unit}"
    );
    assert_eq!(bad_unit["code"], "VALIDATION_FAILED");

    // 单价必须能被换算倍数整除（入库按基础单位计价）
    let (status, not_divisible) =
        create_po(&fx, &fx.buyer, &format!("po-div-{tag}"), 1, 3601).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "单价不整除必须 422：{not_divisible}"
    );

    // 缺幂等键 422
    let (status, no_key) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-orders",
        &fx.buyer,
        None,
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{"sku_code": fx.sku_code, "unit_name": "箱", "qty_ordered": 1, "unit_price_cent": 3600}],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺幂等键必须 422：{no_key}"
    );

    // 入库草稿引用采购明细 id（供后续用例复用同一夹具语义）
    assert!(po_item_id > 0);
}

// ---------------------------------------------------------------------------
// U164 / U165：分批入库、超收与重复确认
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u164_u165_batched_receipts_over_receipt_and_double_confirm() {
    let tag = format!("m407b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 100, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    let (status, submitted) = submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    assert_eq!(status, StatusCode::OK, "{submitted}");

    // 第一批 30 箱（360 瓶）→ partially_received
    let (status, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        360,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建入库单失败：{r1}");
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    assert!(r1_no.starts_with("RK"), "入库单号前缀必须是 RK：{r1_no}");
    assert_eq!(r1["total_amount_cent"], 108000);
    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认入库失败：{confirmed}");
    assert_eq!(confirmed["status"], "confirmed");
    let (on_hand, cost_cent) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 360);
    assert_eq!(cost_cent, 108000, "入库金额按 amount_cent/100 进库存金额");
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 108000);

    // 第二批 50 箱（600 瓶）→ 仍 partially_received
    let (_, r2) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r2-{tag}"),
        &po_no,
        po_item_id,
        600,
    )
    .await;
    let r2_no = r2["receipt_no"].as_str().expect("入库单号").to_owned();
    let (status, _) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r2c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r2_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, po) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/purchase-orders/{po_no}"),
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(po["status"], "partially_received");
    assert_eq!(po["received_base"], 960);
    assert_eq!(po["open_base"], 240);

    // U165：累计已收 80 箱，再收 30 箱 → 建单即 422 PURCHASE_OVER_RECEIPT
    let (status, over) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("over-{tag}"),
        &po_no,
        po_item_id,
        360,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超收必须 422：{over}"
    );
    assert_eq!(over["code"], "PURCHASE_OVER_RECEIPT");

    // 两张草稿各 20 箱 / 1 箱：建单时都放行（草稿不占待收），确认时在采购单行锁内裁决
    let (_, r3) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r3-{tag}"),
        &po_no,
        po_item_id,
        240,
    )
    .await;
    let r3_no = r3["receipt_no"].as_str().expect("入库单号").to_owned();
    let (status, r4) =
        create_receipt(&fx, &fx.buyer, &format!("r4-{tag}"), &po_no, po_item_id, 12).await;
    assert_eq!(status, StatusCode::CREATED, "草稿入库应放行：{r4}");
    let r4_no = r4["receipt_no"].as_str().expect("入库单号").to_owned();

    let (status, _) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r3c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r3_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, po) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/purchase-orders/{po_no}"),
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(po["status"], "completed", "全部收完应 completed：{po}");
    assert_eq!(po["open_base"], 0);

    // 确认时超收 422（草稿在确认前不占量，确认才是权威判定）
    let (status, over_confirm) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r4c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r4_no}/confirm"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "确认时超收必须 422：{over_confirm}"
    );
    assert_eq!(over_confirm["code"], "PURCHASE_OVER_RECEIPT");

    // 重复确认同一入库单 → 409 RECEIPT_ALREADY_CONFIRMED，库存/应付只增一次
    let (status, twice) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r3c2-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r3_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认必须 409：{twice}");
    assert_eq!(twice["code"], "RECEIPT_ALREADY_CONFIRMED");

    let (on_hand, cost_cent) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 1200, "100 箱 = 1200 瓶");
    assert_eq!(cost_cent, 360000, "应付与库存金额一致");
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 360000);
    assert_eq!(
        movement_count(&fx, "purchase_in").await,
        3,
        "每张已确认入库单每明细一条流水"
    );
}

// ---------------------------------------------------------------------------
// U166：已入库不得取消；关闭剩余必须填原因；关闭后不再收
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u166_cancel_not_allowed_and_close_remaining() {
    let tag = format!("m407c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 100, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        360,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;

    // 已部分入库 → 取消 409 PURCHASE_CANCEL_NOT_ALLOWED
    let (status, cancel) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("cancel-{tag}"),
        &format!("/api/v1/admin/purchase-orders/{po_no}/cancel"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已入库不得取消：{cancel}");
    assert_eq!(cancel["code"], "PURCHASE_CANCEL_NOT_ALLOWED");
    assert_eq!(cancel["current_status"], "partially_received");
    assert!(
        cancel["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .iter()
            .any(|action| action == "close_purchase"),
        "只能关闭剩余：{cancel}"
    );

    // 关闭剩余：必须填原因
    let (status, no_reason) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/purchase-orders/{po_no}/close"),
        &fx.buyer,
        Some(&format!("close-noreason-{tag}")),
        Some(json!({"reason": "   "})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺原因必须 422：{no_reason}"
    );

    let (status, closed) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/purchase-orders/{po_no}/close"),
        &fx.buyer,
        Some(&format!("close-{tag}")),
        Some(json!({"reason": "供应商停产，剩余不再收"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "关闭剩余失败：{closed}");
    assert_eq!(closed["status"], "closed");
    assert_eq!(
        closed["closed_base"], 840,
        "剩余 70 箱 = 840 瓶记入 qty_closed_base"
    );
    assert_eq!(closed["open_base"], 0);
    assert_eq!(closed["close_reason"], "供应商停产，剩余不再收");

    // 关闭后不得再入库
    let (status, after_close) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r-after-{tag}"),
        &po_no,
        po_item_id,
        12,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "关闭后不得入库：{after_close}"
    );

    // 草稿采购单可取消；有草稿入库单时不可取消
    let (_, draft) = create_po(&fx, &fx.buyer, &format!("po2-{tag}"), 10, 3600).await;
    let draft_no = draft["po_no"].as_str().expect("单号").to_owned();
    let (status, cancelled) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("cancel2-{tag}"),
        &format!("/api/v1/admin/purchase-orders/{draft_no}/cancel"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "草稿取消失败：{cancelled}");
    assert_eq!(cancelled["status"], "cancelled");

    let (_, po3) = create_po(&fx, &fx.buyer, &format!("po3-{tag}"), 10, 3600).await;
    let po3_no = po3["po_no"].as_str().expect("单号").to_owned();
    let po3_item = po3["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub3-{tag}"), &po3_no).await;
    create_receipt(&fx, &fx.buyer, &format!("r3-{tag}"), &po3_no, po3_item, 12).await;
    let (status, cancel3) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("cancel3-{tag}"),
        &format!("/api/v1/admin/purchase-orders/{po3_no}/cancel"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已有入库单（含草稿）不得取消：{cancel3}"
    );
    assert_eq!(cancel3["code"], "PURCHASE_CANCEL_NOT_ALLOWED");
}

// ---------------------------------------------------------------------------
// U167 / U168：采购退货按当前均价出库 + 价差快照；超退 422
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u167_u168_return_price_diff_snapshot_and_qty_exceeded() {
    let tag = format!("m407d{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 入库 10 箱 @3600 分/箱（3.00 元/瓶），再入 10 箱 @4200 分/箱（3.50 元/瓶）
    // → 240 瓶 / 780.00 元 → 当前均价 3.25 元/瓶
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 20, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    let receipt_item_id = r1["items"][0]["id"].as_i64().expect("入库明细 id");

    let (_, po2) = create_po(&fx, &fx.buyer, &format!("po2-{tag}"), 10, 4200).await;
    let po2_no = po2["po_no"].as_str().expect("单号").to_owned();
    let po2_item = po2["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub2-{tag}"), &po2_no).await;
    let (_, r2) =
        create_receipt(&fx, &fx.buyer, &format!("r2-{tag}"), &po2_no, po2_item, 120).await;
    let r2_no = r2["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r2c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r2_no}/confirm"),
    )
    .await;

    let (on_hand, cost_cent) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 240);
    assert_eq!(cost_cent, 78000, "360 + 420 = 780 元");

    // 退货前的采购单待收量：PO1 下 20 箱只收 10 箱，剩 10 箱（120 瓶）未收
    let (_, po_before) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/purchase-orders/{po_no}"),
        &fx.buyer,
        None,
        None,
    )
    .await;
    let open_before = po_before["open_base"].as_i64().expect("待收量");
    assert_eq!(open_before, 120);

    // U167：退 12 瓶，原退价 3.00 元/瓶（3600 分），当前均价 3.25 元/瓶
    // 用带成本可见性的账号建单与确认，响应里才带成本/价差字段。
    let (status, ret) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer_cost,
        Some(&format!("ret-{tag}")),
        Some(json!({
            "receipt_no": r1_no,
            "reason": "包装破损",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 12}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建退货单失败：{ret}");
    let return_no = ret["return_no"].as_str().expect("退货单号").to_owned();
    assert!(
        return_no.starts_with("TH"),
        "退货单号前缀必须是 TH：{return_no}"
    );
    assert_eq!(ret["total_amount_cent"], 3600, "按原退价 300 分/瓶");

    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.buyer_cost,
        &format!("retc-{tag}"),
        &format!("/api/v1/admin/purchase-returns/{return_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认退货失败：{confirmed}");
    assert_eq!(confirmed["status"], "confirmed");
    // 按当前均价 3.25 元/瓶出库 12 瓶 = 39.00 元；价差 = 3900 − 3600 = 300 分
    assert_eq!(confirmed["price_diff_cent"], 300, "价差快照：{confirmed}");
    assert_eq!(confirmed["total_cost_value"], "39.00000000");

    let (on_hand, cost_cent) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 228);
    assert_eq!(cost_cent, 74100, "780 − 39 = 741 元");
    assert_eq!(
        ledger_balance(&fx, fx.supplier_id).await,
        36000 + 42000 - 3600,
        "按原退价冲应付"
    );
    assert_eq!(movement_count(&fx, "purchase_return_out").await, 1);

    // 成本字段按 cost.view + can_view_cost 双条件返回
    let (status, hidden) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/purchase-returns/{return_no}"),
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        hidden["total_cost_value"].is_null(),
        "无成本权限不得返回成本：{hidden}"
    );
    assert!(hidden["price_diff_cent"].is_null());
    let (status, visible) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/purchase-returns/{return_no}"),
        &fx.buyer_cost,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(visible["price_diff_cent"], 300);

    // P1-4 真库证据：生产确认退货写路径把 `price_diff_cent` 写入审计原始数据，
    // 无 cost_visible 的审计查看者读取详情时必须被遮蔽，有双条件时才可见。
    let (audit_id, stored_diff): (i64, Option<i64>) = sqlx::query_as(
        "SELECT id, (after_data->>'price_diff_cent')::bigint FROM audit_logs
          WHERE action = 'purchase_return.confirmed' AND after_data->>'return_no' = $1
          ORDER BY id DESC LIMIT 1",
    )
    .bind(&return_no)
    .fetch_one(&fx.pool)
    .await
    .expect("直查退货审计");
    assert_eq!(stored_diff, Some(300), "审计原始数据应记录成本价差");
    let audit_viewer = add_staff(
        &fx.pool,
        "audmask",
        &tag,
        vec!["audit.view".to_owned()],
        true,
        vec![],
        false,
    )
    .await;
    let audit_viewer_token = staff_login(&fx.router, &audit_viewer).await;
    let (status, audit_hidden) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        &audit_viewer_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "退货审计详情失败：{audit_hidden}");
    assert!(
        audit_hidden["after_data"]["price_diff_cent"].is_null(),
        "无成本可见性时审计必须遮蔽 price_diff_cent：{audit_hidden}"
    );
    let audit_cost_viewer = add_staff(
        &fx.pool,
        "audcost",
        &tag,
        vec!["audit.view".to_owned(), "cost.view".to_owned()],
        true,
        vec![],
        true,
    )
    .await;
    let audit_cost_token = staff_login(&fx.router, &audit_cost_viewer).await;
    let (status, audit_visible) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        &audit_cost_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "退货审计详情失败：{audit_visible}");
    assert_eq!(audit_visible["after_data"]["price_diff_cent"], 300);

    // U168：已入库 10 箱、已退 1 箱（未退 9 箱 = 108 瓶），再退 10 箱 = 120 瓶 → 422 PURCHASE_RETURN_QTY_EXCEEDED
    let (status, over) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("ret-over-{tag}")),
        Some(json!({
            "receipt_no": r1_no,
            "reason": "超退",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 120}],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超退必须 422：{over}"
    );
    assert_eq!(over["code"], "PURCHASE_RETURN_QTY_EXCEEDED");
    let (on_hand_after, cost_after) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand_after, 228, "超退不得动库存");
    assert_eq!(cost_after, 74100);

    // 退货不回补原采购待收量
    let (_, po) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/purchase-orders/{po_no}"),
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(
        po["open_base"].as_i64(),
        Some(open_before),
        "退货不得回补待收量：{po}"
    );

    // 可用库存不足（全部被预留）→ 确认退货 422 PURCHASE_RETURN_QTY_EXCEEDED
    sqlx::query(
        "UPDATE stock_balances SET reserved = on_hand
          WHERE warehouse_id = $1 AND sku_id = (SELECT id FROM skus WHERE code = $2)",
    )
    .bind(fx.warehouse_id)
    .bind(&fx.sku_code)
    .execute(&fx.pool)
    .await
    .expect("占满预留");
    let (status, ret2) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("ret2-{tag}")),
        Some(json!({
            "receipt_no": r1_no,
            "reason": "可用库存不足",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 12}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ret2}");
    let return2_no = ret2["return_no"].as_str().expect("退货单号").to_owned();
    let (status, insufficient) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("ret2c-{tag}"),
        &format!("/api/v1/admin/purchase-returns/{return2_no}/confirm"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "可用库存不足必须 422：{insufficient}"
    );
    assert_eq!(insufficient["code"], "PURCHASE_RETURN_QTY_EXCEEDED");
    let (on_hand_final, _) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand_final, 228, "失败不得扣库存");
}

// ---------------------------------------------------------------------------
// U169：供应商付款 / 收回退款与往来方向
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u169_supplier_payment_and_refund_ledger_direction() {
    let tag = format!("m407e{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 入库 100 箱 → 应付 360000
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 100, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        1200,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 360000);

    // 付款 200000 → 往来 payment 负向
    let (status, payment) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 200000,
            "method": "bank",
            "note": "首期款",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "登记付款失败：{payment}");
    let payment_no = payment["payment_no"].as_str().expect("付款单号").to_owned();
    assert!(
        payment_no.starts_with("FK"),
        "付款单号前缀必须是 FK：{payment_no}"
    );
    assert_eq!(payment["status"], "draft");
    assert_eq!(
        ledger_balance(&fx, fx.supplier_id).await,
        360000,
        "草稿不入往来"
    );

    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("payc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{payment_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认付款失败：{confirmed}");
    assert_eq!(confirmed["status"], "confirmed");
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 160000);

    // 收回退款 360 → 往来 supplier_refund 正向
    let (status, refund) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("ref-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "supplier_refund",
            "amount_cent": 360,
            "method": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    let refund_no = refund["payment_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("refc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{refund_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 160360);

    // 重复确认 → 409，同来源同类型只入账一次
    let (status, twice) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("payc2-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{payment_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认必须 409：{twice}");
    let entries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM supplier_ledger_entries
          WHERE supplier_id = $1 AND source_type = 'supplier_payment'",
    )
    .bind(fx.supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读往来条数");
    assert_eq!(entries, 2, "两笔确认各一条往来");

    // 停用供应商不得登记付款
    let (status, disabled) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-dis-{tag}")),
        Some(json!({
            "supplier_id": fx.disabled_supplier_id,
            "kind": "payment",
            "amount_cent": 100,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{disabled}");
    assert_eq!(disabled["code"], "SUPPLIER_DISABLED");

    // 无 purchase.pay 不得登记付款（403）
    let (status, forbidden) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.viewer,
        Some(&format!("pay-view-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 100,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无付款授权必须 403：{forbidden}"
    );
}

// ---------------------------------------------------------------------------
// U161 / U162：供应商期间对账与同期唯一
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u161_u162_supplier_settlement_and_overlap() {
    let tag = format!("m407f{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 期间一律取「过去」：生成时期间结束日不得晚于当前业务日（评审 P1-2）。
    let period_a_start = shop_date(&fx.pool, -60).await;
    let period_a_end = shop_date(&fx.pool, -31).await;
    let period_b_start = shop_date(&fx.pool, -30).await;
    let period_b_end = shop_date(&fx.pool, 0).await;

    // 直接种往来：入库 360000、退货 36000、付款 200000（U161 示例 → 期末 124000）
    // source_id 按供应商 id 派生，保证跨次运行唯一（`ux_sle_source`）；业务日落在期间 A 内。
    for (index, (kind, amount, source_type)) in [
        ("receipt", 360000_i64, "purchase_receipt"),
        ("return", -36000, "purchase_return"),
        ("payment", -200000, "supplier_payment"),
    ]
    .into_iter()
    .enumerate()
    {
        let source_id = fx.supplier_id * 1000 + index as i64 + 1;
        sqlx::query(
            "INSERT INTO supplier_ledger_entries
               (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
             VALUES ($1, ((now() AT TIME ZONE 'Asia/Shanghai')::date - 45), $2, $3, $4, $5, $6)",
        )
        .bind(fx.supplier_id)
        .bind(kind)
        .bind(amount)
        .bind(source_type)
        .bind(source_id)
        .bind(format!("SEED-{source_id}"))
        .execute(&fx.pool)
        .await
        .expect("种往来");
    }

    let body = json!({
        "supplier_id": fx.supplier_id,
        "period_start": period_a_start,
        "period_end": period_a_end,
    });
    let (status, created) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成对账单失败：{created}");
    assert_eq!(created["status"], "draft");
    assert_eq!(created["opening_balance_cent"], 0);
    assert_eq!(created["receipt_cent"], 360000);
    assert_eq!(created["return_cent"], 36000);
    assert_eq!(created["payment_cent"], 200000);
    assert_eq!(created["supplier_refund_cent"], 0);
    assert_eq!(created["adjustment_cent"], 0);
    assert_eq!(
        created["closing_balance_cent"], 124000,
        "期末 = 期初 + 入库 − 退货 − 付款"
    );
    let settlement_id = created["id"].as_i64().expect("对账单 id");

    // 同键重放 200
    let (status, replay) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replay}");
    assert_eq!(replay["id"], settlement_id);

    // U162：同期 / 重叠期间 409 SETTLEMENT_PERIOD_OVERLAP
    let (status, overlap) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-over-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "period_start": shop_date(&fx.pool, -45).await,
            "period_end": shop_date(&fx.pool, -20).await,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "期间重叠必须 409：{overlap}");
    assert_eq!(overlap["code"], "SETTLEMENT_PERIOD_OVERLAP");

    // 预期期末与账本不符 → 422 RECON_AMOUNT_MISMATCH（该期间无往来，期末应为 0）
    let (status, mismatch) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-mis-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "period_start": shop_date(&fx.pool, -90).await,
            "period_end": shop_date(&fx.pool, -61).await,
            "expected_closing_cent": 999,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "金额不符必须 422：{mismatch}"
    );
    assert_eq!(mismatch["code"], "RECON_AMOUNT_MISMATCH");

    // 后续期间：期初 = 上期期末 124000
    let (status, next) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-next-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "period_start": period_b_start,
            "period_end": period_b_end,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{next}");
    assert_eq!(next["opening_balance_cent"], 124000);
    assert_eq!(next["closing_balance_cent"], 124000);

    // 确认 → confirmed；重复确认 409（已确认不可改数）
    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssc-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{settlement_id}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认对账单失败：{confirmed}");
    assert_eq!(confirmed["status"], "confirmed");
    let (status, again) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssc2-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{settlement_id}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认必须 409：{again}");
    assert_eq!(again["current_status"], "confirmed");

    // 对账汇总与下钻
    let (status, recon) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/reconciliations/suppliers?supplier_id={}",
            fx.supplier_id
        ),
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{recon}");
    assert_eq!(recon["items"][0]["balance_cent"], 124000);
    assert_eq!(recon["items"][0]["receipt_cent"], 360000);
    assert_eq!(recon["items"][0]["return_cent"], 36000);
    assert_eq!(recon["items"][0]["payment_cent"], 200000);

    let (status, ledger) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/suppliers/{}/ledger", fx.supplier_id),
        &fx.finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ledger}");
    assert_eq!(ledger["items"].as_array().expect("往来明细").len(), 3);
}

#[tokio::test]
async fn u170_permissions_scope_and_time_window() {
    let tag = format!("m407g{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 采购账号不得触达销售订单接口
    let (status, orders) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/orders",
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "采购不得访问订单接口：{orders}"
    );

    // 无采购授权的账号全部 403
    let (status, _) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/suppliers",
        &fx.outsider,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = create_po(&fx, &fx.outsider, &format!("po-out-{tag}"), 1, 3600).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 只授 purchase.view 不得建单
    let (status, _) = create_po(&fx, &fx.viewer, &format!("po-view-{tag}"), 1, 3600).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, list) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/purchase-orders",
        &fx.viewer,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "只读账号可查列表：{list}");

    // 写限目标仓：受限账号（仅乙仓）对甲仓建单 403
    let (status, cross) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-orders",
        &fx.restricted,
        Some(&format!("po-restr-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{"sku_code": fx.sku_code, "unit_name": "箱", "qty_ordered": 1, "unit_price_cent": 3600}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非目标仓写必须 403：{cross}");

    // 采购身份库存/在途全仓只读：甲仓 + 乙仓的单都能查到
    let (_, own) = create_po(&fx, &fx.buyer, &format!("po-a-{tag}"), 1, 3600).await;
    assert_eq!(own["warehouse_id"], fx.warehouse_id);
    let (status, other) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-orders",
        &fx.restricted,
        Some(&format!("po-b-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.other_warehouse_id,
            "items": [{"sku_code": fx.sku_code, "unit_name": "箱", "qty_ordered": 1, "unit_price_cent": 3600}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "授权仓可写：{other}");
    let (status, all) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/purchase-orders",
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let warehouses: Vec<i64> = all["items"]
        .as_array()
        .expect("列表")
        .iter()
        .filter_map(|item| item["warehouse_id"].as_i64())
        .collect();
    assert!(warehouses.contains(&fx.warehouse_id));
    assert!(
        warehouses.contains(&fx.other_warehouse_id),
        "全仓只读：{all}"
    );

    // 受限账号列表只看到自己的仓
    let (status, restricted_list) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/purchase-orders",
        &fx.restricted,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for item in restricted_list["items"].as_array().expect("列表") {
        assert_eq!(
            item["warehouse_id"], fx.other_warehouse_id,
            "范围外不得可见"
        );
    }

    // 时间范围默认近 24 个月：三年前的单不进列表
    let old_po_no = format!("CG-OLD-{tag}");
    sqlx::query(
        "INSERT INTO purchase_orders
           (po_no, supplier_id, warehouse_id, business_date, status, total_amount_cent)
         VALUES ($1, $2, $3, (CURRENT_DATE - interval '3 years')::date, 'draft', 0)",
    )
    .bind(&old_po_no)
    .bind(fx.supplier_id)
    .bind(fx.warehouse_id)
    .execute(&fx.pool)
    .await
    .expect("种历史采购单");
    let (status, recent) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/purchase-orders",
        &fx.buyer,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let po_nos: Vec<&str> = recent["items"]
        .as_array()
        .expect("列表")
        .iter()
        .filter_map(|item| item["po_no"].as_str())
        .collect();
    assert!(
        !po_nos.contains(&old_po_no.as_str()),
        "超出 24 个月不得进列表：{recent}"
    );

    // 导出：未授权 403 且不生成文件；授权账号可导出
    let (status, _) = get_text(
        &fx.router,
        "/api/v1/admin/reconciliations/suppliers/export",
        &fx.no_export,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "导出未授权必须 403");
    let (status, csv) = get_text(
        &fx.router,
        "/api/v1/admin/reconciliations/suppliers/export",
        &fx.finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "授权导出应 200：{csv}");
    assert!(
        csv.starts_with("supplier_id,code,name,balance_cent"),
        "{csv}"
    );
    let exported: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'reconciliation.exported'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读导出审计");
    assert!(exported >= 1, "导出必须写审计");

    // 供应商档案：新建 / 编辑 / 启停
    let (status, supplier) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/suppliers",
        &fx.buyer,
        None,
        Some(json!({"code": format!("SUP7N{tag}"), "name": "新供应商", "phone": "13900008888"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建供应商失败：{supplier}");
    let supplier_id = supplier["id"].as_i64().expect("供应商 id");
    let (status, duplicated) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/suppliers",
        &fx.buyer,
        None,
        Some(json!({"code": format!("SUP7N{tag}"), "name": "重复编码"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "编码重复必须 422：{duplicated}"
    );

    let (status, updated) = call(
        &fx.router,
        Method::PUT,
        &format!("/api/v1/admin/suppliers/{supplier_id}"),
        &fx.buyer,
        None,
        Some(json!({"name": "新供应商（改名）", "contact_name": "李经理"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "新供应商（改名）");

    let (status, disabled) = call(
        &fx.router,
        Method::PUT,
        &format!("/api/v1/admin/suppliers/{supplier_id}/status"),
        &fx.buyer,
        None,
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{disabled}");
    assert_eq!(disabled["status"], "disabled");
    let (status, same) = call(
        &fx.router,
        Method::PUT,
        &format!("/api/v1/admin/suppliers/{supplier_id}/status"),
        &fx.buyer,
        None,
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "连续设置同一状态 409：{same}");
    assert_eq!(same["current_status"], "disabled");

    // 评审 B1：启停流水归属必须是 doc_type='supplier' + doc_id=supplier_id，
    // 且不得把供应商 id 写成对账单流水（旧实现写 doc_type='supplier_settlement'，本断言必红）。
    let supplier_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM doc_status_logs WHERE doc_type = 'supplier' AND doc_id = $1",
    )
    .bind(supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读供应商状态流水");
    assert_eq!(supplier_logs, 1, "启停必须写一条 doc_type='supplier' 流水");
    let wrong_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM doc_status_logs
          WHERE doc_type = 'supplier_settlement' AND doc_id = $1",
    )
    .bind(supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读错归属流水");
    assert_eq!(wrong_logs, 0, "不得把供应商启停写成对账单流水（B1）");
    let log_shape: (String, String, String) = sqlx::query_as(
        "SELECT from_status, to_status, event FROM doc_status_logs
          WHERE doc_type = 'supplier' AND doc_id = $1",
    )
    .bind(supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读流水形状");
    assert_eq!(log_shape.0, "active");
    assert_eq!(log_shape.1, "disabled");
    assert_eq!(log_shape.2, "supplier_status_changed");
    let (status, _) = call(
        &fx.router,
        Method::PUT,
        "/api/v1/admin/suppliers/99999999/status",
        &fx.buyer,
        None,
        Some(json!({"status": "active"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知供应商 404");
}

// ---------------------------------------------------------------------------
// U183 / U184：并发只入账一次
// ---------------------------------------------------------------------------
#[tokio::test]
async fn u183_u184_concurrent_confirm_posts_once() {
    let tag = format!("m407h{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // U183：待收 20 箱，两张各 20 箱的入库单并发确认 → 恰一成功，另一 422
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 20, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, a) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("ra-{tag}"),
        &po_no,
        po_item_id,
        240,
    )
    .await;
    let (_, b) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("rb-{tag}"),
        &po_no,
        po_item_id,
        240,
    )
    .await;
    let a_no = a["receipt_no"].as_str().expect("单号").to_owned();
    let b_no = b["receipt_no"].as_str().expect("单号").to_owned();
    let a_item = a["items"][0]["id"].as_i64().expect("入库明细 id");
    let b_item = b["items"][0]["id"].as_i64().expect("入库明细 id");

    let uri_a = format!("/api/v1/admin/purchase-receipts/{a_no}/confirm");
    let uri_b = format!("/api/v1/admin/purchase-receipts/{b_no}/confirm");
    let key_a = format!("rac-{tag}");
    let key_b = format!("rbc-{tag}");
    let (left, right) = tokio::join!(
        confirm_doc(&fx, &fx.buyer, &key_a, &uri_a),
        confirm_doc(&fx, &fx.buyer, &key_b, &uri_b),
    );
    let statuses = [left.0, right.0];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1,
        "恰一张入库单确认成功：{left:?} / {right:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::UNPROCESSABLE_ENTITY)
            .count(),
        1,
        "另一张必须 422 PURCHASE_OVER_RECEIPT：{left:?} / {right:?}"
    );
    let (on_hand, cost_cent) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 240, "库存只增 20 箱一次");
    assert_eq!(cost_cent, 72000);
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 72000);
    assert_eq!(movement_count(&fx, "purchase_in").await, 1);

    // U184：同一退货单并发确认 → 只执行一次（退货必须挂在确认成功的那张入库单上）
    let (winner_no, winner_item) = if left.0 == StatusCode::OK {
        (a_no.clone(), a_item)
    } else {
        (b_no.clone(), b_item)
    };
    let (status, ret) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("ret-{tag}")),
        Some(json!({
            "receipt_no": winner_no,
            "reason": "并发退货",
            "items": [{"receipt_item_id": winner_item, "qty_base": 12}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ret}");
    let return_no = ret["return_no"].as_str().expect("单号").to_owned();
    let uri = format!("/api/v1/admin/purchase-returns/{return_no}/confirm");
    let key_one = format!("retc1-{tag}");
    let key_two = format!("retc2-{tag}");
    let (left, right) = tokio::join!(
        confirm_doc(&fx, &fx.buyer, &key_one, &uri),
        confirm_doc(&fx, &fx.buyer, &key_two, &uri),
    );
    let statuses = [left.0, right.0];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1,
        "退货确认只成功一次：{left:?} / {right:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CONFLICT)
            .count(),
        1,
        "另一并发必须 409：{left:?} / {right:?}"
    );
    let (on_hand, cost_cent) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 228, "库存只扣一次");
    assert_eq!(cost_cent, 72000 - 3600);
    assert_eq!(movement_count(&fx, "purchase_return_out").await, 1);
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 72000 - 3600);
}

// ---------------------------------------------------------------------------
// 评审 P1-1 / P2-1：付款确认走资金事务（失败整体回滚）+ 超付与重复付款提示
// ---------------------------------------------------------------------------
#[tokio::test]
async fn p1_payment_funds_rollback_overpay_and_duplicate_hints() {
    let tag = format!("m407i{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 入库 100 箱 → 应付 360000
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 100, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        1200,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 360000);

    // 超付（允许）：付 500000 > 应付 360000 → 确认后余额为负，overpaid=true 且写审计
    let (status, over) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("over-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 500000,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{over}");
    assert_eq!(
        over["current_balance_cent"], 360000,
        "草稿响应带当前应付余额"
    );
    assert!(over["balance_after_cent"].is_null(), "草稿不动余额");
    assert_eq!(over["overpaid"], false);
    assert_eq!(over["duplicate_suspect"], false);
    let over_no = over["payment_no"].as_str().expect("单号").to_owned();
    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("overc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{over_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "超付允许（预付合法）：{confirmed}");
    assert_eq!(confirmed["balance_after_cent"], -140000);
    assert_eq!(confirmed["overpaid"], true, "超付必须可见：{confirmed}");
    let overpaid_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'supplier_payment.overpaid'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读超付审计");
    assert!(overpaid_audit >= 1, "超付必须写审计标记");

    // 重复付款提示：同供应商 + 同类型 + 同金额 + 同业务日 + 同方式，不同幂等键
    let (status, dup) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("dup-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 500000,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{dup}");
    assert_eq!(
        dup["duplicate_suspect"], true,
        "同金额不同键必须提示：{dup}"
    );
    let dup_no = dup["payment_no"].as_str().expect("单号").to_owned();
    let (status, dup_confirmed) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("dupc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{dup_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提示不阻断：{dup_confirmed}");
    assert_eq!(dup_confirmed["duplicate_suspect"], true);
    let dup_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'supplier_payment.duplicate_suspect'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读重复付款审计");
    assert!(dup_audit >= 1, "疑似重复必须写审计标记");

    // 资金事务失败回滚：预置一条同 (source_type, source_id, kind) 的往来，确认时唯一索引冲突
    // → 资金事务必须整体回滚：付款单仍 draft、无状态流水、无确认审计。
    let (status, rb) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("rb-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 1000,
            "method": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rb}");
    let rb_no = rb["payment_no"].as_str().expect("单号").to_owned();
    let rb_id: i64 = sqlx::query_scalar("SELECT id FROM supplier_payments WHERE payment_no = $1")
        .bind(&rb_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读付款单 id");
    sqlx::query(
        "INSERT INTO supplier_ledger_entries
           (supplier_id, entry_date, kind, amount_cent, source_type, source_id, source_no)
         VALUES ($1, CURRENT_DATE, 'payment', -1, 'supplier_payment', $2, 'CONFLICT')",
    )
    .bind(fx.supplier_id)
    .bind(rb_id)
    .execute(&fx.pool)
    .await
    .expect("预置冲突往来");
    let ledger_before = ledger_balance(&fx, fx.supplier_id).await;

    let (status, failed) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("rbc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{rb_no}/confirm"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "唯一索引冲突必须失败：{failed}"
    );
    let rb_status: String =
        sqlx::query_scalar("SELECT status FROM supplier_payments WHERE id = $1")
            .bind(rb_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读付款单状态");
    assert_eq!(
        rb_status, "draft",
        "资金事务失败必须整体回滚（单据仍 draft）"
    );
    let rb_logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM doc_status_logs
          WHERE doc_type = 'supplier_payment' AND doc_id = $1 AND event = 'confirm'",
    )
    .bind(rb_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读状态流水");
    assert_eq!(rb_logs, 0, "回滚后不得留状态流水");
    let rb_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'supplier_payment.confirmed' AND object_id = $1",
    )
    .bind(rb_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读确认审计");
    assert_eq!(rb_audit, 0, "回滚后不得留确认审计");
    assert_eq!(
        ledger_balance(&fx, fx.supplier_id).await,
        ledger_before,
        "往来只多预置的那一条"
    );
}

// ---------------------------------------------------------------------------
// 评审 P1-2：对账单封账（倒签 / 补录 409）+ 作废 / 重开 + 已付款不可作废
// ---------------------------------------------------------------------------
#[tokio::test]
async fn p1_settlement_freeze_void_and_regenerate() {
    let tag = format!("m407j{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let today = shop_date(&fx.pool, 0).await;
    let month_start = shop_month_start(&fx.pool).await;
    let tomorrow = shop_date(&fx.pool, 1).await;

    // PO 20 箱：先确认入库 10 箱（120 瓶），再建一张 10 箱入库草稿（冻结前已存在）
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 20, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    let (_, r2) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r2-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r2_no = r2["receipt_no"].as_str().expect("入库单号").to_owned();

    // 生成并确认对账单（本月 1 日..今天）→ 该期间封账
    let body = json!({
        "supplier_id": fx.supplier_id,
        "period_start": month_start,
        "period_end": today,
    });
    let (status, settlement) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{settlement}");
    let settlement_id = settlement["id"].as_i64().expect("对账单 id");
    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssc-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{settlement_id}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");

    // 封账：确认冻结前建好的入库草稿 → 409（平铺 current_status + allowed_actions）
    let (status, blocked) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r2c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r2_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "封账期间不得入账：{blocked}");
    assert_eq!(blocked["code"], "STATE_CONFLICT");
    assert_eq!(blocked["current_status"], "confirmed");
    assert!(
        blocked["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .iter()
            .any(|action| action == "void_settlement"),
        "409 必须给出 void_settlement：{blocked}"
    );

    // 封账：补录（新建付款，业务日落在冻结期间）→ 409
    let (status, backfill) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("backfill-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 1000,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "补录必须 409：{backfill}");
    assert_eq!(backfill["current_status"], "confirmed");

    // 不得提前生成：期间结束日晚于当前业务日 → 422
    let (status, future) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-future-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "period_start": month_start,
            "period_end": tomorrow,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "不得提前生成：{future}"
    );

    // 作废（期间内无已确认付款）→ 200 voided
    let (status, voided) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssv-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{settlement_id}/void"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "无付款的已确认对账单可作废：{voided}"
    );
    assert_eq!(voided["status"], "voided");

    // 解冻：之前被挡的入库草稿现在可以确认
    let (status, unblocked) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r2c2-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r2_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "作废后期间解冻：{unblocked}");

    // 作废后同期间可重新生成；草稿也可作废
    let (status, regenerated) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss2-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "作废后该期间可重新生成：{regenerated}"
    );
    let regen_id = regenerated["id"].as_i64().expect("对账单 id");
    let (status, draft_void) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ss2v-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{regen_id}/void"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "草稿可作废：{draft_void}");

    // 已付款不可作废：未冻结期间先确认一笔付款，再生成 + 确认对账单，再作废 → 409
    let (status, pay) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 1000,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{pay}");
    let pay_no = pay["payment_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("payc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{pay_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, s3) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss3-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{s3}");
    let s3_id = s3["id"].as_i64().expect("对账单 id");
    let (status, _) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ss3c-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{s3_id}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, paid_void) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ss3v-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{s3_id}/void"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已付款不可作废：{paid_void}");
    assert_eq!(paid_void["current_status"], "confirmed");
}

// ---------------------------------------------------------------------------
// 评审 P3：两退货并发争同一入库明细 + 并发生成同一期间对账单
// ---------------------------------------------------------------------------
#[tokio::test]
async fn p2_concurrent_returns_on_same_receipt_item_and_settlement_generation() {
    let tag = format!("m407k{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 10, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    let receipt_item_id = r1["items"][0]["id"].as_i64().expect("入库明细 id");

    // 两张退货单各退全部 120 瓶（争同一入库明细的未退量），并发确认 → 恰一成功
    let (status, a) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("ra-{tag}")),
        Some(json!({
            "receipt_no": r1_no,
            "reason": "并发退货甲",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 120}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    let (status, b) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("rb-{tag}")),
        Some(json!({
            "receipt_no": r1_no,
            "reason": "并发退货乙",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 120}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    let a_no = a["return_no"].as_str().expect("单号").to_owned();
    let b_no = b["return_no"].as_str().expect("单号").to_owned();
    let uri_a = format!("/api/v1/admin/purchase-returns/{a_no}/confirm");
    let uri_b = format!("/api/v1/admin/purchase-returns/{b_no}/confirm");
    let key_a = format!("rac-{tag}");
    let key_b = format!("rbc-{tag}");
    let (left, right) = tokio::join!(
        confirm_doc(&fx, &fx.buyer, &key_a, &uri_a),
        confirm_doc(&fx, &fx.buyer, &key_b, &uri_b),
    );
    let statuses = [left.0, right.0];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::OK)
            .count(),
        1,
        "同一入库明细的未退量只够一张退货单：{left:?} / {right:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::UNPROCESSABLE_ENTITY)
            .count(),
        1,
        "另一张必须 422 PURCHASE_RETURN_QTY_EXCEEDED：{left:?} / {right:?}"
    );
    let (on_hand, _) = stock_cent(&fx, fx.warehouse_id).await;
    assert_eq!(on_hand, 0, "库存只扣一次");
    assert_eq!(movement_count(&fx, "purchase_return_out").await, 1);
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 36000 - 36000);

    // 并发生成同一供应商同一期间的对账单 → 一 201、一 409
    let today = shop_date(&fx.pool, 0).await;
    let month_start = shop_month_start(&fx.pool).await;
    let body = json!({
        "supplier_id": fx.supplier_id,
        "period_start": month_start,
        "period_end": today,
    });
    let key_one = format!("ssc1-{tag}");
    let key_two = format!("ssc2-{tag}");
    let (left, right) = tokio::join!(
        call(
            &fx.router,
            Method::POST,
            "/api/v1/admin/supplier-settlements",
            &fx.finance,
            Some(&key_one),
            Some(body.clone()),
        ),
        call(
            &fx.router,
            Method::POST,
            "/api/v1/admin/supplier-settlements",
            &fx.finance,
            Some(&key_two),
            Some(body.clone()),
        ),
    );
    let statuses = [left.0, right.0];
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CREATED)
            .count(),
        1,
        "并发生成只成功一次：{left:?} / {right:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|status| **status == StatusCode::CONFLICT)
            .count(),
        1,
        "另一并发必须 409 SETTLEMENT_PERIOD_OVERLAP：{left:?} / {right:?}"
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM supplier_settlements WHERE supplier_id = $1")
            .bind(fx.supplier_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读对账单数");
    assert_eq!(count, 1, "不得产生第二份");
}

// ---------------------------------------------------------------------------
// 评审 P3：确认类端点同键重放 200 + 退货仓固定为入库仓（不支持跨仓退货）
// ---------------------------------------------------------------------------
#[tokio::test]
async fn p3_confirm_replays_same_key_and_return_warehouse_is_receipt_warehouse() {
    let tag = format!("m407l{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 10, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    let receipt_item_id = r1["items"][0]["id"].as_i64().expect("入库明细 id");

    // 入库确认：同键重放 200 且响应一致
    let receipt_uri = format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm");
    let receipt_key = format!("r1c-{tag}");
    let (status, first) = confirm_doc(&fx, &fx.buyer, &receipt_key, &receipt_uri).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (status, replay) = confirm_doc(&fx, &fx.buyer, &receipt_key, &receipt_uri).await;
    assert_eq!(status, StatusCode::OK, "确认类同键重放必须 200：{replay}");
    assert_eq!(replay["receipt_no"], first["receipt_no"]);
    assert_eq!(replay["status"], "confirmed");
    assert_eq!(
        movement_count(&fx, "purchase_in").await,
        1,
        "重放不得二次过账"
    );

    // 退货确认：同键重放 200；退货仓 = 入库仓（不支持跨仓退货）
    let (status, ret) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("ret-{tag}")),
        Some(json!({
            "receipt_no": r1_no,
            "reason": "重放与仓口径",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 12}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ret}");
    assert_eq!(
        ret["warehouse_id"], fx.warehouse_id,
        "退货仓固定为入库仓，不支持跨仓退货：{ret}"
    );
    let return_no = ret["return_no"].as_str().expect("单号").to_owned();
    let return_uri = format!("/api/v1/admin/purchase-returns/{return_no}/confirm");
    let return_key = format!("retc-{tag}");
    let (status, confirmed) = confirm_doc(&fx, &fx.buyer, &return_key, &return_uri).await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    let (status, replay) = confirm_doc(&fx, &fx.buyer, &return_key, &return_uri).await;
    assert_eq!(status, StatusCode::OK, "退货确认同键重放 200：{replay}");
    assert_eq!(movement_count(&fx, "purchase_return_out").await, 1);

    // 付款确认：同键重放 200
    let (status, pay) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 1000,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{pay}");
    let pay_no = pay["payment_no"].as_str().expect("单号").to_owned();
    let pay_uri = format!("/api/v1/admin/supplier-payments/{pay_no}/confirm");
    let pay_key = format!("payc-{tag}");
    let (status, _) = confirm_doc(&fx, &fx.buyer, &pay_key, &pay_uri).await;
    assert_eq!(status, StatusCode::OK);
    let (status, replay) = confirm_doc(&fx, &fx.buyer, &pay_key, &pay_uri).await;
    assert_eq!(status, StatusCode::OK, "付款确认同键重放 200：{replay}");
    let entries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM supplier_ledger_entries
          WHERE supplier_id = $1 AND source_type = 'supplier_payment'",
    )
    .bind(fx.supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读往来条数");
    assert_eq!(entries, 1, "重放不得二次入账");

    // 对账单确认：同键重放 200
    let today = shop_date(&fx.pool, 0).await;
    let month_start = shop_month_start(&fx.pool).await;
    let (status, settlement) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "period_start": month_start,
            "period_end": today,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{settlement}");
    let settlement_id = settlement["id"].as_i64().expect("对账单 id");
    let settlement_uri = format!("/api/v1/admin/supplier-settlements/{settlement_id}/confirm");
    let settlement_key = format!("ssc-{tag}");
    let (status, _) = confirm_doc(&fx, &fx.finance, &settlement_key, &settlement_uri).await;
    assert_eq!(status, StatusCode::OK);
    let (status, replay) = confirm_doc(&fx, &fx.finance, &settlement_key, &settlement_uri).await;
    assert_eq!(status, StatusCode::OK, "对账单确认同键重放 200：{replay}");
    assert_eq!(replay["status"], "confirmed");
}

// ---------------------------------------------------------------------------
// 评审 B2：对账单确认在供应商锁内重算比对（生成 → 期间内补录 → 确认必须失败）
// + 建单侧封账 409 + 只有退款的期间可作废
// ---------------------------------------------------------------------------
#[tokio::test]
async fn b2_settlement_confirm_recomputes_and_blocks_stale_snapshot() {
    let tag = format!("m407m{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let today = shop_date(&fx.pool, 0).await;
    let month_start = shop_month_start(&fx.pool).await;

    // 入库 10 箱（应付 36000）
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 10, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 36000);

    // 1) 生成对账单 draft（期末 = 36000）
    let body = json!({
        "supplier_id": fx.supplier_id,
        "period_start": month_start,
        "period_end": today,
    });
    let (status, settlement) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{settlement}");
    assert_eq!(settlement["closing_balance_cent"], 36000);
    let settlement_id = settlement["id"].as_i64().expect("对账单 id");

    // 2) 期间内补一笔入库（业务日 = today）：期间尚未 confirmed，封账不拦
    let (_, po2) = create_po(&fx, &fx.buyer, &format!("po2-{tag}"), 5, 3600).await;
    let po2_no = po2["po_no"].as_str().expect("单号").to_owned();
    let po2_item = po2["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub2-{tag}"), &po2_no).await;
    let (_, r2) = create_receipt(&fx, &fx.buyer, &format!("r2-{tag}"), &po2_no, po2_item, 60).await;
    let r2_no = r2["receipt_no"].as_str().expect("入库单号").to_owned();
    let (status, _) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r2c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r2_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "期间未封账时补录应放行");
    assert_eq!(ledger_balance(&fx, fx.supplier_id).await, 54000);

    // 3) 确认必须失败：快照 36000 ≠ 当前台账 54000 → 422 RECON_AMOUNT_MISMATCH，单据仍 draft
    let (status, stale) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssc-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{settlement_id}/confirm"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "生成后期间内又有入账，确认必须失败：{stale}"
    );
    assert_eq!(stale["code"], "RECON_AMOUNT_MISMATCH");
    let details = stale["details"].as_array().expect("details");
    assert!(
        details
            .iter()
            .any(|item| item["field"] == "closing_balance_cent"),
        "必须指出哪一项不符：{stale}"
    );
    let still_draft: String =
        sqlx::query_scalar("SELECT status FROM supplier_settlements WHERE id = $1")
            .bind(settlement_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读对账单状态");
    assert_eq!(still_draft, "draft", "不得把旧快照置为 confirmed");

    // 4) 作废后重新生成 → 确认成功（期末 = 54000）
    let (status, _) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssv-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{settlement_id}/void"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, regenerated) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss2-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{regenerated}");
    assert_eq!(regenerated["closing_balance_cent"], 54000);
    let regen_id = regenerated["id"].as_i64().expect("对账单 id");
    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ss2c-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{regen_id}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重生成后确认应成功：{confirmed}");
    assert_eq!(
        confirmed["allowed_actions"],
        json!(["void_settlement"]),
        "对账单响应必须带 allowed_actions：{confirmed}"
    );

    // 5) 建单侧封账 409：入库草稿 / 退货草稿 / 付款都不得落在冻结期间
    let (_, po3) = create_po(&fx, &fx.buyer, &format!("po3-{tag}"), 5, 3600).await;
    let po3_no = po3["po_no"].as_str().expect("单号").to_owned();
    let po3_item = po3["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub3-{tag}"), &po3_no).await;
    let (status, receipt_blocked) =
        create_receipt(&fx, &fx.buyer, &format!("r3-{tag}"), &po3_no, po3_item, 12).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "冻结期间内不得建入库草稿：{receipt_blocked}"
    );
    assert_eq!(receipt_blocked["current_status"], "confirmed");

    let r2_item_id = r2["items"][0]["id"].as_i64().expect("入库明细 id");
    let (status, return_blocked) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(&format!("ret-{tag}")),
        Some(json!({
            "receipt_no": r2_no,
            "reason": "冻结期间退货",
            "items": [{"receipt_item_id": r2_item_id, "qty_base": 12}],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "冻结期间内不得建退货草稿：{return_blocked}"
    );

    let (status, payment_blocked) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 1000,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "冻结期间内不得登记付款：{payment_blocked}"
    );

    // 6) 只有退款的期间仍可作废：另起一个供应商，期间内只确认一笔 supplier_refund
    let (status, supplier) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/suppliers",
        &fx.buyer,
        None,
        Some(json!({"code": format!("SUP7R{tag}"), "name": "退款供应商"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{supplier}");
    let refund_supplier_id = supplier["id"].as_i64().expect("供应商 id");
    let (status, refund) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("ref-{tag}")),
        Some(json!({
            "supplier_id": refund_supplier_id,
            "kind": "supplier_refund",
            "amount_cent": 500,
            "method": "bank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund}");
    let refund_no = refund["payment_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("refc-{tag}"),
        &format!("/api/v1/admin/supplier-payments/{refund_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, refund_settlement) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ssr-{tag}")),
        Some(json!({
            "supplier_id": refund_supplier_id,
            "period_start": month_start,
            "period_end": today,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{refund_settlement}");
    assert_eq!(refund_settlement["supplier_refund_cent"], 500);
    let refund_settlement_id = refund_settlement["id"].as_i64().expect("对账单 id");
    let (status, _) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssrc-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{refund_settlement_id}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, refund_void) = confirm_doc(
        &fx,
        &fx.finance,
        &format!("ssrv-{tag}"),
        &format!("/api/v1/admin/supplier-settlements/{refund_settlement_id}/void"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "期间内只有收回退款（无付款）时仍可作废：{refund_void}"
    );
}

// ---------------------------------------------------------------------------
// 评审 B2：并发「对账单确认」与「期间内入账」只有一个顺序，且金额始终一致
// ---------------------------------------------------------------------------
#[tokio::test]
async fn b2_concurrent_settlement_confirm_and_receipt_confirm_stay_consistent() {
    let tag = format!("m407n{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let today = shop_date(&fx.pool, 0).await;
    let month_start = shop_month_start(&fx.pool).await;

    // PO 20 箱：先确认入库 10 箱（36000），再建一张 10 箱入库草稿
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 20, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, r1) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r1_no = r1["receipt_no"].as_str().expect("入库单号").to_owned();
    confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{r1_no}/confirm"),
    )
    .await;
    let (_, r2) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r2-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let r2_no = r2["receipt_no"].as_str().expect("入库单号").to_owned();

    // 生成对账单 draft（期末 = 36000，只含第一张入库单）
    let (status, settlement) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-settlements",
        &fx.finance,
        Some(&format!("ss-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "period_start": month_start,
            "period_end": today,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{settlement}");
    assert_eq!(settlement["closing_balance_cent"], 36000);
    let settlement_id = settlement["id"].as_i64().expect("对账单 id");

    // 并发：确认对账单 vs 确认期间内入库草稿
    let settlement_uri = format!("/api/v1/admin/supplier-settlements/{settlement_id}/confirm");
    let receipt_uri = format!("/api/v1/admin/purchase-receipts/{r2_no}/confirm");
    let key_settlement = format!("ssc-{tag}");
    let key_receipt = format!("r2c-{tag}");
    let (left, right) = tokio::join!(
        confirm_doc(&fx, &fx.finance, &key_settlement, &settlement_uri),
        confirm_doc(&fx, &fx.buyer, &key_receipt, &receipt_uri),
    );
    let (settlement_status, receipt_status) = (left.0, right.0);

    let settlement_state: String =
        sqlx::query_scalar("SELECT status FROM supplier_settlements WHERE id = $1")
            .bind(settlement_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读对账单状态");
    let stored_closing: i64 =
        sqlx::query_scalar("SELECT closing_balance_cent FROM supplier_settlements WHERE id = $1")
            .bind(settlement_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读对账单期末");
    let ledger_total = ledger_balance(&fx, fx.supplier_id).await;
    let receipt_state: String =
        sqlx::query_scalar("SELECT status FROM purchase_receipts WHERE receipt_no = $1")
            .bind(&r2_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读入库单状态");

    if settlement_status == StatusCode::OK {
        // 顺序一：对账单确认先提交 → 入库确认必须被封账拦下（409），台账与快照一致
        assert_eq!(settlement_state, "confirmed");
        assert_eq!(
            receipt_status,
            StatusCode::CONFLICT,
            "对账单已确认后，期间内入账必须 409：{right:?}"
        );
        assert_eq!(receipt_state, "draft");
        assert_eq!(
            ledger_total, stored_closing,
            "已确认对账单必须与台账一致（不得漏掉期间内往来）"
        );
    } else {
        // 顺序二：入账先提交 → 对账单确认因锁内重算不一致而失败（422），单据仍 draft
        assert_eq!(
            settlement_status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "入账先提交时，确认必须因快照过期失败：{left:?}"
        );
        assert_eq!(settlement_state, "draft");
        assert_eq!(receipt_status, StatusCode::OK, "入账应成功：{right:?}");
        assert_eq!(receipt_state, "confirmed");
        assert_eq!(ledger_total, stored_closing + 36000);
    }
}

/// 种一张私有附件（可指定上传人与归属），返回附件 id。
async fn seed_attachment(
    pool: &PgPool,
    storage_key: &str,
    created_by: Option<i64>,
    owner: Option<(&str, i64)>,
) -> i64 {
    let owner_type = owner.map(|(kind, _)| kind.to_owned());
    let owner_id = owner.map(|(_, id)| id);
    sqlx::query_scalar(
        "INSERT INTO files
           (storage_key, visibility, mime, size_bytes, sha256, created_by, owner_type, owner_id)
         VALUES ($1, 'private', 'application/pdf', 128, $2, $3, $4, $5)
         RETURNING id",
    )
    .bind(storage_key)
    .bind("e".repeat(64))
    .bind(created_by)
    .bind(owner_type)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("种附件")
}

/// 建采购退货单（可带证据附件）。
async fn create_return_with_file(
    fx: &Fixture,
    key: &str,
    receipt_no: &str,
    receipt_item_id: i64,
    file_id: Option<i64>,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/purchase-returns",
        &fx.buyer,
        Some(key),
        Some(json!({
            "receipt_no": receipt_no,
            "reason": "P2-3 附件守卫",
            "evidence_file_id": file_id,
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 12}],
        })),
    )
    .await
}

/// 按登录名读员工用户 id。
async fn staff_user_id(pool: &PgPool, login_name: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT u.id FROM users u
           JOIN identities i ON i.user_id = u.id
           JOIN staff_credentials sc ON sc.identity_id = i.id
          WHERE sc.login_name = $1",
    )
    .bind(login_name)
    .fetch_one(pool)
    .await
    .expect("读员工用户 id")
}

/// P2-3（M4-09 门禁）：采购退货证据 / 供应商付款凭证附件归属校验——
/// 文件必须存在、私有、未被其它单据占用，且必须是本人上传；建单后归属到本单据。
#[tokio::test]
async fn p2_3_attachment_ownership_guard() {
    let tag = format!("m407p23{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let buyer_user_id: i64 = staff_user_id(&fx.pool, &format!("m4_07_buyer_{tag}")).await;
    let other_user_id: i64 = staff_user_id(&fx.pool, &format!("m4_07_view_{tag}")).await;

    // 准备一张已确认入库单，供退货用。
    let (_, created) = create_po(&fx, &fx.buyer, &format!("po-{tag}"), 10, 3600).await;
    let po_no = created["po_no"].as_str().expect("单号").to_owned();
    let po_item_id = created["items"][0]["id"].as_i64().expect("明细 id");
    submit_po(&fx, &fx.buyer, &format!("sub-{tag}"), &po_no).await;
    let (_, receipt) = create_receipt(
        &fx,
        &fx.buyer,
        &format!("r1-{tag}"),
        &po_no,
        po_item_id,
        120,
    )
    .await;
    let receipt_no = receipt["receipt_no"].as_str().expect("入库单号").to_owned();
    let receipt_item_id = receipt["items"][0]["id"].as_i64().expect("入库明细 id");
    let (status, confirmed) = confirm_doc(
        &fx,
        &fx.buyer,
        &format!("r1c-{tag}"),
        &format!("/api/v1/admin/purchase-receipts/{receipt_no}/confirm"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认入库失败：{confirmed}");

    // 1) 文件不存在 → 422，且不建单。
    let (status, body) = create_return_with_file(
        &fx,
        &format!("ret-missing-{tag}"),
        &receipt_no,
        receipt_item_id,
        Some(9_999_999),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "不存在的附件应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let returns_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM purchase_returns
          WHERE receipt_id = (SELECT id FROM purchase_receipts WHERE receipt_no = $1)",
    )
    .bind(&receipt_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读退货单数");
    assert_eq!(returns_count, 0, "校验失败不得建单");

    // 2) 他人上传的私有附件 → 403。
    let other_file = seed_attachment(
        &fx.pool,
        &format!("m4-07-p23/{tag}/other.pdf"),
        Some(other_user_id),
        None,
    )
    .await;
    let (status, body) = create_return_with_file(
        &fx,
        &format!("ret-other-{tag}"),
        &receipt_no,
        receipt_item_id,
        Some(other_file),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "他人附件应 403：{body}");

    // 3) 已被其它单据占用的附件 → 422。
    let occupied = seed_attachment(
        &fx.pool,
        &format!("m4-07-p23/{tag}/occupied.pdf"),
        Some(buyer_user_id),
        Some(("invoice", 1)),
    )
    .await;
    let (status, body) = create_return_with_file(
        &fx,
        &format!("ret-occupied-{tag}"),
        &receipt_no,
        receipt_item_id,
        Some(occupied),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已占用附件应 422：{body}"
    );

    // 4) 本人上传的私有附件 → 201，且归属到本退货单。
    let own_file = seed_attachment(
        &fx.pool,
        &format!("m4-07-p23/{tag}/own.pdf"),
        Some(buyer_user_id),
        None,
    )
    .await;
    let (status, body) = create_return_with_file(
        &fx,
        &format!("ret-own-{tag}"),
        &receipt_no,
        receipt_item_id,
        Some(own_file),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "本人附件应 201：{body}");
    let return_id: i64 = sqlx::query_scalar("SELECT id FROM purchase_returns WHERE return_no = $1")
        .bind(body["return_no"].as_str().expect("退货单号"))
        .fetch_one(&fx.pool)
        .await
        .expect("读退货单 id");
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(own_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读附件归属");
    assert_eq!(
        owner,
        (Some("purchase_return".to_owned()), Some(return_id)),
        "附件必须归属到本退货单"
    );

    // 5) 同一附件不得被第二张单据复用 → 422。
    let (status, body) = create_return_with_file(
        &fx,
        &format!("ret-reuse-{tag}"),
        &receipt_no,
        receipt_item_id,
        Some(own_file),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "复用应 422：{body}"
    );

    // 6) 供应商付款凭证同口径：他人附件 403、本人附件 201 并归属。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-other-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 10_000,
            "method": "bank",
            "voucher_file_id": other_file,
            "note": "P2-3",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "他人凭证应 403：{body}");

    let voucher = seed_attachment(
        &fx.pool,
        &format!("m4-07-p23/{tag}/voucher.pdf"),
        Some(buyer_user_id),
        None,
    )
    .await;
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/supplier-payments",
        &fx.buyer,
        Some(&format!("pay-own-{tag}")),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 10_000,
            "method": "bank",
            "voucher_file_id": voucher,
            "note": "P2-3",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "本人凭证应 201：{body}");
    let payment_id: i64 =
        sqlx::query_scalar("SELECT id FROM supplier_payments WHERE payment_no = $1")
            .bind(body["payment_no"].as_str().expect("付款单号"))
            .fetch_one(&fx.pool)
            .await
            .expect("读付款单 id");
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(voucher)
            .fetch_one(&fx.pool)
            .await
            .expect("读凭证归属");
    assert_eq!(
        owner,
        (Some("supplier_payment".to_owned()), Some(payment_id)),
        "凭证必须归属到本付款单"
    );
}
