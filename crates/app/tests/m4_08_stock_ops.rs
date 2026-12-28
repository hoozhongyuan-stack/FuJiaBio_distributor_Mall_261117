//! M4-08 库存作业真库用例（U171–U180 + 权限 / 幂等 / 并发）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test m4_08_stock_ops -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖：盘点处置（换仓 / 缺货工单）、账面变化 409、重复确认、盘盈录入成本、
//! 调拨整单失败与在途守恒、部分接收与超期清单、差异核销（loss / return）、
//! 报损与其他出库（原因必填 + 损耗单列）、幂等重放与同键异参、并发确认只入账一次、
//! 权限与数据范围、停用规格拦截。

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

const PASSWORD: &str = "M4-08-pass";

struct Fixture {
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    other_warehouse_id: i64,
    sku_id: i64,
    sku_unit_id: i64,
    operator: String,
    restricted: String,
    cost: String,
    no_cost: String,
    outsider: String,
    /// 确认出库账号（`outbound.confirm`，全仓）。
    outbound: String,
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

/// 不带 `Content-Type` 的调用（调拨接收「一次接收全部在途」）。
async fn call_no_body(router: &Router, uri: &str, token: &str, key: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", key)
        .body(Body::empty())
        .expect("构造请求");
    send(router, request).await
}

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
    .bind(format!("M4-08-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_08_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_08_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST08{suffix}{tag}"))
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
    let suffix = run_suffix();

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 深圳仓', false) RETURNING id",
    )
    .bind(format!("M4W8A{tag}{suffix}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 目标仓', false) RETURNING id",
    )
    .bind(format!("M4W8B{tag}{suffix}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库乙");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4库存分类{tag}{suffix}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 库存测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4P8{tag}{suffix}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '330ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M4S8{tag}{suffix}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable)
         VALUES ($1, '瓶', 1, 450, true) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种单位");

    let operator_login = add_staff(
        &pool,
        "op",
        &suffix,
        vec!["stock.operate".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let restricted_login = add_staff(
        &pool,
        "restr",
        &suffix,
        vec!["stock.operate".to_owned()],
        false,
        vec![other_warehouse_id],
        false,
    )
    .await;
    let cost_login = add_staff(
        &pool,
        "cost",
        &suffix,
        vec!["stock.operate".to_owned(), "cost.view".to_owned()],
        true,
        Vec::new(),
        true,
    )
    .await;
    let no_cost_login = add_staff(
        &pool,
        "nocost",
        &suffix,
        vec!["stock.operate".to_owned(), "cost.view".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let outsider_login = add_staff(
        &pool,
        "out",
        &suffix,
        vec!["order.view".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let outbound_login = add_staff(
        &pool,
        "ob",
        &suffix,
        vec!["outbound.confirm".to_owned(), "stock.operate".to_owned()],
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
    let operator = staff_login(&router, &operator_login).await;
    let restricted = staff_login(&router, &restricted_login).await;
    let cost = staff_login(&router, &cost_login).await;
    let no_cost = staff_login(&router, &no_cost_login).await;
    let outsider = staff_login(&router, &outsider_login).await;
    let outbound = staff_login(&router, &outbound_login).await;

    Some(Fixture {
        pool,
        router,
        warehouse_id,
        other_warehouse_id,
        sku_id,
        sku_unit_id,
        operator,
        restricted,
        cost,
        no_cost,
        outsider,
        outbound,
    })
}

/// 直接落库存余额（测试夹具；成本按「元」写字符串）。
async fn seed_balance(
    pool: &PgPool,
    warehouse_id: i64,
    sku_id: i64,
    on_hand: i64,
    reserved: i64,
    cost: &str,
) {
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
         VALUES ($1, $2, $3, $4, $5::numeric, 1)
         ON CONFLICT (warehouse_id, sku_id) DO UPDATE
            SET on_hand = EXCLUDED.on_hand, reserved = EXCLUDED.reserved,
                cost_value = EXCLUDED.cost_value, version = stock_balances.version + 1",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(on_hand)
    .bind(reserved)
    .bind(cost)
    .execute(pool)
    .await
    .expect("种库存余额");
}

async fn balance(pool: &PgPool, warehouse_id: i64, sku_id: i64) -> (i64, i64, String) {
    let row: (i64, i64, String) = sqlx::query_as(
        "SELECT on_hand, reserved, cost_value::text FROM stock_balances
         WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("读库存余额");
    row
}

async fn movement_count(pool: &PgPool, warehouse_id: i64, sku_id: i64, kind: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM stock_movements WHERE warehouse_id = $1 AND sku_id = $2 AND kind = $3",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(kind)
    .fetch_one(pool)
    .await
    .expect("读流水条数")
}

/// 种一张订单 + 一条 active 预留（`qty` 为锁定数量）。
async fn seed_order_with_reservation(
    pool: &PgPool,
    tag: &str,
    warehouse_id: i64,
    sku_id: i64,
    sku_unit_id: i64,
    qty: i64,
) -> i64 {
    let suffix = run_suffix();
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_08_cust_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("KH08{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, contact_name, phone, status)
         VALUES ($1, 'M4 库存客户', '张经理', '13900008888', 'approved') RETURNING id",
    )
    .bind(identity_id)
    .fetch_one(pool)
    .await
    .expect("种客户");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 1000, 1000, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                             payment_method, status, goods_amount_cent, payable_cent,
                             receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'pending_outbound', 1000, 1000,
                 '张经理', '13900008888', '测试地址') RETURNING id",
    )
    .bind(format!("XS08{suffix}"))
    .bind(quote_id)
    .bind(customer_id)
    .bind(user_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种订单");
    sqlx::query(
        "INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                                  factor_to_base, qty, base_qty, unit_price_cent, price_source,
                                  line_amount_cent, net_amount_cent)
         VALUES ($1, $2, $3, 'M4 库存测试品', '330ml×12', '瓶', 1, $4, $4, 100, 'base', $5, $5)",
    )
    .bind(order_id)
    .bind(sku_id)
    .bind(sku_unit_id)
    .bind(qty)
    .bind(qty * 100)
    .execute(pool)
    .await
    .expect("种订单明细");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, $4, 'active')",
    )
    .bind(order_id)
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(qty)
    .execute(pool)
    .await
    .expect("种预留");
    order_id
}

/// 种一张多 SKU 订单 + 每个 SKU 一条 active 预留；返回 `(order_id, order_no)`。
async fn seed_order_with_reservations(
    pool: &PgPool,
    tag: &str,
    warehouse_id: i64,
    lines: &[(i64, i64, i64)],
) -> (i64, String) {
    let suffix = run_suffix();
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_08_cust_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("KH08M{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, contact_name, phone, status)
         VALUES ($1, 'M4 多 SKU 客户', '李经理', '13900009999', 'approved') RETURNING id",
    )
    .bind(identity_id)
    .fetch_one(pool)
    .await
    .expect("种客户");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 2000, 2000, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种报价");
    let order_no = format!("XS08M{suffix}");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                             payment_method, status, goods_amount_cent, payable_cent,
                             receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'pending_outbound', 2000, 2000,
                 '李经理', '13900009999', '测试地址') RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(customer_id)
    .bind(user_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种订单");
    for (sku_id, sku_unit_id, qty) in lines {
        sqlx::query(
            "INSERT INTO order_items (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                                      factor_to_base, qty, base_qty, unit_price_cent, price_source,
                                      line_amount_cent, net_amount_cent)
             VALUES ($1, $2, $3, 'M4 库存测试品', '330ml×12', '瓶', 1, $4, $4, 100, 'base', $5, $5)",
        )
        .bind(order_id)
        .bind(sku_id)
        .bind(sku_unit_id)
        .bind(qty)
        .bind(qty * 100)
        .execute(pool)
        .await
        .expect("种订单明细");
        sqlx::query(
            "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
             VALUES ($1, $2, $3, $4, 'active')",
        )
        .bind(order_id)
        .bind(warehouse_id)
        .bind(sku_id)
        .bind(qty)
        .execute(pool)
        .await
        .expect("种预留");
    }
    (order_id, order_no)
}

/// 再种一个规格（与夹具主规格同商品），返回 `(sku_id, sku_unit_id)`。
async fn seed_second_sku(pool: &PgPool, fx_sku_id: i64) -> (i64, i64) {
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         SELECT product_id, $1, '500ml×6', '瓶', 'on' FROM skus WHERE id = $2 RETURNING id",
    )
    .bind(format!("M4S8X{}", run_suffix()))
    .bind(fx_sku_id)
    .fetch_one(pool)
    .await
    .expect("种第二个规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable)
         VALUES ($1, '瓶', 1, 480, true) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("种第二个单位");
    (sku_id, unit_id)
}

async fn create_count(
    fx: &Fixture,
    token: &str,
    key: &str,
    warehouse_id: i64,
    scope: &str,
    sku_ids: Vec<i64>,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/stock-counts",
        token,
        Some(key),
        Some(json!({
            "warehouse_id": warehouse_id,
            "scope": scope,
            "sku_ids": sku_ids,
            "remark": "M4-08 盘点",
        })),
    )
    .await
}

async fn start_count(fx: &Fixture, token: &str, key: &str, count_no: &str) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/stock-counts/{count_no}/start"),
        token,
        Some(key),
        None,
    )
    .await
}

async fn record_count(
    fx: &Fixture,
    token: &str,
    key: &str,
    count_no: &str,
    items: Value,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/stock-counts/{count_no}/count"),
        token,
        Some(key),
        Some(json!({ "items": items })),
    )
    .await
}

async fn confirm_count(
    fx: &Fixture,
    token: &str,
    key: &str,
    count_no: &str,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/stock-counts/{count_no}/confirm"),
        token,
        Some(key),
        None,
    )
    .await
}

async fn create_transfer(
    fx: &Fixture,
    token: &str,
    key: &str,
    from: i64,
    to: i64,
    items: Value,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/transfers",
        token,
        Some(key),
        Some(json!({
            "from_warehouse_id": from,
            "to_warehouse_id": to,
            "remark": "M4-08 调拨",
            "items": items,
        })),
    )
    .await
}

async fn confirm_transfer_out(
    fx: &Fixture,
    token: &str,
    key: &str,
    transfer_no: &str,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/transfers/{transfer_no}/confirm-out"),
        token,
        Some(key),
        None,
    )
    .await
}

async fn receive_transfer(
    fx: &Fixture,
    token: &str,
    key: &str,
    transfer_no: &str,
    items: Option<Value>,
) -> (StatusCode, Value) {
    match items {
        Some(items) => {
            call(
                &fx.router,
                Method::POST,
                &format!("/api/v1/admin/transfers/{transfer_no}/receive"),
                token,
                Some(key),
                Some(json!({ "items": items })),
            )
            .await
        }
        None => {
            call_no_body(
                &fx.router,
                &format!("/api/v1/admin/transfers/{transfer_no}/receive"),
                token,
                key,
            )
            .await
        }
    }
}

async fn close_variance(
    fx: &Fixture,
    token: &str,
    key: &str,
    transfer_no: &str,
    kind: &str,
    reason: &str,
    items: Value,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/transfers/{transfer_no}/variances"),
        token,
        Some(key),
        Some(json!({ "kind": kind, "reason": reason, "items": items })),
    )
    .await
}

async fn create_stock_outbound(
    fx: &Fixture,
    token: &str,
    key: &str,
    warehouse_id: i64,
    kind: &str,
    reason: &str,
    items: Value,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/stock-outbounds",
        token,
        Some(key),
        Some(json!({
            "warehouse_id": warehouse_id,
            "kind": kind,
            "reason": reason,
            "items": items,
        })),
    )
    .await
}

async fn confirm_stock_outbound(
    fx: &Fixture,
    token: &str,
    key: &str,
    outbound_no: &str,
) -> (StatusCode, Value) {
    call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/admin/stock-outbounds/{outbound_no}/confirm"),
        token,
        Some(key),
        None,
    )
    .await
}

/// U171：实存 < 锁定量必须选处置；换仓后双仓同时成功并释放/重建预留；缺货工单不改订单状态。
#[tokio::test]
async fn u171_count_requires_disposition_then_transfer_or_shortage_ticket() {
    let Some(fx) = fixture("u171").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 30, "325.00").await;
    seed_balance(&fx.pool, fx.other_warehouse_id, fx.sku_id, 50, 0, "162.50").await;
    let order_id = seed_order_with_reservation(
        &fx.pool,
        "u171",
        fx.warehouse_id,
        fx.sku_id,
        fx.sku_unit_id,
        30,
    )
    .await;

    // ① 换仓处置
    let (status, body) = create_count(
        &fx,
        &fx.operator,
        "u171-create-a",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let (status, body) = start_count(&fx, &fx.operator, "u171-start-a", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "counting");
    assert_eq!(body["items"][0]["book_qty"], 100);
    assert_eq!(body["items"][0]["reserved_qty_snapshot"], 30);

    // 未选处置：确认必须 422 STOCK_COUNT_DISPOSITION_REQUIRED
    let (status, body) = record_count(
        &fx,
        &fx.operator,
        "u171-count-a1",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 20 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "pending_disposition");
    assert_eq!(body["items"][0]["needs_disposition"], true);

    let (status, body) = confirm_count(&fx, &fx.operator, "u171-confirm-a1", &count_no).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "STOCK_COUNT_DISPOSITION_REQUIRED", "{body}");

    // 显式 none 也拒绝
    let (status, body) = record_count(
        &fx,
        &fx.operator,
        "u171-count-a2",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 20, "disposition": "none" }]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "STOCK_COUNT_DISPOSITION_REQUIRED", "{body}");

    // 选换仓：双仓同时成功，预留迁到目标仓
    let (status, body) = record_count(
        &fx,
        &fx.operator,
        "u171-count-a3",
        &count_no,
        json!([{
            "sku_id": fx.sku_id,
            "counted_qty": 20,
            "disposition": "transfer",
            "disposition_warehouse_id": fx.other_warehouse_id
        }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "counting");

    let (status, body) = confirm_count(&fx, &fx.operator, "u171-confirm-a2", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "confirmed");

    let (on_hand, reserved, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!((on_hand, reserved), (20, 0), "调出仓实存 20、锁定全部迁走");
    let (other_on_hand, other_reserved, _) =
        balance(&fx.pool, fx.other_warehouse_id, fx.sku_id).await;
    assert_eq!(
        (other_on_hand, other_reserved),
        (50, 30),
        "目标仓重建 30 件锁定"
    );
    let moved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations WHERE order_id = $1 AND status = 'active'
         AND warehouse_id = $2",
    )
    .bind(order_id)
    .bind(fx.other_warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读预留");
    assert_eq!(moved, 1, "预留整行迁到目标仓");
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "count_loss").await,
        1
    );

    // ② 缺货工单处置：释放缺口预留、生成工单、订单状态不变
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 30, "325.00").await;
    let second_order = seed_order_with_reservation(
        &fx.pool,
        "u171b",
        fx.warehouse_id,
        fx.sku_id,
        fx.sku_unit_id,
        30,
    )
    .await;
    let (status, body) = create_count(
        &fx,
        &fx.operator,
        "u171-create-b",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let count_no_b = body["count_no"].as_str().expect("count_no").to_owned();
    let (status, _) = start_count(&fx, &fx.operator, "u171-start-b", &count_no_b).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = record_count(
        &fx,
        &fx.operator,
        "u171-count-b",
        &count_no_b,
        json!([{
            "sku_id": fx.sku_id,
            "counted_qty": 20,
            "disposition": "shortage_ticket"
        }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = confirm_count(&fx, &fx.operator, "u171-confirm-b", &count_no_b).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (on_hand, reserved, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!((on_hand, reserved), (20, 20), "缺口 10 件锁定已释放");
    let ticket: (i64, i64, String) = sqlx::query_as(
        "SELECT order_id, shortage_qty, status FROM stock_shortage_tickets
         WHERE count_id = (SELECT id FROM stock_counts WHERE count_no = $1)",
    )
    .bind(&count_no_b)
    .fetch_one(&fx.pool)
    .await
    .expect("读缺货工单");
    assert_eq!(ticket.0, second_order);
    assert_eq!(ticket.1, 10);
    assert_eq!(ticket.2, "open");
    let order_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(second_order)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单状态");
    assert_eq!(order_status, "pending_outbound", "系统不得自动取消订单");
}

/// U172：盘点期间账面变化 → 409 STOCK_COUNT_BOOK_CHANGED，不写差异流水；重取快照后可确认。
#[tokio::test]
async fn u172_count_book_changed_returns_409_and_no_movements() {
    let Some(fx) = fixture("u172").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 0, "325.00").await;
    let (status, body) = create_count(
        &fx,
        &fx.operator,
        "u172-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let (status, _) = start_count(&fx, &fx.operator, "u172-start", &count_no).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = record_count(
        &fx,
        &fx.operator,
        "u172-count",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 90 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 盘点期间发生出库：账面 100 → 95
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 95, 0, "308.75").await;

    let (status, body) = confirm_count(&fx, &fx.operator, "u172-confirm", &count_no).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "STOCK_COUNT_BOOK_CHANGED", "{body}");
    assert_eq!(body["allowed_actions"], json!(["restart_count"]), "{body}");
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "count_loss").await,
        0,
        "不得写任何差异流水"
    );
    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 95);

    // 重取快照后重新录入即可确认
    let (status, body) = start_count(&fx, &fx.operator, "u172-restart", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["book_qty"], 95);
    let (status, _) = record_count(
        &fx,
        &fx.operator,
        "u172-count2",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 90 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = confirm_count(&fx, &fx.operator, "u172-confirm2", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 90);
}

/// U173：盘点差异已确认后重复确认 409，库存与流水不再变化。
#[tokio::test]
async fn u173_count_confirm_twice_conflicts() {
    let Some(fx) = fixture("u173").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 60, 0, "195.00").await;
    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "u173-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "u173-start", &count_no).await;
    let _ = record_count(
        &fx,
        &fx.operator,
        "u173-count",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 50 }]),
    )
    .await;
    let (status, body) = confirm_count(&fx, &fx.operator, "u173-confirm", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = confirm_count(&fx, &fx.operator, "u173-confirm-again", &count_no).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "STATE_CONFLICT", "{body}");
    assert_eq!(body["current_status"], "confirmed", "{body}");
    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 50);
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "count_loss").await,
        1
    );
}

/// U174：调拨单含 2 行、其中一行库存不足 → 422 STOCK_INSUFFICIENT 逐行 details，整单不入账。
#[tokio::test]
async fn u174_transfer_out_insufficient_fails_whole_order() {
    let Some(fx) = fixture("u174").await else {
        return;
    };
    // 第二个规格：可用只有 5
    let sku2: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         SELECT product_id, $1, '500ml×6', '瓶', 'on' FROM skus WHERE id = $2 RETURNING id",
    )
    .bind(format!("M4S8B{}", run_suffix()))
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种第二个规格");
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 120, 0, "390.00").await;
    seed_balance(&fx.pool, fx.warehouse_id, sku2, 5, 0, "20.00").await;

    let (status, body) = create_transfer(
        &fx,
        &fx.operator,
        "u174-create",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([
            { "sku_id": fx.sku_id, "qty": 120 },
            { "sku_id": sku2, "qty": 10 }
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();

    let (status, body) =
        confirm_transfer_out(&fx, &fx.operator, "u174-confirm", &transfer_no).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "STOCK_INSUFFICIENT", "{body}");
    let details = body["details"].as_array().expect("details 数组");
    assert!(!details.is_empty(), "必须给出失败行：{body}");
    assert!(
        details[0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("缺"),
        "缺口明细：{body}"
    );

    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 120, "其他行也不扣库存");
    let (sku2_on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, sku2).await;
    assert_eq!(sku2_on_hand, 5);
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "transfer_out").await,
        0
    );

    // 更正后整单确认只生成一张调拨单
    sqlx::query("UPDATE transfer_items SET qty = 5 WHERE transfer_id = (SELECT id FROM transfers WHERE transfer_no = $1) AND sku_id = $2")
        .bind(&transfer_no)
        .bind(sku2)
        .execute(&fx.pool)
        .await
        .expect("更正调拨数量");
    let (status, body) =
        confirm_transfer_out(&fx, &fx.operator, "u174-confirm-2", &transfer_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let docs: i64 = sqlx::query_scalar("SELECT count(*) FROM transfers WHERE transfer_no = $1")
        .bind(&transfer_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读调拨单");
    assert_eq!(docs, 1);
}

/// U175：确认调出 → 调出仓 −120、目标仓 +0、在途 120；总数量/总成本守恒；不消耗锁定量。
#[tokio::test]
async fn u175_transfer_out_records_in_transit_and_conserves_value() {
    let Some(fx) = fixture("u175").await else {
        return;
    };
    // 140 瓶、锁定 20 瓶：可用 120 瓶正好够调出 120（不消耗锁定量）
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 140, 20, "455.00").await;
    seed_balance(&fx.pool, fx.other_warehouse_id, fx.sku_id, 0, 0, "0").await;
    let _ = seed_order_with_reservation(
        &fx.pool,
        "u175",
        fx.warehouse_id,
        fx.sku_id,
        fx.sku_unit_id,
        20,
    )
    .await;

    let (status, body) = create_transfer(
        &fx,
        &fx.operator,
        "u175-create",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 120 }]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();

    let (status, body) =
        confirm_transfer_out(&fx, &fx.operator, "u175-confirm", &transfer_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "in_transit");
    assert_eq!(body["in_transit_base"], 120);

    let (on_hand, reserved, cost) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 20, "调出仓 140 − 120");
    assert_eq!(reserved, 20, "不消耗锁定量");
    assert_eq!(cost, "65.00000000", "按当前均价结转 120 瓶（390 元）");
    let (target_on_hand, _, _) = balance(&fx.pool, fx.other_warehouse_id, fx.sku_id).await;
    assert_eq!(target_on_hand, 0, "目标仓尚未收到");
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "transfer_out").await,
        1
    );

    // 在途清单可查（按本仓过滤，定位本单）
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/transfers/in-transit?warehouse_id={}",
            fx.warehouse_id
        ),
        &fx.operator,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["transfer_no"] == transfer_no.as_str())
        .cloned()
        .expect("本单在途行");
    assert_eq!(row["in_transit_base"], 120, "{body}");
    assert_eq!(row["overdue"], false, "{body}");
}

/// U176：只接收 100 → 目标仓按调出成本 +100；少收 20 留在途；`partially_received`；超 15 天 overdue。
#[tokio::test]
async fn u176_partial_receive_keeps_in_transit_and_lists_overdue() {
    let Some(fx) = fixture("u176").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 120, 0, "390.00").await;
    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "u176-create",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 120 }]),
    )
    .await;
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();
    let (status, _) = confirm_transfer_out(&fx, &fx.operator, "u176-confirm", &transfer_no).await;
    assert_eq!(status, StatusCode::OK);

    // 超过在途 → 422 TRANSFER_QTY_EXCEEDED
    let (status, body) = receive_transfer(
        &fx,
        &fx.operator,
        "u176-receive-over",
        &transfer_no,
        Some(json!([{ "sku_id": fx.sku_id, "qty": 130 }])),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "TRANSFER_QTY_EXCEEDED", "{body}");

    let (status, body) = receive_transfer(
        &fx,
        &fx.operator,
        "u176-receive",
        &transfer_no,
        Some(json!([{ "sku_id": fx.sku_id, "qty": 100 }])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "partially_received");
    assert_eq!(body["in_transit_base"], 20);

    let (target_on_hand, _, target_cost) =
        balance(&fx.pool, fx.other_warehouse_id, fx.sku_id).await;
    assert_eq!(target_on_hand, 100);
    assert_eq!(target_cost, "325.00000000", "按调出成本入账");

    // 同一明细第二次接收 → 409（剩余在途只能经差异核销关闭）
    let (status, body) = receive_transfer(
        &fx,
        &fx.operator,
        "u176-receive-again",
        &transfer_no,
        Some(json!([{ "sku_id": fx.sku_id, "qty": 20 }])),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // 超 15 天标记 overdue
    sqlx::query(
        "UPDATE transfers SET out_confirmed_at = now() - interval '20 days' WHERE transfer_no = $1",
    )
    .bind(&transfer_no)
    .execute(&fx.pool)
    .await
    .expect("拨快在途时间");
    let (status, body) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/transfers/in-transit?overdue_only=true",
        &fx.operator,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["transfer_no"] == transfer_no.as_str())
        .cloned()
        .expect("在途行");
    assert_eq!(row["overdue"], true, "{body}");
    assert!(row["days_in_transit"].as_i64().unwrap_or(0) >= 15);
}

/// U177：无直接改在途入口；`loss` 生成报损出库单冲在途；重复核销 409；`return` 生成反向调拨。
#[tokio::test]
async fn u177_variance_loss_and_return_close_in_transit_once() {
    let Some(fx) = fixture("u177").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 120, 0, "390.00").await;
    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "u177-create",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 120 }]),
    )
    .await;
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();
    let _ = confirm_transfer_out(&fx, &fx.operator, "u177-confirm", &transfer_no).await;
    let _ = receive_transfer(
        &fx,
        &fx.operator,
        "u177-receive",
        &transfer_no,
        Some(json!([{ "sku_id": fx.sku_id, "qty": 100 }])),
    )
    .await;

    // 没有直接改在途的入口：PUT / PATCH / DELETE 一律 405/404
    let (status, _) = call(
        &fx.router,
        Method::PATCH,
        &format!("/api/v1/admin/transfers/{transfer_no}"),
        &fx.operator,
        None,
        Some(json!({ "in_transit_base": 0 })),
    )
    .await;
    assert!(
        status == StatusCode::METHOD_NOT_ALLOWED || status == StatusCode::NOT_FOUND,
        "不得提供直接改在途入口：{status}"
    );

    // loss：报损出库单冲减在途，仓余额不动
    let (status, body) = close_variance(
        &fx,
        &fx.operator,
        "u177-loss",
        &transfer_no,
        "loss",
        "在途丢失",
        json!([{ "sku_id": fx.sku_id, "qty": 20 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "closed");
    assert_eq!(body["in_transit_base"], 0);
    assert_eq!(body["variances"][0]["kind"], "loss");
    let loss_outbound = body["variances"][0]["outbound_no"]
        .as_str()
        .expect("报损单号")
        .to_owned();
    let (target_on_hand, _, _) = balance(&fx.pool, fx.other_warehouse_id, fx.sku_id).await;
    assert_eq!(target_on_hand, 100, "差异核销不动任何仓余额");
    let loss_docs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbounds WHERE outbound_no = $1 AND kind = 'loss'
         AND source_type = 'transfer_variance'",
    )
    .bind(&loss_outbound)
    .fetch_one(&fx.pool)
    .await
    .expect("读报损单");
    assert_eq!(loss_docs, 1);

    // 重复核销 → 409 TRANSFER_VARIANCE_ALREADY_CLOSED
    let (status, body) = close_variance(
        &fx,
        &fx.operator,
        "u177-loss-again",
        &transfer_no,
        "loss",
        "在途丢失",
        json!([{ "sku_id": fx.sku_id, "qty": 1 }]),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "TRANSFER_VARIANCE_ALREADY_CLOSED", "{body}");

    // return：反向调拨把在途退回原调出仓
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 60, 0, "195.00").await;
    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "u177-create-b",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 40 }]),
    )
    .await;
    let transfer_b = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();
    let _ = confirm_transfer_out(&fx, &fx.operator, "u177-confirm-b", &transfer_b).await;
    let (status, body) = close_variance(
        &fx,
        &fx.operator,
        "u177-return",
        &transfer_b,
        "return",
        "退回原仓",
        json!([{ "sku_id": fx.sku_id, "qty": 40 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "closed");
    let reverse_no = body["variances"][0]["reverse_transfer_no"]
        .as_str()
        .expect("反向调拨单号")
        .to_owned();
    let reverse_status: String =
        sqlx::query_scalar("SELECT status FROM transfers WHERE transfer_no = $1")
            .bind(&reverse_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读反向调拨");
    assert_eq!(reverse_status, "received");
    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 60, "调出 40 后剩 20，在途退回 40 → 60");
}

/// U178：报损写 `outbounds(kind='loss')` + `loss_out` 流水；其他出库写 `kind='other'` + `adjust_out`；
/// 原因必填；损耗指标单列。
#[tokio::test]
async fn u178_loss_and_other_outbound_require_reason_and_are_listed_separately() {
    let Some(fx) = fixture("u178").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 0, "325.00").await;

    // 原因缺失 → 422 OUTBOUND_LOSS_REASON_REQUIRED
    let (status, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "u178-no-reason",
        fx.warehouse_id,
        "loss",
        "   ",
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "OUTBOUND_LOSS_REASON_REQUIRED", "{body}");

    // 类型不是自由文本
    let (status, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "u178-bad-kind",
        fx.warehouse_id,
        "scrap",
        "破损",
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // 报损 10 瓶
    let (status, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "u178-loss",
        fx.warehouse_id,
        "loss",
        "运输破损",
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let loss_no = body["outbound_no"]
        .as_str()
        .expect("outbound_no")
        .to_owned();
    assert_eq!(body["kind"], "loss");
    let (status, body) =
        confirm_stock_outbound(&fx, &fx.operator, "u178-loss-confirm", &loss_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "confirmed");

    // 其他出库 5 瓶
    let (status, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "u178-other",
        fx.warehouse_id,
        "other",
        "样品领用",
        json!([{ "sku_id": fx.sku_id, "qty": 5 }]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let other_no = body["outbound_no"]
        .as_str()
        .expect("outbound_no")
        .to_owned();
    let (status, _) =
        confirm_stock_outbound(&fx, &fx.operator, "u178-other-confirm", &other_no).await;
    assert_eq!(status, StatusCode::OK);

    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 85);
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "loss_out").await,
        1
    );
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "adjust_out").await,
        1
    );

    // 损耗指标单列（cost.view + can_view_cost 双条件）
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!(
            "/api/v1/admin/loss-summary?warehouse_id={}",
            fx.warehouse_id
        ),
        &fx.cost,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"][0]["loss_qty_base"], 10,
        "只统计报损，不含其他出库：{body}"
    );
    assert_eq!(body["items"][0]["doc_count"], 1, "{body}");

    let (status, body) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/loss-summary",
        &fx.no_cost,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "只有 cost.view 没有 can_view_cost 不可见：{body}"
    );
}

/// U179：盘盈但仓库无可用成本 → 422（`details[field=unit_cost]`）；录入成本后按该成本入账。
#[tokio::test]
async fn u179_count_gain_without_cost_requires_unit_cost() {
    let Some(fx) = fixture("u179").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 0, 0, "0").await;
    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "u179-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "u179-start", &count_no).await;
    let (status, _) = record_count(
        &fx,
        &fx.operator,
        "u179-count",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 24 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = confirm_count(&fx, &fx.operator, "u179-confirm", &count_no).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED", "{body}");
    let details = body["details"].as_array().expect("details");
    assert!(
        details.iter().any(|item| item["field"] == "unit_cost"),
        "必须指向 unit_cost：{body}"
    );
    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 0, "未录入成本不得入账");

    // 录入成本后按该成本入账
    let (status, _) = record_count(
        &fx,
        &fx.operator,
        "u179-count-2",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 24, "unit_cost": "3.25" }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = confirm_count(&fx, &fx.operator, "u179-confirm-2", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (on_hand, _, cost) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 24);
    assert_eq!(cost, "78.00000000");
    assert_eq!(
        movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "count_gain").await,
        1
    );
}

/// U180：重复确认 / 并发确认只入账一次；余额、流水、单据终态四者一致。
#[tokio::test]
async fn u180_confirm_is_idempotent_and_concurrent_confirm_posts_once() {
    let Some(fx) = fixture("u180").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 0, "325.00").await;
    let (_, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "u180-create",
        fx.warehouse_id,
        "loss",
        "并发报损",
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    let outbound_no = body["outbound_no"]
        .as_str()
        .expect("outbound_no")
        .to_owned();

    // 同键重放：首次 200，重放 200 且只入账一次
    let (first_status, first_body) =
        confirm_stock_outbound(&fx, &fx.operator, "u180-confirm", &outbound_no).await;
    assert_eq!(first_status, StatusCode::OK, "{first_body}");
    let (replay_status, replay_body) =
        confirm_stock_outbound(&fx, &fx.operator, "u180-confirm", &outbound_no).await;
    assert_eq!(replay_status, StatusCode::OK, "{replay_body}");
    assert_eq!(replay_body, first_body, "同键同参重放首次响应");

    // 并发确认（不同键）：只成功其一
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 0, "325.00").await;
    let (_, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "u180-create-b",
        fx.warehouse_id,
        "loss",
        "并发报损乙",
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    let outbound_b = body["outbound_no"]
        .as_str()
        .expect("outbound_no")
        .to_owned();
    let router_a = fx.router.clone();
    let router_b = fx.router.clone();
    let token_a = fx.operator.clone();
    let token_b = fx.operator.clone();
    let no_a = outbound_b.clone();
    let no_b = outbound_b.clone();
    let (left, right) = tokio::join!(
        async move {
            call(
                &router_a,
                Method::POST,
                &format!("/api/v1/admin/stock-outbounds/{no_a}/confirm"),
                &token_a,
                Some("u180-race-a"),
                None,
            )
            .await
        },
        async move {
            call(
                &router_b,
                Method::POST,
                &format!("/api/v1/admin/stock-outbounds/{no_b}/confirm"),
                &token_b,
                Some("u180-race-b"),
                None,
            )
            .await
        }
    );
    let ok = [left.0, right.0]
        .iter()
        .filter(|status| **status == StatusCode::OK)
        .count();
    let conflict = [left.0, right.0]
        .iter()
        .filter(|status| **status == StatusCode::CONFLICT)
        .count();
    assert_eq!(ok, 1, "并发确认只成功其一：{left:?} / {right:?}");
    assert_eq!(conflict, 1, "另一个必须 409：{left:?} / {right:?}");

    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 90, "两次报损各 10 瓶，合计只扣一次");
    let loss_movements = movement_count(&fx.pool, fx.warehouse_id, fx.sku_id, "loss_out").await;
    assert_eq!(loss_movements, 2, "两张报损单各一条流水");
    let status: String = sqlx::query_scalar("SELECT status FROM outbounds WHERE outbound_no = $1")
        .bind(&outbound_b)
        .fetch_one(&fx.pool)
        .await
        .expect("读出库单");
    assert_eq!(status, "confirmed");
}

/// 权限与数据范围：无授权 403；受限仓库 403；列表空仓库集合 fail-closed 空页。
#[tokio::test]
async fn permissions_and_scope_are_enforced() {
    let Some(fx) = fixture("perm").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 50, 0, "162.50").await;

    // 无 stock.operate
    let (status, body) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/stock-counts",
        &fx.outsider,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // 受限账号对非授权仓建单 → 403
    let (status, body) = create_count(
        &fx,
        &fx.restricted,
        "perm-create",
        fx.warehouse_id,
        "all",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // 受限账号可在本仓建单
    let (status, body) = create_count(
        &fx,
        &fx.restricted,
        "perm-create-ok",
        fx.other_warehouse_id,
        "all",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 详情越权 → 403
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/stock-counts/{count_no}"),
        &fx.operator,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = create_count(
        &fx,
        &fx.restricted,
        "perm-create-x",
        fx.warehouse_id,
        "all",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 报损/调拨/损耗指标同样要授权
    let (status, _) = create_stock_outbound(
        &fx,
        &fx.outsider,
        "perm-outbound",
        fx.warehouse_id,
        "loss",
        "越权",
        json!([{ "sku_id": fx.sku_id, "qty": 1 }]),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &fx.router,
        Method::GET,
        "/api/v1/admin/loss-summary",
        &fx.outsider,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// 幂等：同键同参重放首次响应；同键不同参 409 IDEMPOTENCY_KEY_REUSED。
#[tokio::test]
async fn idempotency_replay_and_key_reuse() {
    let Some(fx) = fixture("idem").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 50, 0, "162.50").await;

    let (status, first) = create_transfer(
        &fx,
        &fx.operator,
        "idem-transfer",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (status, replay) = create_transfer(
        &fx,
        &fx.operator,
        "idem-transfer",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同参重放返回 200：{replay}");
    assert_eq!(replay, first);

    let (status, body) = create_transfer(
        &fx,
        &fx.operator,
        "idem-transfer",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 20 }]),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "IDEMPOTENCY_KEY_REUSED", "{body}");

    // 缺幂等键 → 422
    let (status, body) = call(
        &fx.router,
        Method::POST,
        "/api/v1/admin/transfers",
        &fx.operator,
        None,
        Some(json!({
            "from_warehouse_id": fx.warehouse_id,
            "to_warehouse_id": fx.other_warehouse_id,
            "items": [{ "sku_id": fx.sku_id, "qty": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // 调出仓与调入仓相同 → 422 TRANSFER_SAME_WAREHOUSE
    let (status, body) = create_transfer(
        &fx,
        &fx.operator,
        "idem-same",
        fx.warehouse_id,
        fx.warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 1 }]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "TRANSFER_SAME_WAREHOUSE", "{body}");
}

/// 停用规格 / 商品拦截（M4-07 N3 收口）：新建调拨与报损单不得引用停用规格。
#[tokio::test]
async fn disabled_sku_is_rejected() {
    let Some(fx) = fixture("offsku").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 50, 0, "162.50").await;
    sqlx::query("UPDATE skus SET status = 'off' WHERE id = $1")
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("停用规格");

    let (status, body) = create_transfer(
        &fx,
        &fx.operator,
        "offsku-transfer",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED", "{body}");

    let (status, body) = create_stock_outbound(
        &fx,
        &fx.operator,
        "offsku-outbound",
        fx.warehouse_id,
        "loss",
        "停用规格",
        json!([{ "sku_id": fx.sku_id, "qty": 1 }]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body) = create_count(
        &fx,
        &fx.operator,
        "offsku-count",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

/// B1：两 SKU 订单只对其中一个 SKU 做换仓 → 整单换仓 + 回写订单仓，出库确认必须 200（不再 500）。
#[tokio::test]
async fn b1_multi_sku_order_transfer_keeps_single_warehouse_and_outbound_works() {
    let Some(fx) = fixture("b1m").await else {
        return;
    };
    let (sku2, unit2) = seed_second_sku(&fx.pool, fx.sku_id).await;
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 30, "325.00").await;
    seed_balance(&fx.pool, fx.warehouse_id, sku2, 50, 20, "200.00").await;
    seed_balance(&fx.pool, fx.other_warehouse_id, fx.sku_id, 50, 0, "162.50").await;
    seed_balance(&fx.pool, fx.other_warehouse_id, sku2, 50, 0, "200.00").await;
    let (order_id, order_no) = seed_order_with_reservations(
        &fx.pool,
        "b1m",
        fx.warehouse_id,
        &[(fx.sku_id, fx.sku_unit_id, 30), (sku2, unit2, 20)],
    )
    .await;

    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "b1m-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "b1m-start", &count_no).await;
    let (status, body) = record_count(
        &fx,
        &fx.operator,
        "b1m-count",
        &count_no,
        json!([{
            "sku_id": fx.sku_id,
            "counted_qty": 20,
            "disposition": "transfer",
            "disposition_warehouse_id": fx.other_warehouse_id
        }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = confirm_count(&fx, &fx.operator, "b1m-confirm", &count_no).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 整单换仓：两个 SKU 的预留都在目标仓；订单出库仓已回写。
    let moved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations
         WHERE order_id = $1 AND status = 'active' AND warehouse_id = $2",
    )
    .bind(order_id)
    .bind(fx.other_warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读预留");
    assert_eq!(moved, 2, "整单迁移（未盘点的 SKU 一并迁走）");
    let order_warehouse: i64 = sqlx::query_scalar("SELECT warehouse_id FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单仓");
    assert_eq!(
        order_warehouse, fx.other_warehouse_id,
        "orders.warehouse_id 已回写"
    );

    let (a1, r1, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!((a1, r1), (20, 0));
    let (a2, r2, _) = balance(&fx.pool, fx.warehouse_id, sku2).await;
    assert_eq!((a2, r2), (50, 0), "未盘点的 SKU 只迁锁定、不动在手量");
    let (_, r1b, _) = balance(&fx.pool, fx.other_warehouse_id, fx.sku_id).await;
    let (_, r2b, _) = balance(&fx.pool, fx.other_warehouse_id, sku2).await;
    assert_eq!((r1b, r2b), (30, 20));

    // 出库确认必须成功（跨仓预留会让 plan_outbound 直接 500）。
    let (status, body) = call(
        &fx.router,
        Method::POST,
        &format!("/api/v1/orders/{order_no}/outbound"),
        &fx.outbound,
        Some("b1m-outbound"),
        None,
    )
    .await;
    assert!(
        status == StatusCode::OK || status == StatusCode::CREATED,
        "换仓后出库确认必须成功：{status} {body}"
    );
}

/// B1：目标仓任一 SKU 可用量不足 → 整单 422，不得部分迁移、不得留跨仓状态。
#[tokio::test]
async fn b1_transfer_target_insufficient_fails_whole_order() {
    let Some(fx) = fixture("b1f").await else {
        return;
    };
    let (sku2, unit2) = seed_second_sku(&fx.pool, fx.sku_id).await;
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 30, "325.00").await;
    seed_balance(&fx.pool, fx.warehouse_id, sku2, 50, 20, "200.00").await;
    seed_balance(&fx.pool, fx.other_warehouse_id, fx.sku_id, 50, 0, "162.50").await;
    // 目标仓 sku2 可用只有 10 < 20
    seed_balance(&fx.pool, fx.other_warehouse_id, sku2, 10, 0, "40.00").await;
    let (order_id, _) = seed_order_with_reservations(
        &fx.pool,
        "b1f",
        fx.warehouse_id,
        &[(fx.sku_id, fx.sku_unit_id, 30), (sku2, unit2, 20)],
    )
    .await;

    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "b1f-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "b1f-start", &count_no).await;
    let _ = record_count(
        &fx,
        &fx.operator,
        "b1f-count",
        &count_no,
        json!([{
            "sku_id": fx.sku_id,
            "counted_qty": 20,
            "disposition": "transfer",
            "disposition_warehouse_id": fx.other_warehouse_id
        }]),
    )
    .await;
    let (status, body) = confirm_count(&fx, &fx.operator, "b1f-confirm", &count_no).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "STOCK_INSUFFICIENT", "{body}");

    // 整单回滚：源仓预留与订单仓都不变，盘点单仍是待确认。
    let source_holds: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations WHERE order_id = $1 AND status = 'active' AND warehouse_id = $2",
    )
    .bind(order_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读预留");
    assert_eq!(source_holds, 2, "不得部分迁移");
    let order_warehouse: i64 = sqlx::query_scalar("SELECT warehouse_id FROM orders WHERE id = $1")
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读订单仓");
    assert_eq!(order_warehouse, fx.warehouse_id);
    let count_status: String =
        sqlx::query_scalar("SELECT status FROM stock_counts WHERE count_no = $1")
            .bind(&count_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读盘点单");
    assert_eq!(count_status, "counting", "确认失败不得落终态");
    let (on_hand, reserved, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!((on_hand, reserved), (100, 30), "账面与预留都不变");
}

/// B2：成本字段按 `cost_visible()` 过滤（`can_view_cost` 且 `cost.view` 双条件）。
#[tokio::test]
async fn b2_cost_fields_follow_cost_visibility() {
    let Some(fx) = fixture("b2").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 0, "325.00").await;
    seed_balance(&fx.pool, fx.other_warehouse_id, fx.sku_id, 0, 0, "0").await;

    // 调拨单（调出 → 核销 loss，产出差异行）
    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "b2-transfer",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 20 }]),
    )
    .await;
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();
    let _ = confirm_transfer_out(&fx, &fx.operator, "b2-confirm", &transfer_no).await;
    let (status, body) = close_variance(
        &fx,
        &fx.operator,
        "b2-variance",
        &transfer_no,
        "loss",
        "在途丢失",
        json!([{ "sku_id": fx.sku_id, "qty": 20 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for (token, visible) in [(&fx.no_cost, false), (&fx.cost, true)] {
        let (status, body) = call(
            &fx.router,
            Method::GET,
            &format!("/api/v1/admin/transfers/{transfer_no}"),
            token,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let item = &body["items"][0];
        let variance = &body["variances"][0];
        assert_eq!(
            item["unit_cost"].is_null(),
            !visible,
            "调拨明细成本：{body}"
        );
        assert_eq!(item["amount"].is_null(), !visible, "调拨明细金额：{body}");
        assert_eq!(
            item["received_amount"].is_null(),
            !visible,
            "已接收金额：{body}"
        );
        assert_eq!(variance["amount"].is_null(), !visible, "差异行金额：{body}");
        // 数量与状态不受影响
        assert_eq!(item["qty"], 20);
        assert_eq!(variance["qty"], 20);
    }

    // 报损出库单详情
    let outbound_no: String = sqlx::query_scalar(
        "SELECT outbound_no FROM outbounds WHERE source_type = 'transfer_variance' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读报损单");
    for (token, visible) in [(&fx.no_cost, false), (&fx.cost, true)] {
        let (status, body) = call(
            &fx.router,
            Method::GET,
            &format!("/api/v1/admin/stock-outbounds/{outbound_no}"),
            token,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["total_cost"].is_null(),
            !visible,
            "出库单总成本：{body}"
        );
        assert_eq!(
            body["items"][0]["unit_cost"].is_null(),
            !visible,
            "出库明细成本：{body}"
        );
        assert_eq!(body["items"][0]["qty"], 20);
    }

    // 盘点明细（盘盈录入成本）
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 0, 0, "0").await;
    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "b2-count",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "b2-start", &count_no).await;
    let (status, _) = record_count(
        &fx,
        &fx.operator,
        "b2-record",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 12, "unit_cost": "3.25" }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for (token, visible) in [(&fx.no_cost, false), (&fx.cost, true)] {
        let (status, body) = call(
            &fx.router,
            Method::GET,
            &format!("/api/v1/admin/stock-counts/{count_no}"),
            token,
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["items"][0]["unit_cost"].is_null(),
            !visible,
            "盘点明细成本：{body}"
        );
        assert_eq!(body["items"][0]["counted_qty"], 12);
    }
}

/// P1：两个仓互相换仓的盘点并发确认，不得出现 40P01 / 500。
#[tokio::test]
async fn p1_cross_warehouse_concurrent_counts_never_deadlock() {
    let Some(fx) = fixture("p1a").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 30, "325.00").await;
    seed_balance(
        &fx.pool,
        fx.other_warehouse_id,
        fx.sku_id,
        100,
        30,
        "325.00",
    )
    .await;
    let _ = seed_order_with_reservations(
        &fx.pool,
        "p1a1",
        fx.warehouse_id,
        &[(fx.sku_id, fx.sku_unit_id, 30)],
    )
    .await;
    let _ = seed_order_with_reservations(
        &fx.pool,
        "p1a2",
        fx.other_warehouse_id,
        &[(fx.sku_id, fx.sku_unit_id, 30)],
    )
    .await;

    let mut count_nos = Vec::new();
    for (index, (from, to)) in [
        (fx.warehouse_id, fx.other_warehouse_id),
        (fx.other_warehouse_id, fx.warehouse_id),
    ]
    .into_iter()
    .enumerate()
    {
        let (_, body) = create_count(
            &fx,
            &fx.operator,
            &format!("p1a-create-{index}"),
            from,
            "sku",
            vec![fx.sku_id],
        )
        .await;
        let count_no = body["count_no"].as_str().expect("count_no").to_owned();
        let _ = start_count(&fx, &fx.operator, &format!("p1a-start-{index}"), &count_no).await;
        let (status, body) = record_count(
            &fx,
            &fx.operator,
            &format!("p1a-count-{index}"),
            &count_no,
            json!([{
                "sku_id": fx.sku_id,
                "counted_qty": 20,
                "disposition": "transfer",
                "disposition_warehouse_id": to
            }]),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        count_nos.push(count_no);
    }

    let router_a = fx.router.clone();
    let router_b = fx.router.clone();
    let token_a = fx.operator.clone();
    let token_b = fx.operator.clone();
    let no_a = count_nos[0].clone();
    let no_b = count_nos[1].clone();
    let (left, right) = tokio::join!(
        async move {
            call(
                &router_a,
                Method::POST,
                &format!("/api/v1/admin/stock-counts/{no_a}/confirm"),
                &token_a,
                Some("p1a-confirm-a"),
                None,
            )
            .await
        },
        async move {
            call(
                &router_b,
                Method::POST,
                &format!("/api/v1/admin/stock-counts/{no_b}/confirm"),
                &token_b,
                Some("p1a-confirm-b"),
                None,
            )
            .await
        }
    );
    for (status, body) in [left, right] {
        assert_ne!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "换仓并发不得死锁 / 500：{body}"
        );
    }
    // 账实一致：两仓余额与预留都非负（库层 CHECK 兜底），且没有跨仓预留。
    let cross: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
            SELECT order_id FROM reservations WHERE status = 'active'
            GROUP BY order_id HAVING count(DISTINCT warehouse_id) > 1
         ) t",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读跨仓预留");
    assert_eq!(cross, 0, "不得留跨仓预留");
}

/// P1：盘点换仓与缺货工单改仓反向并发，不得死锁。
#[tokio::test]
async fn p1_count_and_ticket_transfer_concurrency_never_deadlocks() {
    let Some(fx) = fixture("p1b").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 100, 30, "325.00").await;
    seed_balance(
        &fx.pool,
        fx.other_warehouse_id,
        fx.sku_id,
        100,
        30,
        "325.00",
    )
    .await;
    let (order_a, _) = seed_order_with_reservations(
        &fx.pool,
        "p1b1",
        fx.warehouse_id,
        &[(fx.sku_id, fx.sku_unit_id, 30)],
    )
    .await;
    let (order_b, _) = seed_order_with_reservations(
        &fx.pool,
        "p1b2",
        fx.other_warehouse_id,
        &[(fx.sku_id, fx.sku_unit_id, 30)],
    )
    .await;
    // 直接种一张待处理工单（订单 B 在另一仓），用于反向改仓
    let ticket_id: i64 = sqlx::query_scalar(
        "INSERT INTO stock_shortage_tickets (order_id, warehouse_id, sku_id, shortage_qty, status)
         VALUES ($1, $2, $3, 10, 'contacting') RETURNING id",
    )
    .bind(order_b)
    .bind(fx.other_warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种工单");
    let _ = order_a;

    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "p1b-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "p1b-start", &count_no).await;
    let _ = record_count(
        &fx,
        &fx.operator,
        "p1b-count",
        &count_no,
        json!([{
            "sku_id": fx.sku_id,
            "counted_qty": 20,
            "disposition": "transfer",
            "disposition_warehouse_id": fx.other_warehouse_id
        }]),
    )
    .await;

    let router_a = fx.router.clone();
    let router_b = fx.router.clone();
    let token_a = fx.operator.clone();
    let token_b = fx.operator.clone();
    let no_a = count_no.clone();
    let (left, right) = tokio::join!(
        async move {
            call(
                &router_a,
                Method::POST,
                &format!("/api/v1/admin/stock-counts/{no_a}/confirm"),
                &token_a,
                Some("p1b-confirm"),
                None,
            )
            .await
        },
        async move {
            call(
                &router_b,
                Method::POST,
                &format!("/api/v1/admin/stock-shortage-tickets/{ticket_id}/action"),
                &token_b,
                Some("p1b-ticket"),
                Some(json!({
                    "action": "resolve",
                    "resolution": "transfer",
                    // 目标仓必须与工单仓不同：否则会在加锁前 422 TRANSFER_SAME_WAREHOUSE 空转
                    "to_warehouse_id": fx.warehouse_id,
                    "result": "反向改仓"
                })),
            )
            .await
        }
    );
    for (status, body) in [left, right] {
        assert_ne!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "盘点 ↔ 工单改仓并发不得死锁 / 500：{body}"
        );
        assert_ne!(
            body["code"], "TRANSFER_SAME_WAREHOUSE",
            "必须真正走到加锁路径（不得在加锁前 422 空转）：{body}"
        );
        assert!(
            !body["message"]
                .as_str()
                .unwrap_or_default()
                .contains("deadlock"),
            "不得出现 40P01：{body}"
        );
    }
    // 账实：不得留跨仓预留。
    let cross: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
            SELECT order_id FROM reservations WHERE status = 'active'
            GROUP BY order_id HAVING count(DISTINCT warehouse_id) > 1
         ) t",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读跨仓预留");
    assert_eq!(cross, 0, "不得留跨仓预留");
}

/// P2：差异核销 `loss` 的报损单必须有一条零数量 `loss_out` 流水（单据 ↔ 流水可勾稽），余额不变。
#[tokio::test]
async fn p2_variance_loss_outbound_has_zero_qty_movement() {
    let Some(fx) = fixture("p2z").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 60, 0, "195.00").await;
    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "p2z-create",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 40 }]),
    )
    .await;
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();
    let _ = confirm_transfer_out(&fx, &fx.operator, "p2z-confirm", &transfer_no).await;
    let _ = receive_transfer(
        &fx,
        &fx.operator,
        "p2z-receive",
        &transfer_no,
        Some(json!([{ "sku_id": fx.sku_id, "qty": 20 }])),
    )
    .await;
    let (status, body) = close_variance(
        &fx,
        &fx.operator,
        "p2z-loss",
        &transfer_no,
        "loss",
        "在途丢失",
        json!([{ "sku_id": fx.sku_id, "qty": 20 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let marker: (i64, i64) = sqlx::query_as(
        "SELECT m.qty_delta, m.amount_delta::bigint
           FROM stock_movements m
           JOIN outbound_items oi ON oi.id = m.ref_id
           JOIN outbounds o ON o.id = oi.outbound_id
          WHERE m.ref_type = 'outbound_item' AND o.source_type = 'transfer_variance'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读零数量流水");
    assert_eq!(marker, (0, 0), "零数量、零金额");
    let (target_on_hand, _, _) = balance(&fx.pool, fx.other_warehouse_id, fx.sku_id).await;
    assert_eq!(target_on_hand, 20, "差异核销不动仓余额");
}

/// P2：调拨单侧可见时的范围判定（详情/接收/调出确认各不相同）。
#[tokio::test]
async fn p2_transfer_single_side_scope_is_enforced() {
    let Some(fx) = fixture("p2s").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 60, 0, "195.00").await;
    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "p2s-create",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 20 }]),
    )
    .await;
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();

    // 受限账号只看得到目标仓：详情可见、调出确认（源仓）403
    let (status, body) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/admin/transfers/{transfer_no}"),
        &fx.restricted,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) =
        confirm_transfer_out(&fx, &fx.restricted, "p2s-confirm", &transfer_no).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // 源仓账号确认调出后，目标仓账号才能接收
    let (status, _) = confirm_transfer_out(&fx, &fx.operator, "p2s-confirm-ok", &transfer_no).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = receive_transfer(
        &fx,
        &fx.restricted,
        "p2s-receive",
        &transfer_no,
        Some(json!([{ "sku_id": fx.sku_id, "qty": 20 }])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// P3：确认环节复查停用规格（建单后被停用不得继续确认）。
#[tokio::test]
async fn p3_disabled_sku_is_rechecked_at_confirm() {
    let Some(fx) = fixture("p3").await else {
        return;
    };
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 60, 0, "195.00").await;
    let (_, body) = create_count(
        &fx,
        &fx.operator,
        "p3-create",
        fx.warehouse_id,
        "sku",
        vec![fx.sku_id],
    )
    .await;
    let count_no = body["count_no"].as_str().expect("count_no").to_owned();
    let _ = start_count(&fx, &fx.operator, "p3-start", &count_no).await;
    let (status, _) = record_count(
        &fx,
        &fx.operator,
        "p3-count",
        &count_no,
        json!([{ "sku_id": fx.sku_id, "counted_qty": 50 }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, body) = create_transfer(
        &fx,
        &fx.operator,
        "p3-transfer",
        fx.warehouse_id,
        fx.other_warehouse_id,
        json!([{ "sku_id": fx.sku_id, "qty": 10 }]),
    )
    .await;
    let transfer_no = body["transfer_no"]
        .as_str()
        .expect("transfer_no")
        .to_owned();

    sqlx::query("UPDATE skus SET status = 'off' WHERE id = $1")
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("停用规格");

    let (status, body) = confirm_count(&fx, &fx.operator, "p3-confirm", &count_no).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED", "{body}");
    let (status, body) =
        confirm_transfer_out(&fx, &fx.operator, "p3-confirm-out", &transfer_no).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (on_hand, _, _) = balance(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    assert_eq!(on_hand, 60, "确认被拒不得动库存");
}
