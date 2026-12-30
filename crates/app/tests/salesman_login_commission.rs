//! 业务员端补齐切片（真库）：小程序业务员登录矩阵 + 我的提成。
//!
//! 运行方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test salesman_login_commission -- --include-ignored --nocapture
//! ```
//! 默认 `#[ignore]`（无库时不静默假通过）：显式运行时缺 `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖：
//! - 登录矩阵：customer / salesperson / courier / staff / 混合 / 停用；
//! - 业务员登录响应返回 identity_kind、权限组与 data_scope，且不获得员工权限；
//! - 我的提成：仅本人可见、退货冲减、店铺时区月份边界、无数据空数组与合计 0；
//! - 权限边界：客户/配送员/员工/缺 `sales.edit` 业务员访问 `/salesman/commission` 403 + `access.denied`；业务员访问后台结算 403。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::session_token_hash;
use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

#[path = "support/unique_mobile.rs"]
mod unique_mobile;

use unique_mobile::unique_mobile;

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

fn utc(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .expect("合法时间")
        .with_timezone(&Utc)
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.expect("路由响应");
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

async fn post_anon(router: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

struct SeededIdentity {
    user_id: i64,
    identity_id: i64,
    phone: String,
}

struct SeededOrder {
    order_id: i64,
    order_item_id: i64,
    order_no: String,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    adapter: Arc<PgAdapter>,
    router: Router,
    warehouse_id: i64,
    sku_id: i64,
    unit_id: i64,
    courier_id: i64,
}

async fn seed_identity(
    pool: &PgPool,
    tag: &str,
    label: &str,
    phone: &str,
    kind: &str,
    status: &str,
) -> SeededIdentity {
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("sl_{tag}_{label}"))
            .bind(phone)
            .fetch_one(pool)
            .await
            .expect("种用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code, status)
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(format!("SL{tag}{label}"))
    .bind(status)
    .fetch_one(pool)
    .await
    .expect("种身份");
    SeededIdentity {
        user_id,
        identity_id,
        phone: phone.to_owned(),
    }
}

async fn seed_group(
    pool: &PgPool,
    tag: &str,
    label: &str,
    warehouse_id: i64,
    permissions: &[&str],
) -> i64 {
    seed_group_with_limit(pool, tag, label, warehouse_id, permissions, Some(12)).await
}

async fn seed_group_with_limit(
    pool: &PgPool,
    tag: &str,
    label: &str,
    warehouse_id: i64,
    permissions: &[&str],
    months_limit: Option<i32>,
) -> i64 {
    seed_group_with_warehouses(pool, tag, label, &[warehouse_id], permissions, months_limit).await
}

async fn seed_group_with_warehouses(
    pool: &PgPool,
    tag: &str,
    label: &str,
    warehouse_ids: &[i64],
    permissions: &[&str],
    months_limit: Option<i32>,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, warehouse_ids, all_warehouses, salesperson_scope, customer_scope,
            months_limit, permissions, can_view_cost)
         VALUES ($1, $2, false, 'self', 'own', $3, $4, false)
         RETURNING id",
    )
    .bind(format!("SL-{tag}-{label}"))
    .bind(warehouse_ids.to_vec())
    .bind(months_limit)
    .bind(
        permissions
            .iter()
            .map(|permission| (*permission).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组")
}

async fn bind_staff_credentials(
    pool: &PgPool,
    identity_id: i64,
    tag: &str,
    label: &str,
    group_id: i64,
) {
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(identity_id)
    .bind(format!("sl_{tag}_{label}"))
    .bind("$argon2id$placeholder")
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种登录凭据");
}

async fn seed_session(pool: &PgPool, user_id: i64, identity_id: i64, token: &str) {
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种会话");
}

async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    label: &str,
    identity: &SeededIdentity,
    salesperson_id: Option<i64>,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, company_name, phone, status, approved_at, salesperson_id)
         VALUES ($1, $2, $3, 'approved', now(), $4) RETURNING id",
    )
    .bind(identity.identity_id)
    .bind(format!("SL客户{tag}{label}"))
    .bind(&identity.phone)
    .bind(salesperson_id)
    .fetch_one(pool)
    .await
    .expect("种客户")
}

impl Fixture {
    #[allow(clippy::too_many_arguments)]
    async fn seed_order(
        &self,
        customer_id: i64,
        customer_user_id: i64,
        salesperson_id: i64,
        suffix: &str,
        commission_cent: i64,
        task_status: &str,
        signed_at: Option<DateTime<Utc>>,
    ) -> SeededOrder {
        let order_no = format!("XS2026{}{suffix}", self.tag);
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 10000, 10000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, salesperson_id,
                warehouse_id, payment_method, status, goods_amount_cent, payable_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, $6, 'cod', 'completed', 10000, 10000,
                     '收货人', '13900000000', '测试地址')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(customer_id)
        .bind(customer_user_id)
        .bind(salesperson_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, commission_kind,
                commission_amount_cent, commission_cent)
             VALUES ($1, $2, $3, 'SL 提成测试品', '500ml×12', '箱',
                     12, 2, 24, 5000, 'base', 10000, 10000, 'fixed', 200, $4)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.unit_id)
        .bind(commission_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, signed_at)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(format!("PS2026{}{suffix}", self.tag))
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(task_status)
        .bind(self.courier_id)
        .bind(signed_at)
        .execute(&self.pool)
        .await
        .expect("种配送任务");
        SeededOrder {
            order_id,
            order_item_id,
            order_no,
        }
    }

    async fn seed_after_sale(
        &self,
        order: &SeededOrder,
        customer_id: i64,
        suffix: &str,
        status: &str,
        reversal_cent: i64,
        closed_at: Option<DateTime<Utc>>,
    ) {
        let after_sale_id: i64 = sqlx::query_scalar(
            "INSERT INTO after_sales
               (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason, closed_at)
             VALUES ($1, $2, $3, 'refund_only', $4, 'customer', '退货冲减测试', $5)
             RETURNING id",
        )
        .bind(format!("AS{}{suffix}", self.tag))
        .bind(order.order_id)
        .bind(customer_id)
        .bind(status)
        .bind(closed_at)
        .fetch_one(&self.pool)
        .await
        .expect("种售后");
        sqlx::query(
            "INSERT INTO after_sale_items
               (after_sale_id, order_item_id, qty, refund_cent, commission_reversal_cent)
             VALUES ($1, $2, 1, 100, $3)",
        )
        .bind(after_sale_id)
        .bind(order.order_item_id)
        .bind(reversal_cent)
        .execute(&self.pool)
        .await
        .expect("种售后明细");
    }
}

async fn fixture(tag: &str) -> Fixture {
    let url = database_url();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'SL 提成仓', false)
         RETURNING id",
    )
    .bind(format!("SLWH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("SL分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'SL 提成测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("SLPT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("SLSKU{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 5000) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种销售单位");

    let courier = seed_identity(
        &pool,
        tag,
        "courier",
        &unique_mobile("158"),
        "courier",
        "active",
    )
    .await;
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, 'SL配送员', $2) RETURNING id",
    )
    .bind(courier.identity_id)
    .bind(&courier.phone)
    .fetch_one(&pool)
    .await
    .expect("种配送员档案");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    Fixture {
        tag: tag.to_owned(),
        pool,
        adapter,
        router,
        warehouse_id,
        sku_id,
        unit_id,
        courier_id,
    }
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!(
            "DELETE FROM after_sale_items WHERE after_sale_id IN
               (SELECT id FROM after_sales WHERE after_sale_no LIKE 'AS{tag}%')"
        ),
        format!("DELETE FROM after_sales WHERE after_sale_no LIKE 'AS{tag}%'"),
        format!(
            "DELETE FROM commission_settlement_items WHERE settlement_id IN
               (SELECT id FROM commission_settlements WHERE settlement_no LIKE 'JS{tag}%')"
        ),
        format!("DELETE FROM commission_settlements WHERE settlement_no LIKE 'JS{tag}%'"),
        format!(
            "DELETE FROM delivery_tasks WHERE task_no LIKE 'PS2026%{tag}%' OR order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name LIKE 'SL客户{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name LIKE 'SL客户{tag}%'"),
        format!(
            "DELETE FROM couriers WHERE identity_id IN (SELECT id FROM identities WHERE code LIKE 'SL{tag}%')"
        ),
        format!(
            "DELETE FROM staff_credentials WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE 'SL{tag}%')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE 'sl_{tag}%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE 'SL{tag}%')"
        ),
        format!(
            "DELETE FROM identities WHERE code LIKE 'SL{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE 'sl_{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE 'sl_{tag}%'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'SL-{tag}-%'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
    let _ =
        sqlx::query("DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = $1)")
            .bind(format!("SLSKU{tag}"))
            .execute(pool)
            .await;
    let _ = sqlx::query("DELETE FROM skus WHERE code = $1")
        .bind(format!("SLSKU{tag}"))
        .execute(pool)
        .await;
    let _ = sqlx::query("DELETE FROM products WHERE code = $1")
        .bind(format!("SLPT{tag}"))
        .execute(pool)
        .await;
    let _ = sqlx::query("DELETE FROM categories WHERE name = $1")
        .bind(format!("SL分类{tag}"))
        .execute(pool)
        .await;
    let _ = sqlx::query("DELETE FROM warehouses WHERE code = $1")
        .bind(format!("SLWH{tag}"))
        .execute(pool)
        .await;
}

/// 登录矩阵：customer / salesperson / courier / staff / 混合 / 停用；
/// 业务员登录返回权限组与 data_scope，且不获得员工权限。
#[tokio::test]
#[ignore]
async fn mini_login_identity_matrix_and_salesperson_boundaries() {
    let tag = format!("slm{}", run_suffix());
    let fx = fixture(&tag).await;

    // 业务员：仅绑定 salesperson + active，带权限组。
    let sales = seed_identity(
        &fx.pool,
        &tag,
        "sales",
        &unique_mobile("138"),
        "salesperson",
        "active",
    )
    .await;
    let group_id = seed_group(
        &fx.pool,
        &tag,
        "sales",
        fx.warehouse_id,
        &["order.view", "customer.view", "sales.edit"],
    )
    .await;
    bind_staff_credentials(&fx.pool, sales.identity_id, &tag, "sales", group_id).await;

    // 停用业务员。
    let disabled_sales = seed_identity(
        &fx.pool,
        &tag,
        "salesdisabled",
        &unique_mobile("138"),
        "salesperson",
        "disabled",
    )
    .await;
    bind_staff_credentials(
        &fx.pool,
        disabled_sales.identity_id,
        &tag,
        "salesdisabled",
        group_id,
    )
    .await;

    // 业务员但未配置权限组：不得签发空权限会话。
    let nogroup_sales = seed_identity(
        &fx.pool,
        &tag,
        "salesnogroup",
        &unique_mobile("138"),
        "salesperson",
        "active",
    )
    .await;

    // 停用业务员 + customer 混合：仍 403 IDENTITY_DISABLED（不得降级为客户登录）。
    let disabled_mixed_sales = seed_identity(
        &fx.pool,
        &tag,
        "salesdisabledmixed",
        &unique_mobile("138"),
        "salesperson",
        "disabled",
    )
    .await;
    bind_staff_credentials(
        &fx.pool,
        disabled_mixed_sales.identity_id,
        &tag,
        "salesdisabledmixed",
        group_id,
    )
    .await;
    sqlx::query("INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2)")
        .bind(disabled_mixed_sales.user_id)
        .bind(format!("SL{tag}salesdisabledmixedc"))
        .execute(&fx.pool)
        .await
        .expect("种停用业务员混合客户身份");

    // 仅绑定 staff。
    let staff = seed_identity(
        &fx.pool,
        &tag,
        "staff",
        &unique_mobile("138"),
        "staff",
        "active",
    )
    .await;
    bind_staff_credentials(&fx.pool, staff.identity_id, &tag, "staff", group_id).await;

    // 混合绑定：salesperson + customer（active 业务员按业务员登录）。
    let mixed = seed_identity(
        &fx.pool,
        &tag,
        "mixed",
        &unique_mobile("138"),
        "salesperson",
        "active",
    )
    .await;
    bind_staff_credentials(&fx.pool, mixed.identity_id, &tag, "mixed", group_id).await;
    let mixed_customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(mixed.user_id)
    .bind(format!("SL{tag}mixedc"))
    .fetch_one(&fx.pool)
    .await
    .expect("种混合客户身份");
    assert!(mixed_customer_identity > 0);

    // staff + customer 混合：仍 422。
    let staff_mixed = seed_identity(
        &fx.pool,
        &tag,
        "staffmixed",
        &unique_mobile("138"),
        "staff",
        "active",
    )
    .await;
    bind_staff_credentials(
        &fx.pool,
        staff_mixed.identity_id,
        &tag,
        "staffmixed",
        group_id,
    )
    .await;
    sqlx::query("INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2)")
        .bind(staff_mixed.user_id)
        .bind(format!("SL{tag}staffmixedc"))
        .execute(&fx.pool)
        .await
        .expect("种 staff 混合客户身份");

    // 仅绑定 courier。
    let courier = seed_identity(
        &fx.pool,
        &tag,
        "courier2",
        &unique_mobile("138"),
        "courier",
        "active",
    )
    .await;
    sqlx::query("INSERT INTO couriers (identity_id, name, phone) VALUES ($1, '矩阵配送员', $2)")
        .bind(courier.identity_id)
        .bind(&courier.phone)
        .execute(&fx.pool)
        .await
        .expect("种配送员档案");

    // 1) 业务员登录：激活 salesperson，返回对应权限组与 data_scope。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": sales.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员登录失败：{body}");
    assert_eq!(body["identity_kind"], "salesperson");
    assert_eq!(body["identity_id"], sales.identity_id);
    assert_eq!(body["group_name"], format!("SL-{tag}-sales"));
    assert_eq!(
        body["permissions"],
        json!(["order.view", "customer.view", "sales.edit"])
    );
    assert_eq!(
        body["data_scope"]["warehouse_ids"],
        json!([fx.warehouse_id])
    );
    assert_eq!(body["data_scope"]["all_warehouses"], false);
    assert_eq!(body["data_scope"]["salesperson_scope"], "self");
    assert_eq!(body["data_scope"]["customer_scope"], "own");
    assert_eq!(body["data_scope"]["months_limit"], 12);
    assert_eq!(body["can_view_cost"], false);
    assert!(
        !body["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .any(|item| item.as_str() == Some("commission.settle")
                || item.as_str() == Some("admin.identity")),
        "业务员不得通过登录获得员工权限：{body}"
    );
    let sales_token = body["token"].as_str().expect("token").to_owned();
    let (status, me) = get(&fx.router, "/api/v1/auth/me", &sales_token).await;
    assert_eq!(status, StatusCode::OK, "业务员 /auth/me 失败：{me}");
    assert_eq!(me["identity_kind"], "salesperson");
    assert_eq!(me["permissions"], body["permissions"]);
    // 业务员可读本人提成（空数据也 200），但不能访问后台结算（无 commission.settle）。
    let (status, commission) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-12",
        &sales_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员本人提成应可读：{commission}");
    let (status, denied) = get(
        &fx.router,
        "/api/v1/admin/commission/settlements",
        &sales_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "业务员不得获得后台结算权限：{denied}"
    );

    // 2) 新手机号：沿用客户身份。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": unique_mobile("139")}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户登录失败：{body}");
    assert_eq!(body["identity_kind"], "customer");
    assert_eq!(body["permissions"], json!([]));

    // 3) 仅 courier：激活 courier。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": courier.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送员登录失败：{body}");
    assert_eq!(body["identity_kind"], "courier");

    // 4) 仅 staff：仍 422 且不签发会话。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": staff.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "staff 登录应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "phone");
    assert!(body.get("token").is_none());
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(staff.user_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读 staff 会话数");
    assert_eq!(sessions, 0, "staff 不得落会话");

    // 5) 混合绑定（customer + active salesperson）：允许按业务员登录，不再 422。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": mixed.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "customer + active salesperson 应按业务员登录：{body}"
    );
    assert_eq!(body["identity_kind"], "salesperson");
    assert_eq!(body["identity_id"], mixed.identity_id);
    assert_eq!(body["group_name"], format!("SL-{tag}-sales"));
    assert!(
        body["permissions"]
            .as_array()
            .expect("permissions")
            .iter()
            .any(|item| item.as_str() == Some("sales.edit")),
        "应按业务员权限组返回：{body}"
    );

    // 5b) staff + customer 混合：仍 422，不静默降级。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": staff_mixed.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "staff 混合身份应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert!(
        body["details"][0]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("已关联其他身份"),
        "需明确说明已关联其他身份：{body}"
    );
    let staff_mixed_sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
            .bind(staff_mixed.user_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读 staff 混合会话数");
    assert_eq!(staff_mixed_sessions, 0, "staff 混合身份不得落会话");

    // 6) 停用业务员：403 IDENTITY_DISABLED，不签发会话。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": disabled_sales.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用业务员登录应 403：{body}"
    );
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    let disabled_sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
            .bind(disabled_sales.user_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读停用业务员会话数");
    assert_eq!(disabled_sessions, 0, "停用身份不得落会话");

    // 6b) 停用 salesperson + customer 混合：仍 403，不得降级为客户登录。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": disabled_mixed_sales.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用业务员 + customer 混合应 403：{body}"
    );
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    let disabled_mixed_sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
            .bind(disabled_mixed_sales.user_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读停用混合业务员会话数");
    assert_eq!(disabled_mixed_sessions, 0, "停用混合身份不得落会话");

    // 7) 业务员无权限组：422，不签发空权限会话。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": nogroup_sales.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "无权限组业务员登录应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "phone");
    assert!(body.get("token").is_none(), "不得签发空权限会话");
    let nogroup_sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
            .bind(nogroup_sales.user_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读无权限组业务员会话数");
    assert_eq!(nogroup_sessions, 0, "无权限组业务员不得落会话");

    // 8) 生产环境：手机号直登 403 FORBIDDEN（不签发会话）。
    let prod_state = b2b_app::AppState::new(
        Some(Arc::clone(&fx.adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Production,
    );
    let prod_router = b2b_app::build_router(prod_state);
    let (status, body) = post_anon(
        &prod_router,
        "/api/v1/auth/mini/login",
        json!({"phone": sales.phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "生产环境手机号直登应 403：{body}"
    );
    assert_eq!(body["code"], "FORBIDDEN");
    let prod_sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE user_id = $1")
        .bind(sales.user_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读生产环境会话数");
    assert_eq!(prod_sessions, 1, "仅开发环境那一次业务员登录会话");
}

/// 我的提成：仅本人可见、退货冲减、店铺时区月份边界、无数据与权限边界。
#[tokio::test]
#[ignore]
async fn salesman_commission_self_only_reversal_month_boundary_and_empty() {
    let tag = format!("slc{}", run_suffix());
    let fx = fixture(&tag).await;

    // 业务员 A / B。
    let sales_a = seed_identity(
        &fx.pool,
        &tag,
        "salesa",
        &unique_mobile("137"),
        "salesperson",
        "active",
    )
    .await;
    let sales_b = seed_identity(
        &fx.pool,
        &tag,
        "salesb",
        &unique_mobile("137"),
        "salesperson",
        "active",
    )
    .await;
    let group_id = seed_group(
        &fx.pool,
        &tag,
        "sales",
        fx.warehouse_id,
        &["order.view", "sales.edit"],
    )
    .await;
    bind_staff_credentials(&fx.pool, sales_a.identity_id, &tag, "salesa", group_id).await;
    bind_staff_credentials(&fx.pool, sales_b.identity_id, &tag, "salesb", group_id).await;

    // 客户 A / B，各自归属对应业务员。
    let customer_a = seed_identity(
        &fx.pool,
        &tag,
        "customera",
        &unique_mobile("136"),
        "customer",
        "active",
    )
    .await;
    let customer_a_id =
        seed_customer(&fx.pool, &tag, "a", &customer_a, Some(sales_a.identity_id)).await;
    let customer_b = seed_identity(
        &fx.pool,
        &tag,
        "customerb",
        &unique_mobile("136"),
        "customer",
        "active",
    )
    .await;
    let customer_b_id =
        seed_customer(&fx.pool, &tag, "b", &customer_b, Some(sales_b.identity_id)).await;

    // A：2026-12 签收，计提 400；退货冲减 150 在 2027-01 生效（按生效月归属，不改 12 月）。
    let order_a1 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a1",
            400,
            "completed",
            Some(utc("2026-12-15T06:00:00Z")),
        )
        .await;
    fx.seed_after_sale(
        &order_a1,
        customer_a_id,
        "a1",
        "closed",
        150,
        Some(utc("2027-01-10T04:00:00Z")),
    )
    .await;

    // A：2026-12-31 15:59:59Z（UTC+8 仍为 12 月 31 日 23:59:59），计提 200；已确认结算。
    let order_a2 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a2",
            200,
            "completed",
            Some(utc("2026-12-31T15:59:59Z")),
        )
        .await;
    // 已确认结算单标记 order_a2 已结算（不改变 12 月计提）。
    let settlement_id: i64 = sqlx::query_scalar(
        "INSERT INTO commission_settlements
           (settlement_no, salesperson_id, period_start, period_end, status,
            accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent,
            confirmed_by, confirmed_at)
         VALUES ($1, $2, '2026-12-01', '2026-12-31', 'confirmed', 200, 0, 0, 0, 200, $3, now())
         RETURNING id",
    )
    .bind(format!("JS{tag}a2"))
    .bind(sales_a.identity_id)
    .bind(sales_a.user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种结算单");
    sqlx::query(
        "INSERT INTO commission_settlement_items
           (settlement_id, order_item_id, kind, amount_cent, source_type, source_id)
         VALUES ($1, $2, 'accrual', 200, 'order', $3)",
    )
    .bind(settlement_id)
    .bind(order_a2.order_item_id)
    .bind(order_a2.order_id)
    .execute(&fx.pool)
    .await
    .expect("种结算明细");
    // 同一订单行两笔生效冲减（60 + 40 = 100），均在 2027-01 生效，验证多笔求和。
    fx.seed_after_sale(
        &order_a2,
        customer_a_id,
        "a2r1",
        "closed",
        60,
        Some(utc("2027-01-15T04:00:00Z")),
    )
    .await;
    fx.seed_after_sale(
        &order_a2,
        customer_a_id,
        "a2r2",
        "closed",
        40,
        Some(utc("2027-01-16T04:00:00Z")),
    )
    .await;

    // A：2026-12-31 16:00:00Z（UTC+8 已是 2027-01-01 00:00），归 2027-01。
    let order_a3 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a3",
            300,
            "completed",
            Some(utc("2026-12-31T16:00:00Z")),
        )
        .await;
    // A：2026-11-30 15:59:59Z（UTC+8 11 月 30 日 23:59:59），归 2026-11。
    let order_a4 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a4",
            500,
            "completed",
            Some(utc("2026-11-30T15:59:59Z")),
        )
        .await;
    // A：2026-11-30 16:00:00Z（UTC+8 12 月 1 日 00:00），归 2026-12。
    let order_a5 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a5",
            100,
            "completed",
            Some(utc("2026-11-30T16:00:00Z")),
        )
        .await;
    // 1 月退款成功、2 月才结案：冲减按退款成功时间优先，仍归 2027-01（不挪到 2027-02）。
    fx.seed_after_sale(
        &order_a5,
        customer_a_id,
        "a5r",
        "closed",
        30,
        Some(utc("2027-02-05T04:00:00Z")),
    )
    .await;
    let a5_after_sale_id: i64 =
        sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
            .bind(format!("AS{}a5r", fx.tag))
            .fetch_one(&fx.pool)
            .await
            .expect("读 a5 售后 id");
    sqlx::query(
        "INSERT INTO refunds
           (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no, finished_at)
         VALUES ($1, $2, $3, 100, 'wechat', 'succeeded', $4, $5)",
    )
    .bind(format!("TK{tag}a5r"))
    .bind(order_a5.order_id)
    .bind(a5_after_sale_id)
    .bind(format!("OR{tag}a5r"))
    .bind(utc("2027-01-20T04:00:00Z"))
    .execute(&fx.pool)
    .await
    .expect("种成功退款 finished_at");
    // A：未签收（delivering）不计提。
    let order_a6 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a6",
            700,
            "delivering",
            Some(utc("2026-12-10T06:00:00Z")),
        )
        .await;
    // A：售后未生效（pending_review）不冲减；计提 50 仍计入。
    let order_a7 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "a7",
            50,
            "completed",
            Some(utc("2026-12-20T06:00:00Z")),
        )
        .await;
    fx.seed_after_sale(&order_a7, customer_a_id, "a7", "pending_review", 999, None)
        .await;
    // A：completed 但 signed_at IS NULL，不计提且不报错。
    let order_a_null = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "anull",
            999,
            "completed",
            None,
        )
        .await;
    // B：同月已签收，计提 999，不得出现在 A 的结果里。
    let order_b1 = fx
        .seed_order(
            customer_b_id,
            customer_b.user_id,
            sales_b.identity_id,
            "b1",
            999,
            "completed",
            Some(utc("2026-12-15T06:00:00Z")),
        )
        .await;

    // 登录业务员 A / B。
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": sales_a.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员 A 登录失败：{body}");
    let token_a = body["token"].as_str().expect("token").to_owned();
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": sales_b.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员 B 登录失败：{body}");
    let token_b = body["token"].as_str().expect("token").to_owned();

    // 客户转移前：A 的 2026-12 为 750，B 为 999。
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-12",
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "A 查提成失败：{body}");
    assert_eq!(body["total_cent"], 750, "A 12 月计提合计：{body}");
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-12",
        &token_b,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "B 查提成失败：{body}");
    assert_eq!(body["total_cent"], 999, "B 12 月计提合计：{body}");

    // 客户 A 转移给业务员 B：历史提成仍归订单快照 salesperson_id（A）；新订单归 B。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(sales_b.identity_id)
        .bind(customer_a_id)
        .execute(&fx.pool)
        .await
        .expect("转移客户归属");
    let order_a8 = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_b.identity_id,
            "a8",
            80,
            "completed",
            Some(utc("2026-12-25T06:00:00Z")),
        )
        .await;

    // A 查 2026-12：客户转移后历史提成仍归 A；12 月计提 750（400+200+100+50），无冲减行。
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-12",
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "A 查提成失败：{body}");
    assert_eq!(body["month"], "2026-12");
    assert_eq!(
        body["accrual_cent"], 750,
        "历史提成不因客户转移易主：{body}"
    );
    assert_eq!(body["reversal_cent"], 0, "12 月无生效退货冲减：{body}");
    assert_eq!(body["total_cent"], 750);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 4, "应只含 A 本人 12 月已签收订单行：{body}");
    let order_nos = items
        .iter()
        .map(|item| item["order_no"].as_str().expect("order_no"))
        .collect::<Vec<_>>();
    assert!(order_nos.contains(&order_a1.order_no.as_str()));
    assert!(order_nos.contains(&order_a2.order_no.as_str()));
    assert!(order_nos.contains(&order_a5.order_no.as_str()));
    assert!(order_nos.contains(&order_a7.order_no.as_str()));
    assert!(
        !order_nos.contains(&order_a3.order_no.as_str()),
        "跨月不归 12 月"
    );
    assert!(
        !order_nos.contains(&order_a4.order_no.as_str()),
        "跨月不归 12 月"
    );
    assert!(
        !order_nos.contains(&order_a6.order_no.as_str()),
        "未签收不计提"
    );
    assert!(
        !order_nos.contains(&order_a_null.order_no.as_str()),
        "signed_at IS NULL 不计提"
    );
    assert!(
        !order_nos.contains(&order_b1.order_no.as_str()),
        "不得看到他人提成"
    );
    assert!(
        !order_nos.contains(&order_a8.order_no.as_str()),
        "客户转移后的新订单归 B，不归 A"
    );
    let item_a1 = items
        .iter()
        .find(|item| item["order_no"] == order_a1.order_no.as_str())
        .expect("含 a1");
    assert_eq!(item_a1["commission_cent"], 400);
    assert_eq!(item_a1["settled"], false);
    let item_a2 = items
        .iter()
        .find(|item| item["order_no"] == order_a2.order_no.as_str())
        .expect("含 a2");
    assert_eq!(item_a2["commission_cent"], 200);
    assert_eq!(item_a2["settled"], true, "已确认结算单应标记 settled");
    let item_a7 = items
        .iter()
        .find(|item| item["order_no"] == order_a7.order_no.as_str())
        .expect("含 a7");
    assert_eq!(item_a7["commission_cent"], 50);
    assert_eq!(body["reversals"], json!([]), "12 月不应有冲减行");

    // 尝试传 salesperson_id 查他人：仍只返回本人数据。
    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/salesman/commission?month=2026-12&salesperson_id={}",
            sales_b.identity_id
        ),
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total_cent"], 750, "禁止通过参数查他人提成");
    assert_eq!(body["items"].as_array().expect("items").len(), 4);

    // 月份边界：11 月仅 a4；2027-01 计提 a3=300，冲减 a1=150 + a2 两笔 60+40 + a5r=30 = 280，净 20。
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-11",
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total_cent"], 500);
    assert_eq!(body["items"].as_array().expect("items").len(), 1);
    assert_eq!(body["items"][0]["order_no"], order_a4.order_no.as_str());

    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2027-01",
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accrual_cent"], 300);
    assert_eq!(body["reversal_cent"], 280, "多笔冲减应求和：{body}");
    assert_eq!(body["total_cent"], 20);
    assert_eq!(body["items"].as_array().expect("items").len(), 1);
    assert_eq!(body["items"][0]["order_no"], order_a3.order_no.as_str());
    let reversals = body["reversals"].as_array().expect("reversals");
    assert_eq!(reversals.len(), 4, "a1 一笔 + a2 两笔 + a5r 一笔：{body}");
    let reversal_sum: i64 = reversals
        .iter()
        .map(|item| item["reversal_cent"].as_i64().expect("reversal_cent"))
        .sum();
    assert_eq!(reversal_sum, 280);
    assert!(reversals.iter().any(|item| {
        item["after_sale_no"] == format!("AS{}a1", fx.tag)
            && item["reversal_cent"] == 150
            && item["accrual_settled"] == false
    }));
    assert!(reversals.iter().any(|item| {
        item["after_sale_no"] == format!("AS{}a2r1", fx.tag) && item["accrual_settled"] == true
    }));
    assert!(reversals.iter().any(|item| {
        item["after_sale_no"] == format!("AS{}a2r2", fx.tag) && item["reversal_cent"] == 40
    }));
    let a5r = reversals
        .iter()
        .find(|item| item["after_sale_no"] == format!("AS{}a5r", fx.tag))
        .expect("1 月退款成功、2 月结案的冲减应归 1 月");
    assert_eq!(a5r["reversal_cent"], 30);
    assert!(
        a5r["reversal_at"]
            .as_str()
            .unwrap_or("")
            .starts_with("2027-01-20"),
        "冲减时间应取退款成功 finished_at：{a5r}"
    );

    // 2 月无新增退款成功，2 月结案不得把 1 月退款冲减挪到 2 月。
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2027-02",
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["reversal_cent"], 0, "2 月结案不应产生冲减：{body}");
    assert_eq!(body["reversals"], json!([]));

    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-10",
        &token_a,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total_cent"], 0);
    assert_eq!(body["accrual_cent"], 0);
    assert_eq!(body["reversal_cent"], 0);
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["reversals"], json!([]));

    // B 查 2026-12：只看到自己 b1=999 与客户转移后新单 a8=80，不继承 A 的历史提成。
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-12",
        &token_b,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["accrual_cent"], 1079,
        "B 应含 b1 与转移后新单 a8：{body}"
    );
    assert_eq!(body["total_cent"], 1079);
    let b_items = body["items"].as_array().expect("items");
    assert_eq!(b_items.len(), 2);
    let b_order_nos = b_items
        .iter()
        .map(|item| item["order_no"].as_str().expect("order_no"))
        .collect::<Vec<_>>();
    assert!(b_order_nos.contains(&order_b1.order_no.as_str()));
    assert!(b_order_nos.contains(&order_a8.order_no.as_str()));
    assert!(
        !b_order_nos.contains(&order_a1.order_no.as_str()),
        "客户转移后 B 不得继承 A 的历史提成"
    );

    // 月份非法 / 缺失：422 field=month（含 -123-01 这类伪四位年）。
    for bad in ["2026-13", "-123-01", "2026-1", "2026-00", "0000-01"] {
        let (status, body) = get(
            &fx.router,
            &format!("/api/v1/salesman/commission?month={bad}"),
            &token_a,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法月份 {bad} 应 422：{body}"
        );
        assert_eq!(body["details"][0]["field"], "month");
    }
    let (status, body) = get(&fx.router, "/api/v1/salesman/commission", &token_a).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["details"][0]["field"], "month");

    // 权限边界：客户 / 配送员 / 员工（无业务员身份）403。
    let staff = seed_identity(
        &fx.pool,
        &tag,
        "staff",
        &unique_mobile("137"),
        "staff",
        "active",
    )
    .await;
    let staff_token = format!("sl-{tag}-staff-token");
    seed_session(&fx.pool, staff.user_id, staff.identity_id, &staff_token).await;
    let customer_token = format!("sl-{tag}-customer-token");
    seed_session(
        &fx.pool,
        customer_a.user_id,
        customer_a.identity_id,
        &customer_token,
    )
    .await;
    let courier = seed_identity(
        &fx.pool,
        &tag,
        "boundcourier",
        &unique_mobile("137"),
        "courier",
        "active",
    )
    .await;
    sqlx::query("INSERT INTO couriers (identity_id, name, phone) VALUES ($1, '边界配送员', $2)")
        .bind(courier.identity_id)
        .bind(&courier.phone)
        .execute(&fx.pool)
        .await
        .expect("种配送员");
    let courier_token = format!("sl-{tag}-courier-token");
    seed_session(
        &fx.pool,
        courier.user_id,
        courier.identity_id,
        &courier_token,
    )
    .await;
    for (label, token) in [
        ("customer", customer_token.as_str()),
        ("courier", courier_token.as_str()),
        ("staff", staff_token.as_str()),
    ] {
        let (status, body) = get(
            &fx.router,
            "/api/v1/salesman/commission?month=2026-12",
            token,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 不应可读业务员提成：{body}"
        );
    }
    // 非业务员身份 403 均落 access.denied（与 performance 同口径：permission=sales.edit、真实端点模板）。
    for (identity, user_id) in [
        (format!("customer:SL{tag}customera"), customer_a.user_id),
        (format!("courier:SL{tag}boundcourier"), courier.user_id),
        (format!("staff:SL{tag}staff"), staff.user_id),
    ] {
        let denied: (Option<i64>, Option<String>, String) = sqlx::query_as(
            "SELECT actor_user_id, request_id, result FROM audit_logs
              WHERE action = 'access.denied' AND actor_identity = $1
                AND after_data->>'permission_code' = 'sales.edit'
                AND after_data->>'endpoint_template' = '/api/v1/salesman/commission'",
        )
        .bind(&identity)
        .fetch_one(&fx.pool)
        .await
        .expect("读非业务员提成拒绝审计");
        assert_eq!(
            denied.0,
            Some(user_id),
            "access.denied 应记录 actor_user_id"
        );
        assert_eq!(denied.2, "failed", "access.denied 的 result 应为 failed");
        let request_id = denied.1.expect("access.denied 应带 request_id");
        assert!(!request_id.trim().is_empty(), "request_id 不得为空");
        // 审计测试补回 count(*)==1 断言：同一身份同一拒绝口径只应落一条审计，不得重复/缺失。
        let denied_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs
              WHERE action = 'access.denied' AND actor_identity = $1
                AND after_data->>'permission_code' = 'sales.edit'
                AND after_data->>'endpoint_template' = '/api/v1/salesman/commission'",
        )
        .bind(&identity)
        .fetch_one(&fx.pool)
        .await
        .expect("读非业务员提成拒绝审计条数");
        assert_eq!(
            denied_count, 1,
            "access.denied 审计 count(*) 应为 1（{identity}）"
        );
    }

    // 业务员缺少 sales.edit：403 + access.denied（permission=sales.edit、endpoint_template=/api/v1/salesman/commission）。
    let sales_noperm = seed_identity(
        &fx.pool,
        &tag,
        "salesnoperm",
        &unique_mobile("137"),
        "salesperson",
        "active",
    )
    .await;
    let group_noedit = seed_group(&fx.pool, &tag, "noedit", fx.warehouse_id, &["order.view"]).await;
    bind_staff_credentials(
        &fx.pool,
        sales_noperm.identity_id,
        &tag,
        "salesnoperm",
        group_noedit,
    )
    .await;
    let noperm_token = format!("sl-{tag}-noperm-token");
    seed_session(
        &fx.pool,
        sales_noperm.user_id,
        sales_noperm.identity_id,
        &noperm_token,
    )
    .await;
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2026-12",
        &noperm_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺少 sales.edit 的业务员不应可读提成：{body}"
    );
    assert_eq!(body["code"], "FORBIDDEN");
    let denied: (Option<i64>, Option<String>, String) = sqlx::query_as(
        "SELECT actor_user_id, request_id, result FROM audit_logs
          WHERE action = 'access.denied' AND actor_identity = $1
            AND after_data->>'permission_code' = 'sales.edit'
            AND after_data->>'endpoint_template' = '/api/v1/salesman/commission'",
    )
    .bind(format!("salesperson:SL{tag}salesnoperm"))
    .fetch_one(&fx.pool)
    .await
    .expect("读缺 sales.edit 拒绝审计");
    assert_eq!(
        denied.0,
        Some(sales_noperm.user_id),
        "access.denied 应记录 actor_user_id"
    );
    assert_eq!(denied.2, "failed", "access.denied 的 result 应为 failed");
    let request_id = denied.1.expect("access.denied 应带 request_id");
    assert!(!request_id.trim().is_empty(), "request_id 不得为空");
    // 审计测试补回 count(*)==1 断言：缺 sales.edit 的业务员同一拒绝口径只应落一条审计。
    let denied_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied' AND actor_identity = $1
            AND after_data->>'permission_code' = 'sales.edit'
            AND after_data->>'endpoint_template' = '/api/v1/salesman/commission'",
    )
    .bind(format!("salesperson:SL{tag}salesnoperm"))
    .fetch_one(&fx.pool)
    .await
    .expect("读缺 sales.edit 拒绝审计条数");
    assert_eq!(
        denied_count, 1,
        "access.denied 审计 count(*) 应为 1（salesnoperm）"
    );
}

/// B4（LEO 已定）：`months_limit` 约束「我的提成」——超出时间窗的历史月份被裁剪为空，窗口内仍可见。
#[tokio::test]
#[ignore]
async fn salesman_commission_months_limit_trims_history() {
    let tag = format!("sll{}", run_suffix());
    let fx = fixture(&tag).await;
    let sales = seed_identity(
        &fx.pool,
        &tag,
        "sales",
        &unique_mobile("135"),
        "salesperson",
        "active",
    )
    .await;
    let group_id = seed_group_with_limit(
        &fx.pool,
        &tag,
        "sales",
        fx.warehouse_id,
        &["order.view", "sales.edit"],
        Some(1),
    )
    .await;
    bind_staff_credentials(&fx.pool, sales.identity_id, &tag, "sales", group_id).await;
    let customer = seed_identity(
        &fx.pool,
        &tag,
        "customer",
        &unique_mobile("135"),
        "customer",
        "active",
    )
    .await;
    let customer_id =
        seed_customer(&fx.pool, &tag, "old", &customer, Some(sales.identity_id)).await;
    let old_order = fx
        .seed_order(
            customer_id,
            customer.user_id,
            sales.identity_id,
            "old",
            120,
            "completed",
            Some(utc("2025-01-15T06:00:00Z")),
        )
        .await;
    let recent_order = fx
        .seed_order(
            customer_id,
            customer.user_id,
            sales.identity_id,
            "recent",
            80,
            "completed",
            Some(Utc::now()),
        )
        .await;
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": sales.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员登录失败：{body}");
    let token = body["token"].as_str().expect("token").to_owned();

    // 超月数：历史月份被裁剪为空（不泄露历史提成）。
    let (status, body) = get(
        &fx.router,
        "/api/v1/salesman/commission?month=2025-01",
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "历史月查询失败：{body}");
    assert_eq!(body["total_cent"], 0, "超月数应被裁剪：{body}");
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["reversals"], json!([]));

    // 窗口内：本月仍可见。
    let today = ShopTimeZone::default_cn().business_date(Utc::now());
    let month = format!("{:04}-{:02}", today.year(), today.month());
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/salesman/commission?month={month}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "本月查询失败：{body}");
    assert_eq!(body["total_cent"], 80, "窗口内提成应可见：{body}");
    assert_eq!(body["items"].as_array().expect("items").len(), 1);
    assert_eq!(body["items"][0]["order_no"], recent_order.order_no.as_str());
    assert!(
        !body.to_string().contains(&old_order.order_no),
        "超月数历史订单不得出现：{body}"
    );
}

/// B4（LEO 已定）：`/salesman/commission` 与 `/salesman/performance` 按仓库范围与月份上限裁剪；
/// 空仓库范围 fail-closed 403。
#[tokio::test]
#[ignore]
async fn b4_salesman_commission_and_performance_trim_by_warehouse_and_fail_closed_on_empty() {
    let tag = format!("slw{}", run_suffix());
    let fx = fixture(&tag).await;
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'SL 他仓', false) RETURNING id",
    )
    .bind(format!("SLWH{tag}B"))
    .fetch_one(&fx.pool)
    .await
    .expect("种他仓");

    let sales = seed_identity(
        &fx.pool,
        &tag,
        "sales",
        &unique_mobile("134"),
        "salesperson",
        "active",
    )
    .await;
    let group_id = seed_group_with_warehouses(
        &fx.pool,
        &tag,
        "sales",
        &[fx.warehouse_id],
        &["order.view", "sales.edit"],
        Some(1),
    )
    .await;
    bind_staff_credentials(&fx.pool, sales.identity_id, &tag, "sales", group_id).await;

    let customer = seed_identity(
        &fx.pool,
        &tag,
        "customer",
        &unique_mobile("134"),
        "customer",
        "active",
    )
    .await;
    let customer_id = seed_customer(
        &fx.pool,
        &tag,
        "allowed",
        &customer,
        Some(sales.identity_id),
    )
    .await;
    let customer_cross = seed_identity(
        &fx.pool,
        &tag,
        "customercross",
        &unique_mobile("134"),
        "customer",
        "active",
    )
    .await;
    let customer_cross_id = seed_customer(
        &fx.pool,
        &tag,
        "cross",
        &customer_cross,
        Some(sales.identity_id),
    )
    .await;

    let recent = Utc::now();
    let allowed_order = fx
        .seed_order(
            customer_id,
            customer.user_id,
            sales.identity_id,
            "allow",
            300,
            "completed",
            Some(recent),
        )
        .await;
    let cross_order = fx
        .seed_order(
            customer_id,
            customer.user_id,
            sales.identity_id,
            "cross",
            500,
            "completed",
            Some(recent),
        )
        .await;
    let cross_only_order = fx
        .seed_order(
            customer_cross_id,
            customer_cross.user_id,
            sales.identity_id,
            "cross2",
            700,
            "completed",
            Some(recent),
        )
        .await;
    for order_id in [cross_order.order_id, cross_only_order.order_id] {
        sqlx::query("UPDATE orders SET warehouse_id = $1 WHERE id = $2")
            .bind(other_warehouse_id)
            .bind(order_id)
            .execute(&fx.pool)
            .await
            .expect("改订单仓");
        sqlx::query("UPDATE delivery_tasks SET warehouse_id = $1 WHERE order_id = $2")
            .bind(other_warehouse_id)
            .bind(order_id)
            .execute(&fx.pool)
            .await
            .expect("改配送任务仓");
    }

    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": sales.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员登录失败：{body}");
    let token = body["token"].as_str().expect("token").to_owned();
    let today = ShopTimeZone::default_cn().business_date(Utc::now());
    let month = format!("{:04}-{:02}", today.year(), today.month());

    // 提成：只保留允许仓库订单，他仓订单被裁剪。
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/salesman/commission?month={month}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提成查询失败：{body}");
    assert_eq!(body["total_cent"], 300, "只应包含允许仓库提成：{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["order_no"], allowed_order.order_no.as_str());
    assert!(
        !body.to_string().contains(&cross_order.order_no)
            && !body.to_string().contains(&cross_only_order.order_no),
        "他仓订单不得出现：{body}"
    );

    // 业绩：订单仅统计允许仓库；新增客户按客户归属与时间窗统计（客户无仓库维度）。
    let (status, body) = get(&fx.router, "/api/v1/salesman/performance", &token).await;
    assert_eq!(status, StatusCode::OK, "业绩查询失败：{body}");
    assert_eq!(
        body["today_sales_cent"], 10000,
        "只统计允许仓库订单：{body}"
    );
    assert_eq!(body["today_order_count"], 1);
    assert_eq!(body["month_sales_cent"], 10000);
    assert_eq!(body["month_order_count"], 1);
    assert_eq!(body["today_new_customer_count"], 2);
    assert_eq!(body["month_new_customer_count"], 2);

    // 空仓库范围 fail-closed：两个端点均 403。
    let empty_sales = seed_identity(
        &fx.pool,
        &tag,
        "empty",
        &unique_mobile("134"),
        "salesperson",
        "active",
    )
    .await;
    let empty_group = seed_group_with_warehouses(
        &fx.pool,
        &tag,
        "empty",
        &[],
        &["order.view", "sales.edit"],
        Some(1),
    )
    .await;
    bind_staff_credentials(
        &fx.pool,
        empty_sales.identity_id,
        &tag,
        "empty",
        empty_group,
    )
    .await;
    let (status, body) = post_anon(
        &fx.router,
        "/api/v1/auth/mini/login",
        json!({"phone": empty_sales.phone}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "空仓业务员登录失败：{body}");
    let empty_token = body["token"].as_str().expect("token").to_owned();
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/salesman/commission?month={month}"),
        &empty_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "空仓提成必须 403：{body}");
    let (status, body) = get(&fx.router, "/api/v1/salesman/performance", &empty_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "空仓业绩必须 403：{body}");
}

/// B-02：业务员业绩汇总（仅本人、聚合口径与来源行一致、权限 403 + access.denied）。
#[tokio::test]
#[ignore]
async fn mp_b3_salesman_performance_self_only_and_permission() {
    let tag = format!("slp{}", run_suffix());
    let fx = fixture(&tag).await;
    let sales_a = seed_identity(
        &fx.pool,
        &tag,
        "salesa",
        &unique_mobile("137"),
        "salesperson",
        "active",
    )
    .await;
    let sales_b = seed_identity(
        &fx.pool,
        &tag,
        "salesb",
        &unique_mobile("137"),
        "salesperson",
        "active",
    )
    .await;
    let sales_noperm = seed_identity(
        &fx.pool,
        &tag,
        "salesnoperm",
        &unique_mobile("137"),
        "salesperson",
        "active",
    )
    .await;
    let group_id = seed_group(
        &fx.pool,
        &tag,
        "sales",
        fx.warehouse_id,
        &["order.view", "customer.view", "sales.edit"],
    )
    .await;
    let group_empty = seed_group(&fx.pool, &tag, "noedit", fx.warehouse_id, &[]).await;
    bind_staff_credentials(&fx.pool, sales_a.identity_id, &tag, "salesa", group_id).await;
    bind_staff_credentials(&fx.pool, sales_b.identity_id, &tag, "salesb", group_id).await;
    bind_staff_credentials(
        &fx.pool,
        sales_noperm.identity_id,
        &tag,
        "salesnoperm",
        group_empty,
    )
    .await;
    let token_a = format!("slp-{tag}-a");
    let token_b = format!("slp-{tag}-b");
    let token_noperm = format!("slp-{tag}-noperm");
    seed_session(&fx.pool, sales_a.user_id, sales_a.identity_id, &token_a).await;
    seed_session(&fx.pool, sales_b.user_id, sales_b.identity_id, &token_b).await;
    seed_session(
        &fx.pool,
        sales_noperm.user_id,
        sales_noperm.identity_id,
        &token_noperm,
    )
    .await;

    let customer_a = seed_identity(
        &fx.pool,
        &tag,
        "customera",
        &unique_mobile("136"),
        "customer",
        "active",
    )
    .await;
    let customer_a_id =
        seed_customer(&fx.pool, &tag, "a", &customer_a, Some(sales_a.identity_id)).await;
    let customer_a2 = seed_identity(
        &fx.pool,
        &tag,
        "customera2",
        &unique_mobile("136"),
        "customer",
        "active",
    )
    .await;
    let _customer_a2_id = seed_customer(
        &fx.pool,
        &tag,
        "a2",
        &customer_a2,
        Some(sales_a.identity_id),
    )
    .await;
    let customer_b = seed_identity(
        &fx.pool,
        &tag,
        "customerb",
        &unique_mobile("136"),
        "customer",
        "active",
    )
    .await;
    let customer_b_id =
        seed_customer(&fx.pool, &tag, "b", &customer_b, Some(sales_b.identity_id)).await;

    // A：两笔有效（各 10000）+ 取消/关闭各一笔（排除）；B：一笔 10000。
    let _ = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "p1",
            0,
            "completed",
            None,
        )
        .await;
    let _ = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "p2",
            0,
            "completed",
            None,
        )
        .await;
    let cancelled = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "pc",
            0,
            "completed",
            None,
        )
        .await;
    sqlx::query("UPDATE orders SET status = 'cancelled' WHERE id = $1")
        .bind(cancelled.order_id)
        .execute(&fx.pool)
        .await
        .expect("置取消");
    let closed = fx
        .seed_order(
            customer_a_id,
            customer_a.user_id,
            sales_a.identity_id,
            "px",
            0,
            "completed",
            None,
        )
        .await;
    sqlx::query("UPDATE orders SET status = 'closed' WHERE id = $1")
        .bind(closed.order_id)
        .execute(&fx.pool)
        .await
        .expect("置关闭");
    let _ = fx
        .seed_order(
            customer_b_id,
            customer_b.user_id,
            sales_b.identity_id,
            "pb",
            0,
            "completed",
            None,
        )
        .await;

    // 口径断言：与来源订单/客户行集一致（排除 cancelled/closed）；显式使用与接口相同的
    // 店铺时区今日/本月时间窗，消除跨日/跨月 flake。
    let shop_tz = ShopTimeZone::default_cn();
    let now = Utc::now();
    let today = shop_tz.business_date(now);
    let month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).expect("月初");
    let (next_year, next_month) = if today.month() == 12 {
        (today.year() + 1, 1)
    } else {
        (today.year(), today.month() + 1)
    };
    let next_month_start = NaiveDate::from_ymd_opt(next_year, next_month, 1).expect("下月初");
    let today_from = shop_tz.business_day_start_utc(today).expect("今日起点");
    let today_to = shop_tz
        .business_day_start_utc(today.checked_add_days(Days::new(1)).expect("明日"))
        .expect("今日终点");
    let month_from = shop_tz
        .business_day_start_utc(month_start)
        .expect("本月起点");
    let month_to = shop_tz
        .business_day_start_utc(next_month_start)
        .expect("本月终点");
    let (source_today_sales, source_today_orders): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(payable_cent), 0)::bigint, count(*)::bigint
           FROM orders
          WHERE salesperson_id = $1 AND status NOT IN ('cancelled', 'closed')
            AND placed_at >= $2 AND placed_at < $3",
    )
    .bind(sales_a.identity_id)
    .bind(today_from)
    .bind(today_to)
    .fetch_one(&fx.pool)
    .await
    .expect("来源今日订单汇总");
    let (source_month_sales, source_month_orders): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(payable_cent), 0)::bigint, count(*)::bigint
           FROM orders
          WHERE salesperson_id = $1 AND status NOT IN ('cancelled', 'closed')
            AND placed_at >= $2 AND placed_at < $3",
    )
    .bind(sales_a.identity_id)
    .bind(month_from)
    .bind(month_to)
    .fetch_one(&fx.pool)
    .await
    .expect("来源本月订单汇总");
    let source_today_customers: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM customers
          WHERE salesperson_id = $1 AND created_at >= $2 AND created_at < $3",
    )
    .bind(sales_a.identity_id)
    .bind(today_from)
    .bind(today_to)
    .fetch_one(&fx.pool)
    .await
    .expect("来源今日客户计数");
    let source_month_customers: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM customers
          WHERE salesperson_id = $1 AND created_at >= $2 AND created_at < $3",
    )
    .bind(sales_a.identity_id)
    .bind(month_from)
    .bind(month_to)
    .fetch_one(&fx.pool)
    .await
    .expect("来源本月客户计数");
    assert_eq!(source_today_sales, 20000);
    assert_eq!(source_today_orders, 2);
    assert_eq!(source_month_sales, 20000);
    assert_eq!(source_month_orders, 2);
    assert_eq!(source_today_customers, 2);
    assert_eq!(source_month_customers, 2);

    let (status, body) = get(&fx.router, "/api/v1/salesman/performance", &token_a).await;
    assert_eq!(status, StatusCode::OK, "业绩汇总失败：{body}");
    let month = today.format("%Y-%m").to_string();
    assert_eq!(body["month"], month.as_str());
    assert_eq!(body["today_sales_cent"], source_today_sales);
    assert_eq!(body["month_sales_cent"], source_month_sales);
    assert_eq!(body["today_order_count"], source_today_orders);
    assert_eq!(body["month_order_count"], source_month_orders);
    assert_eq!(body["today_new_customer_count"], source_today_customers);
    assert_eq!(body["month_new_customer_count"], source_month_customers);

    // 仅本人：B 只看到自己的 1 单 / 1 客户。
    let (status, body_b) = get(&fx.router, "/api/v1/salesman/performance", &token_b).await;
    assert_eq!(status, StatusCode::OK, "B 汇总失败：{body_b}");
    assert_eq!(body_b["today_sales_cent"], 10000);
    assert_eq!(body_b["today_order_count"], 1);
    assert_eq!(body_b["today_new_customer_count"], 1);

    // 缺 sales.edit：403 + access.denied。
    let (status, denied) = get(&fx.router, "/api/v1/salesman/performance", &token_noperm).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["code"], "FORBIDDEN");
    let denied: (Option<i64>, Option<String>, String) = sqlx::query_as(
        "SELECT actor_user_id, request_id, result FROM audit_logs
          WHERE action = 'access.denied' AND actor_identity = $1
            AND after_data->>'permission_code' = 'sales.edit'",
    )
    .bind(format!("salesperson:SL{tag}salesnoperm"))
    .fetch_one(&fx.pool)
    .await
    .expect("读拒绝审计");
    assert_eq!(denied.0, Some(sales_noperm.user_id));
    assert_eq!(denied.2, "failed");
    let request_id = denied.1.expect("request_id");
    assert!(!request_id.trim().is_empty());

    // 非业务员身份：403 + access.denied；错误方法 4xx。
    let customer_token = format!("slp-{tag}-customer");
    seed_session(
        &fx.pool,
        customer_a.user_id,
        customer_a.identity_id,
        &customer_token,
    )
    .await;
    let (status, denied) = get(&fx.router, "/api/v1/salesman/performance", &customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    let denied: (Option<i64>, Option<String>, String) = sqlx::query_as(
        "SELECT actor_user_id, request_id, result FROM audit_logs
          WHERE action = 'access.denied' AND actor_identity = $1
            AND after_data->>'permission_code' = 'sales.edit'",
    )
    .bind(format!("customer:SL{tag}customera"))
    .fetch_one(&fx.pool)
    .await
    .expect("读非业务员拒绝审计");
    assert_eq!(denied.0, Some(customer_a.user_id));
    assert_eq!(denied.2, "failed");
    let request_id = denied.1.expect("request_id");
    assert!(!request_id.trim().is_empty());
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/salesman/performance")
        .header("authorization", format!("Bearer {token_a}"))
        .body(Body::empty())
        .expect("构造 POST");
    let (status, _, _) = send(&fx.router, request).await;
    assert!(status.is_client_error() && status != StatusCode::NOT_FOUND);
}
