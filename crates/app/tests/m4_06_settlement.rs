//! M4-06 结算与对账真库用例（U155–U160 / U162 / U158 / U159）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_06_settlement -- --nocapture
//! ```
//! 未设置时整条测试跳过。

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

const PASSWORD: &str = "M4-06-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    customer_id: i64,
    salesperson_id: i64,
    courier_id: i64,
    settle_finance: String,
    commission_only: String,
    delivery_only: String,
    no_export: String,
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

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("M4-06-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_06_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_06_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST06{suffix}{tag}"))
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

    let _warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 结算仓', false) RETURNING id",
    )
    .bind(format!("M4W6{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4结算分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 结算测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4P6{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M4S6{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let _box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 900) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");

    // 业务员身份（提成归属）与配送员档案（配送费归属）
    let salesperson_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_06_sales_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种业务员用户");
    let salesperson_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(salesperson_user)
    .bind(format!("M4SA06{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种业务员身份");
    let courier_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_06_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user)
    .bind(format!("M4CO06{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone, status)
         VALUES ($1, 'M4 配送员', '13900006666', 'active') RETURNING id",
    )
    .bind(courier_identity)
    .fetch_one(&pool)
    .await
    .expect("种配送员");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_06_customer_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M4KH06{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at, salesperson_id)
         VALUES ($1, $2, '13700006666', 'approved', now(), $3) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M4结算客户{tag}"))
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let settle_login = add_staff(
        &pool,
        tag,
        "fin",
        vec![
            "commission.settle".to_owned(),
            "delivery_fee.settle".to_owned(),
            "finance.reconcile".to_owned(),
            "export.execute".to_owned(),
            "order.view".to_owned(),
        ],
    )
    .await;
    let commission_login =
        add_staff(&pool, tag, "comm", vec!["commission.settle".to_owned()]).await;
    let delivery_login =
        add_staff(&pool, tag, "deliv", vec!["delivery_fee.settle".to_owned()]).await;
    let no_export_login = add_staff(
        &pool,
        tag,
        "noexp",
        vec![
            "commission.settle".to_owned(),
            "delivery_fee.settle".to_owned(),
            "finance.reconcile".to_owned(),
        ],
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let settle_finance = staff_login(&router, &settle_login).await;
    let commission_only = staff_login(&router, &commission_login).await;
    let delivery_only = staff_login(&router, &delivery_login).await;
    let no_export = staff_login(&router, &no_export_login).await;

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        customer_id,
        salesperson_id,
        courier_id,
        settle_finance,
        commission_only,
        delivery_only,
        no_export,
    })
}

#[allow(dead_code)]
struct SeededOrder {
    order_id: i64,
    order_item_id: i64,
    task_id: i64,
}

/// 种一张已签收订单：10 箱、已付 9000、固定提成 2000 分、配送费 3000 分、代收 52000/已交 30000。
async fn seed_signed_order(fx: &Fixture, suffix: &str) -> SeededOrder {
    let order_no = format!("XS2026{}{suffix}", fx.tag);
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', (SELECT id FROM warehouses WHERE code = $2), 9000, 9000, now() + interval '1 day')
         RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(format!("M4W6{}", fx.tag))
    .fetch_one(&fx.pool)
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
                 'self', (SELECT id FROM warehouses WHERE code = $4), 'online', 'completed',
                 9000, 9000, 9000, '丁老板', '13900005555', '上海市 M4 结算路 6 号')
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(fx.customer_id)
    .bind(format!("M4W6{}", fx.tag))
    .fetch_one(&fx.pool)
    .await
    .expect("种订单");
    let order_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent,
            commission_kind, commission_amount_cent, commission_cent)
         VALUES ($1,
                 (SELECT id FROM skus WHERE code = $2),
                 (SELECT id FROM sku_units WHERE sku_id =
                    (SELECT id FROM skus WHERE code = $2) LIMIT 1),
                 'M4 结算测试品', '500ml×12', '箱', 12, 10, 120, 900, 'base',
                 9000, 9000, 300, 'fixed', 200, 2000)
         RETURNING id",
    )
    .bind(order_id)
    .bind(format!("M4S6{}", fx.tag))
    .fetch_one(&fx.pool)
    .await
    .expect("种订单行");
    sqlx::query(
        "INSERT INTO payments
           (payment_no, order_id, channel, amount_cent, status, out_trade_no, transaction_id, paid_at)
         VALUES ($1, $2, 'wechat', 9000, 'succeeded', $3, $4, now())",
    )
    .bind(format!("ZF2026{}{suffix}", fx.tag))
    .bind(order_id)
    .bind(format!("B2BZF2026{}{suffix}", fx.tag))
    .bind(format!("WXTX{}{suffix}", fx.tag))
    .execute(&fx.pool)
    .await
    .expect("种支付单");
    let task_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks
           (task_no, order_id, warehouse_id, status, courier_id, signed_at,
            delivery_fee_cent, collected_cent)
         VALUES ($1, $2, (SELECT id FROM warehouses WHERE code = $3), 'completed', $4, now(),
                 3000, 52000)
         RETURNING id",
    )
    .bind(format!("PS2026{}{suffix}", fx.tag))
    .bind(order_id)
    .bind(format!("M4W6{}", fx.tag))
    .bind(fx.courier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种配送任务");
    let sign_id: i64 = sqlx::query_scalar(
        "INSERT INTO sign_records (task_id, signer_name, courier_id, pay_channel, actual_collected_cent)
         VALUES ($1, '丁老板', $2, 'cash', 52000) RETURNING id",
    )
    .bind(task_id)
    .bind(fx.courier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种签收");
    sqlx::query(
        "INSERT INTO sign_items (sign_id, order_item_id, qty_received) VALUES ($1, $2, 120)",
    )
    .bind(sign_id)
    .bind(order_item_id)
    .execute(&fx.pool)
    .await
    .expect("种签收明细");
    sqlx::query(
        "INSERT INTO cash_collections (task_id, receivable_cent, confirmed_cent, status)
         VALUES ($1, 52000, 30000, 'partial')",
    )
    .bind(task_id)
    .execute(&fx.pool)
    .await
    .expect("种代收");
    SeededOrder {
        order_id,
        order_item_id,
        task_id,
    }
}

#[tokio::test]
async fn u155_u157_u162_settlement_lifecycle_and_period_overlap() {
    let tag = format!("m406a{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    seed_signed_order(&fx, "a").await;

    // U155：生成提成结算单（计提 2000 分），同键重放 200，异键同期 409
    let body = json!({
        "subject_id": fx.salesperson_id,
        "period_start": "2026-12-01",
        "period_end": "2026-12-31",
    });
    let (status, created) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &fx.settle_finance,
        Some(&format!("cs-create-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成提成结算失败：{created}");
    assert_eq!(created["accrual_cent"], 2000);
    assert_eq!(created["reversal_cent"], 0);
    assert_eq!(created["closing_unpaid_cent"], 2000);
    assert_eq!(created["status"], "draft");
    let settlement_no = created["settlement_no"]
        .as_str()
        .expect("结算单号")
        .to_owned();
    let (status, replay) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &fx.settle_finance,
        Some(&format!("cs-create-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replay}");
    assert_eq!(replay["settlement_no"], settlement_no.as_str());
    // U162：同期重复生成 409 SETTLEMENT_PERIOD_OVERLAP
    let (status, overlap) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &fx.settle_finance,
        Some(&format!("cs-overlap-{tag}")),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2026-12-15",
            "period_end": "2027-01-15",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同期重叠必须 409：{overlap}");
    assert_eq!(overlap["code"], "SETTLEMENT_PERIOD_OVERLAP");
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commission_settlements WHERE salesperson_id = $1")
            .bind(fx.salesperson_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读结算单数");
    assert_eq!(count, 1, "不得产生第二份");

    // 明细列表：已结算行 settled=true
    let (status, items) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/commission/items?subject_id={}",
            fx.salesperson_id
        ),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提成明细失败：{items}");
    assert_eq!(items["page"]["total"], 1);
    assert_eq!(items["items"][0]["settled"], true);
    assert_eq!(items["items"][0]["commission_cent"], 2000);

    // 确认 → 付款 → 重复付款 409
    let (status, confirmed) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{settlement_no}/confirm"),
        &fx.settle_finance,
        Some(&format!("cs-confirm-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认失败：{confirmed}");
    assert_eq!(confirmed["status"], "confirmed");
    let (status, paid) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{settlement_no}/pay"),
        &fx.settle_finance,
        Some(&format!("cs-pay-{tag}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "付款失败：{paid}");
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["paid_cent"], 2000);
    assert_eq!(paid["closing_unpaid_cent"], 0);
    let (status, again) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{settlement_no}/pay"),
        &fx.settle_finance,
        Some(&format!("cs-pay-again-{tag}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复付款必须 409：{again}");
    let row: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT accrual_cent, reversal_cent, paid_cent, closing_unpaid_cent
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(&settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读结算单");
    assert_eq!(row, (2000, 0, 2000, 0), "恒等式必须成立");

    // U157：配送费结算（计提 3000 分），退货不冲配送费
    let (status, fee) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &fx.settle_finance,
        Some(&format!("dfs-create-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2026-12-01",
            "period_end": "2026-12-31",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成配送费结算失败：{fee}");
    assert_eq!(fee["accrual_cent"], 3000);
    assert_eq!(fee["closing_unpaid_cent"], 3000);
    let fee_no = fee["settlement_no"].as_str().expect("结算单号").to_owned();
    let (status, _) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{fee_no}/confirm"),
        &fx.settle_finance,
        Some(&format!("dfs-confirm-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, fee_paid) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{fee_no}/pay"),
        &fx.settle_finance,
        Some(&format!("dfs-pay-{tag}")),
        Some(json!({"amount_cent": 3000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费付款失败：{fee_paid}");
    assert_eq!(fee_paid["status"], "paid");
}

#[tokio::test]
async fn u158_u159_u160_separated_permissions_exports_and_reconciliation() {
    let tag = format!("m406b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    seed_signed_order(&fx, "b").await;

    // U158：只授提成结算不得查看/操作配送费结算，反之亦然
    for (uri, token) in [
        ("/api/v1/admin/delivery-fee/items", &fx.commission_only),
        (
            "/api/v1/admin/delivery-fee/settlements",
            &fx.commission_only,
        ),
        (
            "/api/v1/admin/delivery-fee/settlements/export",
            &fx.commission_only,
        ),
        ("/api/v1/admin/commission/items", &fx.delivery_only),
        ("/api/v1/admin/commission/settlements", &fx.delivery_only),
        (
            "/api/v1/admin/commission/settlements/export",
            &fx.delivery_only,
        ),
    ] {
        let (status, body) = call(&fx.router, Method::GET, uri, token, None, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri} 必须 403：{body}");
    }
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &fx.commission_only,
        Some(&format!("dfs-denied-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2026-12-01",
            "period_end": "2026-12-31",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "越权生成必须 403：{body}");
    let (status, own) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/commission/items",
        &fx.commission_only,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提成页应正常：{own}");

    // U159：导出独立授权——无 export.execute 一律 403 且不生成文件
    for uri in [
        "/api/v1/admin/commission/settlements/export",
        "/api/v1/admin/delivery-fee/settlements/export",
        "/api/v1/admin/reconciliations/customers/export",
    ] {
        let (status, _) = get_text(&fx.router, uri, &fx.no_export).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri} 未授权导出必须 403");
    }
    let (status, csv) = get_text(
        &fx.router,
        "/api/v1/admin/reconciliations/customers/export",
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "授权账号导出应 200");
    assert!(csv.starts_with("order_id,order_no,customer_id"), "{csv}");

    // U160：客户净付款 = 在线成功 + COD 已代收 − 成功退款；配送员待上交 = 代收 − 已交
    let (status, customers) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/reconciliations/customers?subject_id={}",
            fx.customer_id
        ),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户对账失败：{customers}");
    assert_eq!(customers["page"]["total"], 1);
    // 在线成功 9000 + COD 已代收 30000（COD 未确认部分不计）
    assert_eq!(customers["items"][0]["paid_cent"], 39000);
    assert_eq!(customers["items"][0]["net_paid_cent"], 39000);
    let (status, couriers) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/reconciliations/couriers?subject_id={}",
            fx.courier_id
        ),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员对账失败：{couriers}");
    let row = couriers["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["courier_id"].as_i64() == Some(fx.courier_id))
        })
        .expect("本用例配送员行");
    assert_eq!(row["collected_cent"], 52000);
    assert_eq!(row["remitted_cent"], 30000);
    assert_eq!(row["outstanding_cent"], 22000, "待上交 = 代收 − 已上交");
}
