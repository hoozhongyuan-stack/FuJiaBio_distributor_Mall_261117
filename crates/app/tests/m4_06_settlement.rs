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
use b2b_adapters::repositories::PgAfterSales;
use b2b_core::ShopTimeZone;
use b2b_core::auth::hash_password;
use b2b_core::ports::UnitOfWork;
use b2b_modules::AfterSaleFacade;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M4-06-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    adapter: Arc<PgAdapter>,
    router: Router,
    customer_id: i64,
    salesperson_id: i64,
    courier_id: i64,
    warehouse_id: i64,
    settle_finance_user_id: i64,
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

    let warehouse_id: i64 = sqlx::query_scalar(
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
            "refund.execute".to_owned(),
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
    let settle_finance_user_id: i64 = sqlx::query_scalar(
        "SELECT u.id FROM users u
           JOIN identities i ON i.user_id = u.id
           JOIN staff_credentials sc ON sc.identity_id = i.id
          WHERE sc.login_name = $1",
    )
    .bind(&settle_login)
    .fetch_one(&pool)
    .await
    .expect("读财务用户");

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        adapter,
        router,
        customer_id,
        salesperson_id,
        courier_id,
        warehouse_id,
        settle_finance_user_id,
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
    seed_signed_order_at(fx, suffix, None).await
}

/// 同上，但可指定签收时间（历史期间 / 跨期用例用，避免依赖运行当天）。
async fn seed_signed_order_at(fx: &Fixture, suffix: &str, signed_at: Option<&str>) -> SeededOrder {
    seed_signed_order_in(
        fx,
        suffix,
        signed_at,
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await
}

/// 种一张已签收订单（显式客户/业务员/仓库，供混合仓与归属维度用例）。
async fn seed_signed_order_in(
    fx: &Fixture,
    suffix: &str,
    signed_at: Option<&str>,
    customer_id: i64,
    salesperson_id: i64,
    warehouse_id: i64,
) -> SeededOrder {
    let order_no = format!("XS2026{}{suffix}", fx.tag);
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 9000, 9000, now() + interval '1 day')
         RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, salesperson_id, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3,
                 (SELECT user_id FROM identities WHERE id =
                    (SELECT identity_id FROM customers WHERE id = $3)),
                 'self', $4, $5, 'online', 'completed',
                 9000, 9000, 9000, '丁老板', '13900005555', '上海市 M4 结算路 6 号')
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(customer_id)
    .bind(salesperson_id)
    .bind(warehouse_id)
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
            delivery_fee_cent, courier_fee_cent, collected_cent)
         VALUES ($1, $2, $3, 'completed', $4,
                 COALESCE($5::timestamptz, now()), 3000, 3000, 52000)
         RETURNING id",
    )
    .bind(format!("PS2026{}{suffix}", fx.tag))
    .bind(order_id)
    .bind(warehouse_id)
    .bind(fx.courier_id)
    .bind(signed_at)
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
    // M4-09 G1/G3：对账改读资金台账，夹具同步种台账行（签收代收 / 已确认交款 / 在线收款）。
    sqlx::query(
        "INSERT INTO cash_ledger_entries
           (subject_type, courier_id, customer_id, order_id, task_id, warehouse_id,
            business_date, occurred_at, kind, direction, amount_cent,
            source_type, source_no, event_key, note)
         VALUES
           ('courier', $1, $2, $3, $4, $5,
            CURRENT_DATE, now(), 'collected', 'in', 52000,
            'cash_collection', $6, $7, 'M4-06 夹具：签收代收'),
           ('courier', $1, $2, $3, $4, $5,
            CURRENT_DATE, now(), 'remitted', 'out', -30000,
            'cash_collection', $6, $8, 'M4-06 夹具：已确认交款'),
           ('customer', NULL, $2, $3, NULL, $5,
            CURRENT_DATE, now(), 'payment', 'in', 9000,
            'payment', $9, $10, 'M4-06 夹具：在线收款')",
    )
    .bind(fx.courier_id)
    .bind(customer_id)
    .bind(order_id)
    .bind(task_id)
    .bind(warehouse_id)
    .bind(format!("PS2026{}{suffix}", fx.tag))
    .bind(format!("m406:collected:{}{suffix}", fx.tag))
    .bind(format!("m406:remitted:{}{suffix}", fx.tag))
    .bind(format!("ZF2026{}{suffix}", fx.tag))
    .bind(format!("m406:payment:{}{suffix}", fx.tag))
    .execute(&fx.pool)
    .await
    .expect("种台账行");
    SeededOrder {
        order_id,
        order_item_id,
        task_id,
    }
}

/// 新增真库用例的缺库策略：真库 job（存在 `DATABASE_URL`）或本地显式运行缺库必须 panic；
/// 仅快检 rust job（无 `DATABASE_URL` 且固定 `SQLX_OFFLINE=true`）跳过，避免离线编译 job 误报。
async fn fixture_required(tag: &str) -> Option<Fixture> {
    match fixture(tag).await {
        Some(fx) => Some(fx),
        None => {
            let offline_quick_job = std::env::var("SQLX_OFFLINE").ok().as_deref() == Some("true")
                && std::env::var("DATABASE_URL").is_err();
            if offline_quick_job {
                return None;
            }
            panic!("m4_06_settlement 需要真库：未设置 B2B_TEST_DATABASE_URL");
        }
    }
}

/// 种一个额外客户（用于配送费归属维度混合用例），返回 customer_id。
async fn seed_extra_customer(fx: &Fixture, suffix: &str, salesperson_id: i64) -> i64 {
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_06_extra_customer_{}_{suffix}", fx.tag))
        .fetch_one(&fx.pool)
        .await
        .expect("种额外客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4KH06X{}{suffix}", fx.tag))
    .fetch_one(&fx.pool)
    .await
    .expect("种额外客户身份");
    sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at, salesperson_id)
         VALUES ($1, $2, '13700007777', 'approved', now(), $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("M4结算客户X{}{suffix}", fx.tag))
    .bind(salesperson_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种额外客户")
}

/// 种一个额外业务员/员工身份（用于混合归属），返回 identity_id。
async fn seed_extra_identity(fx: &Fixture, suffix: &str, kind: &str) -> i64 {
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_06_extra_identity_{}_{suffix}", fx.tag))
        .fetch_one(&fx.pool)
        .await
        .expect("种额外身份用户");
    sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(format!("M4EX06{}{suffix}", fx.tag))
    .fetch_one(&fx.pool)
    .await
    .expect("种额外身份")
}

/// 新建一个仓库，返回 warehouse_id。
async fn seed_extra_warehouse(fx: &Fixture, suffix: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, $2, false) RETURNING id",
    )
    .bind(format!("M4W6X{}{suffix}", fx.tag))
    .bind(format!("M4 额外仓{suffix}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种额外仓库")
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

    // 明细列表：草稿不算已结算（评审 P2-1/P2-2），确认/付款后才置 settled=true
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
    assert_eq!(items["items"][0]["settled"], false, "草稿不算已结算");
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
        Some(json!({"method": "bank", "account": "6222020200001234567"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "付款失败：{paid}");
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["paid_cent"], 2000);
    assert_eq!(paid["closing_unpaid_cent"], 0);
    // P1-3 真库证据：生产付款写路径把审计 `account` 脱敏为后 4 位后落库，详情也不明文返回。
    let (audit_id, stored_account): (i64, Option<String>) = sqlx::query_as(
        "SELECT id, after_data->>'account' FROM audit_logs
          WHERE action = 'settlement.paid' AND after_data->>'settlement_no' = $1
          ORDER BY id DESC LIMIT 1",
    )
    .bind(&settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("直查付款审计");
    assert_eq!(
        stored_account.as_deref(),
        Some("****4567"),
        "审计落库必须保留后 4 位而非明文"
    );
    let audit_login = add_staff(&fx.pool, "acctaud", &tag, vec!["audit.view".to_owned()]).await;
    let audit_token = staff_login(&fx.router, &audit_login).await;
    let (status, audit_detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        &audit_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "付款审计详情失败：{audit_detail}");
    assert_eq!(audit_detail["after_data"]["account"], "****4567");
    assert!(
        !audit_detail.to_string().contains("6222020200001234567"),
        "审计详情不得泄露付款账户明文：{audit_detail}"
    );
    let (status, again) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{settlement_no}/pay"),
        &fx.settle_finance,
        Some(&format!("cs-pay-again-{tag}")),
        Some(json!({"method": "bank", "account": "6222020200001234567"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复付款必须 409：{again}");

    // 付款后该行才算已结算（confirmed/paid）。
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
    assert_eq!(items["items"][0]["settled"], true, "付款后应为已结算");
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
        Some(json!({"amount_cent": 3000, "method": "bank", "account": "6222***0001"})),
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

    // U159：导出独立授权——无 export.execute 一律 403 且不生成文件（仅 P1-1 保留的两个同步导出）
    for uri in [
        "/api/v1/admin/commission/settlements/export",
        "/api/v1/admin/delivery-fee/settlements/export",
    ] {
        let (status, _) = get_text(&fx.router, uri, &fx.no_export).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri} 未授权导出必须 403");
    }
    // B6：三个旧同步导出端点净删除（有权限也 404）；两个保留端点仍 200 返回 CSV。
    for uri in [
        "/api/v1/admin/orders/export",
        "/api/v1/admin/reconciliations/customers/export",
        "/api/v1/admin/reconciliations/suppliers/export",
    ] {
        let (status, body) = get_text(&fx.router, uri, &fx.settle_finance).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "B6 已下线 {uri} 必须 404：{body}"
        );
    }
    let (status, csv) = get_text(
        &fx.router,
        "/api/v1/admin/commission/settlements/export",
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保留的提成结算导出应 200：{csv}");
    assert!(
        csv.starts_with("settlement_no,subject_id,period_start,period_end,status"),
        "{csv}"
    );
    let (status, csv) = get_text(
        &fx.router,
        "/api/v1/admin/delivery-fee/settlements/export",
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保留的配送费结算导出应 200：{csv}");
    assert!(
        csv.starts_with("settlement_no,subject_id,period_start,period_end,status"),
        "{csv}"
    );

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

// ---------------------------------------------------------------------------
// 评审修复用例（B1 冲减写入点 / B2 四维范围 / 草稿作废 / 负向结清 / 导出分页与审计）
// ---------------------------------------------------------------------------

/// 种一张退货退款售后单（实收 = 申请、可回库 = 实收），状态直接落 `refund_pending`。
async fn seed_return_after_sale(
    fx: &Fixture,
    order: &SeededOrder,
    suffix: &str,
    qty: i64,
    refund_cent: i64,
) -> String {
    seed_after_sale_on(
        fx,
        order,
        suffix,
        "return_refund",
        "refund_pending",
        qty,
        refund_cent,
    )
    .await
}

/// 在既有订单行上种一张售后单：退货退款落实收/回库，仅退款不退货则无实收。
#[allow(clippy::too_many_arguments)]
async fn seed_after_sale_on(
    fx: &Fixture,
    order: &SeededOrder,
    suffix: &str,
    kind: &str,
    status: &str,
    qty: i64,
    refund_cent: i64,
) -> String {
    let after_sale_no = format!("AS2026{}{suffix}", fx.tag);
    let is_return = kind == "return_refund";
    let after_sale_id: i64 = sqlx::query_scalar(
        "INSERT INTO after_sales
           (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason,
            reviewed_by, reviewed_at, warehouse_id, received_by, received_at, received_mismatch)
         VALUES ($1, $2, $3, $4::text, $5::text, 'customer', 'M4-06 售后',
                 $6, now(),
                 CASE WHEN $7::boolean THEN $8::bigint ELSE NULL END,
                 CASE WHEN $7::boolean THEN $6 ELSE NULL END,
                 CASE WHEN $7::boolean THEN now() ELSE NULL END,
                 false)
         RETURNING id",
    )
    .bind(&after_sale_no)
    .bind(order.order_id)
    .bind(fx.customer_id)
    .bind(kind)
    .bind(status)
    .bind(fx.settle_finance_user_id)
    .bind(is_return)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种售后单");
    sqlx::query(
        "INSERT INTO after_sale_items
           (after_sale_id, order_item_id, qty, refund_cent, received_qty, restock_qty,
            damage_qty, restock_unit_cost, restock_value)
         VALUES ($1, $2, $3, $4,
                 CASE WHEN $5::boolean THEN $3 ELSE 0 END,
                 CASE WHEN $5::boolean THEN $3 ELSE 0 END,
                 0,
                 CASE WHEN $5::boolean THEN 0::numeric ELSE NULL END,
                 0)",
    )
    .bind(after_sale_id)
    .bind(order.order_item_id)
    .bind(qty)
    .bind(refund_cent)
    .bind(is_return)
    .execute(&fx.pool)
    .await
    .expect("种售后明细");
    after_sale_no
}

/// 种一张退款凭证文件（归属财务本人）。
async fn seed_voucher_file(fx: &Fixture, suffix: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 128, $2, $3) RETURNING id",
    )
    .bind(format!("m4-06/{}/{suffix}", fx.tag))
    .bind("b".repeat(64))
    .bind(fx.settle_finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种凭证文件")
}

/// 发起线下退款并确认成功（资金事务），返回 `(退款单号, 确认幂等键)`。
async fn refund_success(fx: &Fixture, after_sale_no: &str, key: &str) -> (String, String) {
    let voucher = seed_voucher_file(fx, key).await;
    let (status, created) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.settle_finance,
        Some(&format!("rf-init-{key}-{}", fx.tag)),
        Some(json!({
            "channel": "offline",
            "refund_person": "财务甲",
            "payee": "丁老板",
            "voucher_file_id": voucher,
            "offline_paid_date": "2026-12-20",
            "remark": "M4-06 冲减",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起线下退款失败：{created}");
    let refund_no = created["refund_no"].as_str().expect("退款单号").to_owned();
    let confirm_key = format!("rf-confirm-{key}-{}", fx.tag);
    let (status, confirmed) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.settle_finance,
        Some(&confirm_key),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认退款失败：{confirmed}");
    assert_eq!(confirmed["status"], "succeeded");
    (refund_no, confirm_key)
}

/// 读售后单当前的提成冲减合计（分）。
async fn commission_reversal_of(fx: &Fixture, after_sale_no: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(asi.commission_reversal_cent), 0)::bigint
           FROM after_sale_items asi
           JOIN after_sales s ON s.id = asi.after_sale_id
          WHERE s.after_sale_no = $1",
    )
    .bind(after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读提成冲减")
}

async fn create_settlement(
    fx: &Fixture,
    kind_path: &str,
    key: &str,
    subject_id: i64,
    period_start: &str,
    period_end: &str,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/{kind_path}/settlements"),
        &fx.settle_finance,
        Some(&format!("{key}-{}", fx.tag)),
        Some(json!({
            "subject_id": subject_id,
            "period_start": period_start,
            "period_end": period_end,
        })),
    )
    .await
}

async fn confirm_settlement(
    fx: &Fixture,
    kind_path: &str,
    settlement_no: &str,
    key: &str,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/{kind_path}/settlements/{settlement_no}/confirm"),
        &fx.settle_finance,
        Some(&format!("{key}-{}", fx.tag)),
        None,
    )
    .await
}

async fn pay_settlement(
    fx: &Fixture,
    kind_path: &str,
    settlement_no: &str,
    key: &str,
    amount_cent: Option<i64>,
) -> (StatusCode, Value) {
    let body = match amount_cent {
        Some(amount) => {
            json!({ "amount_cent": amount, "method": "bank", "account": "6222***0001" })
        }
        None => json!({ "method": "bank", "account": "6222***0001" }),
    };
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/{kind_path}/settlements/{settlement_no}/pay"),
        &fx.settle_finance,
        Some(&format!("{key}-{}", fx.tag)),
        Some(body),
    )
    .await
}

async fn void_settlement(
    fx: &Fixture,
    kind_path: &str,
    settlement_no: &str,
    key: &str,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/{kind_path}/settlements/{settlement_no}/void"),
        &fx.settle_finance,
        Some(&format!("{key}-{}", fx.tag)),
        None,
    )
    .await
}

/// 带四维范围的员工（可绑定既有身份，用于 `customer_scope=own` 判定）。
#[allow(clippy::too_many_arguments)]
async fn add_scoped_staff(
    fx: &Fixture,
    suffix: &str,
    all_warehouses: bool,
    warehouse_ids: &[i64],
    customer_scope: &str,
    months_limit: Option<i32>,
    permissions: Vec<String>,
    identity_id: Option<i64>,
) -> String {
    add_scoped_staff_full(
        fx,
        suffix,
        all_warehouses,
        warehouse_ids,
        "all",
        customer_scope,
        months_limit,
        permissions,
        identity_id,
    )
    .await
}

/// 带四维范围的员工（可显式指定 `salesperson_scope`，用于配送费归属维度用例）。
#[allow(clippy::too_many_arguments)]
async fn add_scoped_staff_full(
    fx: &Fixture,
    suffix: &str,
    all_warehouses: bool,
    warehouse_ids: &[i64],
    salesperson_scope: &str,
    customer_scope: &str,
    months_limit: Option<i32>,
    permissions: Vec<String>,
    identity_id: Option<i64>,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, $4, $5, $6, false, $7) RETURNING id",
    )
    .bind(format!("M4-06-scoped-{suffix}-{}", fx.tag))
    .bind(all_warehouses)
    .bind(warehouse_ids.to_vec())
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(permissions)
    .bind(months_limit)
    .fetch_one(&fx.pool)
    .await
    .expect("种范围权限组");
    let identity_id = match identity_id {
        Some(id) => id,
        None => {
            let user_id: i64 =
                sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
                    .bind(format!("m4_06_scoped_user_{}_{suffix}", fx.tag))
                    .fetch_one(&fx.pool)
                    .await
                    .expect("种范围员工用户");
            sqlx::query_scalar(
                "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
            )
            .bind(user_id)
            .bind(format!("M4SC06{}{suffix}", fx.tag))
            .fetch_one(&fx.pool)
            .await
            .expect("种范围员工身份")
        }
    };
    let login_name = format!("m4_06_scoped_{}_{suffix}", fx.tag);
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(identity_id)
    .bind(&login_name)
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(&fx.pool)
    .await
    .expect("种范围员工凭据");
    staff_login(&fx.router, &login_name).await
}

/// 提成结算单 DB 事实：`(status, paid_cent, closing_unpaid_cent)`。
async fn commission_db_facts(fx: &Fixture, settlement_no: &str) -> (String, i64, i64) {
    sqlx::query_as(
        "SELECT status, paid_cent, closing_unpaid_cent
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读提成结算单事实")
}

/// 配送费结算单 DB 事实：`(status, paid_cent, closing_unpaid_cent)`。
async fn delivery_fee_db_facts(fx: &Fixture, settlement_no: &str) -> (String, i64, i64) {
    sqlx::query_as(
        "SELECT status, paid_cent, closing_unpaid_cent
           FROM delivery_fee_settlements WHERE settlement_no = $1",
    )
    .bind(settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读配送费结算单事实")
}

async fn count_payments(fx: &Fixture, settlement_no: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM settlement_payments WHERE settlement_no = $1")
        .bind(settlement_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读结算付款记录数")
}

async fn count_settlement_ledger(fx: &Fixture, settlement_no: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM cash_ledger_entries
          WHERE kind = 'settlement_paid' AND source_no = $1",
    )
    .bind(settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读结算付款台账数")
}

async fn count_commission_items_for_order(fx: &Fixture, order_item_id: i64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM commission_settlement_items WHERE order_item_id = $1")
        .bind(order_item_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单行结算明细数")
}

/// B1（未结算）：退货退款成功写冲减 → 未结算重算金额下降；重复回调不重复冲减。
#[tokio::test]
async fn b1_unsettled_recalc_drops_amount_and_repeated_callback_is_idempotent() {
    let tag = format!("m406c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order = seed_signed_order_at(&fx, "c", Some("2026-12-15 10:00:00+08")).await;
    let after_sale_no = seed_return_after_sale(&fx, &order, "c", 2, 1800).await;

    // 固定提成 200 分/箱 × 退回 2 箱 = 400 分冲减。
    let (refund_no, confirm_key) = refund_success(&fx, &after_sale_no, "c").await;
    assert_eq!(
        commission_reversal_of(&fx, &after_sale_no).await,
        400,
        "退款成功必须写提成冲减"
    );

    // 重复回调：同键重放 200、换键 409，冲减不重复累加。
    let (status, replay) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.settle_finance,
        Some(&confirm_key),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replay}");
    let (status, again) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.settle_finance,
        Some(&format!("rf-confirm-again-{tag}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "换键重复确认应 409：{again}");
    assert_eq!(
        commission_reversal_of(&fx, &after_sale_no).await,
        400,
        "重复回调不得二次冲减"
    );

    // 未结算重算：计提 2000 − 冲减 400 = 1600，reversal_cent 仍为 0。
    let (status, created) = create_settlement(
        &fx,
        "commission",
        "cs-b1-unsettled",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成结算失败：{created}");
    assert_eq!(created["accrual_cent"], 1600, "未结算重算必须扣冲减");
    assert_eq!(created["reversal_cent"], 0);
    assert_eq!(created["closing_unpaid_cent"], 1600);
    assert_eq!(created["items"][0]["amount_cent"], 1600);
    assert_eq!(created["items"][0]["kind"], "accrual");
}

/// B1（已结算）+ 负向结清：已结算行追加负向明细，原单不变；负向 closing 不支持付款结清（复评 P2）。
#[tokio::test]
async fn b1_settled_appends_negative_item_and_negative_closing_can_settle() {
    let tag = format!("m406d{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order = seed_signed_order_at(&fx, "d", Some("2026-12-15 10:00:00+08")).await;

    // 先按毛额生成并结清（2000 分）。
    let (status, first) = create_settlement(
        &fx,
        "commission",
        "cs-b1-first",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成结算失败：{first}");
    assert_eq!(first["accrual_cent"], 2000);
    let first_no = first["settlement_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_settlement(&fx, "commission", &first_no, "cs-b1-first-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, paid) =
        pay_settlement(&fx, "commission", &first_no, "cs-b1-first-pay", None).await;
    assert_eq!(status, StatusCode::OK, "付款失败：{paid}");
    assert_eq!(paid["status"], "paid");

    // 结算后发生退货退款 → 冲减 400。
    let after_sale_no = seed_return_after_sale(&fx, &order, "d", 2, 1800).await;
    refund_success(&fx, &after_sale_no, "d").await;
    assert_eq!(commission_reversal_of(&fx, &after_sale_no).await, 400);

    // 已结算（confirmed/paid）行：下一张结算单追加负向明细，不覆盖已付记录。
    let (status, second) = create_settlement(
        &fx,
        "commission",
        "cs-b1-negative",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "负向结算生成失败：{second}");
    assert_eq!(second["accrual_cent"], 0);
    assert_eq!(second["reversal_cent"], 400);
    assert_eq!(second["closing_unpaid_cent"], -400);
    assert_eq!(second["items"][0]["kind"], "refund_reversal");
    assert_eq!(second["items"][0]["amount_cent"], -400);
    assert_eq!(second["items"][0]["source_type"], "after_sale");
    let second_no = second["settlement_no"].as_str().expect("单号").to_owned();

    let (status, paid_cent, closing): (String, i64, i64) = sqlx::query_as(
        "SELECT status, paid_cent, closing_unpaid_cent
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(&first_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读原结算单");
    assert_eq!(
        (status.as_str(), paid_cent, closing),
        ("paid", 2000, 0),
        "原单已付记录不得被覆盖"
    );

    // 负向 closing：正数付款 422；复评 P2 起 0 元付款同样 422（库层 amount_cent > 0），
    // 负向单不做付款结清，由人工结转。
    let (status, _) = confirm_settlement(&fx, "commission", &second_no, "cs-b1-neg-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, rejected) = pay_settlement(
        &fx,
        "commission",
        &second_no,
        "cs-b1-neg-pay-bad",
        Some(400),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "负向单不得正数付款：{rejected}"
    );
    let (status, rejected_zero) =
        pay_settlement(&fx, "commission", &second_no, "cs-b1-neg-pay-zero", Some(0)).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "0 元付款必须 422：{rejected_zero}"
    );
    let (status, paid_cent, closing): (String, i64, i64) = sqlx::query_as(
        "SELECT status, paid_cent, closing_unpaid_cent
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(&second_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读负向结算单");
    assert_eq!(
        (status.as_str(), paid_cent, closing),
        ("confirmed", 0, -400),
        "负向单不得被 0 元付款结清"
    );
}

/// B2：列表与两个结算导出套四维范围（空仓库 fail-closed、仅本人、跨仓、近 N 月）。
#[tokio::test]
async fn b2_list_and_exports_follow_four_dimension_scope() {
    let tag = format!("m406e{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    seed_signed_order_at(&fx, "e", Some("2026-12-15 10:00:00+08")).await;
    seed_signed_order_at(&fx, "eold", Some("2025-06-15 10:00:00+08")).await;
    let (status, current) = create_settlement(
        &fx,
        "commission",
        "cs-b2-current",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成当期结算失败：{current}");
    let current_no = current["settlement_no"].as_str().expect("单号").to_owned();
    let (status, old) = create_settlement(
        &fx,
        "commission",
        "cs-b2-old",
        fx.salesperson_id,
        "2025-06-01",
        "2025-06-30",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成历史结算失败：{old}");
    let old_no = old["settlement_no"].as_str().expect("单号").to_owned();

    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 他仓', false) RETURNING id",
    )
    .bind(format!("M4W6X{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种他仓");

    let settle_permissions = vec![
        "commission.settle".to_owned(),
        "delivery_fee.settle".to_owned(),
        "finance.reconcile".to_owned(),
        "export.execute".to_owned(),
    ];
    let empty_token = add_scoped_staff(
        &fx,
        "empty",
        false,
        &[],
        "own",
        None,
        settle_permissions.clone(),
        None,
    )
    .await;
    let own_token = add_scoped_staff(
        &fx,
        "own",
        true,
        &[],
        "own",
        None,
        settle_permissions.clone(),
        Some(fx.salesperson_id),
    )
    .await;
    let other_own_token = add_scoped_staff(
        &fx,
        "otherown",
        true,
        &[],
        "own",
        None,
        settle_permissions.clone(),
        None,
    )
    .await;
    let cross_token = add_scoped_staff(
        &fx,
        "cross",
        false,
        &[other_warehouse_id],
        "all",
        None,
        settle_permissions.clone(),
        None,
    )
    .await;
    let months_token = add_scoped_staff(
        &fx,
        "months",
        true,
        &[],
        "all",
        Some(1),
        settle_permissions,
        None,
    )
    .await;

    let list_uri = format!(
        "/api/v1/admin/commission/settlements?subject_id={}",
        fx.salesperson_id
    );

    // 空仓库 deny-all：列表空页、导出 403。
    let (status, body) = call(&fx.router, Method::GET, &list_uri, &empty_token, None, None).await;
    assert_eq!(status, StatusCode::OK, "空仓库列表应 200 空页：{body}");
    assert_eq!(body["page"]["total"], 0);
    assert!(body["items"].as_array().expect("items").is_empty());
    let (status, _) = get_text(
        &fx.router,
        "/api/v1/admin/commission/settlements/export",
        &empty_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "空仓库导出必须 403");
    let (status, _) = get_text(
        &fx.router,
        "/api/v1/admin/delivery-fee/settlements/export",
        &empty_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "空仓库导出必须 403");

    // 仅本人：本单业务员可见两张单；其他身份 0 条。
    let (status, own) = call(&fx.router, Method::GET, &list_uri, &own_token, None, None).await;
    assert_eq!(status, StatusCode::OK, "仅本人列表失败：{own}");
    assert_eq!(own["page"]["total"], 2);
    let own_numbers: Vec<&str> = own["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["settlement_no"].as_str())
        .collect();
    assert!(
        own_numbers.contains(&current_no.as_str()) && own_numbers.contains(&old_no.as_str()),
        "本人结算单应可见：{own_numbers:?}"
    );
    let (status, other) = call(
        &fx.router,
        Method::GET,
        &list_uri,
        &other_own_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other["page"]["total"], 0, "他人结算单不可见：{other}");

    // 跨仓：订单不在授权仓库 → 列表 0 条、导出只有表头。
    let (status, cross) = call(&fx.router, Method::GET, &list_uri, &cross_token, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cross["page"]["total"], 0, "跨仓结算单不可见：{cross}");
    let (status, csv) = get_text(
        &fx.router,
        "/api/v1/admin/commission/settlements/export",
        &cross_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(csv.lines().count(), 1, "跨仓导出只能有表头：{csv}");

    // 近 N 月：历史结算单不可见（当期是否可见取决于运行日，不做断言以免时间抖动）。
    let (status, months) = call(
        &fx.router,
        Method::GET,
        &list_uri,
        &months_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let numbers: Vec<&str> = months["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["settlement_no"].as_str())
        .collect();
    assert!(
        !numbers.contains(&old_no.as_str()),
        "超期结算单不可见：{numbers:?}"
    );
}

/// 安全存量 P0：结算单列表/详情/导出按仓库范围裁剪明细并重算金额合计；
/// 与允许仓库无交集的详情返回 404。
#[tokio::test]
async fn settlement_scope_clips_items_and_recomputes_totals() {
    let tag = format!("m406s{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    // 混合仓：两张已签收订单分别落在允许仓与其他仓，同一结算期。
    let order_allowed = seed_signed_order_at(&fx, "mixa", Some("2026-12-15 10:00:00+08")).await;
    let order_other = seed_signed_order_at(&fx, "mixb", Some("2026-12-15 10:00:00+08")).await;
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 受限仓', false) RETURNING id",
    )
    .bind(format!("M4W6S{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种受限仓");
    sqlx::query("UPDATE orders SET warehouse_id = $1 WHERE id = $2")
        .bind(other_warehouse_id)
        .bind(order_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("改订单仓");
    sqlx::query("UPDATE delivery_tasks SET warehouse_id = $1 WHERE order_id = $2")
        .bind(other_warehouse_id)
        .bind(order_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("改配送任务仓");

    // 仅含其他仓库明细的结算单（另一期间）。
    let order_only_other =
        seed_signed_order_at(&fx, "onlyother", Some("2027-01-15 10:00:00+08")).await;
    sqlx::query("UPDATE orders SET warehouse_id = $1 WHERE id = $2")
        .bind(other_warehouse_id)
        .bind(order_only_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("改订单仓");
    sqlx::query("UPDATE delivery_tasks SET warehouse_id = $1 WHERE order_id = $2")
        .bind(other_warehouse_id)
        .bind(order_only_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("改配送任务仓");

    let (status, mixed_cs) = create_settlement(
        &fx,
        "commission",
        "scope-mix-cs",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成混合提成结算失败：{mixed_cs}"
    );
    let mixed_cs_no = mixed_cs["settlement_no"].as_str().expect("单号").to_owned();
    assert_eq!(mixed_cs["accrual_cent"], 4000);
    assert_eq!(mixed_cs["items"].as_array().map(Vec::len), Some(2));

    let (status, other_cs) = create_settlement(
        &fx,
        "commission",
        "scope-other-cs",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成他仓提成结算失败：{other_cs}"
    );
    let other_cs_no = other_cs["settlement_no"].as_str().expect("单号").to_owned();

    let (status, mixed_dfs) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-mix-dfs",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成混合配送费结算失败：{mixed_dfs}"
    );
    let mixed_dfs_no = mixed_dfs["settlement_no"]
        .as_str()
        .expect("单号")
        .to_owned();
    assert_eq!(mixed_dfs["accrual_cent"], 6000);
    assert_eq!(mixed_dfs["items"].as_array().map(Vec::len), Some(2));

    let (status, other_dfs) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-other-dfs",
        fx.courier_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成他仓配送费结算失败：{other_dfs}"
    );
    let other_dfs_no = other_dfs["settlement_no"]
        .as_str()
        .expect("单号")
        .to_owned();

    let permissions = vec![
        "commission.settle".to_owned(),
        "delivery_fee.settle".to_owned(),
        "export.execute".to_owned(),
    ];
    let allowed_token = add_scoped_staff(
        &fx,
        "scopeallow",
        false,
        &[fx.warehouse_id],
        "all",
        None,
        permissions,
        None,
    )
    .await;

    // 提成详情：混合单只保留允许仓行，金额合计按裁剪后重算。
    let (status, detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{mixed_cs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限仓查看混合单失败：{detail}");
    let items = detail["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "只应保留允许仓库明细：{detail}");
    assert_eq!(items[0]["order_item_id"], order_allowed.order_item_id);
    assert_eq!(detail["accrual_cent"], 2000);
    assert_eq!(detail["reversal_cent"], 0);
    assert_eq!(detail["adjustment_cent"], 0);
    assert!(
        detail["paid_cent"].is_null(),
        "受限视图不得下发已付：{detail}"
    );
    assert!(
        detail["closing_unpaid_cent"].is_null(),
        "受限视图不得下发待付：{detail}"
    );
    assert!(
        detail["payments"].is_null(),
        "受限视图不得下发付款记录：{detail}"
    );

    // 仅含他仓明细的提成单：无交集详情 404。
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{other_cs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "跨仓提成详情必须 404：{body}"
    );

    // 提成列表：混合单裁剪后返回，他仓单不可见。
    let list_uri = format!(
        "/api/v1/admin/commission/settlements?subject_id={}",
        fx.salesperson_id
    );
    let (status, list) = call(
        &fx.router,
        Method::GET,
        &list_uri,
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限仓提成列表失败：{list}");
    assert_eq!(list["page"]["total"], 1);
    let rows = list["items"].as_array().expect("items");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["settlement_no"], mixed_cs_no.as_str());
    assert_eq!(rows[0]["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        rows[0]["items"][0]["order_item_id"],
        order_allowed.order_item_id
    );
    assert_eq!(rows[0]["accrual_cent"], 2000);
    assert!(
        rows[0]["paid_cent"].is_null(),
        "受限列表已付应为 null：{list}"
    );
    assert!(
        rows[0]["closing_unpaid_cent"].is_null(),
        "受限列表待付应为 null：{list}"
    );
    assert!(
        rows[0]["payments"].is_null(),
        "受限列表付款记录应为 null：{list}"
    );

    // 提成导出：与列表同源，仅混合单且金额为裁剪后合计。
    let (status, csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/commission/settlements/export?subject_id={}",
            fx.salesperson_id
        ),
        &allowed_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限仓提成导出失败：{csv}");
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 2, "应只有表头 + 混合单一行：{csv}");
    assert!(lines[1].starts_with(&format!("{mixed_cs_no},")), "{csv}");
    let cols: Vec<&str> = lines[1].split(',').collect();
    assert_eq!(
        cols[5..10].join(","),
        "2000,0,0,,",
        "导出金额必须按裁剪后重算且受限视图 paid/closing 留空：{csv}"
    );
    assert!(!csv.contains(&other_cs_no), "跨仓结算单不得导出：{csv}");

    // 配送费详情/列表/导出同口径。
    let (status, detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{mixed_dfs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "受限仓查看混合配送费单失败：{detail}"
    );
    let items = detail["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "只应保留允许仓库明细：{detail}");
    assert_eq!(items[0]["task_id"], order_allowed.task_id);
    assert_eq!(detail["accrual_cent"], 3000);
    assert_eq!(detail["reversal_cent"], 0);
    assert!(
        detail["paid_cent"].is_null(),
        "受限视图不得下发已付：{detail}"
    );
    assert!(
        detail["closing_unpaid_cent"].is_null(),
        "受限视图不得下发待付：{detail}"
    );
    assert!(
        detail["payments"].is_null(),
        "受限视图不得下发付款记录：{detail}"
    );

    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{other_dfs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "跨仓配送费详情必须 404：{body}"
    );

    let fee_list_uri = format!(
        "/api/v1/admin/delivery-fee/settlements?subject_id={}",
        fx.courier_id
    );
    let (status, fee_list) = call(
        &fx.router,
        Method::GET,
        &fee_list_uri,
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限仓配送费列表失败：{fee_list}");
    assert_eq!(fee_list["page"]["total"], 1);
    let fee_rows = fee_list["items"].as_array().expect("items");
    assert_eq!(fee_rows[0]["settlement_no"], mixed_dfs_no.as_str());
    assert_eq!(fee_rows[0]["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(fee_rows[0]["accrual_cent"], 3000);
    assert!(
        fee_rows[0]["paid_cent"].is_null(),
        "受限列表已付应为 null：{fee_list}"
    );
    assert!(
        fee_rows[0]["closing_unpaid_cent"].is_null(),
        "受限列表待付应为 null：{fee_list}"
    );
    assert!(
        fee_rows[0]["payments"].is_null(),
        "受限列表付款记录应为 null：{fee_list}"
    );

    let (status, fee_csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-fee/settlements/export?subject_id={}",
            fx.courier_id
        ),
        &allowed_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限仓配送费导出失败：{fee_csv}");
    let fee_lines: Vec<&str> = fee_csv.lines().collect();
    assert_eq!(
        fee_lines.len(),
        2,
        "应只有表头 + 混合配送费单一行：{fee_csv}"
    );
    assert!(
        fee_lines[1].starts_with(&format!("{mixed_dfs_no},")),
        "{fee_csv}"
    );
    let fee_cols: Vec<&str> = fee_lines[1].split(',').collect();
    assert_eq!(
        fee_cols[5..10].join(","),
        "3000,0,0,,",
        "导出金额必须按裁剪后重算且受限视图 paid/closing 留空：{fee_csv}"
    );
    assert!(
        !fee_csv.contains(&other_dfs_no),
        "跨仓配送费结算单不得导出：{fee_csv}"
    );
}

/// P0/B2 全范围对照 + 空范围详情 404 + 多页与导出逐字段一致（提成/配送费）。
#[tokio::test]
async fn settlement_scope_full_vs_empty_and_pagination_export_consistency() {
    let tag = format!("m406p{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    let other_wh = seed_extra_warehouse(&fx, "other").await;
    let order_mix_a = seed_signed_order_in(
        &fx,
        "mixA",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let _order_mix_b = seed_signed_order_in(
        &fx,
        "mixB",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;
    let _order_jan_b = seed_signed_order_in(
        &fx,
        "janB",
        Some("2027-01-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;
    let _order_feb_a = seed_signed_order_in(
        &fx,
        "febA",
        Some("2027-02-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;

    let (status, cs_dec) = create_settlement(
        &fx,
        "commission",
        "scope-p-cs-dec",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成混合提成单失败：{cs_dec}");
    let cs_dec_no = cs_dec["settlement_no"].as_str().expect("单号").to_owned();
    let (status, cs_jan) = create_settlement(
        &fx,
        "commission",
        "scope-p-cs-jan",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成他仓提成单失败：{cs_jan}");
    let cs_jan_no = cs_jan["settlement_no"].as_str().expect("单号").to_owned();
    let (status, cs_feb) = create_settlement(
        &fx,
        "commission",
        "scope-p-cs-feb",
        fx.salesperson_id,
        "2027-02-01",
        "2027-02-28",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成二月提成单失败：{cs_feb}");
    let cs_feb_no = cs_feb["settlement_no"].as_str().expect("单号").to_owned();

    let (status, dfs_dec) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-p-dfs-dec",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成混合配送费单失败：{dfs_dec}"
    );
    let dfs_dec_no = dfs_dec["settlement_no"].as_str().expect("单号").to_owned();
    let (status, dfs_jan) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-p-dfs-jan",
        fx.courier_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成他仓配送费单失败：{dfs_jan}"
    );
    let dfs_jan_no = dfs_jan["settlement_no"].as_str().expect("单号").to_owned();
    let (status, dfs_feb) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-p-dfs-feb",
        fx.courier_id,
        "2027-02-01",
        "2027-02-28",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成二月配送费单失败：{dfs_feb}"
    );
    let dfs_feb_no = dfs_feb["settlement_no"].as_str().expect("单号").to_owned();

    let permissions = vec![
        "commission.settle".to_owned(),
        "delivery_fee.settle".to_owned(),
        "export.execute".to_owned(),
    ];
    let allowed_token = add_scoped_staff(
        &fx,
        "pageallow",
        false,
        &[fx.warehouse_id],
        "all",
        None,
        permissions.clone(),
        None,
    )
    .await;
    let empty_token =
        add_scoped_staff(&fx, "pageempty", false, &[], "all", None, permissions, None).await;

    // 全范围对照：提成/配送费详情与列表保持原口径（完整 items、paid/closing/payments 原值）。
    let (status, full_cs_detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_dec_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "全范围提成详情失败：{full_cs_detail}"
    );
    assert_eq!(full_cs_detail["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_cs_detail["accrual_cent"], 4000);
    assert_eq!(full_cs_detail["paid_cent"], 0);
    assert_eq!(full_cs_detail["closing_unpaid_cent"], 4000);
    assert_eq!(full_cs_detail["payments"], json!([]));

    let (status, full_dfs_detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{dfs_dec_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "全范围配送费详情失败：{full_dfs_detail}"
    );
    assert_eq!(full_dfs_detail["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_dfs_detail["accrual_cent"], 6000);
    assert_eq!(full_dfs_detail["paid_cent"], 0);
    assert_eq!(full_dfs_detail["closing_unpaid_cent"], 6000);
    assert_eq!(full_dfs_detail["payments"], json!([]));

    // 受限视图：items 裁剪、金额重算、paid/closing/payments 为 null。
    let (status, cs_detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_dec_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限提成详情失败：{cs_detail}");
    assert_eq!(cs_detail["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        cs_detail["items"][0]["order_item_id"],
        order_mix_a.order_item_id
    );
    assert_eq!(cs_detail["accrual_cent"], 2000);
    assert!(cs_detail["paid_cent"].is_null());
    assert!(cs_detail["closing_unpaid_cent"].is_null());
    assert!(cs_detail["payments"].is_null());

    let (status, dfs_detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{dfs_dec_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限配送费详情失败：{dfs_detail}");
    assert_eq!(dfs_detail["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(dfs_detail["items"][0]["task_id"], order_mix_a.task_id);
    assert_eq!(dfs_detail["accrual_cent"], 3000);
    assert!(dfs_detail["paid_cent"].is_null());
    assert!(dfs_detail["closing_unpaid_cent"].is_null());
    assert!(dfs_detail["payments"].is_null());

    // 空仓库范围：详情 404（与越权口径一致），列表空页，导出 403。
    for uri in [
        format!("/api/v1/admin/commission/settlements/{cs_dec_no}"),
        format!("/api/v1/admin/delivery-fee/settlements/{dfs_dec_no}"),
    ] {
        let (status, body) = call(&fx.router, Method::GET, &uri, &empty_token, None, None).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "空范围详情必须 404：{uri} {body}"
        );
    }
    let (status, empty_cs_list) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/commission/settlements?subject_id={}",
            fx.salesperson_id
        ),
        &empty_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty_cs_list["page"]["total"], 0);
    let (status, empty_dfs_list) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/delivery-fee/settlements?subject_id={}",
            fx.courier_id
        ),
        &empty_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty_dfs_list["page"]["total"], 0);
    for uri in [
        "/api/v1/admin/commission/settlements/export",
        "/api/v1/admin/delivery-fee/settlements/export",
    ] {
        let (status, _) = get_text(&fx.router, uri, &empty_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围导出必须 403：{uri}");
    }

    // 提成受限多页（page_size=1）：total=2（混合单 + 二月允许仓单），他仓一月单被排除。
    let mut cs_rows = Vec::new();
    for page in [1_i64, 2_i64] {
        let (status, body) = call(
            &fx.router,
            Method::GET,
            &format!(
                "/api/v1/admin/commission/settlements?subject_id={}&page={page}&page_size=1",
                fx.salesperson_id
            ),
            &allowed_token,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "受限提成第 {page} 页失败：{body}");
        assert_eq!(body["page"]["total"], 2);
        let page_rows = body["items"].as_array().expect("items");
        assert_eq!(page_rows.len(), 1);
        let row = page_rows[0].clone();
        assert!(row["paid_cent"].is_null(), "受限列表已付 null：{row}");
        assert!(
            row["closing_unpaid_cent"].is_null(),
            "受限列表待付 null：{row}"
        );
        assert!(row["payments"].is_null(), "受限列表付款记录 null：{row}");
        assert_eq!(row["accrual_cent"], 2000);
        assert_eq!(row["items"].as_array().map(Vec::len), Some(1));
        assert_ne!(row["settlement_no"], cs_jan_no.as_str());
        cs_rows.push(row);
    }
    assert_eq!(cs_rows[0]["settlement_no"], cs_feb_no.as_str());
    assert_eq!(cs_rows[1]["settlement_no"], cs_dec_no.as_str());
    let (status, cs_csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/commission/settlements/export?subject_id={}&page_size=10",
            fx.salesperson_id
        ),
        &allowed_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限提成导出失败：{cs_csv}");
    let csv_rows: Vec<Vec<&str>> = cs_csv
        .lines()
        .skip(1)
        .map(|line| line.split(',').collect())
        .collect();
    assert_eq!(
        csv_rows.len(),
        cs_rows.len(),
        "导出行数应与列表一致：{cs_csv}"
    );
    for (idx, (csv_row, row)) in csv_rows.iter().zip(cs_rows.iter()).enumerate() {
        assert_eq!(csv_row.len(), 10);
        assert_eq!(
            csv_row[0],
            row["settlement_no"].as_str().unwrap(),
            "row {idx}"
        );
        assert_eq!(csv_row[1], row["salesperson_id"].to_string(), "row {idx}");
        assert_eq!(
            csv_row[2],
            row["period_start"].as_str().unwrap(),
            "row {idx}"
        );
        assert_eq!(csv_row[3], row["period_end"].as_str().unwrap(), "row {idx}");
        assert_eq!(csv_row[4], row["status"].as_str().unwrap(), "row {idx}");
        assert_eq!(csv_row[5], row["accrual_cent"].to_string(), "row {idx}");
        assert_eq!(csv_row[6], row["reversal_cent"].to_string(), "row {idx}");
        assert_eq!(csv_row[7], row["adjustment_cent"].to_string(), "row {idx}");
        assert_eq!(csv_row[8], "", "受限导出 paid 留空 row {idx}");
        assert_eq!(csv_row[9], "", "受限导出 closing 留空 row {idx}");
    }

    // 全范围提成多页 + 导出逐字段一致（3 行，含他仓一月单）。
    let (status, full_cs_list) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/commission/settlements?subject_id={}&page_size=10",
            fx.salesperson_id
        ),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全范围提成列表失败：{full_cs_list}");
    assert_eq!(full_cs_list["page"]["total"], 3);
    let full_cs_rows = full_cs_list["items"].as_array().expect("items");
    let (status, full_cs_csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/commission/settlements/export?subject_id={}&page_size=10",
            fx.salesperson_id
        ),
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let full_csv_rows: Vec<Vec<&str>> = full_cs_csv
        .lines()
        .skip(1)
        .map(|line| line.split(',').collect())
        .collect();
    assert_eq!(full_csv_rows.len(), full_cs_rows.len());
    for (idx, (csv_row, row)) in full_csv_rows.iter().zip(full_cs_rows.iter()).enumerate() {
        assert_eq!(
            csv_row[0],
            row["settlement_no"].as_str().unwrap(),
            "full row {idx}"
        );
        assert_eq!(
            csv_row[5],
            row["accrual_cent"].to_string(),
            "full row {idx}"
        );
        assert_eq!(
            csv_row[8],
            row["paid_cent"].as_i64().expect("全范围 paid").to_string(),
            "full row {idx}"
        );
        assert_eq!(
            csv_row[9],
            row["closing_unpaid_cent"]
                .as_i64()
                .expect("全范围 closing")
                .to_string(),
            "full row {idx}"
        );
    }

    // 配送费受限多页 + 导出逐字段一致。
    let mut dfs_rows = Vec::new();
    for page in [1_i64, 2_i64] {
        let (status, body) = call(
            &fx.router,
            Method::GET,
            &format!(
                "/api/v1/admin/delivery-fee/settlements?subject_id={}&page={page}&page_size=1",
                fx.courier_id
            ),
            &allowed_token,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "受限配送费第 {page} 页失败：{body}");
        assert_eq!(body["page"]["total"], 2);
        let page_rows = body["items"].as_array().expect("items");
        assert_eq!(page_rows.len(), 1);
        let row = page_rows[0].clone();
        assert!(row["paid_cent"].is_null());
        assert!(row["closing_unpaid_cent"].is_null());
        assert!(row["payments"].is_null());
        assert_eq!(row["accrual_cent"], 3000);
        assert_eq!(row["items"].as_array().map(Vec::len), Some(1));
        assert_ne!(row["settlement_no"], dfs_jan_no.as_str());
        dfs_rows.push(row);
    }
    assert_eq!(dfs_rows[0]["settlement_no"], dfs_feb_no.as_str());
    assert_eq!(dfs_rows[1]["settlement_no"], dfs_dec_no.as_str());
    let (status, dfs_csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-fee/settlements/export?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &allowed_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限配送费导出失败：{dfs_csv}");
    let fee_csv_rows: Vec<Vec<&str>> = dfs_csv
        .lines()
        .skip(1)
        .map(|line| line.split(',').collect())
        .collect();
    assert_eq!(fee_csv_rows.len(), dfs_rows.len());
    for (idx, (csv_row, row)) in fee_csv_rows.iter().zip(dfs_rows.iter()).enumerate() {
        assert_eq!(
            csv_row[0],
            row["settlement_no"].as_str().unwrap(),
            "fee row {idx}"
        );
        assert_eq!(csv_row[1], row["courier_id"].to_string(), "fee row {idx}");
        assert_eq!(csv_row[5], row["accrual_cent"].to_string(), "fee row {idx}");
        assert_eq!(csv_row[8], "", "受限导出 paid 留空 fee row {idx}");
        assert_eq!(csv_row[9], "", "受限导出 closing 留空 fee row {idx}");
    }

    // 全范围配送费列表 + 导出对照。
    let (status, full_dfs_list) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/delivery-fee/settlements?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "全范围配送费列表失败：{full_dfs_list}"
    );
    assert_eq!(full_dfs_list["page"]["total"], 3);
    assert_eq!(full_dfs_list["items"][0]["payments"], json!([]));
    assert!(full_dfs_list["items"][0]["paid_cent"].is_i64());
    assert!(full_dfs_list["items"][0]["closing_unpaid_cent"].is_i64());
    let (status, full_dfs_csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-fee/settlements/export?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        full_dfs_csv.lines().count(),
        4,
        "全范围配送费导出 3 行：{full_dfs_csv}"
    );
    assert!(!full_dfs_csv.contains(&cs_jan_no));
    assert!(full_dfs_csv.contains(&dfs_jan_no));
}

/// B2：非零冲减与部分付款/已结清的裁剪视图不再返回 paid/closing/payments，彻底断开反推通道。
#[tokio::test]
async fn settlement_restricted_view_hides_paid_with_reversal_and_partial_payment() {
    let tag = format!("m406p2{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    let other_wh = seed_extra_warehouse(&fx, "other").await;
    let order_a = seed_signed_order_in(
        &fx,
        "revA",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let _order_b = seed_signed_order_in(
        &fx,
        "revB",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;
    let (status, created) = create_settlement(
        &fx,
        "commission",
        "scope-p2-cs",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成混合提成单失败：{created}");
    let cs_no = created["settlement_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_settlement(&fx, "commission", &cs_no, "scope-p2-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, paid) =
        pay_settlement(&fx, "commission", &cs_no, "scope-p2-pay1", Some(1000)).await;
    assert_eq!(status, StatusCode::OK, "部分付款失败：{paid}");

    let permissions = vec![
        "commission.settle".to_owned(),
        "delivery_fee.settle".to_owned(),
        "export.execute".to_owned(),
    ];
    let allowed_token = add_scoped_staff(
        &fx,
        "revallow",
        false,
        &[fx.warehouse_id],
        "all",
        None,
        permissions,
        None,
    )
    .await;

    // 部分付款：全范围视图保留 paid=1000 / closing=3000 / payments 1 条；受限视图三者全为 null。
    let (status, full) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full["status"], "confirmed");
    assert_eq!(full["paid_cent"], 1000);
    assert_eq!(full["closing_unpaid_cent"], 3000);
    assert_eq!(full["payments"].as_array().map(Vec::len), Some(1));
    assert_eq!(full["payments"][0]["amount_cent"], 1000);

    let (status, clipped) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限视图失败：{clipped}");
    assert_eq!(clipped["status"], "confirmed", "status 必须保留");
    assert_eq!(clipped["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(clipped["accrual_cent"], 2000);
    assert_eq!(clipped["reversal_cent"], 0);
    assert_eq!(clipped["adjustment_cent"], 0);
    assert!(clipped["paid_cent"].is_null());
    assert!(clipped["closing_unpaid_cent"].is_null());
    assert!(clipped["payments"].is_null());

    // 结清：全范围 paid=4000 / closing=0 / payments 2 条；受限视图仍全为 null、status=paid。
    let (status, paid_all) = pay_settlement(&fx, "commission", &cs_no, "scope-p2-pay2", None).await;
    assert_eq!(status, StatusCode::OK, "结清失败：{paid_all}");
    let (status, full) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full["status"], "paid");
    assert_eq!(full["paid_cent"], 4000);
    assert_eq!(full["closing_unpaid_cent"], 0);
    assert_eq!(full["payments"].as_array().map(Vec::len), Some(2));

    let (status, clipped) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(clipped["status"], "paid");
    assert_eq!(clipped["accrual_cent"], 2000);
    assert!(clipped["paid_cent"].is_null());
    assert!(clipped["closing_unpaid_cent"].is_null());
    assert!(clipped["payments"].is_null());

    // 非零冲减：下一期捕获 refund_reversal（-400）；受限视图保留裁剪后冲减、paid/closing/payments 为 null。
    let after_sale_no = seed_return_after_sale(&fx, &order_a, "rev", 2, 1800).await;
    refund_success(&fx, &after_sale_no, "rev").await;
    assert_eq!(commission_reversal_of(&fx, &after_sale_no).await, 400);
    let (status, rev_cs) = create_settlement(
        &fx,
        "commission",
        "scope-p2-rev",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成冲减结算失败：{rev_cs}");
    let rev_no = rev_cs["settlement_no"].as_str().expect("单号").to_owned();
    assert_eq!(rev_cs["accrual_cent"], 0);
    assert_eq!(rev_cs["reversal_cent"], 400);
    assert_eq!(rev_cs["items"][0]["kind"], "refund_reversal");
    assert_eq!(rev_cs["items"][0]["amount_cent"], -400);

    let (status, full) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{rev_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full["accrual_cent"], 0);
    assert_eq!(full["reversal_cent"], 400);
    assert_eq!(full["closing_unpaid_cent"], -400);
    assert_eq!(full["paid_cent"], 0);
    assert_eq!(full["payments"], json!([]));

    let (status, clipped) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{rev_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限冲减视图失败：{clipped}");
    assert_eq!(clipped["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(clipped["items"][0]["amount_cent"], -400);
    assert_eq!(clipped["accrual_cent"], 0);
    assert_eq!(clipped["reversal_cent"], 400);
    assert_eq!(clipped["adjustment_cent"], 0);
    assert!(clipped["paid_cent"].is_null());
    assert!(clipped["closing_unpaid_cent"].is_null());
    assert!(clipped["payments"].is_null());
}

/// B1：create/confirm/pay/void 写前仓库交集 fail-closed；create 待结算按允许仓库过滤；
/// 越权写不改变状态/已付/付款记录/资金台账/订单行占用。
#[tokio::test]
async fn settlement_write_scope_fail_closed_and_create_filters_pending() {
    let tag = format!("m406w{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    let other_wh = seed_extra_warehouse(&fx, "w").await;
    let _order_a_dec = seed_signed_order_in(
        &fx,
        "wDecA",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let _order_b_dec = seed_signed_order_in(
        &fx,
        "wDecB",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;
    let order_b_jan = seed_signed_order_in(
        &fx,
        "wJanB",
        Some("2027-01-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;
    let order_b_mar = seed_signed_order_in(
        &fx,
        "wMarB",
        Some("2027-03-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;
    let order_a_apr = seed_signed_order_in(
        &fx,
        "wAprA",
        Some("2027-04-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let order_b_apr = seed_signed_order_in(
        &fx,
        "wAprB",
        Some("2027-04-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;

    let (status, mixed_cs) = create_settlement(
        &fx,
        "commission",
        "scope-w-cs-dec",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成混合提成单失败：{mixed_cs}"
    );
    let mixed_cs_no = mixed_cs["settlement_no"].as_str().expect("单号").to_owned();
    let (status, other_cs) = create_settlement(
        &fx,
        "commission",
        "scope-w-cs-jan",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成他仓提成单失败：{other_cs}"
    );
    let other_cs_no = other_cs["settlement_no"].as_str().expect("单号").to_owned();
    let (status, mixed_dfs) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-w-dfs-dec",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成混合配送费单失败：{mixed_dfs}"
    );
    let mixed_dfs_no = mixed_dfs["settlement_no"]
        .as_str()
        .expect("单号")
        .to_owned();
    let (status, other_dfs) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-w-dfs-jan",
        fx.courier_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成他仓配送费单失败：{other_dfs}"
    );
    let other_dfs_no = other_dfs["settlement_no"]
        .as_str()
        .expect("单号")
        .to_owned();

    let permissions = vec![
        "commission.settle".to_owned(),
        "delivery_fee.settle".to_owned(),
        "export.execute".to_owned(),
    ];
    let allowed_token = add_scoped_staff(
        &fx,
        "writeallow",
        false,
        &[fx.warehouse_id],
        "all",
        None,
        permissions.clone(),
        None,
    )
    .await;
    let empty_token = add_scoped_staff(
        &fx,
        "writeempty",
        false,
        &[],
        "all",
        None,
        permissions,
        None,
    )
    .await;

    // 他仓提成单：confirm/void 404，不改状态/不写付款/台账/明细占用。
    let before_items = count_commission_items_for_order(&fx, order_b_jan.order_item_id).await;
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{other_cs_no}/confirm"),
        &allowed_token,
        Some(&format!("scope-w-confirm-other-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "他仓 confirm 必须 404：{body}"
    );
    assert_eq!(commission_db_facts(&fx, &other_cs_no).await.0, "draft");
    assert_eq!(count_payments(&fx, &other_cs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &other_cs_no).await, 0);
    assert_eq!(
        count_commission_items_for_order(&fx, order_b_jan.order_item_id).await,
        before_items
    );
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{other_cs_no}/void"),
        &allowed_token,
        Some(&format!("scope-w-void-other-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "他仓 void 必须 404：{body}");
    assert_eq!(commission_db_facts(&fx, &other_cs_no).await.0, "draft");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commission_settlements WHERE settlement_no = $1")
            .bind(&other_cs_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读他仓结算单");
    assert_eq!(remaining, 1, "越权作废不得删除结算单");

    // 全范围确认他仓提成单后，受限 pay 404，不改已付/付款/台账。
    let (status, _) =
        confirm_settlement(&fx, "commission", &other_cs_no, "scope-w-full-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{other_cs_no}/pay"),
        &allowed_token,
        Some(&format!("scope-w-pay-other-{tag}")),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "他仓 pay 必须 404：{body}");
    assert_eq!(
        commission_db_facts(&fx, &other_cs_no).await,
        ("confirmed".to_owned(), 0, 2000),
        "越权付款不得改已付/待付"
    );
    assert_eq!(count_payments(&fx, &other_cs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &other_cs_no).await, 0);

    // 他仓配送费单：confirm/void/pay 404，不改状态/已付/付款/台账。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{other_dfs_no}/confirm"),
        &allowed_token,
        Some(&format!("scope-w-dfs-confirm-other-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "他仓配送费 confirm 404：{body}"
    );
    assert_eq!(delivery_fee_db_facts(&fx, &other_dfs_no).await.0, "draft");
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{other_dfs_no}/void"),
        &allowed_token,
        Some(&format!("scope-w-dfs-void-other-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "他仓配送费 void 404：{body}");
    assert_eq!(delivery_fee_db_facts(&fx, &other_dfs_no).await.0, "draft");
    let (status, _) = confirm_settlement(
        &fx,
        "delivery-fee",
        &other_dfs_no,
        "scope-w-dfs-full-confirm",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{other_dfs_no}/pay"),
        &allowed_token,
        Some(&format!("scope-w-dfs-pay-other-{tag}")),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "他仓配送费 pay 404：{body}");
    assert_eq!(
        delivery_fee_db_facts(&fx, &other_dfs_no).await,
        ("confirmed".to_owned(), 0, 3000)
    );
    assert_eq!(count_payments(&fx, &other_dfs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &other_dfs_no).await, 0);

    // 空仓库范围：confirm/pay/void/create 全部 404 且无任何变化。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{mixed_cs_no}/confirm"),
        &empty_token,
        Some(&format!("scope-w-empty-confirm-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "空范围 confirm 404：{body}");
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{mixed_cs_no}/void"),
        &empty_token,
        Some(&format!("scope-w-empty-void-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "空范围 void 404：{body}");
    assert_eq!(
        commission_db_facts(&fx, &mixed_cs_no).await,
        ("draft".to_owned(), 0, 4000)
    );
    assert_eq!(count_payments(&fx, &mixed_cs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &mixed_cs_no).await, 0);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{other_cs_no}/pay"),
        &empty_token,
        Some(&format!("scope-w-empty-pay-{tag}")),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "空范围 pay 404：{body}");
    assert_eq!(
        commission_db_facts(&fx, &other_cs_no).await,
        ("confirmed".to_owned(), 0, 2000)
    );
    assert_eq!(count_payments(&fx, &other_cs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &other_cs_no).await, 0);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{mixed_dfs_no}/confirm"),
        &empty_token,
        Some(&format!("scope-w-empty-dfs-confirm-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "空范围配送费 confirm 404：{body}"
    );
    assert_eq!(delivery_fee_db_facts(&fx, &mixed_dfs_no).await.0, "draft");

    // 空范围 create 404：不落单、不占订单行。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &empty_token,
        Some(&format!("scope-w-empty-create-{tag}")),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2027-05-01",
            "period_end": "2027-05-31",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "空范围 create 404：{body}");
    let created_empty: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commission_settlements
          WHERE salesperson_id = $1 AND period_start = '2027-05-01' AND period_end = '2027-05-31'",
    )
    .bind(fx.salesperson_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读空范围创建结果");
    assert_eq!(created_empty, 0, "空范围不得落结算单");

    // B-NEW-1（裁决）：受限 create 与写接口同口径——混合期间存在范围外候选时整体 404，
    // 不取号、不落单、不占订单行/任务、不占期间；随后全范围 create 200 含全部候选。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &allowed_token,
        Some(&format!("scope-w-allow-create-cs-{tag}")),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2027-04-01",
            "period_end": "2027-04-30",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合期间受限提成 create 必须 404：{body}"
    );
    let apr_cs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commission_settlements
          WHERE salesperson_id = $1 AND period_start = '2027-04-01' AND period_end = '2027-04-30'",
    )
    .bind(fx.salesperson_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读四月提成结算单");
    assert_eq!(apr_cs, 0, "混合期间受限 create 不得落结算单");
    assert_eq!(
        count_commission_items_for_order(&fx, order_a_apr.order_item_id).await,
        0,
        "混合期间受限 create 不得占用允许仓订单行"
    );
    assert_eq!(
        count_commission_items_for_order(&fx, order_b_apr.order_item_id).await,
        0,
        "混合期间受限 create 不得占用他仓订单行"
    );
    let (status, full_apr_cs) = create_settlement(
        &fx,
        "commission",
        "scope-w-full-cs-apr",
        fx.salesperson_id,
        "2027-04-01",
        "2027-04-30",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "受限拒绝后全范围提成 create 应成功（期间未被占）：{full_apr_cs}"
    );
    assert_eq!(full_apr_cs["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_apr_cs["accrual_cent"], 4000);
    assert_eq!(full_apr_cs["paid_cent"], 0);
    assert_eq!(full_apr_cs["closing_unpaid_cent"], 4000);
    assert_eq!(full_apr_cs["payments"].as_array().map(Vec::len), Some(0));

    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &allowed_token,
        Some(&format!("scope-w-allow-create-dfs-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2027-04-01",
            "period_end": "2027-04-30",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合期间受限配送费 create 必须 404：{body}"
    );
    let apr_dfs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delivery_fee_settlements
          WHERE courier_id = $1 AND period_start = '2027-04-01' AND period_end = '2027-04-30'",
    )
    .bind(fx.courier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读四月配送费结算单");
    assert_eq!(apr_dfs, 0, "混合期间受限配送费 create 不得落结算单");
    for task_id in [order_a_apr.task_id, order_b_apr.task_id] {
        let items: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM delivery_fee_settlement_items WHERE task_id = $1",
        )
        .bind(task_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读任务结算明细");
        assert_eq!(items, 0, "混合期间受限配送费 create 不得占用任务");
    }
    let (status, full_apr_dfs) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-w-full-dfs-apr",
        fx.courier_id,
        "2027-04-01",
        "2027-04-30",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "受限拒绝后全范围配送费 create 应成功（期间未被占）：{full_apr_dfs}"
    );
    assert_eq!(full_apr_dfs["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_apr_dfs["accrual_cent"], 6000);
    assert_eq!(full_apr_dfs["paid_cent"], 0);
    assert_eq!(full_apr_dfs["closing_unpaid_cent"], 6000);
    assert_eq!(full_apr_dfs["payments"].as_array().map(Vec::len), Some(0));

    // 全部候选都在允许范围内（五月仅允许仓订单）：受限 create 正常落单，写后响应走 scoped。
    let order_a_may = seed_signed_order_in(
        &fx,
        "wMayA",
        Some("2027-05-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let (status, created) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &allowed_token,
        Some(&format!("scope-w-allow-create-cs-may-{tag}")),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2027-05-01",
            "period_end": "2027-05-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "全量在允许范围时受限提成 create 失败：{created}"
    );
    assert_eq!(created["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        created["items"][0]["order_item_id"],
        order_a_may.order_item_id
    );
    assert_eq!(created["accrual_cent"], 2000);
    assert!(created["paid_cent"].is_null());
    assert!(created["closing_unpaid_cent"].is_null());
    assert!(created["payments"].is_null());
    let created_cs_no = created["settlement_no"].as_str().expect("单号").to_owned();
    assert_eq!(
        count_commission_items_for_order(&fx, order_a_may.order_item_id).await,
        1
    );
    let (status, created_dfs) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &allowed_token,
        Some(&format!("scope-w-allow-create-dfs-may-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2027-05-01",
            "period_end": "2027-05-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "全量在允许范围时受限配送费 create 失败：{created_dfs}"
    );
    assert_eq!(created_dfs["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(created_dfs["items"][0]["task_id"], order_a_may.task_id);
    assert_eq!(created_dfs["accrual_cent"], 3000);
    assert!(created_dfs["paid_cent"].is_null());
    assert!(created_dfs["closing_unpaid_cent"].is_null());
    assert!(created_dfs["payments"].is_null());
    let created_dfs_no = created_dfs["settlement_no"]
        .as_str()
        .expect("单号")
        .to_owned();

    // 期间仅含他仓订单（三月）：受限 create 404，不落单、不占订单行。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/commission/settlements",
        &allowed_token,
        Some(&format!("scope-w-allow-create-mar-{tag}")),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2027-03-01",
            "period_end": "2027-03-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "他仓期间 create 必须 404：{body}"
    );
    let mar_settlements: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commission_settlements
          WHERE salesperson_id = $1 AND period_start = '2027-03-01' AND period_end = '2027-03-31'",
    )
    .bind(fx.salesperson_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读三月结算单");
    assert_eq!(mar_settlements, 0);
    assert_eq!(
        count_commission_items_for_order(&fx, order_b_mar.order_item_id).await,
        0,
        "他仓订单行不得被拒绝的 create 占用"
    );
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &allowed_token,
        Some(&format!("scope-w-allow-create-dfs-mar-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2027-03-01",
            "period_end": "2027-03-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "他仓期间配送费 create 404：{body}"
    );

    // R-1（裁决）：跨仓混合已有单一律 404——confirm/pay/void 均不改状态/已付/付款/台账。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{mixed_cs_no}/confirm"),
        &allowed_token,
        Some(&format!("scope-w-allow-confirm-mix-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合单受限 confirm 必须 404：{body}"
    );
    assert_eq!(
        commission_db_facts(&fx, &mixed_cs_no).await,
        ("draft".to_owned(), 0, 4000)
    );
    assert_eq!(count_payments(&fx, &mixed_cs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &mixed_cs_no).await, 0);
    // 全范围确认后，受限 pay 仍 404。
    let (status, _) =
        confirm_settlement(&fx, "commission", &mixed_cs_no, "scope-w-full-confirm-mix").await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{mixed_cs_no}/pay"),
        &allowed_token,
        Some(&format!("scope-w-allow-pay-mix-{tag}")),
        Some(json!({"amount_cent": 1000, "method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合单受限 pay 必须 404：{body}"
    );
    assert_eq!(
        commission_db_facts(&fx, &mixed_cs_no).await,
        ("confirmed".to_owned(), 0, 4000)
    );
    assert_eq!(count_payments(&fx, &mixed_cs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &mixed_cs_no).await, 0);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{mixed_cs_no}/void"),
        &allowed_token,
        Some(&format!("scope-w-allow-void-mix-cs-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合单受限 void 必须 404：{body}"
    );

    // 混合仓配送费单：confirm/void/pay 一律 404，不改状态/已付/付款/台账。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{mixed_dfs_no}/confirm"),
        &allowed_token,
        Some(&format!("scope-w-allow-confirm-mix-dfs-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合配送费单 confirm 必须 404：{body}"
    );
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{mixed_dfs_no}/void"),
        &allowed_token,
        Some(&format!("scope-w-allow-void-mix-dfs-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合配送费单 void 必须 404：{body}"
    );
    assert_eq!(
        delivery_fee_db_facts(&fx, &mixed_dfs_no).await,
        ("draft".to_owned(), 0, 6000)
    );
    let (status, _) = confirm_settlement(
        &fx,
        "delivery-fee",
        &mixed_dfs_no,
        "scope-w-full-confirm-mix-dfs",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{mixed_dfs_no}/pay"),
        &allowed_token,
        Some(&format!("scope-w-allow-pay-mix-dfs-{tag}")),
        Some(json!({"amount_cent": 1000, "method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合配送费单 pay 必须 404：{body}"
    );
    assert_eq!(
        delivery_fee_db_facts(&fx, &mixed_dfs_no).await,
        ("confirmed".to_owned(), 0, 6000)
    );
    assert_eq!(count_payments(&fx, &mixed_dfs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &mixed_dfs_no).await, 0);

    // 全部明细都在允许范围的受限单：confirm/pay/void 允许，写后响应仍走 scoped（paid/closing/payments null）。
    let (status, confirmed) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{created_cs_no}/confirm"),
        &allowed_token,
        Some(&format!("scope-w-allow-confirm-clean-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "全量在范围内 confirm 失败：{confirmed}"
    );
    assert_eq!(confirmed["status"], "confirmed");
    assert_eq!(confirmed["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(confirmed["accrual_cent"], 2000);
    assert!(confirmed["paid_cent"].is_null());
    assert!(confirmed["closing_unpaid_cent"].is_null());
    assert!(confirmed["payments"].is_null());
    let (status, paid) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/commission/settlements/{created_cs_no}/pay"),
        &allowed_token,
        Some(&format!("scope-w-allow-pay-clean-{tag}")),
        Some(json!({"amount_cent": 1000, "method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全量在范围内 pay 失败：{paid}");
    assert!(paid["paid_cent"].is_null());
    assert!(paid["closing_unpaid_cent"].is_null());
    assert!(paid["payments"].is_null());
    assert_eq!(paid["payment"]["amount_cent"], 1000);
    assert_eq!(
        commission_db_facts(&fx, &created_cs_no).await,
        ("confirmed".to_owned(), 1000, 1000)
    );
    let (status, voided) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/delivery-fee/settlements/{created_dfs_no}/void"),
        &allowed_token,
        Some(&format!("scope-w-allow-void-clean-dfs-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全量在范围内 void 失败：{voided}");
    assert_eq!(voided["status"], "voided");
}

/// 等待其他连接在指定 SQL 上进入锁等待（用于确定性构造写前预检与写后回读之间的并发窗口）。
async fn wait_for_lock_wait(pool: &PgPool, needle: &str) {
    let pattern = format!("%{needle}%");
    for _ in 0..100 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
              WHERE datname = current_database()
                AND wait_event_type = 'Lock'
                AND query ILIKE $1",
        )
        .bind(&pattern)
        .fetch_one(pool)
        .await
        .expect("读 pg_stat_activity");
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("等待写路径锁阻塞超时：{needle}");
}

/// B-NEW-1 TOCTOU：写后 scoped 回读的 `items.len() == item_count` 复核不通过时，
/// confirm/pay 整事务回滚（状态/已付/付款/台账不变，外部并发归属变更保留）。
#[tokio::test]
async fn post_write_scope_recheck_rolls_back_on_concurrent_owner_change() {
    let tag = format!("m406tc{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    seed_signed_order_in(
        &fx,
        "tc",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let (status, created) = create_settlement(
        &fx,
        "delivery-fee",
        "toctou-dfs",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "种 TOCTOU 配送费结算单失败：{created}"
    );
    let dfs_no = created["settlement_no"].as_str().expect("单号").to_owned();

    // 仅归属维度受限（全仓库、业务员范围 self，身份即客户当前业务员）。
    let owner_token = add_scoped_staff_full(
        &fx,
        "toctou",
        true,
        &[],
        "self",
        "all",
        None,
        vec!["delivery_fee.settle".to_owned()],
        Some(fx.salesperson_id),
    )
    .await;
    let other_salesperson = seed_extra_identity(&fx, "toctou", "staff").await;
    let owner_user_id: i64 = sqlx::query_scalar("SELECT user_id FROM identities WHERE id = $1")
        .bind(fx.salesperson_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读业务员用户");
    let owner_of_customer = || async {
        let owner: Option<i64> =
            sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
                .bind(fx.customer_id)
                .fetch_one(&fx.pool)
                .await
                .expect("读客户归属");
        owner
    };
    let reassign_customer = |owner: i64| {
        let pool = fx.pool.clone();
        let customer_id = fx.customer_id;
        async move {
            sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
                .bind(owner)
                .bind(customer_id)
                .execute(&pool)
                .await
                .expect("改客户归属");
        }
    };

    // confirm：锁确认人 users 行，使 confirm 在预检后、写 confirmed_by 的 FK 检查处阻塞；
    // 阻塞期间并发改客户归属并提交，解除锁后写后 scoped 回读数量不等 → 404 回滚。
    let mut lock_tx = fx.pool.begin().await.expect("开启 confirm 阻塞事务");
    sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
        .bind(owner_user_id)
        .fetch_one(&mut *lock_tx)
        .await
        .expect("锁确认人");
    let router = fx.router.clone();
    let token = owner_token.clone();
    let confirm_path = format!("/api/v1/admin/delivery-fee/settlements/{dfs_no}/confirm");
    let confirm_key = format!("toctou-confirm-{tag}");
    let confirm_task = tokio::spawn(async move {
        call(
            &router,
            Method::POST,
            &confirm_path,
            &token,
            Some(&confirm_key),
            None,
        )
        .await
    });
    wait_for_lock_wait(&fx.pool, "UPDATE delivery_fee_settlements").await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(other_salesperson)
        .bind(fx.customer_id)
        .execute(&mut *lock_tx)
        .await
        .expect("并发改客户归属");
    lock_tx.commit().await.expect("提交并发客户归属变更");
    let (status, body) = confirm_task.await.expect("confirm 任务");
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "写后复核不等 confirm 必须 404：{body}"
    );
    assert_eq!(
        delivery_fee_db_facts(&fx, &dfs_no).await,
        ("draft".to_owned(), 0, 3000),
        "写后复核失败不得提交确认状态"
    );
    assert_eq!(count_payments(&fx, &dfs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &dfs_no).await, 0);
    assert_eq!(
        owner_of_customer().await,
        Some(other_salesperson),
        "外部并发归属变更应保留"
    );

    // 恢复归属并由全范围确认，进入 pay 的 TOCTOU 注入。
    reassign_customer(fx.salesperson_id).await;
    let (status, _) = confirm_settlement(&fx, "delivery-fee", &dfs_no, "toctou-full-confirm").await;
    assert_eq!(status, StatusCode::OK);

    // pay：锁今日 JF 取号行，使 pay 在预检后、取号处阻塞；阻塞期间并发改归属并提交，
    // 解除锁后写后 scoped 回读数量不等 → 404 回滚付款/台账/状态。
    sqlx::query(
        "INSERT INTO document_sequence (prefix, business_date, last_serial)
         VALUES ('JF', (now() AT TIME ZONE 'Asia/Shanghai')::date, 0)
         ON CONFLICT DO NOTHING",
    )
    .execute(&fx.pool)
    .await
    .expect("确保 JF 取号行");
    let mut lock_tx = fx.pool.begin().await.expect("开启 pay 阻塞事务");
    sqlx::query(
        "SELECT last_serial FROM document_sequence
          WHERE prefix = 'JF'
            AND business_date = (now() AT TIME ZONE 'Asia/Shanghai')::date
          FOR UPDATE",
    )
    .fetch_one(&mut *lock_tx)
    .await
    .expect("锁 JF 取号行");
    let router = fx.router.clone();
    let token = owner_token.clone();
    let pay_path = format!("/api/v1/admin/delivery-fee/settlements/{dfs_no}/pay");
    let pay_key = format!("toctou-pay-{tag}");
    let pay_task = tokio::spawn(async move {
        call(
            &router,
            Method::POST,
            &pay_path,
            &token,
            Some(&pay_key),
            Some(json!({"amount_cent": 1000, "method": "bank", "account": "6222***0001"})),
        )
        .await
    });
    wait_for_lock_wait(&fx.pool, "next_document_no").await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(other_salesperson)
        .bind(fx.customer_id)
        .execute(&mut *lock_tx)
        .await
        .expect("并发改客户归属");
    lock_tx.commit().await.expect("提交并发客户归属变更");
    let (status, body) = pay_task.await.expect("pay 任务");
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "写后复核不等 pay 必须 404：{body}"
    );
    assert_eq!(
        delivery_fee_db_facts(&fx, &dfs_no).await,
        ("confirmed".to_owned(), 0, 3000),
        "写后复核失败不得提交付款/状态"
    );
    assert_eq!(count_payments(&fx, &dfs_no).await, 0);
    assert_eq!(count_settlement_ledger(&fx, &dfs_no).await, 0);
    assert_eq!(
        owner_of_customer().await,
        Some(other_salesperson),
        "外部并发归属变更应保留"
    );
}

/// B3：配送费归属维度（客户当前归属 `customers.salesperson_id`）统一谓词：
/// 明细过滤、列表 EXISTS、详情判定与合计重算三处同源；归属维度无交集详情 404。
#[tokio::test]
async fn delivery_fee_owner_dimension_unified_predicate_and_detail_404() {
    let tag = format!("m406b3{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    let sales2 = seed_extra_identity(&fx, "sales2", "staff").await;
    let customer2 = seed_extra_customer(&fx, "c2", sales2).await;
    let sales_cross = seed_extra_identity(&fx, "salescross", "staff").await;
    let customer_cross = seed_extra_customer(&fx, "ccross", sales_cross).await;
    let wh_b = seed_extra_warehouse(&fx, "b").await;

    // 十二月：同仓混合归属（客户 1 归属 sales1，客户 2 归属 sales2）。
    let order1 = seed_signed_order_in(
        &fx,
        "ownDec1",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let _order2 = seed_signed_order_in(
        &fx,
        "ownDec2",
        Some("2026-12-15 10:00:00+08"),
        customer2,
        sales2,
        fx.warehouse_id,
    )
    .await;
    // 一月：仅 sales2 归属。
    let _order3 = seed_signed_order_in(
        &fx,
        "ownJan2",
        Some("2027-01-15 10:00:00+08"),
        customer2,
        sales2,
        fx.warehouse_id,
    )
    .await;
    // 二月：跨维度错配（A 仓+sales2；B 仓+sales_cross），无单行同时命中 A 仓+sales_cross。
    let _order_x = seed_signed_order_in(
        &fx,
        "ownFebX",
        Some("2027-02-15 10:00:00+08"),
        customer2,
        sales2,
        fx.warehouse_id,
    )
    .await;
    let _order_y = seed_signed_order_in(
        &fx,
        "ownFebY",
        Some("2027-02-15 10:00:00+08"),
        customer_cross,
        sales_cross,
        wh_b,
    )
    .await;

    let (status, dec) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-b3-dec",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成十二月配送费单失败：{dec}");
    let dec_no = dec["settlement_no"].as_str().expect("单号").to_owned();
    let (status, jan) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-b3-jan",
        fx.courier_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成一月配送费单失败：{jan}");
    let jan_no = jan["settlement_no"].as_str().expect("单号").to_owned();
    let (status, feb) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-b3-feb",
        fx.courier_id,
        "2027-02-01",
        "2027-02-28",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成二月配送费单失败：{feb}");
    let feb_no = feb["settlement_no"].as_str().expect("单号").to_owned();

    let permissions = vec![
        "delivery_fee.settle".to_owned(),
        "export.execute".to_owned(),
    ];
    let owner_token = add_scoped_staff_full(
        &fx,
        "owner",
        true,
        &[],
        "self",
        "all",
        None,
        permissions.clone(),
        Some(fx.salesperson_id),
    )
    .await;
    let cross_token = add_scoped_staff_full(
        &fx,
        "crossdim",
        false,
        &[fx.warehouse_id],
        "self",
        "all",
        None,
        permissions,
        Some(sales_cross),
    )
    .await;

    // 全范围对照：十二月含两行 6000，一月含 sales2 一行 3000。
    let (status, full_dec) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{dec_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full_dec["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_dec["accrual_cent"], 6000);
    assert_eq!(full_dec["paid_cent"], 0);
    assert_eq!(full_dec["closing_unpaid_cent"], 6000);
    assert_eq!(full_dec["payments"], json!([]));
    let (status, full_jan) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{jan_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full_jan["accrual_cent"], 3000);
    assert_eq!(full_jan["closing_unpaid_cent"], 3000);

    // 归属受限详情：只保留 sales1 归属行；一月仅 sales2 归属 → 404。
    let (status, detail) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{dec_no}"),
        &owner_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属受限详情失败：{detail}");
    assert_eq!(detail["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(detail["items"][0]["task_id"], order1.task_id);
    assert_eq!(detail["accrual_cent"], 3000);
    assert_eq!(detail["reversal_cent"], 0);
    assert_eq!(detail["adjustment_cent"], 0);
    assert!(detail["paid_cent"].is_null());
    assert!(detail["closing_unpaid_cent"].is_null());
    assert!(detail["payments"].is_null());
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{jan_no}"),
        &owner_token,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "归属无交集详情必须 404：{body}"
    );

    // N-2：可结算配送费明细同样按客户当前归属裁剪（与详情/列表/合计同谓词）。
    let items_uri = format!(
        "/api/v1/admin/delivery-fee/items?subject_id={}&period_start=2026-12-01&period_end=2026-12-31",
        fx.courier_id
    );
    let (status, owner_items) = call(
        &fx.router,
        Method::GET,
        &items_uri,
        &owner_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属受限明细失败：{owner_items}");
    assert_eq!(owner_items["page"]["total"], 1);
    assert_eq!(owner_items["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(owner_items["items"][0]["task_id"], order1.task_id);
    let (status, full_items) = call(
        &fx.router,
        Method::GET,
        &items_uri,
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full_items["page"]["total"], 2);

    // 归属受限列表：只返回十二月（一月排除），items/合计与详情一致。
    let (status, list) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/delivery-fee/settlements?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &owner_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属受限列表失败：{list}");
    assert_eq!(list["page"]["total"], 1);
    let rows = list["items"].as_array().expect("items");
    assert_eq!(rows[0]["settlement_no"], dec_no.as_str());
    assert_eq!(rows[0]["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(rows[0]["accrual_cent"], 3000);
    assert!(rows[0]["paid_cent"].is_null());
    assert!(rows[0]["closing_unpaid_cent"].is_null());
    assert!(rows[0]["payments"].is_null());

    // 归属受限导出：与列表/详情一致（一月不出现）。
    let (status, csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-fee/settlements/export?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &owner_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属受限导出失败：{csv}");
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 2, "仅十二月一行：{csv}");
    assert!(lines[1].starts_with(&format!("{dec_no},")));
    let cols: Vec<&str> = lines[1].split(',').collect();
    assert_eq!(cols[5..10].join(","), "3000,0,0,,");
    assert!(!csv.contains(&jan_no));

    // 跨维度错配（A 仓+sales_cross）：二月无单行同时命中 → 详情 404、列表/导出均排除；
    // 列表 EXISTS 与明细过滤同谓词（若拆成两个独立 EXISTS 会误选中二月单）。
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{feb_no}"),
        &cross_token,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "跨维度错配详情必须 404：{body}"
    );
    let (status, cross_list) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/delivery-fee/settlements?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &cross_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跨维度列表失败：{cross_list}");
    assert_eq!(
        cross_list["page"]["total"], 0,
        "跨维度错配单不得入选：{cross_list}"
    );
    let (status, cross_items) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/delivery-fee/items?subject_id={}&period_start=2027-02-01&period_end=2027-02-28",
            fx.courier_id
        ),
        &cross_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跨维度明细失败：{cross_items}");
    assert_eq!(
        cross_items["page"]["total"], 0,
        "跨维度错配任务不得出现在明细：{cross_items}"
    );
    let (status, cross_csv) = get_text(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-fee/settlements/export?subject_id={}&page_size=10",
            fx.courier_id
        ),
        &cross_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        cross_csv.lines().count(),
        1,
        "跨维度导出只能有表头：{cross_csv}"
    );
    assert!(
        !cross_csv.contains(&feb_no),
        "二月错配单不得导出：{cross_csv}"
    );

    // B-NEW-1：归属受限 create 与写接口同口径——三月混合归属期间存在范围外候选，整体 404，
    // 不落单、不占任务、不占期间；随后全范围 create 200 含全部候选。
    let order_mar1 = seed_signed_order_in(
        &fx,
        "ownMar1",
        Some("2027-03-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let order_mar2 = seed_signed_order_in(
        &fx,
        "ownMar2",
        Some("2027-03-15 10:00:00+08"),
        customer2,
        sales2,
        fx.warehouse_id,
    )
    .await;
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &owner_token,
        Some(&format!("scope-b3-create-mar-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2027-03-01",
            "period_end": "2027-03-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "混合归属期间受限 create 必须 404：{body}"
    );
    let mar_settlements: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delivery_fee_settlements
          WHERE courier_id = $1 AND period_start = '2027-03-01' AND period_end = '2027-03-31'",
    )
    .bind(fx.courier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读三月配送费结算单");
    assert_eq!(mar_settlements, 0, "混合归属受限 create 不得落结算单");
    for task_id in [order_mar1.task_id, order_mar2.task_id] {
        let items: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM delivery_fee_settlement_items WHERE task_id = $1",
        )
        .bind(task_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读归属任务结算明细");
        assert_eq!(items, 0, "混合归属受限 create 不得占用任务");
    }
    let (status, full_mar) = create_settlement(
        &fx,
        "delivery-fee",
        "scope-b3-full-mar",
        fx.courier_id,
        "2027-03-01",
        "2027-03-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "受限拒绝后全范围配送费 create 应成功（期间未被占）：{full_mar}"
    );
    assert_eq!(full_mar["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_mar["accrual_cent"], 6000);
    assert_eq!(full_mar["paid_cent"], 0);
    assert_eq!(full_mar["closing_unpaid_cent"], 6000);
    assert_eq!(full_mar["payments"].as_array().map(Vec::len), Some(0));

    // 全部候选都在本人归属（四月仅 sales1 任务）：归属受限 create 正常落单，写后响应 scoped。
    let order_apr = seed_signed_order_in(
        &fx,
        "ownApr1",
        Some("2027-04-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let (status, created) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/delivery-fee/settlements",
        &owner_token,
        Some(&format!("scope-b3-create-apr-{tag}")),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2027-04-01",
            "period_end": "2027-04-30",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "全量在本人归属时受限 create 失败：{created}"
    );
    assert_eq!(created["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(created["items"][0]["task_id"], order_apr.task_id);
    assert_eq!(created["accrual_cent"], 3000);
    assert!(created["paid_cent"].is_null());
    assert!(created["closing_unpaid_cent"].is_null());
    assert!(created["payments"].is_null());
}

/// N-3：冲减符号与 manual_adjustment 归集；paid_cent>0 时负 closing 的全量/裁剪视图对照。
#[tokio::test]
async fn settlement_recompute_signs_manual_adjustment_and_paid_negative_closing() {
    let tag = format!("m406n3{}", run_suffix());
    let Some(fx) = fixture_required(&tag).await else {
        return;
    };
    let other_wh = seed_extra_warehouse(&fx, "n3").await;
    let order_a = seed_signed_order_in(
        &fx,
        "n3A",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        fx.warehouse_id,
    )
    .await;
    let order_b = seed_signed_order_in(
        &fx,
        "n3B",
        Some("2026-12-15 10:00:00+08"),
        fx.customer_id,
        fx.salesperson_id,
        other_wh,
    )
    .await;

    // 提成：先结清（paid_cent=4000），再直接补 refund_reversal(-400) 与 manual_adjustment(-150)，
    // 形成 paid_cent>0 且 closing=-550 的结算单。
    let (status, cs) = create_settlement(
        &fx,
        "commission",
        "n3-cs",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成提成单失败：{cs}");
    let cs_no = cs["settlement_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_settlement(&fx, "commission", &cs_no, "n3-cs-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = pay_settlement(&fx, "commission", &cs_no, "n3-cs-pay", None).await;
    assert_eq!(status, StatusCode::OK);
    sqlx::query(
        "INSERT INTO commission_settlement_items
           (settlement_id, order_item_id, kind, amount_cent, source_type, note)
         SELECT id, $2, 'refund_reversal', -400, 'after_sale', 'n3 冲减'
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(&cs_no)
    .bind(order_a.order_item_id)
    .execute(&fx.pool)
    .await
    .expect("种 refund_reversal");
    sqlx::query(
        "INSERT INTO commission_settlement_items
           (settlement_id, order_item_id, kind, amount_cent, source_type, note)
         SELECT id, $2, 'manual_adjustment', -150, 'manual', 'n3 调整'
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(&cs_no)
    .bind(order_a.order_item_id)
    .execute(&fx.pool)
    .await
    .expect("种 manual_adjustment");
    sqlx::query(
        "UPDATE commission_settlements
            SET reversal_cent = 400, adjustment_cent = -150, closing_unpaid_cent = -550
          WHERE settlement_no = $1",
    )
    .bind(&cs_no)
    .execute(&fx.pool)
    .await
    .expect("更新提成单合计");

    let (status, full) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全量提成详情失败：{full}");
    assert_eq!(full["status"], "paid");
    assert_eq!(full["accrual_cent"], 4000);
    assert_eq!(full["reversal_cent"], 400);
    assert_eq!(full["adjustment_cent"], -150);
    assert_eq!(full["paid_cent"], 4000);
    assert_eq!(
        full["closing_unpaid_cent"], -550,
        "paid>0 且负 closing：{full}"
    );
    assert_eq!(full["payments"].as_array().map(Vec::len), Some(1));

    let permissions = vec![
        "commission.settle".to_owned(),
        "delivery_fee.settle".to_owned(),
        "export.execute".to_owned(),
    ];
    let allowed_token = add_scoped_staff(
        &fx,
        "n3allow",
        false,
        &[fx.warehouse_id],
        "all",
        None,
        permissions,
        None,
    )
    .await;
    let (status, clipped) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/commission/settlements/{cs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "裁剪提成详情失败：{clipped}");
    assert_eq!(clipped["status"], "paid");
    assert_eq!(clipped["items"].as_array().map(Vec::len), Some(3));
    assert_eq!(clipped["accrual_cent"], 2000);
    assert_eq!(
        clipped["reversal_cent"], 400,
        "refund_reversal 符号归集：{clipped}"
    );
    assert_eq!(
        clipped["adjustment_cent"], -150,
        "manual_adjustment 负向归集：{clipped}"
    );
    assert!(clipped["paid_cent"].is_null());
    assert!(clipped["closing_unpaid_cent"].is_null());
    assert!(clipped["payments"].is_null());

    // 配送费：shortage_reversal(-500) 归入 reversal，manual_adjustment(-100/+200) 归入 adjustment。
    let (status, dfs) = create_settlement(
        &fx,
        "delivery-fee",
        "n3-dfs",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成配送费单失败：{dfs}");
    let dfs_no = dfs["settlement_no"].as_str().expect("单号").to_owned();
    sqlx::query(
        "INSERT INTO delivery_fee_settlement_items
           (settlement_id, task_id, kind, amount_cent, qty_received_base, note)
         SELECT id, $2, 'shortage_reversal', -500, 0, 'n3 少货冲减'
           FROM delivery_fee_settlements WHERE settlement_no = $1",
    )
    .bind(&dfs_no)
    .bind(order_a.task_id)
    .execute(&fx.pool)
    .await
    .expect("种 shortage_reversal");
    sqlx::query(
        "INSERT INTO delivery_fee_settlement_items
           (settlement_id, task_id, kind, amount_cent, qty_received_base, note)
         SELECT id, $2, 'manual_adjustment', -100, 0, 'n3 调整A'
           FROM delivery_fee_settlements WHERE settlement_no = $1",
    )
    .bind(&dfs_no)
    .bind(order_a.task_id)
    .execute(&fx.pool)
    .await
    .expect("种 manual_adjustment A");
    sqlx::query(
        "INSERT INTO delivery_fee_settlement_items
           (settlement_id, task_id, kind, amount_cent, qty_received_base, note)
         SELECT id, $2, 'manual_adjustment', 200, 0, 'n3 调整B'
           FROM delivery_fee_settlements WHERE settlement_no = $1",
    )
    .bind(&dfs_no)
    .bind(order_b.task_id)
    .execute(&fx.pool)
    .await
    .expect("种 manual_adjustment B");
    sqlx::query(
        "UPDATE delivery_fee_settlements
            SET reversal_cent = 500, adjustment_cent = 100, closing_unpaid_cent = 5600
          WHERE settlement_no = $1",
    )
    .bind(&dfs_no)
    .execute(&fx.pool)
    .await
    .expect("更新配送费单合计");

    let (status, full) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{dfs_no}"),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全量配送费详情失败：{full}");
    assert_eq!(full["items"].as_array().map(Vec::len), Some(5));
    assert_eq!(full["accrual_cent"], 6000);
    assert_eq!(full["reversal_cent"], 500);
    assert_eq!(full["adjustment_cent"], 100);
    assert_eq!(full["closing_unpaid_cent"], 5600);

    let (status, clipped) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/delivery-fee/settlements/{dfs_no}"),
        &allowed_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "裁剪配送费详情失败：{clipped}");
    assert_eq!(clipped["items"].as_array().map(Vec::len), Some(3));
    assert_eq!(clipped["accrual_cent"], 3000);
    assert_eq!(
        clipped["reversal_cent"], 500,
        "shortage_reversal 符号归集：{clipped}"
    );
    assert_eq!(
        clipped["adjustment_cent"], -100,
        "manual_adjustment 按裁剪后明细归集：{clipped}"
    );
    assert!(clipped["paid_cent"].is_null());
    assert!(clipped["closing_unpaid_cent"].is_null());
    assert!(clipped["payments"].is_null());
}

/// 草稿作废与重新生成；confirmed / paid 不可作废。
#[tokio::test]
async fn draft_void_releases_period_and_confirmed_or_paid_cannot_void() {
    let tag = format!("m406f{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    seed_signed_order_at(&fx, "f", Some("2026-12-15 10:00:00+08")).await;

    let (status, first) = create_settlement(
        &fx,
        "commission",
        "cs-void-1",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成草稿失败：{first}");
    let first_no = first["settlement_no"].as_str().expect("单号").to_owned();

    let (status, voided) = void_settlement(&fx, "commission", &first_no, "cs-void-1-void").await;
    assert_eq!(status, StatusCode::OK, "作废草稿失败：{voided}");
    assert_eq!(voided["status"], "voided");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commission_settlements WHERE settlement_no = $1")
            .bind(&first_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读草稿");
    assert_eq!(remaining, 0, "作废后草稿不得残留");

    // 作废后该期间可重新生成。
    let (status, second) = create_settlement(
        &fx,
        "commission",
        "cs-void-2",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "作废后应可重新生成：{second}");
    let second_no = second["settlement_no"].as_str().expect("单号").to_owned();
    assert_ne!(first_no, second_no);

    // confirmed 不可作废。
    let (status, _) = confirm_settlement(&fx, "commission", &second_no, "cs-void-2-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, conflict) = void_settlement(&fx, "commission", &second_no, "cs-void-2-void").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "confirmed 不得作废：{conflict}"
    );
    assert_eq!(conflict["current_status"], "confirmed");

    // paid 不可作废。
    let (status, _) = pay_settlement(&fx, "commission", &second_no, "cs-void-2-pay", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, conflict) = void_settlement(&fx, "commission", &second_no, "cs-void-3-void").await;
    assert_eq!(status, StatusCode::CONFLICT, "paid 不得作废：{conflict}");
    assert_eq!(conflict["current_status"], "paid");

    // 配送费草稿同样可作废并重新生成。
    let (status, fee) = create_settlement(
        &fx,
        "delivery-fee",
        "dfs-void-1",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成配送费草稿失败：{fee}");
    let fee_no = fee["settlement_no"].as_str().expect("单号").to_owned();
    let (status, voided) = void_settlement(&fx, "delivery-fee", &fee_no, "dfs-void-1-void").await;
    assert_eq!(status, StatusCode::OK, "作废配送费草稿失败：{voided}");
    let (status, again) = create_settlement(
        &fx,
        "delivery-fee",
        "dfs-void-2",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "配送费应可重新生成：{again}");
}

/// 保留的同步导出：显式分页（不再静默截断）、超限 422、状态枚举校验与导出审计。
#[tokio::test]
async fn export_paginates_explicitly_writes_audit_and_rejects_invalid_params() {
    let tag = format!("m406g{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    seed_signed_order_at(&fx, "g1", Some("2026-11-15 10:00:00+08")).await;
    seed_signed_order_at(&fx, "g2", Some("2026-12-15 10:00:00+08")).await;
    let (status, _) = create_settlement(
        &fx,
        "commission",
        "cs-exp-1",
        fx.salesperson_id,
        "2026-11-01",
        "2026-11-30",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = create_settlement(
        &fx,
        "commission",
        "cs-exp-2",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let uri = format!(
        "/api/v1/admin/commission/settlements/export?subject_id={}",
        fx.salesperson_id
    );
    // page_size=1：表头 + 1 行（不再固定 1000 行静默截断）。
    let (status, csv) = get_text(
        &fx.router,
        &format!("{uri}&page_size=1"),
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(csv.lines().count(), 2, "应只导出请求的一页：{csv}");
    // 超上限 422。
    let (status, _) = get_text(
        &fx.router,
        &format!("{uri}&page_size=2000"),
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "超限必须 422");
    // 非法状态 422。
    let (status, _) = get_text(
        &fx.router,
        &format!("{uri}&status=bogus"),
        &fx.settle_finance,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "非法状态必须 422");

    // 导出审计。
    let exported: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'settlement.exported'
            AND actor_user_id = $1
            AND after_data->>'page_size' = '1'",
    )
    .bind(fx.settle_finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读导出审计");
    assert!(exported >= 1, "导出必须写审计");
}

// ---------------------------------------------------------------------------
// 复评修复用例（B3 冲减重复捕获 / P2 比例零净额与累计封顶 / P2 refund_only 口径）
// ---------------------------------------------------------------------------

/// 种一行订单（不建配送任务与支付），专供直接调用门面验证冲减公式。
async fn seed_minimal_order_line(
    fx: &Fixture,
    suffix: &str,
    commission_kind: &str,
    commission_amount_cent: Option<i64>,
    commission_cent: i64,
    net_amount_cent: i64,
) -> SeededOrder {
    let order_no = format!("XS2026{}{suffix}", fx.tag);
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, $3, $3, now() + interval '1 day') RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .bind(net_amount_cent)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, salesperson_id, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3,
                 (SELECT user_id FROM identities WHERE id =
                    (SELECT identity_id FROM customers WHERE id = $3)),
                 'self', (SELECT salesperson_id FROM customers WHERE id = $3),
                 $4, 'online', 'completed', $5, $5, $5, '丁老板', '13900005555', '上海市 M4 结算路 6 号')
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .bind(net_amount_cent)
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
                 $3, $3, 0, $4::text, $5, $6)
         RETURNING id",
    )
    .bind(order_id)
    .bind(format!("M4S6{}", fx.tag))
    .bind(net_amount_cent)
    .bind(commission_kind)
    .bind(commission_amount_cent)
    .bind(commission_cent)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单行");
    SeededOrder {
        order_id,
        order_item_id,
        task_id: 0,
    }
}

/// 直接经门面写冲减（真库；绕开 HTTP 可退额校验，专测公式 / 封顶 / 零净额）。
async fn apply_reversal_direct(fx: &Fixture, after_sale_no: &str) -> i64 {
    let after_sale_id: i64 =
        sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
            .bind(after_sale_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后单 id");
    let uow = fx.adapter.unit_of_work();
    let mut tx = uow.begin().await.expect("开事务");
    let facade = AfterSaleFacade::new(Arc::new(PgAfterSales));
    let total = facade
        .apply_commission_reversal(&mut *tx, after_sale_id)
        .await
        .expect("写提成冲减");
    tx.commit().await.expect("提交事务");
    total
}

/// 复评 B3：草稿已捕获的冲减不得被后续期间再次捕获，两张草稿确认后也不得双冲。
#[tokio::test]
async fn b3_draft_capture_blocks_second_capture_and_double_confirm() {
    let tag = format!("m406i{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order = seed_signed_order_at(&fx, "i", Some("2026-12-15 10:00:00+08")).await;

    // S1：12 月结算确认并付款（提成 2000 已结清）。
    let (status, first) = create_settlement(
        &fx,
        "commission",
        "cs-b3-s1",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "S1 生成失败：{first}");
    let first_no = first["settlement_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_settlement(&fx, "commission", &first_no, "cs-b3-s1-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = pay_settlement(&fx, "commission", &first_no, "cs-b3-s1-pay", None).await;
    assert_eq!(status, StatusCode::OK);

    // 退货退款 2 箱 → 冲减 400。
    let after_sale_no = seed_return_after_sale(&fx, &order, "i", 2, 1800).await;
    refund_success(&fx, &after_sale_no, "i").await;
    assert_eq!(commission_reversal_of(&fx, &after_sale_no).await, 400);

    // S2：2027-01 草稿捕获 -400。
    let (status, second) = create_settlement(
        &fx,
        "commission",
        "cs-b3-s2",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "S2 应捕获冲减：{second}");
    assert_eq!(second["reversal_cent"], 400);
    let second_no = second["settlement_no"].as_str().expect("单号").to_owned();

    // S3：2027-02（自带另一张单的计提）不得再次捕获同一笔冲减。
    seed_signed_order_at(&fx, "i2", Some("2027-02-15 10:00:00+08")).await;
    let (status, third) = create_settlement(
        &fx,
        "commission",
        "cs-b3-s3",
        fx.salesperson_id,
        "2027-02-01",
        "2027-02-28",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "S3 应可生成：{third}");
    assert_eq!(third["accrual_cent"], 2000);
    assert_eq!(
        third["reversal_cent"], 0,
        "草稿已捕获的冲减不得被后续期间重复捕获：{third}"
    );
    let kinds: Vec<&str> = third["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["kind"].as_str())
        .collect();
    assert!(!kinds.contains(&"refund_reversal"), "{kinds:?}");
    let third_no = third["settlement_no"].as_str().expect("单号").to_owned();

    // 两张草稿都确认后，冲减合计仍只有一笔 -400。
    let (status, _) = confirm_settlement(&fx, "commission", &second_no, "cs-b3-s2-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = confirm_settlement(&fx, "commission", &third_no, "cs-b3-s3-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let reversed: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(csi.amount_cent), 0)::bigint
           FROM commission_settlement_items csi
           JOIN commission_settlements cs ON cs.id = csi.settlement_id
          WHERE cs.salesperson_id = $1 AND csi.kind = 'refund_reversal'",
    )
    .bind(fx.salesperson_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读冲减合计");
    assert_eq!(reversed, -400, "两张草稿不得双确认双冲");
}

/// 复评 B3：作废草稿后（明细随外键删除），冲减才可被重新捕获。
#[tokio::test]
async fn b3_void_releases_capture_for_next_settlement() {
    let tag = format!("m406k{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order = seed_signed_order_at(&fx, "k", Some("2026-12-15 10:00:00+08")).await;

    let (status, first) = create_settlement(
        &fx,
        "commission",
        "cs-b3v-s1",
        fx.salesperson_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "S1 生成失败：{first}");
    let first_no = first["settlement_no"].as_str().expect("单号").to_owned();
    let (status, _) = confirm_settlement(&fx, "commission", &first_no, "cs-b3v-s1-confirm").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = pay_settlement(&fx, "commission", &first_no, "cs-b3v-s1-pay", None).await;
    assert_eq!(status, StatusCode::OK);

    let after_sale_no = seed_return_after_sale(&fx, &order, "k", 2, 1800).await;
    refund_success(&fx, &after_sale_no, "k").await;
    assert_eq!(commission_reversal_of(&fx, &after_sale_no).await, 400);

    // S2 草稿捕获 -400，随后作废。
    let (status, second) = create_settlement(
        &fx,
        "commission",
        "cs-b3v-s2",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "S2 应捕获冲减：{second}");
    assert_eq!(second["reversal_cent"], 400);
    let second_no = second["settlement_no"].as_str().expect("单号").to_owned();
    let (status, voided) = void_settlement(&fx, "commission", &second_no, "cs-b3v-s2-void").await;
    assert_eq!(status, StatusCode::OK, "作废草稿失败：{voided}");

    // 作废后同一期间可重新生成，并重新捕获 -400。
    let (status, third) = create_settlement(
        &fx,
        "commission",
        "cs-b3v-s3",
        fx.salesperson_id,
        "2027-01-01",
        "2027-01-31",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "作废后应可重新捕获：{third}");
    assert_eq!(third["reversal_cent"], 400);
    assert_eq!(third["items"][0]["kind"], "refund_reversal");
    assert_eq!(third["items"][0]["amount_cent"], -400);
}

/// 复评 P2：比例提成部分退款按比例冲减、多次售后累计封顶原提成、零净额明确写 0。
#[tokio::test]
async fn p2_ratio_partial_cap_and_zero_net_are_explicit() {
    let tag = format!("m406l{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    // 部分退款：行净额 9000、比例提成 900，退 1800 → round(900 × 1800 ÷ 9000) = 180。
    let partial = seed_minimal_order_line(&fx, "l1", "ratio", None, 900, 9000).await;
    let partial_no = seed_after_sale_on(
        &fx,
        &partial,
        "l1",
        "return_refund",
        "refund_pending",
        2,
        1800,
    )
    .await;
    assert_eq!(apply_reversal_direct(&fx, &partial_no).await, 180);

    // 累计封顶：提成 500；第一张退 4500 → round(500 × 4500 ÷ 9000) = 250；
    // 第二张退 9000 → 算 500，但同一订单行封顶 500 − 250 = 250（无封顶会是 750）。
    let capped = seed_minimal_order_line(&fx, "l2", "ratio", None, 500, 9000).await;
    let first_no = seed_after_sale_on(
        &fx,
        &capped,
        "l2a",
        "return_refund",
        "refund_pending",
        5,
        4500,
    )
    .await;
    assert_eq!(apply_reversal_direct(&fx, &first_no).await, 250);
    let second_no = seed_after_sale_on(
        &fx,
        &capped,
        "l2b",
        "return_refund",
        "refund_pending",
        5,
        9000,
    )
    .await;
    assert_eq!(
        apply_reversal_direct(&fx, &second_no).await,
        250,
        "同一订单行累计不得超原提成"
    );
    let capped_total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(asi.commission_reversal_cent), 0)::bigint
           FROM after_sale_items asi
           JOIN after_sales s ON s.id = asi.after_sale_id
          WHERE s.after_sale_no IN ($1, $2)",
    )
    .bind(&first_no)
    .bind(&second_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读累计冲减");
    assert_eq!(capped_total, 500);

    // 零净额：比例提成 + 行净额 0 → 明确写 0（不报错，也不按封顶全额冲减）。
    let zero = seed_minimal_order_line(&fx, "l3", "ratio", None, 300, 0).await;
    let zero_no =
        seed_after_sale_on(&fx, &zero, "l3", "return_refund", "refund_pending", 1, 100).await;
    assert_eq!(apply_reversal_direct(&fx, &zero_no).await, 0);
}

/// 复评 P2：仅退款不退货（`refund_only`）没有退回数量，固定提成按退款额占行净额比例冲减。
#[tokio::test]
async fn p2_refund_only_fixed_commission_reverses_by_amount_ratio() {
    let tag = format!("m406m{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order = seed_signed_order_at(&fx, "m", Some("2026-12-15 10:00:00+08")).await;

    // 申请数量 2 箱但只退 900 分（半价补偿）：按 qty 冲会冲 400，按金额比例是 200。
    let after_sale_no =
        seed_after_sale_on(&fx, &order, "m", "refund_only", "approved", 2, 900).await;
    refund_success(&fx, &after_sale_no, "m").await;
    assert_eq!(
        commission_reversal_of(&fx, &after_sale_no).await,
        200,
        "仅退款不退货应按退款额比例冲减"
    );
    // 仅退款不退货：订单行不记退回数量。
    let returned_qty: i64 =
        sqlx::query_scalar("SELECT returned_qty FROM order_items WHERE id = $1")
            .bind(order.order_item_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读退回量");
    assert_eq!(returned_qty, 0);
}

/// 返工回归：M4 配送费结算改用独立收益快照 `courier_fee_cent`（与成本 `delivery_fee_cent` 分离）；
/// 未配置规则（null）的任务不计入计提。
#[tokio::test]
async fn delivery_fee_settlement_uses_courier_fee_snapshot() {
    let tag = format!("m406r{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let configured = seed_signed_order_at(&fx, "r1", Some("2026-12-15 10:00:00+08")).await;
    let unconfigured = seed_signed_order_at(&fx, "r2", Some("2026-12-15 10:00:00+08")).await;
    // 成本口径 delivery_fee_cent 固定 3000；收益快照分别设为 2000 与 NULL。
    sqlx::query("UPDATE delivery_tasks SET courier_fee_cent = 2000 WHERE id = $1")
        .bind(configured.task_id)
        .execute(&fx.pool)
        .await
        .expect("改收益快照");
    sqlx::query("UPDATE delivery_tasks SET courier_fee_cent = NULL WHERE id = $1")
        .bind(unconfigured.task_id)
        .execute(&fx.pool)
        .await
        .expect("清空收益快照");

    let (status, items) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/delivery-fee/items?subject_id={}&period_start=2026-12-01&period_end=2026-12-31",
            fx.courier_id
        ),
        &fx.settle_finance,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费明细失败：{items}");
    assert_eq!(items["page"]["total"], 2);
    let rows = items["items"].as_array().expect("items");
    let row_configured = rows
        .iter()
        .find(|row| row["task_no"] == format!("PS2026{}r1", fx.tag).as_str())
        .expect("已配置任务");
    assert_eq!(row_configured["courier_fee_cent"], 2000);
    assert!(
        row_configured.get("delivery_fee_cent").is_none(),
        "明细只暴露收益快照字段：{row_configured}"
    );
    let row_unconfigured = rows
        .iter()
        .find(|row| row["task_no"] == format!("PS2026{}r2", fx.tag).as_str())
        .expect("未配置任务");
    assert!(
        row_unconfigured["courier_fee_cent"].is_null(),
        "未配置收益快照应为 null：{row_unconfigured}"
    );

    let (status, settlement) = create_settlement(
        &fx,
        "delivery-fee",
        "snapshot",
        fx.courier_id,
        "2026-12-01",
        "2026-12-31",
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成配送费结算失败：{settlement}"
    );
    assert_eq!(settlement["accrual_cent"], 2000, "只按收益快照 2000 计提");
    assert_eq!(settlement["closing_unpaid_cent"], 2000);
}
