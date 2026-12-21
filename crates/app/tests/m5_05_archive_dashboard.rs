//! M5-05 归档冷表与工作台（真实数据库，U208–U209）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test m5_05_archive_dashboard -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M5-05-pass";

struct Fixture {
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    warehouse_a: i64,
    warehouse_b: i64,
    sku_id: i64,
    sku_unit_id: i64,
    customer_a_id: i64,
    customer_a_user_id: i64,
    customer_b_id: i64,
    customer_b_user_id: i64,
    customer_token: String,
    manager: String,
    manager_cost: String,
    manager_flag: String,
    viewer_cost: String,
    viewer_nocost: String,
    viewer_flag: String,
    viewer_only: String,
    no_perm: String,
    dash_full: String,
    dash_restricted: String,
    dash_restricted_flag: String,
    dash_order_only: String,
    dash_delivery_only: String,
    dash_own: String,
    dash_own_identity_id: i64,
    dash_months: String,
    dash_empty: String,
}

/// 归档批次作用全店旧数据、工作台做业务表只读快照：同一二进制内两条用例串行，避免并发污染。
fn suite_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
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

fn norm_decimal_str(raw: &str) -> String {
    norm_decimal(&Value::String(raw.to_owned()))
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

#[allow(clippy::too_many_arguments)]
async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<&str>,
    can_view_cost: bool,
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
    months_limit: Option<i32>,
    customer_scope: &str,
) -> (String, i64, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, 'all', $4, $5, $6, $7) RETURNING id",
    )
    .bind(format!("M5-05-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(&warehouse_ids)
    .bind(customer_scope)
    .bind(
        permissions
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    )
    .bind(can_view_cost)
    .bind(months_limit)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_05_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_05_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST05{}{suffix}", short_tag(tag)))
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
        .expect("构造登录请求");
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    level_id: i64,
    nanos: i64,
) -> (i64, i64, i64, String) {
    let token = format!("m5-05-c-{suffix}-{tag}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_05_customer_{suffix}_{}", short_tag(tag)))
            .bind(format!("1370{nanos}{suffix}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5KH05{}{suffix}", short_tag(tag)))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status, group_name,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '联系人', $4, 'approved', $5, true, true, now())
         RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("M5-05客户{suffix}{}", short_tag(tag)))
    .bind(format!("1370{nanos}{suffix}"))
    .bind(format!("M5-05分组{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO sessions
           (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种客户会话");
    (customer_id, user_id, identity_id, token)
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_05_archive_dashboard 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let tiny = short_tag(tag).to_owned();
    let nanos: i64 = run_suffix().parse::<i64>().unwrap_or(0);

    let warehouse_a: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M5-05仓A', false) RETURNING id",
    )
    .bind(format!("M5A5A{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库A");
    let warehouse_b: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M5-05仓B', false) RETURNING id",
    )
    .bind(format!("M5A5B{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库B");

    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5-05等级{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种等级");
    let (customer_a_id, customer_a_user_id, _, customer_token) =
        seed_customer(&pool, tag, "a", level_id, nanos).await;
    let (customer_b_id, customer_b_user_id, _, _) =
        seed_customer(&pool, tag, "b", level_id, nanos).await;

    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M5-05类别{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5-05冷表商品', $2, 'on') RETURNING id",
    )
    .bind(format!("M5P5{tiny}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M5S5{tiny}"))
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

    let (manager_login, _, _) = add_staff(
        &pool,
        tag,
        "mg",
        vec!["archive.manage"],
        false,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    // B1：archive.manage 与成本双条件两两组合——全具备（manager_cost）、缺 can_view_cost（manager_flag）、
    // 全缺（manager）。
    let (manager_cost_login, _, _) = add_staff(
        &pool,
        tag,
        "mc",
        vec!["archive.manage", "cost.view"],
        true,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    let (manager_flag_login, _, _) = add_staff(
        &pool,
        tag,
        "mf",
        vec!["archive.manage", "cost.view"],
        false,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    let (viewer_cost_login, _, _) = add_staff(
        &pool,
        tag,
        "vc",
        vec!["archive.view", "cost.view"],
        true,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    let (viewer_nocost_login, _, _) = add_staff(
        &pool,
        tag,
        "vn",
        vec!["archive.view"],
        true,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    let (viewer_flag_login, _, _) = add_staff(
        &pool,
        tag,
        "vf",
        vec!["archive.view", "cost.view"],
        false,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    let (viewer_only_login, _, _) = add_staff(
        &pool,
        tag,
        "vo",
        vec!["archive.view"],
        false,
        true,
        vec![],
        None,
        "all",
    )
    .await;
    let (no_perm_login, _, _) = add_staff(
        &pool,
        tag,
        "np",
        vec!["order.view"],
        false,
        true,
        vec![],
        None,
        "all",
    )
    .await;

    let all_dash_perms = vec![
        "order.view",
        "delivery.manage",
        "after_sale.view",
        "refund.execute",
    ];
    // 工作台夹具仓库范围收窄为本次专属仓 [A, B]，避免共享测试库中其它套件数据干扰断言；
    // 仍保留「限仓 A」「空仓库集合」与「客户归属 own / 近 1 月」组合验证四维裁剪。
    let both_warehouses = vec![warehouse_a, warehouse_b];
    let (dash_full_login, _, _) = add_staff(
        &pool,
        tag,
        "df",
        vec![
            "order.view",
            "delivery.manage",
            "after_sale.view",
            "refund.execute",
            "cost.view",
        ],
        true,
        false,
        both_warehouses.clone(),
        None,
        "all",
    )
    .await;
    let (dash_restricted_login, _, _) = add_staff(
        &pool,
        tag,
        "dr",
        all_dash_perms.clone(),
        true,
        false,
        vec![warehouse_a],
        None,
        "all",
    )
    .await;
    let (dash_restricted_flag_login, _, _) = add_staff(
        &pool,
        tag,
        "dfl",
        vec![
            "order.view",
            "delivery.manage",
            "after_sale.view",
            "refund.execute",
            "cost.view",
        ],
        false,
        false,
        vec![warehouse_a],
        None,
        "all",
    )
    .await;
    let (dash_order_only_login, _, _) = add_staff(
        &pool,
        tag,
        "do",
        vec!["order.view"],
        false,
        false,
        both_warehouses.clone(),
        None,
        "all",
    )
    .await;
    let (dash_delivery_only_login, _, _) = add_staff(
        &pool,
        tag,
        "dd",
        vec!["delivery.manage"],
        false,
        false,
        both_warehouses.clone(),
        None,
        "all",
    )
    .await;
    let (dash_own_login, _, dash_own_identity_id) = add_staff(
        &pool,
        tag,
        "down",
        vec![
            "order.view",
            "delivery.manage",
            "after_sale.view",
            "refund.execute",
        ],
        false,
        false,
        both_warehouses.clone(),
        None,
        "own",
    )
    .await;
    let (dash_months_login, _, _) = add_staff(
        &pool,
        tag,
        "dm",
        vec![
            "order.view",
            "delivery.manage",
            "after_sale.view",
            "refund.execute",
        ],
        false,
        false,
        both_warehouses.clone(),
        Some(1),
        "all",
    )
    .await;
    let (dash_empty_login, _, _) = add_staff(
        &pool,
        tag,
        "de",
        vec!["order.view"],
        false,
        false,
        vec![],
        None,
        "all",
    )
    .await;
    // 客户 A 的归属业务员 = dash_own 的员工身份（用于 customer_scope=own 范围收敛）。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(dash_own_identity_id)
        .bind(customer_a_id)
        .execute(&pool)
        .await
        .expect("设置客户归属业务员");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());

    let manager = staff_login(&router, &manager_login).await;
    let manager_cost = staff_login(&router, &manager_cost_login).await;
    let manager_flag = staff_login(&router, &manager_flag_login).await;
    let viewer_cost = staff_login(&router, &viewer_cost_login).await;
    let viewer_nocost = staff_login(&router, &viewer_nocost_login).await;
    let viewer_flag = staff_login(&router, &viewer_flag_login).await;
    let viewer_only = staff_login(&router, &viewer_only_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;
    let dash_full = staff_login(&router, &dash_full_login).await;
    let dash_restricted = staff_login(&router, &dash_restricted_login).await;
    let dash_restricted_flag = staff_login(&router, &dash_restricted_flag_login).await;
    let dash_order_only = staff_login(&router, &dash_order_only_login).await;
    let dash_delivery_only = staff_login(&router, &dash_delivery_only_login).await;
    let dash_own = staff_login(&router, &dash_own_login).await;
    let dash_months = staff_login(&router, &dash_months_login).await;
    let dash_empty = staff_login(&router, &dash_empty_login).await;

    Fixture {
        pool,
        router,
        state,
        warehouse_a,
        warehouse_b,
        sku_id,
        sku_unit_id,
        customer_a_id,
        customer_a_user_id,
        customer_b_id,
        customer_b_user_id,
        customer_token,
        manager,
        manager_cost,
        manager_flag,
        viewer_cost,
        viewer_nocost,
        viewer_flag,
        viewer_only,
        no_perm,
        dash_full,
        dash_restricted,
        dash_restricted_flag,
        dash_order_only,
        dash_delivery_only,
        dash_own,
        dash_own_identity_id,
        dash_months,
        dash_empty,
    }
}

/// 种一张订单（含报价），返回订单 id；`placed_at` 为 SQL 兼容 UTC 时间字符串。
#[allow(clippy::too_many_arguments)]
async fn seed_order(
    fx: &Fixture,
    order_no: &str,
    customer_id: i64,
    customer_user_id: i64,
    warehouse_id: i64,
    status: &str,
    placed_at: &str,
    goods_cent: i64,
    discount_cent: i64,
    payable_cent: i64,
    paid_cent: i64,
    refunded_cent: i64,
) -> i64 {
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, $3, $4, $5, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_id)
    .bind(warehouse_id)
    .bind(goods_cent)
    .bind(discount_cent)
    .bind(payable_cent)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");
    sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, discount_cent, payable_cent,
            paid_cent, collected_cent, refunded_cent, receiver, receiver_phone,
            receiver_address, placed_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', $6,
                 $7, $8, $9, $10, 0, $11, '收货人', '13800000000', '上海市 M5-05 路', $12::timestamptz)
         RETURNING id",
    )
    .bind(order_no)
    .bind(quote_id)
    .bind(customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .bind(status)
    .bind(goods_cent)
    .bind(discount_cent)
    .bind(payable_cent)
    .bind(paid_cent)
    .bind(refunded_cent)
    .bind(placed_at)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单")
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u208_archive_batches_cold_queries_failure_atomic_and_restore_drill() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m505a{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();

    // 旧订单（超过 24 个月）2 单 + 近期订单 1 单（不归档）；仓库 A 专属，便于冷表精确查询。
    let old1_no = format!("XSOLD1{tiny}");
    let old2_no = format!("XSOLD2{tiny}");
    let recent_no = format!("XSNEW{tiny}");
    let old1 = seed_order(
        &fx,
        &old1_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-10 10:00:00+08",
        1000,
        0,
        1000,
        1000,
        0,
    )
    .await;
    let old2 = seed_order(
        &fx,
        &old2_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-10 11:00:00+08",
        2000,
        0,
        2000,
        2000,
        0,
    )
    .await;
    let recent = seed_order(
        &fx,
        &recent_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2026-12-20 10:00:00+08",
        3000,
        0,
        3000,
        3000,
        0,
    )
    .await;

    // 旧库存流水 2 条（超过 12 个月）+ 近期 1 条；需先有库存余额行（FK）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 11, 0, 22)",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    let old_mv1: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'purchase_in', 10, 2, 20, '2024-01-10 09:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧流水1");
    let old_mv2: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'sale_out', -3, 2, -6, '2024-01-10 10:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧流水2");
    let recent_mv: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'purchase_in', 4, 2, 8, '2026-12-20 09:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种近期流水");

    // 权限：无 archive.manage 403 且不落批次；缺幂等键 422；非法类型 422；archive.view-only 不可创建/列表。
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.no_perm,
        Some(&format!("ar-deny-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 archive.manage 应 403");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.viewer_only,
        Some(&format!("ar-deny2-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仅 archive.view 不可创建");
    let (status, _) = get(&fx.router, "/api/v1/admin/archive-batches", &fx.viewer_only).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仅 archive.view 不可查批次");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.customer_token,
        Some(&format!("ar-cust-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不可创建归档批次");
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不可查看归档批次列表");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        None,
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "缺幂等键应 422");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-bad-{tag}")),
        Some(json!({"archive_type": "unknown"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法归档类型应 422"
    );
    let no_batch: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM archive_batches WHERE batch_no LIKE $1")
            .bind(format!("%{tiny}%"))
            .fetch_one(&fx.pool)
            .await
            .expect("统计批次");
    assert_eq!(no_batch, 0, "被拒请求不得创建批次");

    // 创建订单归档批次：201 pending；同键重放 200 同批次；同键异参 409；同类型活跃批次冲突 409。
    let orders_key = format!("ar-orders-{tag}");
    let (status, created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&orders_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建订单归档批次失败：{created}"
    );
    let orders_batch = created["batch_no"].as_str().expect("batch_no").to_owned();
    assert!(orders_batch.starts_with("AR"), "批次号应以 AR 开头");
    assert_eq!(created["archive_type"], "orders");
    assert_eq!(created["retention_months"], 24);
    assert_eq!(created["status"], "pending");
    assert_eq!(created["row_count"], 0);
    // B1：manager 缺 cost.view 且 can_view_cost=false，创建响应不得返回成本值。
    assert_eq!(created["cost_visible"], false);
    assert!(
        created["cost_total"].is_null(),
        "无成本权限不得返回 cost_total"
    );
    assert!(created["processing_at"].is_null(), "pending 批次未认领");
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不可查看归档批次详情");
    assert_eq!(
        audit_count(&fx, "archive.batch_created", "batch_no", &orders_batch).await,
        1
    );
    let (status, replayed) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&orders_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replayed}");
    assert_eq!(replayed["batch_no"], orders_batch);
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&orders_key),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409");
    let (status, active_conflict) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-orders-dup-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同类型活跃批次冲突应 409：{active_conflict}"
    );
    assert_eq!(active_conflict["current_status"], "pending");
    assert_eq!(active_conflict["allowed_actions"], json!([]));

    let (status, pending_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批次详情失败：{pending_detail}");
    assert_eq!(pending_detail["status"], "pending");
    assert!(pending_detail["cutoff_at"].is_string());

    // worker 执行：复制冷表 + 按本批 batch_id 校验一致 → completed。
    let processed = fx
        .state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker");
    assert!(processed >= 1, "应至少处理 1 个归档批次");
    let (status, done) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "完成后详情失败：{done}");
    assert_eq!(done["status"], "completed");
    assert!(done["started_at"].is_string());
    assert!(done["processing_at"].is_string(), "认领时间应保留");
    assert!(done["finished_at"].is_string());
    assert!(done["error"].is_null());
    let orders_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&orders_batch)
            .fetch_one(&fx.pool)
            .await
            .expect("查订单批次 id");
    // P2-2：台账只统计本批 batch_id 新写入的冷行（不按 cutoff 全量累计）。
    let (batch_cold_count, batch_cold_paid): (i64, i64) = sqlx::query_as(
        "SELECT count(*)::bigint, COALESCE(SUM(paid_cent), 0)::bigint
           FROM archived_orders WHERE batch_id = $1",
    )
    .bind(orders_batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("统计本批冷表订单");
    assert_eq!(done["row_count"], batch_cold_count);
    assert_eq!(done["amount_cent"], batch_cold_paid);
    assert!(
        batch_cold_count >= 2,
        "本批至少应写入本次 2 张旧订单：{batch_cold_count}"
    );
    let captured_old: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_orders
          WHERE batch_id = $1 AND order_no IN ($2, $3)",
    )
    .bind(orders_batch_id)
    .bind(&old1_no)
    .bind(&old2_no)
    .fetch_one(&fx.pool)
    .await
    .expect("查本批捕获的旧订单");
    assert_eq!(captured_old, 2, "本批应捕获 2 张旧订单");
    // B1：manager（archive.manage-only，无 cost.view 且 can_view_cost=false）成本隐藏。
    assert_eq!(done["cost_visible"], false);
    assert!(
        done["cost_total"].is_null(),
        "无成本权限不得返回 cost_total"
    );
    // B1 正负例：双条件全满足可见；有 cost.view 但 can_view_cost=false 仍隐藏。
    let (status, done_cost) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch}"),
        &fx.manager_cost,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "成本可见账号详情失败：{done_cost}");
    assert_eq!(done_cost["cost_visible"], true);
    assert_eq!(norm_decimal(&done_cost["cost_total"]), "0");
    let (status, done_flag) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch}"),
        &fx.manager_flag,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "can_view_cost=false 详情失败：{done_flag}"
    );
    assert_eq!(done_flag["cost_visible"], false);
    assert!(
        done_flag["cost_total"].is_null(),
        "can_view_cost=false 不得返回 cost_total"
    );
    assert_eq!(
        audit_count(&fx, "archive.batch_completed", "batch_no", &orders_batch).await,
        1
    );

    // 冷表含本次 2 张旧订单且不含近期订单；热表保留全部订单（不删除）。
    let cold_old_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_orders
          WHERE warehouse_id = $1 AND order_no IN ($2, $3)",
    )
    .bind(fx.warehouse_a)
    .bind(&old1_no)
    .bind(&old2_no)
    .fetch_one(&fx.pool)
    .await
    .expect("查旧订单冷行");
    assert_eq!(cold_old_count, 2);
    let cold_recent: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM archived_orders WHERE order_no = $1")
            .bind(&recent_no)
            .fetch_one(&fx.pool)
            .await
            .expect("查近期订单冷行");
    assert_eq!(cold_recent, 0, "未到期订单不得进入冷表");
    let hot_orders: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM orders WHERE id IN ($1, $2, $3)")
            .bind(old1)
            .bind(old2)
            .bind(recent)
            .fetch_one(&fx.pool)
            .await
            .expect("查热表订单");
    assert_eq!(hot_orders, 3, "归档不得删除热表数据");
    // 本批冷表自包含快照与归档时热表逐字段一致（P2-2：只比对本批 batch_id，不按全表）。
    let mismatch: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_orders a
           JOIN orders o ON o.id = a.order_id
           LEFT JOIN customers c ON c.id = o.customer_id
           LEFT JOIN warehouses w ON w.id = o.warehouse_id
          WHERE a.batch_id = $1
            AND (a.order_no <> o.order_no
             OR a.customer_name <> COALESCE(c.company_name, '')
             OR a.paid_cent <> o.paid_cent
             OR a.payable_cent <> o.payable_cent
             OR a.refunded_cent <> o.refunded_cent
             OR a.placed_at <> o.placed_at
             OR a.warehouse_code <> COALESCE(w.code, ''))",
    )
    .bind(orders_batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("本批冷表逐字段比对");
    assert_eq!(mismatch, 0, "本批冷表快照应与归档时热表逐字段一致");

    // 冷表查询（archive.view）：缺 from/to 422；显式区间 + 仓库过滤返回本次 2 张旧订单；
    // archive.manage-only 不可查冷表；无权限 403。
    let (status, missing) = get(
        &fx.router,
        "/api/v1/admin/archive-orders?warehouse_id=1",
        &fx.viewer_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺 from/to 应 422：{missing}"
    );
    assert!(
        missing["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|detail| detail["field"] == "from"),
        "422 details 应定位 from：{missing}"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/archive-orders?from=2024-01-01&to=2024-01-31",
        &fx.manager,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅 archive.manage 不可查冷表"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/archive-orders?from=2024-01-01&to=2024-01-31",
        &fx.no_perm,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 archive.view 应 403");
    let (status, cold_orders) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/archive-orders?from=2024-01-01&to=2024-01-31&warehouse_id={}",
            fx.warehouse_a
        ),
        &fx.viewer_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "订单冷表查询失败：{cold_orders}");
    assert_eq!(cold_orders["page"]["total"], 2);
    assert_eq!(cold_orders["items"].as_array().expect("items").len(), 2);
    let order_nos: Vec<String> = cold_orders["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["order_no"].as_str().expect("order_no").to_owned())
        .collect();
    assert!(order_nos.contains(&old1_no));
    assert!(order_nos.contains(&old2_no));
    assert!(!order_nos.contains(&recent_no));

    // 库存流水归档批次：12 个月保留期；worker 后 completed，本批冷行与源表行数/数量/金额一致。
    // B1 正例：创建者具备 archive.manage + cost.view + can_view_cost=true，创建响应返回成本（pending 为 0）。
    let stock_key = format!("ar-stock-{tag}");
    let (status, stock_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager_cost,
        Some(&stock_key),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建库存归档批次失败：{stock_created}"
    );
    let stock_batch = stock_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    assert_eq!(stock_created["retention_months"], 12);
    assert_eq!(stock_created["status"], "pending");
    assert_eq!(stock_created["cost_visible"], true, "成本双条件满足应可见");
    assert_eq!(norm_decimal(&stock_created["cost_total"]), "0");
    assert!(stock_created["processing_at"].is_null());
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（库存）");
    let (status, stock_done) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{stock_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "库存批次详情失败：{stock_done}");
    assert_eq!(stock_done["status"], "completed");
    // B1 负例：manager（无 cost.view 且 can_view_cost=false）看不到库存成本合计。
    assert_eq!(stock_done["cost_visible"], false);
    assert!(
        stock_done["cost_total"].is_null(),
        "仅 archive.manage 的账号不得返回 cost_total"
    );
    let stock_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&stock_batch)
            .fetch_one(&fx.pool)
            .await
            .expect("查库存批次 id");
    // P2-2：台账只统计本批 batch_id 新写入的冷行。
    let (batch_mv_count, batch_mv_qty, batch_mv_amount): (i64, i64, String) = sqlx::query_as(
        "SELECT count(*)::bigint, COALESCE(SUM(qty_delta), 0)::bigint,
                COALESCE(SUM(amount_delta), 0)::text
           FROM archived_stock_movements WHERE batch_id = $1",
    )
    .bind(stock_batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("统计本批冷表流水");
    assert_eq!(stock_done["row_count"], batch_mv_count);
    assert_eq!(stock_done["qty_total"], batch_mv_qty);
    assert_eq!(stock_done["amount_cent"], 0);
    assert_eq!(
        audit_count(&fx, "archive.batch_completed", "batch_no", &stock_batch).await,
        1
    );
    // B1 正例：双条件全满足的 manager_cost 在详情/列表可见成本合计；
    // 缺 can_view_cost（manager_flag）仍为 null。
    let (status, stock_done_cost) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{stock_batch}"),
        &fx.manager_cost,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "库存成本详情失败：{stock_done_cost}"
    );
    assert_eq!(stock_done_cost["cost_visible"], true);
    assert_eq!(
        norm_decimal(&stock_done_cost["cost_total"]),
        norm_decimal_str(&batch_mv_amount)
    );
    let (status, stock_done_flag) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{stock_batch}"),
        &fx.manager_flag,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "库存无成本详情失败：{stock_done_flag}"
    );
    assert_eq!(stock_done_flag["cost_visible"], false);
    assert!(
        stock_done_flag["cost_total"].is_null(),
        "cost.view 有但 can_view_cost=false 不得返回 cost_total"
    );
    for (label, token, visible) in [
        ("缺 cost.view", &fx.manager, false),
        ("can_view_cost=false", &fx.manager_flag, false),
        ("双条件满足", &fx.manager_cost, true),
    ] {
        let (status, stock_list) = get(
            &fx.router,
            "/api/v1/admin/archive-batches?archive_type=stock&status=completed&page_size=100",
            token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{label} 批次列表失败：{stock_list}");
        let row = stock_list["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["batch_no"] == stock_batch.as_str())
            .unwrap_or_else(|| panic!("{label} 列表缺少库存批次：{stock_list}"));
        assert_eq!(row["cost_visible"], visible, "{label}");
        if visible {
            assert_eq!(
                norm_decimal(&row["cost_total"]),
                norm_decimal_str(&batch_mv_amount),
                "{label} 列表应返回成本合计"
            );
        } else {
            assert!(row["cost_total"].is_null(), "{label} 列表不得返回成本合计");
        }
    }
    let cold_mv_old: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_stock_movements
          WHERE movement_id IN ($1, $2)",
    )
    .bind(old_mv1)
    .bind(old_mv2)
    .fetch_one(&fx.pool)
    .await
    .expect("查旧流水冷行");
    assert_eq!(cold_mv_old, 2);
    let cold_mv_recent: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_stock_movements WHERE movement_id = $1",
    )
    .bind(recent_mv)
    .fetch_one(&fx.pool)
    .await
    .expect("查近期流水冷行");
    assert_eq!(cold_mv_recent, 0, "未到期流水不得进入冷表");
    let hot_mvs: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM stock_movements WHERE id IN ($1, $2, $3)")
            .bind(old_mv1)
            .bind(old_mv2)
            .bind(recent_mv)
            .fetch_one(&fx.pool)
            .await
            .expect("查热表流水");
    assert_eq!(hot_mvs, 3, "归档不得删除热表流水");

    // 库存流水冷表查询与成本双条件。
    let stock_uri = format!(
        "/api/v1/admin/archive-stock?from=2024-01-01&to=2024-01-31&warehouse_id={}",
        fx.warehouse_a
    );
    let (status, stock_cost) = get(&fx.router, &stock_uri, &fx.viewer_cost).await;
    assert_eq!(status, StatusCode::OK, "库存冷表查询失败：{stock_cost}");
    assert_eq!(stock_cost["cost_visible"], true);
    assert_eq!(stock_cost["page"]["total"], 2);
    let amounts: Vec<String> = stock_cost["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| norm_decimal(&item["amount_delta"]))
        .collect();
    assert!(amounts.contains(&"20".to_owned()));
    assert!(amounts.contains(&"-6".to_owned()));
    for (label, token) in [
        ("缺 cost.view", &fx.viewer_nocost),
        ("can_view_cost=false", &fx.viewer_flag),
    ] {
        let (status, hidden) = get(&fx.router, &stock_uri, token).await;
        assert_eq!(status, StatusCode::OK, "{label} 查询失败：{hidden}");
        assert_eq!(hidden["cost_visible"], false, "{label}");
        assert!(
            hidden["items"][0]["unit_cost"].is_null(),
            "{label} unit_cost 应为 null"
        );
        assert!(
            hidden["items"][0]["amount_delta"].is_null(),
            "{label} amount_delta 应为 null"
        );
        assert!(
            hidden["items"][0]["qty_delta"].is_number(),
            "{label} 数量字段仍返回"
        );
    }

    // 失败批次不半写（P2-2）：先建失败探针批次并取其 batch_id，再预置一条属于该批、同 order_id
    // 但金额不一致的冷行；worker 只按本批 batch_id 校验，发现错配 → 整体回滚本批冷表写入、
    // 批次 failed、终态审计。不修改热表 orders 对齐（冷表不可变 + 热表可变是正常业务现实）。
    let extra_no = format!("XSEXTRA{tiny}");
    let extra_id = seed_order(
        &fx,
        &extra_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-11 10:00:00+08",
        1234,
        0,
        1234,
        1234,
        0,
    )
    .await;
    let (status, fail_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-fail-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建失败探针批次：{fail_created}"
    );
    let fail_batch = fail_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    let fail_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&fail_batch)
            .fetch_one(&fx.pool)
            .await
            .expect("查失败探针批次 id");
    sqlx::query(
        "INSERT INTO archived_orders
           (order_id, order_no, customer_id, customer_name, warehouse_id, warehouse_code,
            warehouse_name, status, payment_method, goods_amount_cent, discount_cent,
            payable_cent, paid_cent, collected_cent, refunded_cent, placed_at, batch_id)
         VALUES ($1, $2, $3, $4, $5, $6, 'M5-05仓A', 'completed', 'online',
                 1234, 0, 1234, 999, 0, 0, '2024-01-11 10:00:00+08'::timestamptz, $7)",
    )
    .bind(extra_id)
    .bind(&extra_no)
    .bind(fx.customer_a_id)
    .bind(format!("M5-05客户a{tiny}"))
    .bind(fx.warehouse_a)
    .bind(format!("M5A5A{tiny}"))
    .bind(fail_batch_id)
    .execute(&fx.pool)
    .await
    .expect("种本批冷表脏行");
    let cold_before: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM archived_orders")
        .fetch_one(&fx.pool)
        .await
        .expect("统计冷表行数");
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（失败批次）");
    let (status, failed_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{fail_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "失败批次详情：{failed_detail}");
    assert_eq!(failed_detail["status"], "failed");
    assert!(
        failed_detail["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "失败批次应带非空 error：{failed_detail}"
    );
    assert!(failed_detail["finished_at"].is_string());
    assert!(
        failed_detail["processing_at"].is_null(),
        "失败后应清空处理时间"
    );
    assert_eq!(failed_detail["row_count"], 0);
    let cold_after: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM archived_orders")
        .fetch_one(&fx.pool)
        .await
        .expect("统计失败后冷表行数");
    assert_eq!(cold_after, cold_before, "失败批次不得留下部分冷表写入");
    assert_eq!(
        audit_count(&fx, "archive.batch_failed", "batch_no", &fail_batch).await,
        1,
        "失败批次应写终态审计 archive.batch_failed"
    );
    let extra_cold: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_orders WHERE order_id = $1 AND paid_cent = 1234",
    )
    .bind(extra_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查冲突订单冷行");
    assert_eq!(extra_cold, 0, "失败批次不得覆盖或补写脏行");
    let probe_row: (i64, i64) =
        sqlx::query_as("SELECT paid_cent, batch_id FROM archived_orders WHERE order_id = $1")
            .bind(extra_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查探针脏行");
    assert_eq!(
        probe_row,
        (999, fail_batch_id),
        "探针脏行保持原样且归属失败批次"
    );

    // 批次列表（archive.manage）：类型/状态筛选与分页。
    let (status, listed) = get(
        &fx.router,
        "/api/v1/admin/archive-batches?archive_type=orders&status=completed",
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批次列表失败：{listed}");
    assert!(
        listed["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["batch_no"] == orders_batch.as_str()),
        "列表应包含已完成订单批次"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/archive-batches/AR-NOT-EXIST",
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在批次应 404");
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u208b_archive_reclaim_and_manual_cancel() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m505c{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();

    // 旧订单 2 张 + 旧库存流水 1 条。
    let old1_no = format!("XSRC1{tiny}");
    let old2_no = format!("XSRC2{tiny}");
    seed_order(
        &fx,
        &old1_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-10 10:00:00+08",
        1000,
        0,
        1000,
        1000,
        0,
    )
    .await;
    seed_order(
        &fx,
        &old2_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-11 10:00:00+08",
        2000,
        0,
        2000,
        2000,
        0,
    )
    .await;
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 10, 0, 20)",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    let old_mv: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'purchase_in', 10, 2, 20, '2024-01-10 09:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧流水");

    // P2-1 超时回收：pending 批次模拟进程崩溃后停留在 running（processing_at 超过 2 小时），
    // B1 负例：创建者缺 can_view_cost，创建响应 cost_total=null。
    let reclaim_key = format!("ar-reclaim-{tag}");
    let (status, reclaim_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager_flag,
        Some(&reclaim_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建回收探针批次失败：{reclaim_created}"
    );
    assert_eq!(reclaim_created["cost_visible"], false);
    assert!(
        reclaim_created["cost_total"].is_null(),
        "缺 can_view_cost 时创建响应不得返回 cost_total"
    );
    let reclaim_batch = reclaim_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    let reclaim_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&reclaim_batch)
            .fetch_one(&fx.pool)
            .await
            .expect("查回收探针批次 id");
    sqlx::query(
        "UPDATE archive_batches
            SET status = 'running', started_at = now() - interval '2 hours',
                processing_at = now() - interval '2 hours', updated_at = now()
          WHERE id = $1",
    )
    .bind(reclaim_batch_id)
    .execute(&fx.pool)
    .await
    .expect("模拟崩溃 running 批次");
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（回收）");
    let (status, reclaimed_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{reclaim_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回收批次详情：{reclaimed_detail}");
    assert_eq!(reclaimed_detail["status"], "failed");
    assert!(
        reclaimed_detail["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "超时回收应带非空 error：{reclaimed_detail}"
    );
    assert!(reclaimed_detail["finished_at"].is_string());
    assert!(
        reclaimed_detail["processing_at"].is_null(),
        "回收后应清空 processing_at"
    );
    assert_eq!(reclaimed_detail["row_count"], 0);
    assert_eq!(
        audit_count(&fx, "archive.reclaimed", "batch_no", &reclaim_batch).await,
        1,
        "超时回收应写审计 archive.reclaimed"
    );
    let reclaimed_cold_rows: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM archived_orders WHERE batch_id = $1")
            .bind(reclaim_batch_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查回收批次冷行");
    assert_eq!(reclaimed_cold_rows, 0, "回收批次不得半写冷表");
    assert_eq!(
        audit_count(&fx, "archive.batch_failed", "batch_no", &reclaim_batch).await,
        0,
        "超时回收不是执行失败，不写 batch_failed"
    );

    // 崩溃/超时后能再建同类型批次（failed 不占活跃唯一槽位），并可正常完成。
    let after_reclaim_key = format!("ar-after-reclaim-{tag}");
    let (status, after_reclaim_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&after_reclaim_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "超时回收后应能再建同类型批次：{after_reclaim_created}"
    );
    let after_reclaim_batch = after_reclaim_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（回收后新批次）");
    let (status, after_reclaim_done) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{after_reclaim_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "回收后新批次详情：{after_reclaim_done}"
    );
    assert_eq!(
        after_reclaim_done["status"], "completed",
        "回收后新批次应完成：{after_reclaim_done}"
    );
    let after_reclaim_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&after_reclaim_batch)
            .fetch_one(&fx.pool)
            .await
            .expect("查回收后批次 id");
    let after_reclaim_cold: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_orders
          WHERE batch_id = $1 AND order_no IN ($2, $3)",
    )
    .bind(after_reclaim_batch_id)
    .bind(&old1_no)
    .bind(&old2_no)
    .fetch_one(&fx.pool)
    .await
    .expect("查回收后批次冷行");
    assert_eq!(after_reclaim_cold, 2, "新批次应捕获旧订单");

    // P2-1 手工取消（pending）：缺键 422、无权限 403（viewer/客户）、200 置 failed、同键重放 200、
    // 终态再取消 409 平铺 current_status、不存在 404、审计 archive.batch_cancelled。
    let cancel_stock_key = format!("ar-cancel-stock-{tag}");
    let (status, cancel_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager_cost,
        Some(&cancel_stock_key),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建待取消库存批次失败：{cancel_created}"
    );
    assert_eq!(cancel_created["cost_visible"], true);
    let cancel_batch = cancel_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    let cancel_uri = format!("/api/v1/admin/archive-batches/{cancel_batch}/cancel");
    let (status, _) = post(&fx.router, &cancel_uri, &fx.manager, None, None).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "取消缺幂等键应 422"
    );
    let (status, _) = post(
        &fx.router,
        &cancel_uri,
        &fx.viewer_only,
        Some(&format!("cancel-deny-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅 archive.view 不可取消批次"
    );
    let (status, _) = post(
        &fx.router,
        &cancel_uri,
        &fx.customer_token,
        Some(&format!("cancel-cust-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不可取消批次");
    let cancel_key = format!("cancel-key-{tag}");
    let (status, cancelled) = post(
        &fx.router,
        &cancel_uri,
        &fx.manager,
        Some(&cancel_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "手工取消失败：{cancelled}");
    assert_eq!(cancelled["batch_no"], cancel_batch.as_str());
    assert_eq!(cancelled["status"], "failed");
    assert_eq!(cancelled["error"], "手工取消归档批次");
    assert!(cancelled["finished_at"].is_string());
    assert!(cancelled["processing_at"].is_null());
    assert_eq!(cancelled["cost_visible"], false);
    assert!(cancelled["cost_total"].is_null());
    let (status, replayed_cancel) = post(
        &fx.router,
        &cancel_uri,
        &fx.manager,
        Some(&cancel_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replayed_cancel}");
    assert_eq!(replayed_cancel["status"], "failed");
    assert_eq!(replayed_cancel["error"], "手工取消归档批次");
    let (status, conflict_cancel) = post(
        &fx.router,
        &cancel_uri,
        &fx.manager,
        Some(&format!("cancel-key2-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "终态再取消应 409：{conflict_cancel}"
    );
    assert_eq!(conflict_cancel["current_status"], "failed");
    assert_eq!(conflict_cancel["allowed_actions"], json!([]));
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/AR-NOT-EXIST-{tiny}/cancel"),
        &fx.manager,
        Some(&format!("cancel-404-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "取消不存在批次应 404");
    assert_eq!(
        audit_count(&fx, "archive.batch_cancelled", "batch_no", &cancel_batch).await,
        1,
        "手工取消应写审计 archive.batch_cancelled"
    );

    // 手工取消 pending 后同类型可再建并完成（failed 不占槽位）。
    let next_stock_key = format!("ar-stock-next-{tag}");
    let (status, next_stock_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&next_stock_key),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "取消后应能再建同类型库存批次：{next_stock_created}"
    );
    let next_stock_batch = next_stock_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（取消后新库存批次）");
    let (status, next_stock_done) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{next_stock_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "取消后新库存批次详情：{next_stock_done}"
    );
    assert_eq!(next_stock_done["status"], "completed");
    let next_stock_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&next_stock_batch)
            .fetch_one(&fx.pool)
            .await
            .expect("查取消后库存批次 id");
    let next_stock_cold: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_stock_movements
          WHERE batch_id = $1 AND movement_id = $2",
    )
    .bind(next_stock_batch_id)
    .bind(old_mv)
    .fetch_one(&fx.pool)
    .await
    .expect("查取消后库存冷行");
    assert_eq!(next_stock_cold, 1, "新库存批次应捕获旧流水");

    // 手工取消 running 批次：置 failed、清 processing_at、释放槽位。
    let running_key = format!("ar-cancel-running-{tag}");
    let (status, running_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&running_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建 running 取消探针失败：{running_created}"
    );
    let running_batch = running_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    sqlx::query(
        "UPDATE archive_batches
            SET status = 'running', started_at = now(), processing_at = now(), updated_at = now()
          WHERE batch_no = $1",
    )
    .bind(&running_batch)
    .execute(&fx.pool)
    .await
    .expect("置 running");
    let (status, running_cancelled) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{running_batch}/cancel"),
        &fx.manager,
        Some(&format!("cancel-running-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "取消 running 批次失败：{running_cancelled}"
    );
    assert_eq!(running_cancelled["status"], "failed");
    assert_eq!(running_cancelled["error"], "手工取消归档批次");
    assert!(running_cancelled["processing_at"].is_null());
    assert!(running_cancelled["finished_at"].is_string());
    assert_eq!(
        audit_count(&fx, "archive.batch_cancelled", "batch_no", &running_batch).await,
        1
    );
    let running_next_key = format!("ar-cancel-running-next-{tag}");
    let (status, running_next_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&running_next_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "取消 running 后应能再建同类型批次：{running_next_created}"
    );
    let running_next_batch = running_next_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    // 收尾取消掉该 pending 批次，避免影响后续用例。
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{running_next_batch}/cancel"),
        &fx.manager,
        Some(&format!("cancel-running-next-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 超时阈值可配：processing_at 仅过去 120 秒时，默认 600 秒不回收；策略改为 60 秒才回收。
    let threshold_key = format!("ar-threshold-{tag}");
    let (status, threshold_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&threshold_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建阈值探针批次失败：{threshold_created}"
    );
    let threshold_batch = threshold_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    sqlx::query(
        "UPDATE archive_batches
            SET status = 'running', started_at = now() - interval '120 seconds',
                processing_at = now() - interval '120 seconds', updated_at = now()
          WHERE batch_no = $1",
    )
    .bind(&threshold_batch)
    .execute(&fx.pool)
    .await
    .expect("置 120 秒前 running");
    let _ = fx
        .state
        .archive_center_workflow()
        .reclaim_stale_archive_batches(10)
        .await
        .expect("默认阈值回收");
    let (status, still_running) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{threshold_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        still_running["status"], "running",
        "默认 600 秒阈值不得回收 120 秒前的 running：{still_running}"
    );
    let custom = fx.state.archive_center_workflow().with_archive_policy(60);
    let reclaimed = custom
        .reclaim_stale_archive_batches(10)
        .await
        .expect("60 秒阈值回收");
    assert!(reclaimed >= 1, "60 秒阈值应回收超时批次");
    let (status, threshold_reclaimed) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{threshold_batch}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        threshold_reclaimed["status"], "failed",
        "策略 60 秒应回收 120 秒前的 running：{threshold_reclaimed}"
    );
    assert!(threshold_reclaimed["processing_at"].is_null());
    assert_eq!(
        audit_count(&fx, "archive.reclaimed", "batch_no", &threshold_batch).await,
        1
    );
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u208c_archive_next_batch_after_rename_and_order_changes() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m505d{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();
    let product_id: i64 = sqlx::query_scalar("SELECT product_id FROM skus WHERE id = $1")
        .bind(fx.sku_id)
        .fetch_one(&fx.pool)
        .await
        .expect("查商品 id");

    let old_customer_name = format!("M5-05客户a{tiny}");
    let old_warehouse_name = "M5-05仓A".to_owned();
    let old_warehouse_code = format!("M5A5A{tiny}");
    let old_product_name = "M5-05冷表商品".to_owned();
    let old_sku_code = format!("M5S5{tiny}");
    let new_customer_name = format!("M5-05改名客户{tiny}");
    let new_warehouse_name = format!("M5-05改名仓A{tiny}");
    let new_warehouse_code = format!("M5N5{tiny}");
    let new_product_name = format!("M5-05改名商品{tiny}");
    let new_sku_code = format!("M5S5N{tiny}");

    let old1_no = format!("XSRN1{tiny}");
    let old1_id = seed_order(
        &fx,
        &old1_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-10 10:00:00+08",
        1000,
        0,
        1000,
        1000,
        0,
    )
    .await;
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 10, 0, 20)",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    let old_mv: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'purchase_in', 10, 2, 20, '2024-01-10 09:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧流水");

    // 首批归档（订单 + 库存）完成：冷表保存当时名称/金额快照。
    let (status, orders_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-rename-orders1-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "首批订单批次：{orders_created}"
    );
    let orders_batch1 = orders_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（首批订单）");
    let (status, orders_done1) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch1}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(orders_done1["status"], "completed");
    let orders_batch1_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&orders_batch1)
            .fetch_one(&fx.pool)
            .await
            .expect("查首批订单批次 id");
    let first_cold: (String, String, String, i64, String, String) = sqlx::query_as(
        "SELECT customer_name, warehouse_name, warehouse_code, paid_cent, status, payment_method
           FROM archived_orders WHERE order_id = $1 AND batch_id = $2",
    )
    .bind(old1_id)
    .bind(orders_batch1_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查首批订单冷行");
    assert_eq!(
        first_cold,
        (
            old_customer_name.clone(),
            old_warehouse_name.clone(),
            old_warehouse_code.clone(),
            1000,
            "completed".to_owned(),
            "online".to_owned()
        )
    );

    let (status, stock_created) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-rename-stock1-{tag}")),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "首批库存批次：{stock_created}");
    let stock_batch1 = stock_created["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（首批库存）");
    let (status, stock_done1) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{stock_batch1}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stock_done1["status"], "completed");
    let stock_batch1_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&stock_batch1)
            .fetch_one(&fx.pool)
            .await
            .expect("查首批库存批次 id");
    let first_mv: (String, String, i64) = sqlx::query_as(
        "SELECT product_name, sku_code, qty_delta
           FROM archived_stock_movements WHERE movement_id = $1 AND batch_id = $2",
    )
    .bind(old_mv)
    .bind(stock_batch1_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查首批库存冷行");
    assert_eq!(first_mv.0, old_product_name);
    assert_eq!(first_mv.1, old_sku_code);
    assert_eq!(first_mv.2, 10);

    // 归档后正常业务变化：客户/仓库/商品/规格改名，旧订单退款/关闭，旧流水之后新增新流水，新订单下单。
    sqlx::query("UPDATE customers SET company_name = $1 WHERE id = $2")
        .bind(&new_customer_name)
        .bind(fx.customer_a_id)
        .execute(&fx.pool)
        .await
        .expect("客户改名");
    sqlx::query("UPDATE warehouses SET name = $1, code = $2 WHERE id = $3")
        .bind(&new_warehouse_name)
        .bind(&new_warehouse_code)
        .bind(fx.warehouse_a)
        .execute(&fx.pool)
        .await
        .expect("仓库改名");
    sqlx::query("UPDATE products SET name = $1 WHERE id = $2")
        .bind(&new_product_name)
        .bind(product_id)
        .execute(&fx.pool)
        .await
        .expect("商品改名");
    sqlx::query("UPDATE skus SET code = $1 WHERE id = $2")
        .bind(&new_sku_code)
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("规格改码");
    sqlx::query(
        "UPDATE orders
            SET paid_cent = 800, payment_method = 'cod', status = 'closed',
                closed_reason = 'cancelled_after_outbound', refunded_cent = 200
          WHERE id = $1",
    )
    .bind(old1_id)
    .execute(&fx.pool)
    .await
    .expect("旧订单正常变化");

    let old2_no = format!("XSRN2{tiny}");
    let old2_id = seed_order(
        &fx,
        &old2_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "completed",
        "2024-01-12 10:00:00+08",
        2222,
        0,
        2222,
        2222,
        0,
    )
    .await;
    let new_mv: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'purchase_in', 5, 3, 15, '2024-01-12 09:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_a)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种新流水");

    // 下一批订单归档：仍成功（不因旧冷行与热表现状不同而失败），新冷行带新名称快照，旧冷行保持原快照。
    let (status, orders_created2) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-rename-orders2-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "改名/改单后再建下一批订单应成功：{orders_created2}"
    );
    let orders_batch2 = orders_created2["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（下一批订单）");
    let (status, orders_done2) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch2}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        orders_done2["status"], "completed",
        "改名/改单后下一批订单应完成：{orders_done2}"
    );
    assert!(orders_done2["error"].is_null());
    let orders_batch2_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&orders_batch2)
            .fetch_one(&fx.pool)
            .await
            .expect("查下一批订单批次 id");
    let batch2_count: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM archived_orders WHERE batch_id = $1")
            .bind(orders_batch2_id)
            .fetch_one(&fx.pool)
            .await
            .expect("统计下一批冷行");
    assert_eq!(orders_done2["row_count"], batch2_count);
    assert!(batch2_count >= 1);
    let old1_new_batch: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_orders WHERE batch_id = $1 AND order_id = $2",
    )
    .bind(orders_batch2_id)
    .bind(old1_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查旧订单是否重复入下一批");
    assert_eq!(old1_new_batch, 0, "已归档旧订单不得重复归属下一批");
    let new_cold: (String, String, String, i64) = sqlx::query_as(
        "SELECT customer_name, warehouse_name, warehouse_code, paid_cent
           FROM archived_orders WHERE batch_id = $1 AND order_id = $2",
    )
    .bind(orders_batch2_id)
    .bind(old2_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查下一批新冷行");
    assert_eq!(
        new_cold,
        (
            new_customer_name.clone(),
            new_warehouse_name.clone(),
            new_warehouse_code.clone(),
            2222
        ),
        "新冷行应捕获改名后的名称"
    );
    let old_cold_after: (String, String, i64, String, String) = sqlx::query_as(
        "SELECT customer_name, warehouse_name, paid_cent, status, payment_method
           FROM archived_orders WHERE order_id = $1",
    )
    .bind(old1_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查旧冷行保持原快照");
    assert_eq!(
        old_cold_after,
        (
            old_customer_name.clone(),
            old_warehouse_name.clone(),
            1000,
            "completed".to_owned(),
            "online".to_owned()
        ),
        "旧冷行是不可变历史快照，不得被热表变化改写"
    );
    let hot_changed: (i64, String, String) =
        sqlx::query_as("SELECT paid_cent, status, payment_method FROM orders WHERE id = $1")
            .bind(old1_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查热表旧订单已变化");
    assert_eq!(hot_changed, (800, "closed".to_owned(), "cod".to_owned()));

    // 下一批库存归档：同样成功；新冷行捕获改名后的商品/规格，旧冷行保持原快照。
    let (status, stock_created2) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.manager,
        Some(&format!("ar-rename-stock2-{tag}")),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "改名后再建下一批库存应成功：{stock_created2}"
    );
    let stock_batch2 = stock_created2["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（下一批库存）");
    let (status, stock_done2) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{stock_batch2}"),
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        stock_done2["status"], "completed",
        "改名后下一批库存应完成：{stock_done2}"
    );
    let stock_batch2_id: i64 =
        sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
            .bind(&stock_batch2)
            .fetch_one(&fx.pool)
            .await
            .expect("查下一批库存批次 id");
    let stock2_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_stock_movements WHERE batch_id = $1",
    )
    .bind(stock_batch2_id)
    .fetch_one(&fx.pool)
    .await
    .expect("统计下一批库存冷行");
    assert_eq!(stock_done2["row_count"], stock2_count);
    assert!(stock2_count >= 1);
    let new_mv_cold: (String, String, i64, String) = sqlx::query_as(
        "SELECT product_name, sku_code, qty_delta, amount_delta::text
           FROM archived_stock_movements WHERE batch_id = $1 AND movement_id = $2",
    )
    .bind(stock_batch2_id)
    .bind(new_mv)
    .fetch_one(&fx.pool)
    .await
    .expect("查下一批新库存冷行");
    assert_eq!(new_mv_cold.0, new_product_name);
    assert_eq!(new_mv_cold.1, new_sku_code);
    assert_eq!(new_mv_cold.2, 5);
    assert_eq!(norm_decimal_str(&new_mv_cold.3), "15");
    let old_mv_after: (String, String, i64, String, i64) = sqlx::query_as(
        "SELECT product_name, sku_code, qty_delta, amount_delta::text, batch_id
           FROM archived_stock_movements WHERE movement_id = $1",
    )
    .bind(old_mv)
    .fetch_one(&fx.pool)
    .await
    .expect("查旧库存冷行保持原快照");
    assert_eq!(old_mv_after.0, old_product_name);
    assert_eq!(old_mv_after.1, old_sku_code);
    assert_eq!(old_mv_after.2, 10);
    assert_eq!(norm_decimal_str(&old_mv_after.3), "20");
    assert_eq!(old_mv_after.4, stock_batch1_id, "旧冷行仍归属首批");
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u208d_archive_repeatable_read_under_concurrent_updates() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m505e{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();

    let ids = Arc::new(std::sync::Mutex::new(Vec::<i64>::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let updater = {
        let pool = fx.pool.clone();
        let ids = Arc::clone(&ids);
        let stop = Arc::clone(&stop);
        tokio::spawn(async move {
            let mut tick = 0_i64;
            while !stop.load(Ordering::Relaxed) {
                let snapshot = { ids.lock().expect("锁并发订单 id").clone() };
                for id in snapshot {
                    let paid = 1000 - (tick % 5) * 100;
                    let method = if tick % 2 == 0 { "online" } else { "cod" };
                    sqlx::query(
                        "UPDATE orders SET paid_cent = $1, payment_method = $2 WHERE id = $3",
                    )
                    .bind(paid)
                    .bind(method)
                    .bind(id)
                    .execute(&pool)
                    .await
                    .expect("并发改单");
                }
                tick += 1;
                tokio::task::yield_now().await;
            }
        })
    };

    for round in 0..3_i64 {
        let order_no = format!("XSCC{round}{tiny}");
        let order_id = seed_order(
            &fx,
            &order_no,
            fx.customer_a_id,
            fx.customer_a_user_id,
            fx.warehouse_a,
            "completed",
            "2024-01-10 10:00:00+08",
            1000,
            0,
            1000,
            1000,
            0,
        )
        .await;
        ids.lock().expect("锁并发订单 id").push(order_id);
        tokio::task::yield_now().await;

        let (status, created) = post(
            &fx.router,
            "/api/v1/admin/archive-batches",
            &fx.manager,
            Some(&format!("ar-conc-{round}-{tag}")),
            Some(json!({"archive_type": "orders"})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "并发轮次 {round} 创建批次失败：{created}"
        );
        let batch_no = created["batch_no"].as_str().expect("batch_no").to_owned();
        let processed = fx
            .state
            .archive_center_workflow()
            .run_pending_archive_batches_once(10)
            .await
            .expect("并发归档 worker");
        assert!(processed >= 1, "并发轮次 {round} 应处理至少 1 批");
        let (status, detail) = get(
            &fx.router,
            &format!("/api/v1/admin/archive-batches/{batch_no}"),
            &fx.manager,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "并发轮次 {round} 详情：{detail}");
        assert_eq!(
            detail["status"], "completed",
            "REPEATABLE READ 下并发改单不得误报失败：{detail}"
        );
        assert!(detail["error"].is_null());
        assert_eq!(
            audit_count(&fx, "archive.batch_failed", "batch_no", &batch_no).await,
            0,
            "并发改单不得产生失败审计"
        );
        let batch_id: i64 =
            sqlx::query_scalar("SELECT id FROM archive_batches WHERE batch_no = $1")
                .bind(&batch_no)
                .fetch_one(&fx.pool)
                .await
                .expect("查并发批次 id");
        let captured: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM archived_orders WHERE batch_id = $1 AND order_id = $2",
        )
        .bind(batch_id)
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("查并发批次冷行");
        assert_eq!(captured, 1, "并发轮次 {round} 新订单应落入本批冷表");
    }

    stop.store(true, Ordering::Relaxed);
    updater.await.expect("并发改单任务不得失败");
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

fn card_count(body: &Value, key: &str) -> i64 {
    body["cards"]
        .as_array()
        .expect("cards")
        .iter()
        .find(|card| card["key"] == key)
        .and_then(|card| card["count"].as_i64())
        .unwrap_or_else(|| panic!("卡片缺失：{key}；响应 {body}"))
}

fn card_keys(body: &Value) -> Vec<String> {
    body["cards"]
        .as_array()
        .expect("cards")
        .iter()
        .map(|card| card["key"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u209_dashboard_scope_cost_dedup_and_readonly() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m505b{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();

    // 今日订单：A1（仓 A，待打印，实付 480 退 96）、A2（仓 A，待出库，实付 100）、B1（仓 B，待打印，实付 200）；
    // 另 1 张 3 个月前的待打印订单 OLD（仓 A），用于 months_limit 裁剪。
    let a1_no = format!("XSD1{tiny}");
    let a1 = seed_order(
        &fx,
        &a1_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "pending_print",
        &now_sql(),
        57600,
        9600,
        48000,
        48000,
        9600,
    )
    .await;
    let a2_no = format!("XSD2{tiny}");
    let a2 = seed_order(
        &fx,
        &a2_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "pending_outbound",
        &now_sql(),
        10000,
        0,
        10000,
        10000,
        0,
    )
    .await;
    let b1_no = format!("XSD3{tiny}");
    seed_order(
        &fx,
        &b1_no,
        fx.customer_b_id,
        fx.customer_b_user_id,
        fx.warehouse_b,
        "pending_print",
        &now_sql(),
        20000,
        0,
        20000,
        20000,
        0,
    )
    .await;
    let old_no = format!("XSD4{tiny}");
    seed_order(
        &fx,
        &old_no,
        fx.customer_a_id,
        fx.customer_a_user_id,
        fx.warehouse_a,
        "pending_print",
        &now_minus_3_months_sql(),
        5000,
        0,
        5000,
        5000,
        0,
    )
    .await;

    // A1 订单行 + 销售出库成本 390.00 + 已退款/回库售后 restock_value 78.00 → 今日销售成本 312.00。
    let a1_item: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, discount_share_cent, net_amount_cent, returned_qty, refunded_cent)
         VALUES ($1, $2, $3, 'M5-05冷表商品', '500ml×12', '箱', 12, 10, 120, 5760, 'base',
                 57600, 9600, 48000, 2, 9600)
         RETURNING id",
    )
    .bind(a1)
    .bind(fx.sku_id)
    .bind(fx.sku_unit_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种 A1 订单行");
    sqlx::query(
        "INSERT INTO outbounds
           (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_at)
         VALUES ($1, $2, $3, 'sale', 'confirmed', 390.00, now())",
    )
    .bind(format!("CK5{tiny}"))
    .bind(a1)
    .bind(fx.warehouse_a)
    .execute(&fx.pool)
    .await
    .expect("种今日销售出库");
    let refunded_sale: i64 = sqlx::query_scalar(
        "INSERT INTO after_sales
           (after_sale_no, order_id, customer_id, kind, status, initiated_by, initiated_channel,
            reason, reviewed_by, reviewed_at, received_at, received_by, warehouse_id,
            received_mismatch)
         VALUES ($1, $2, $3, 'return_refund', 'refunded', 'customer', 'miniprogram',
                 'M5-05 回库', $4, now(), now(), $4, $5, false)
         RETURNING id",
    )
    .bind(format!("ASR5{tiny}"))
    .bind(a1)
    .bind(fx.customer_a_id)
    .bind(fx.customer_a_user_id)
    .bind(fx.warehouse_a)
    .fetch_one(&fx.pool)
    .await
    .expect("种回库售后");
    sqlx::query(
        "INSERT INTO after_sale_items
           (after_sale_id, order_item_id, qty, refund_cent, received_qty, restock_qty,
            damage_qty, restock_unit_cost, restock_value)
         VALUES ($1, $2, 24, 9600, 24, 24, 0, 3.25, 78.00)",
    )
    .bind(refunded_sale)
    .bind(a1_item)
    .execute(&fx.pool)
    .await
    .expect("种回库明细");

    // 同一订单 2 条待审核售后（去重后计 1 单）。
    for index in [1_i64, 2_i64] {
        sqlx::query(
            "INSERT INTO after_sales
               (after_sale_no, order_id, customer_id, kind, status, initiated_by,
                initiated_channel, reason)
             VALUES ($1, $2, $3, 'refund_only', 'pending_review', 'customer', 'miniprogram', '待审核')",
        )
        .bind(format!("ASP5{tiny}{index}"))
        .bind(a1)
        .bind(fx.customer_a_id)
        .execute(&fx.pool)
        .await
        .expect("种待审核售后");
    }
    // 同一订单 2 笔待处理退款（去重后计 1 单）。
    for index in [1_i64, 2_i64] {
        sqlx::query(
            "INSERT INTO refunds
               (refund_no, order_id, amount_cent, channel, status, out_refund_no)
             VALUES ($1, $2, 100, 'offline', 'pending', $3)",
        )
        .bind(format!("TK5{tiny}{index}"))
        .bind(a2)
        .bind(format!("OTK5{tiny}{index}"))
        .execute(&fx.pool)
        .await
        .expect("种待处理退款");
    }
    // 仓 A 待配送任务（pending_assign）1 条。
    sqlx::query(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign')",
    )
    .bind(format!("PS5{tiny}"))
    .bind(a2)
    .bind(fx.warehouse_a)
    .execute(&fx.pool)
    .await
    .expect("种待配送任务");

    // 鉴权：匿名 401、客户 403。
    let (status, _) = get(&fx.router, "/api/v1/admin/dashboard", "bogus-token").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名访问工作台应 401");
    let (status, _) = get(&fx.router, "/api/v1/admin/dashboard", &fx.customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户访问工作台应 403");

    // 读前快照（只读断言：不写业务表、不新增审计）。
    let audit_before: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM audit_logs")
        .fetch_one(&fx.pool)
        .await
        .expect("统计审计");
    let order_updated_before: Vec<(i64, i64)> =
        sqlx::query_as("SELECT id, version FROM orders ORDER BY id")
            .fetch_all(&fx.pool)
            .await
            .expect("读订单版本");

    // 全范围 + 成本双条件满足：卡片按订单去重；今日指标 3 单 / 净收 68400 分 / 成本 312 / 毛利 372。
    let (status, full) = get(&fx.router, "/api/v1/admin/dashboard", &fx.dash_full).await;
    assert_eq!(status, StatusCode::OK, "工作台全范围失败：{full}");
    assert_eq!(full["cost_visible"], true);
    assert_eq!(
        full["scope"]["warehouse_ids"],
        json!([fx.warehouse_a, fx.warehouse_b])
    );
    assert_eq!(full["scope"]["months_limit"], Value::Null);
    assert_eq!(card_count(&full, "pending_print"), 3);
    assert_eq!(card_count(&full, "pending_outbound"), 1);
    assert_eq!(card_count(&full, "pending_delivery"), 1);
    assert_eq!(card_count(&full, "after_sale_pending_review"), 1);
    assert_eq!(card_count(&full, "refund_pending"), 1);
    assert_eq!(full["metrics"]["today_order_count"], 3);
    assert_eq!(full["metrics"]["today_net_received_cent"], 68400);
    assert_eq!(norm_decimal(&full["metrics"]["today_sale_cost"]), "312");
    assert_eq!(norm_decimal(&full["metrics"]["today_gross_profit"]), "372");
    // 源表一致性：卡片数字 = 同口径 DISTINCT 订单数；原始明细行多于去重数（证明按订单去重）。
    let pending_print_sql: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT o.id)::bigint FROM orders o
           JOIN customers c ON c.id = o.customer_id
          WHERE o.status = 'pending_print'
            AND o.warehouse_id IN ($1, $2)",
    )
    .bind(fx.warehouse_a)
    .bind(fx.warehouse_b)
    .fetch_one(&fx.pool)
    .await
    .expect("源表 pending_print");
    assert_eq!(card_count(&full, "pending_print"), pending_print_sql);
    let pending_review_raw: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM after_sales WHERE order_id = $1 AND status = 'pending_review'",
    )
    .bind(a1)
    .fetch_one(&fx.pool)
    .await
    .expect("待审核原始行数");
    assert_eq!(pending_review_raw, 2, "同一订单应有 2 条待审核售后");
    assert_eq!(
        card_count(&full, "after_sale_pending_review"),
        1,
        "按订单去重"
    );
    let pending_refunds_raw: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM refunds WHERE order_id = $1 AND status = 'pending'",
    )
    .bind(a2)
    .fetch_one(&fx.pool)
    .await
    .expect("待处理退款原始行数");
    assert_eq!(pending_refunds_raw, 2, "同一订单应有 2 笔待处理退款");
    assert_eq!(card_count(&full, "refund_pending"), 1, "按订单去重");

    // 仓库范围（仓 A）+ 缺 cost.view：只统计仓 A；成本/毛利为 null（成本双条件缺一）。
    let (status, restricted) =
        get(&fx.router, "/api/v1/admin/dashboard", &fx.dash_restricted).await;
    assert_eq!(status, StatusCode::OK, "工作台仓库范围失败：{restricted}");
    assert_eq!(restricted["cost_visible"], false);
    assert_eq!(
        restricted["scope"]["warehouse_ids"],
        json!([fx.warehouse_a])
    );
    assert_eq!(card_count(&restricted, "pending_print"), 2);
    assert_eq!(card_count(&restricted, "pending_outbound"), 1);
    assert_eq!(card_count(&restricted, "pending_delivery"), 1);
    assert_eq!(restricted["metrics"]["today_order_count"], 2);
    assert_eq!(restricted["metrics"]["today_net_received_cent"], 48400);
    assert!(restricted["metrics"]["today_sale_cost"].is_null());
    assert!(restricted["metrics"]["today_gross_profit"].is_null());

    // 仓 A + cost.view 但 can_view_cost=false：成本双条件第二条件缺一 → 仍为 null。
    let (status, flag_false) = get(
        &fx.router,
        "/api/v1/admin/dashboard",
        &fx.dash_restricted_flag,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "工作台 can_view_cost=false 失败：{flag_false}"
    );
    assert_eq!(flag_false["cost_visible"], false);
    assert_eq!(flag_false["metrics"]["today_order_count"], 2);
    assert!(flag_false["metrics"]["today_sale_cost"].is_null());
    assert!(flag_false["metrics"]["today_gross_profit"].is_null());

    // 仅 order.view：只返回订单类卡片与指标；不含 delivery/after_sale/refund 卡片；成本隐藏。
    let (status, order_only) =
        get(&fx.router, "/api/v1/admin/dashboard", &fx.dash_order_only).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "order.view-only 工作台失败：{order_only}"
    );
    assert_eq!(
        card_keys(&order_only),
        vec!["pending_print", "pending_outbound"]
    );
    assert_eq!(order_only["metrics"]["today_order_count"], 3);
    assert!(order_only["metrics"]["today_sale_cost"].is_null());

    // 仅 delivery.manage：只有待配送卡片；无 order.view → metrics=null。
    let (status, delivery_only) = get(
        &fx.router,
        "/api/v1/admin/dashboard",
        &fx.dash_delivery_only,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "delivery-only 工作台失败：{delivery_only}"
    );
    assert_eq!(card_keys(&delivery_only), vec!["pending_delivery"]);
    assert_eq!(card_count(&delivery_only, "pending_delivery"), 1);
    assert!(delivery_only["metrics"].is_null());

    // 客户归属 own：客户 A 归属 dash_own 身份；仅客户 A 的今日/待办被统计（不含仓 B 客户 B 订单）。
    let (status, own) = get(&fx.router, "/api/v1/admin/dashboard", &fx.dash_own).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "customer_scope=own 工作台失败：{own}"
    );
    assert_eq!(own["scope"]["owner_salesperson"], fx.dash_own_identity_id);
    assert_eq!(card_count(&own, "pending_print"), 2);
    assert_eq!(card_count(&own, "pending_outbound"), 1);
    assert_eq!(own["metrics"]["today_order_count"], 2);
    assert_eq!(own["metrics"]["today_net_received_cent"], 48400);

    // 近 1 个月：3 个月前的待打印订单被时间维度裁掉（待打印从 3 降为 2：今日 A1+B1；今日指标仍为 3 单）。
    let (status, months) = get(&fx.router, "/api/v1/admin/dashboard", &fx.dash_months).await;
    assert_eq!(status, StatusCode::OK, "months_limit 工作台失败：{months}");
    assert_eq!(months["scope"]["months_limit"], 1);
    assert_eq!(card_count(&months, "pending_print"), 2);
    assert_eq!(card_count(&months, "pending_outbound"), 1);
    assert_eq!(months["metrics"]["today_order_count"], 3);
    assert_eq!(months["metrics"]["today_net_received_cent"], 68400);

    // 空仓库集合 fail-closed：全部为 0，不泄露任何数据。
    let (status, empty) = get(&fx.router, "/api/v1/admin/dashboard", &fx.dash_empty).await;
    assert_eq!(status, StatusCode::OK, "空范围工作台失败：{empty}");
    assert_eq!(empty["scope"]["warehouse_ids"], json!([]));
    assert_eq!(card_keys(&empty), vec!["pending_print", "pending_outbound"]);
    assert_eq!(card_count(&empty, "pending_print"), 0);
    assert_eq!(card_count(&empty, "pending_outbound"), 0);
    assert_eq!(empty["metrics"]["today_order_count"], 0);
    assert_eq!(empty["metrics"]["today_net_received_cent"], 0);
    assert!(empty["metrics"]["today_sale_cost"].is_null());

    // 只读：业务表与审计零写入。
    let audit_after: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM audit_logs")
        .fetch_one(&fx.pool)
        .await
        .expect("统计审计");
    assert_eq!(audit_after, audit_before, "工作台不得写审计或业务表");
    let order_updated_after: Vec<(i64, i64)> =
        sqlx::query_as("SELECT id, version FROM orders ORDER BY id")
            .fetch_all(&fx.pool)
            .await
            .expect("读订单版本");
    assert_eq!(order_updated_after, order_updated_before);
}

fn now_sql() -> String {
    Utc::now().to_rfc3339()
}

fn now_minus_3_months_sql() -> String {
    (Utc::now() - chrono::Duration::days(90)).to_rfc3339()
}
