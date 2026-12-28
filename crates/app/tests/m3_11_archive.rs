//! M3-11 配送员与回收商品档案（真实数据库）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_11_archive -- --include-ignored --nocapture
//! ```
//! 三个用例默认 `#[ignore]`（无库时不静默 `return` 假通过）：被显式运行时若未设置
//! `B2B_TEST_DATABASE_URL` 直接 panic。
//!
//! 覆盖（M3 §6.2 M3-11 DoD）：
//! - 配送员档案 `GET/POST /admin/couriers`、`PUT /admin/couriers/{id}/status`：
//!   权限 `delivery.manage`（U101）、绑定身份校验、停用前在途任务 409、停用后派单
//!   422 `COURIER_UNAVAILABLE`、停用后抢单/进厅拒绝；
//! - 回收商品档案 `GET/POST /admin/recovery-products`、`PUT .../status`：
//!   权限 `catalog.edit`（U101）、名称唯一/单价 > 0、停用不影响历史快照、停用后签收
//!   422 `RECOVERY_PRODUCT_DISABLED`；
//! - U102：后台任务列表预估配送费只在 `cost.view` + `can_view_cost` 双条件满足时下发，
//!   档案响应不含成本/费用字段。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M3-archive-pass";

struct CourierFixture {
    courier_id: i64,
    identity_id: i64,
    token: String,
    name: String,
    phone: String,
}

struct SeededTask {
    order_no: String,
    task_no: String,
    task_id: i64,
    order_item_id: i64,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    customer_identity_id: i64,
    sku_id: i64,
    box_unit_id: i64,
    courier: CourierFixture,
    /// 未绑定档案的 `courier` 身份（用于显式 identity_id 建档案）。
    unbound_identity_id: i64,
    /// 第二个未绑定 `courier` 身份（用于「显式身份 + 已占用手机号」预检）。
    unbound2_identity_id: i64,
    /// 已停用的 `courier` 身份（显式绑定应 422）。
    disabled_identity_id: i64,
    /// `delivery.manage` + `order.view`，无 `cost.view` / `can_view_cost=false`。
    manager: String,
    /// 只有 `catalog.edit`。
    catalog: String,
    /// 只有 `order.view`（U101 无权限）。
    readonly: String,
    /// 有 `cost.view` 但 `can_view_cost=false`（U102 缺一不可）。
    cost_denied: String,
    /// 双条件满足（U102 对照）。
    cost_ok: String,
}

impl Fixture {
    /// 种一张订单 + 一行明细 + 配送任务（任务号/单号带本用例 tag）。
    #[allow(clippy::too_many_arguments)]
    async fn seed_task(
        &self,
        suffix: &str,
        order_status: &str,
        task_status: &str,
        courier_id: Option<i64>,
        payment_method: &str,
        qty: i64,
        unit_fee_cent: i64,
    ) -> SeededTask {
        let order_no = format!("XS2026{}{suffix}", self.tag);
        let task_no = format!("PS2026{}{suffix}", self.tag);
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 48000, 48000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, $6, $7, 48000, 48000, 0,
                     '丁老板', '13900003333', '上海市浦东新区 M11 路 11 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.customer_user_id)
        .bind(self.warehouse_id)
        .bind(payment_method)
        .bind(order_status)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M11 档案测试品', '500ml×12', '箱', 12, $4, $4 * 12,
                     4800, 'base', $4 * 4800, $4 * 4800, $5)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .bind(qty)
        .bind(unit_fee_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        let task_id: i64 = sqlx::query_scalar(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING id",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(task_status)
        .bind(courier_id)
        .fetch_one(&self.pool)
        .await
        .expect("种配送任务");
        SeededTask {
            order_no,
            task_no,
            task_id,
            order_item_id,
        }
    }

    async fn task_status(&self, task_no: &str) -> (String, Option<i64>) {
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(task_no)
            .fetch_one(&self.pool)
            .await
            .expect("读任务状态")
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
    }

    async fn sign_count(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM sign_records sr
               JOIN delivery_tasks t ON t.id = sr.task_id
              WHERE t.task_no = $1",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读签收数")
    }

    async fn recovery_snapshot(&self, task_no: &str) -> Option<(String, i64)> {
        sqlx::query_as(
            "SELECT ri.product_name, ri.unit_price_cent
               FROM recovery_items ri
               JOIN sign_records sr ON sr.id = ri.sign_id
               JOIN delivery_tasks t ON t.id = sr.task_id
              WHERE t.task_no = $1
              ORDER BY ri.id
              LIMIT 1",
        )
        .bind(task_no)
        .fetch_optional(&self.pool)
        .await
        .expect("读回收快照")
    }
}

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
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

async fn post(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn put(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::PUT)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post_with_key(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("idempotency-key", key)
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

async fn add_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let token = format!("m3-archive-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_archive_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS11{tag}C{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let name = format!("档案配送员{index}{tag}");
    let phone = format!("137{tag}{index}");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(&name)
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种配送员档案");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种配送员会话");
    CourierFixture {
        courier_id,
        identity_id,
        token,
        name,
        phone,
    }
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
    let (status, _, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

#[allow(clippy::too_many_arguments)]
async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    can_view_cost: bool,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, ARRAY[]::bigint[], 'all', 'all', $2, $3, NULL)
         RETURNING id",
    )
    .bind(format!("M3-archive-group-{suffix}-{tag}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m3_archive_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_archive_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3A11{suffix}{tag}"))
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

async fn fixture(tag: &str) -> Fixture {
    let url = database_url();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M11 档案仓', false)
         RETURNING id",
    )
    .bind(format!("M11WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M11档案分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M11 档案测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M11PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M11SKU{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 4800) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");

    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_archive_customer_{tag}"))
            .bind(format!("136{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M3KH11{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M11 档案客户{tag}"))
    .bind(format!("136{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let courier = add_courier(&pool, tag, 0).await;

    // 未绑定档案的 courier 身份（显式 identity_id 建档案用）。
    let unbound_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_archive_unbound_{tag}"))
            .bind(format!("135{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种未绑定用户");
    let unbound_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(unbound_user_id)
    .bind(format!("PS11{tag}U"))
    .fetch_one(&pool)
    .await
    .expect("种未绑定配送员身份");

    let unbound2_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_archive_unbound2_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种第二未绑定用户");
    let unbound2_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(unbound2_user_id)
    .bind(format!("PS11{tag}U2"))
    .fetch_one(&pool)
    .await
    .expect("种第二未绑定配送员身份");

    let disabled_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_archive_disabled_{tag}"))
            .bind(format!("138{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种停用身份用户");
    let disabled_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code, status)
         VALUES ($1, 'courier', $2, 'disabled') RETURNING id",
    )
    .bind(disabled_user_id)
    .bind(format!("PS11{tag}D"))
    .fetch_one(&pool)
    .await
    .expect("种停用配送员身份");

    let manager = add_staff(
        &pool,
        tag,
        "manage",
        vec!["delivery.manage".to_owned(), "order.view".to_owned()],
        false,
    )
    .await;
    let catalog = add_staff(
        &pool,
        tag,
        "catalog",
        vec!["catalog.edit".to_owned()],
        false,
    )
    .await;
    let readonly = add_staff(&pool, tag, "read", vec!["order.view".to_owned()], false).await;
    let cost_denied = add_staff(
        &pool,
        tag,
        "costdeny",
        vec![
            "delivery.manage".to_owned(),
            "order.view".to_owned(),
            "cost.view".to_owned(),
        ],
        false,
    )
    .await;
    let cost_ok = add_staff(
        &pool,
        tag,
        "costok",
        vec![
            "delivery.manage".to_owned(),
            "order.view".to_owned(),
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
    let router = b2b_app::build_router(state);
    let manager = staff_login(&router, &manager).await;
    let catalog = staff_login(&router, &catalog).await;
    let readonly = staff_login(&router, &readonly).await;
    let cost_denied = staff_login(&router, &cost_denied).await;
    let cost_ok = staff_login(&router, &cost_ok).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_user_id,
        customer_identity_id,
        sku_id,
        box_unit_id,
        courier,
        unbound_identity_id,
        unbound2_identity_id,
        disabled_identity_id,
        manager,
        catalog,
        readonly,
        cost_denied,
        cost_ok,
    }
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026%{tag}%'");
    let statements = [
        format!("DELETE FROM outbox_events WHERE dedupe_key LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sign_records WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM cash_collections WHERE task_id IN
               (SELECT t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
                 WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM return_inbound_items WHERE inbound_id IN
               (SELECT id FROM return_inbounds WHERE order_id IN
                  (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM return_inbounds WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_coupons WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id =
               (SELECT id FROM customers WHERE company_name = 'M11 档案客户{tag}')"
        ),
        format!("DELETE FROM recovery_products WHERE name LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%'))"
        ),
        format!(
            "DELETE FROM staff_credentials WHERE login_name LIKE '%{tag}%' OR identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM couriers WHERE phone LIKE '%{tag}%'"),
        format!("DELETE FROM customers WHERE company_name = 'M11 档案客户{tag}'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%' OR phone LIKE '%{tag}%'"),
        format!("DELETE FROM permission_groups WHERE name LIKE '%{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M11SKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M11SKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M11PT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M11档案分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M11WH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

fn find_by<'a>(items: &'a Value, key: &str, value: &str) -> Option<&'a Value> {
    items
        .as_array()?
        .iter()
        .find(|item| item.get(key).and_then(Value::as_str) == Some(value))
}

/// U101 + U102 + 档案 CRUD/校验。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn archive_crud_permissions_validation_and_cost_hiding() {
    let tag = format!("arc{}", run_suffix());
    let fx = fixture(&tag).await;

    // U101：无权限账号对全部档案入口 403；缺对应授权项分别 403。
    let forbidden_calls = [
        (
            Method::GET,
            "/api/v1/admin/couriers".to_owned(),
            Value::Null,
        ),
        (
            Method::POST,
            "/api/v1/admin/couriers".to_owned(),
            json!({"name": "无权限", "phone": format!("134{tag}")}),
        ),
        (
            Method::PUT,
            format!("/api/v1/admin/couriers/{}/status", fx.courier.courier_id),
            json!({"status": "disabled"}),
        ),
        (
            Method::GET,
            "/api/v1/admin/recovery-products".to_owned(),
            Value::Null,
        ),
        (
            Method::POST,
            "/api/v1/admin/recovery-products".to_owned(),
            json!({"name": format!("无权限回收{tag}"), "unit_name": "个", "unit_price_cent": 100}),
        ),
        (
            Method::PUT,
            "/api/v1/admin/recovery-products/999999999/status".to_owned(),
            json!({"status": "off"}),
        ),
    ];
    for (method, uri, body) in forbidden_calls {
        let (status, _) = send_as(&fx.router, method, &uri, &fx.readonly, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "无权限 {uri} 应 403");
    }
    // manager 缺 catalog.edit；catalog 缺 delivery.manage。
    let (status, _) = get(&fx.router, "/api/v1/admin/recovery-products", &fx.manager).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 catalog.edit 应 403");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/recovery-products",
        &fx.manager,
        json!({"name": format!("无权限回收{tag}"), "unit_name": "个", "unit_price_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 catalog.edit 新建应 403");
    let (status, _) = get(&fx.router, "/api/v1/admin/couriers", &fx.catalog).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 delivery.manage 应 403");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.catalog,
        json!({"name": "无权限", "phone": format!("134{tag}")}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 delivery.manage 新建应 403"
    );

    // 配送员档案：列表/筛选。
    let (status, body) = get(&fx.router, "/api/v1/admin/couriers", &fx.manager).await;
    assert_eq!(status, StatusCode::OK, "配送员列表失败：{body}");
    let mine = find_by(&body, "phone", &fx.courier.phone).expect("列表含本用例配送员");
    assert_eq!(mine["name"].as_str(), Some(fx.courier.name.as_str()));
    assert_eq!(mine["identity_id"], fx.courier.identity_id);
    assert_eq!(mine["status"], "active");
    assert_eq!(mine["identity_status"], "active");
    assert_eq!(mine["active_task_count"], 0);
    for key in [
        "estimated_delivery_fee_cent",
        "total_cost",
        "unit_cost",
        "delivery_fee_cent",
    ] {
        assert!(
            mine.get(key).is_none(),
            "配送员档案不得含费用/成本字段 {key}"
        );
    }
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/couriers?status=bogus",
        &fx.manager,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法状态筛选应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "status");

    // 新建校验。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({"name": " ", "phone": " "}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空字段应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let fields: Vec<&str> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .filter_map(|item| item["field"].as_str())
        .collect();
    assert!(fields.contains(&"name") && fields.contains(&"phone"));
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({"name": "错身份", "phone": format!("133{tag}"), "identity_id": fx.customer_identity_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非 courier 身份应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "identity_id");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({"name": "不存在身份", "phone": format!("132{tag}"), "identity_id": 999999999}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "不存在身份应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "identity_id");
    // 显式绑定已停用的 courier 身份 → 422（校验 identities.status）。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({
            "name": format!("停用身份配送员{tag}"),
            "phone": format!("133{tag}"),
            "identity_id": fx.disabled_identity_id,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用身份绑定应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "identity_id");
    // 手机号命中已有非 courier 身份的用户 → 422，提示改用显式 identity_id。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({"name": format!("复用客户账号{tag}"), "phone": format!("136{tag}")}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "复用非 courier 账号应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "phone");
    assert!(
        body["details"][0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("identity_id"),
        "错误提示必须引导改用显式 identity_id：{body}"
    );

    // 显式 identity_id 建档案 → 201；重复绑定 422。
    let bound_phone = format!("131{tag}");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({
            "name": format!("绑定配送员{tag}"),
            "phone": bound_phone,
            "identity_id": fx.unbound_identity_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "绑定身份建档案失败：{body}");
    assert_eq!(body["identity_id"], fx.unbound_identity_id);
    assert_eq!(body["status"], "active");
    assert_eq!(body["active_task_count"], 0);
    let bound_id = body["courier_id"].as_i64().expect("courier_id");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({
            "name": format!("重复绑定{tag}"),
            "phone": format!("130{tag}"),
            "identity_id": fx.unbound_identity_id,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重复绑定应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "identity_id");
    // 显式身份但手机号已被其他档案占用 → 422 `field=phone`（事务内唯一预检）。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({
            "name": format!("占用手机号{tag}"),
            "phone": bound_phone,
            "identity_id": fx.unbound2_identity_id,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已占用手机号应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "phone");

    // 不传 identity_id：按手机号建用户 + courier 身份 + 档案；同手机号再建 422。
    let new_phone = format!("129{tag}");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({"name": format!("新建配送员{tag}"), "phone": new_phone}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建配送员失败：{body}");
    let new_id = body["courier_id"].as_i64().expect("courier_id");
    let new_identity = body["identity_id"].as_i64().expect("identity_id");
    let (kind, phone): (String, String) = sqlx::query_as(
        "SELECT i.kind, u.phone FROM identities i JOIN users u ON u.id = i.user_id WHERE i.id = $1",
    )
    .bind(new_identity)
    .fetch_one(&fx.pool)
    .await
    .expect("读新建身份");
    assert_eq!(kind, "courier");
    assert_eq!(phone, new_phone);
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/couriers",
        &fx.manager,
        json!({"name": format!("重复手机号{tag}"), "phone": new_phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重复手机号应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "phone");

    // 启停校验与幂等。
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/couriers/{bound_id}/status"),
        &fx.manager,
        json!({"status": "bogus"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法启停状态应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "status");
    let (status, _) = put(
        &fx.router,
        "/api/v1/admin/couriers/999999999/status",
        &fx.manager,
        json!({"status": "disabled"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在配送员应 404");
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/couriers/{bound_id}/status"),
        &fx.manager,
        json!({"status": "disabled"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用配送员失败：{body}");
    assert_eq!(body["status"], "disabled");
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/couriers/{bound_id}/status"),
        &fx.manager,
        json!({"status": "disabled"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复停用应幂等 200：{body}");
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/couriers?status=disabled",
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用列表失败：{body}");
    assert!(
        find_by(&body, "phone", &bound_phone).is_some(),
        "停用列表应包含已停用配送员"
    );
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/couriers?status=active",
        &fx.manager,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "在用列表失败：{body}");
    assert!(
        find_by(&body, "phone", &bound_phone).is_none(),
        "在用列表不应包含已停用配送员"
    );
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/couriers/{new_id}/status"),
        &fx.manager,
        json!({"status": "active"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用配送员失败：{body}");
    assert_eq!(body["status"], "active");
    // 运维可区分档案状态与身份状态：身份停用而档案仍 active 时分别返回。
    sqlx::query("UPDATE identities SET status = 'disabled' WHERE id = $1")
        .bind(new_identity)
        .execute(&fx.pool)
        .await
        .expect("置身份停用");
    let (status, body) = get(&fx.router, "/api/v1/admin/couriers", &fx.manager).await;
    assert_eq!(status, StatusCode::OK, "配送员列表失败：{body}");
    let mine = find_by(&body, "phone", &new_phone).expect("列表含新建配送员");
    assert_eq!(mine["status"], "active");
    assert_eq!(mine["identity_status"], "disabled");

    // 回收商品档案：列表/新建/校验/启停。
    let (status, body) = get(&fx.router, "/api/v1/admin/recovery-products", &fx.catalog).await;
    assert_eq!(status, StatusCode::OK, "回收商品列表失败：{body}");
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/recovery-products?status=bogus",
        &fx.catalog,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法筛选应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "status");

    let product_name = format!("周转箱M11{tag}");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/recovery-products",
        &fx.catalog,
        json!({"name": " ", "unit_name": " ", "unit_price_cent": 0}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法回收商品应 422：{body}"
    );
    let fields: Vec<&str> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .filter_map(|item| item["field"].as_str())
        .collect();
    assert!(
        fields.contains(&"name")
            && fields.contains(&"unit_name")
            && fields.contains(&"unit_price_cent")
    );
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/recovery-products",
        &fx.catalog,
        json!({"name": product_name, "unit_name": "个", "unit_price_cent": 1000}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建回收商品失败：{body}");
    assert_eq!(body["name"].as_str(), Some(product_name.as_str()));
    assert_eq!(body["unit_name"], "个");
    assert_eq!(body["unit_price_cent"], 1000);
    assert_eq!(body["status"], "on");
    let product_id = body["recovery_product_id"].as_i64().expect("id");
    for key in ["total_cost", "unit_cost", "estimated_delivery_fee_cent"] {
        assert!(body.get(key).is_none(), "回收商品档案不得含成本字段 {key}");
    }
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/recovery-products",
        &fx.catalog,
        json!({"name": product_name, "unit_name": "个", "unit_price_cent": 2000}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重名应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "name");
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/recovery-products/{product_id}/status"),
        &fx.catalog,
        json!({"status": "bogus"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法状态应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "status");
    let (status, _) = put(
        &fx.router,
        "/api/v1/admin/recovery-products/999999999/status",
        &fx.catalog,
        json!({"status": "off"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在回收商品应 404");
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/recovery-products/{product_id}/status"),
        &fx.catalog,
        json!({"status": "off"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用回收商品失败：{body}");
    assert_eq!(body["status"], "off");
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/recovery-products/{product_id}/status"),
        &fx.catalog,
        json!({"status": "off"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复停用应幂等 200：{body}");
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/recovery-products?status=off",
        &fx.catalog,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用回收商品列表失败：{body}");
    assert!(find_by(&body, "name", &product_name).is_some());
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/recovery-products?status=on",
        &fx.catalog,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用回收商品列表失败：{body}");
    assert!(find_by(&body, "name", &product_name).is_none());

    // U102：后台任务列表预估配送费按 cost.view + can_view_cost 双条件下发。
    let seeded = fx
        .seed_task(
            "cost",
            "pending_delivery",
            "pending_delivery",
            Some(fx.courier.courier_id),
            "cod",
            10,
            300,
        )
        .await;
    let uri = format!(
        "/api/v1/admin/delivery-tasks?courier_id={}",
        fx.courier.courier_id
    );
    for token in [&fx.manager, &fx.cost_denied] {
        let (status, body) = get(&fx.router, &uri, token.as_str()).await;
        assert_eq!(status, StatusCode::OK, "后台任务列表失败：{body}");
        let item = find_by(&body["items"], "task_no", &seeded.task_no).expect("任务在列表中");
        assert!(
            item.get("estimated_delivery_fee_cent").is_none(),
            "缺 cost.view 或 can_view_cost=false 时不得下发预估配送费"
        );
    }
    let (status, body) = get(&fx.router, &uri, &fx.cost_ok).await;
    assert_eq!(status, StatusCode::OK, "双条件任务列表失败：{body}");
    let item = find_by(&body["items"], "task_no", &seeded.task_no).expect("任务在列表中");
    assert_eq!(item["estimated_delivery_fee_cent"], 3_000);
}

/// 停用配送员：在途任务阻止（409）；停用后派单 422、抢单/进厅拒绝。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn courier_disable_blocks_assign_and_grab_but_requires_no_active_tasks() {
    let tag = format!("cd{}", run_suffix());
    let fx = fixture(&tag).await;
    let courier_id = fx.courier.courier_id;

    // 两个在途任务（pending_delivery + delivering）都计入 active_task_count。
    let first = fx
        .seed_task(
            "d1",
            "pending_delivery",
            "pending_delivery",
            Some(courier_id),
            "cod",
            10,
            300,
        )
        .await;
    let second = fx
        .seed_task(
            "d2",
            "delivering",
            "delivering",
            Some(courier_id),
            "cod",
            10,
            300,
        )
        .await;
    let (status, body) = get(&fx.router, "/api/v1/admin/couriers", &fx.manager).await;
    assert_eq!(status, StatusCode::OK, "配送员列表失败：{body}");
    let mine = find_by(&body, "phone", &fx.courier.phone).expect("列表含本用例配送员");
    assert_eq!(mine["active_task_count"], 2);

    // 仍有在途任务：停用 409，顶层 current_status / allowed_actions，档案仍 active。
    let uri = format!("/api/v1/admin/couriers/{courier_id}/status");
    let (status, body) = put(&fx.router, &uri, &fx.manager, json!({"status": "disabled"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "在途任务未清应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "active");
    assert_eq!(body["allowed_actions"], json!([]));
    assert!(body.get("details").is_none(), "409 不使用 details");
    let (status, body) = get(&fx.router, "/api/v1/admin/couriers", &fx.manager).await;
    assert_eq!(status, StatusCode::OK, "配送员列表失败：{body}");
    let mine = find_by(&body, "phone", &fx.courier.phone).expect("列表含本用例配送员");
    assert_eq!(mine["status"], "active");

    // 在途任务清掉后允许停用。
    sqlx::query("UPDATE delivery_tasks SET status = 'completed' WHERE id = ANY($1)")
        .bind(vec![first.task_id, second.task_id])
        .execute(&fx.pool)
        .await
        .expect("置任务完成");
    let (status, body) = put(&fx.router, &uri, &fx.manager, json!({"status": "disabled"})).await;
    assert_eq!(status, StatusCode::OK, "清空在途后应可停用：{body}");
    assert_eq!(body["status"], "disabled");
    assert_eq!(body["active_task_count"], 0);

    // 停用配送员不可被派单：422 COURIER_UNAVAILABLE，任务/订单不变。
    let assign_task = fx
        .seed_task(
            "assign",
            "pending_assign",
            "pending_assign",
            None,
            "cod",
            10,
            300,
        )
        .await;
    let (status, body) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{}/assign", assign_task.task_no),
        &fx.manager,
        &format!("assign-{tag}"),
        json!({"courier_id": courier_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用配送员派单应 422：{body}"
    );
    assert_eq!(body["code"], "COURIER_UNAVAILABLE");
    assert_eq!(body["details"][0]["field"], "courier_id");
    assert_eq!(
        fx.task_status(&assign_task.task_no).await,
        ("pending_assign".to_owned(), None)
    );
    assert_eq!(
        fx.order_status(&assign_task.order_no).await,
        "pending_assign"
    );

    // 停用配送员不可抢单/进厅：403 IDENTITY_DISABLED，任务仍待抢单。
    let grab_task = fx
        .seed_task("grab", "pending_grab", "pending_grab", None, "cod", 10, 300)
        .await;
    let (status, body) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{}/grab", grab_task.task_no),
        &fx.courier.token,
        &format!("grab-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用配送员抢单应 403：{body}"
    );
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    assert_eq!(
        fx.task_status(&grab_task.task_no).await,
        ("pending_grab".to_owned(), None)
    );
    let (status, body) = get(
        &fx.router,
        "/api/v1/delivery-tasks?scope=pool",
        &fx.courier.token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用配送员进厅应 403：{body}"
    );
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    assert!(
        body.get("items").is_none(),
        "大厅成功返回分页对象；403 不得返回任务列表：{body}"
    );
    assert!(
        !body.to_string().contains(&grab_task.task_no),
        "403 不得回显任务号：{body}"
    );
}

/// 停用回收商品：不影响历史快照；停用后签收 422 RECOVERY_PRODUCT_DISABLED。
#[ignore = "需要 B2B_TEST_DATABASE_URL；CI sqlx job 以 --include-ignored 显式运行"]
#[tokio::test]
async fn recovery_product_disable_keeps_snapshot_and_blocks_sign() {
    let tag = format!("rp{}", run_suffix());
    let fx = fixture(&tag).await;

    // 新建回收商品（启用）。
    let product_name = format!("周转箱RP{tag}");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/recovery-products",
        &fx.catalog,
        json!({"name": product_name, "unit_name": "个", "unit_price_cent": 1000}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建回收商品失败：{body}");
    let product_id = body["recovery_product_id"].as_i64().expect("product_id");

    // 先签收一单（启用商品）→ 落快照。
    let signed = fx
        .seed_task(
            "s1",
            "delivering",
            "delivering",
            Some(fx.courier.courier_id),
            "cod",
            10,
            300,
        )
        .await;
    let (status, body) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{}/sign", signed.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-s1"),
        json!({
            "signer_name": "丁老板",
            "items": [{"order_item_id": signed.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": product_id, "qty": 20}],
            "actual_collected_cent": 28000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用回收商品签收失败：{body}");
    assert_eq!(body["recovery_cent"], 20_000);
    assert_eq!(
        fx.recovery_snapshot(&signed.task_no).await,
        Some((product_name.clone(), 1000))
    );

    // 停用回收商品。
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/recovery-products/{product_id}/status"),
        &fx.catalog,
        json!({"status": "off"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用回收商品失败：{body}");
    assert_eq!(body["status"], "off");
    // 历史快照不受停用影响。
    assert_eq!(
        fx.recovery_snapshot(&signed.task_no).await,
        Some((product_name.clone(), 1000)),
        "停用不得改写历史回收快照"
    );

    // 停用后签收 422 RECOVERY_PRODUCT_DISABLED，不落签收、不改状态。
    let blocked = fx
        .seed_task(
            "s2",
            "delivering",
            "delivering",
            Some(fx.courier.courier_id),
            "cod",
            10,
            300,
        )
        .await;
    let (status, body) = post_with_key(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{}/sign", blocked.task_no),
        &fx.courier.token,
        &format!("sign-{tag}-s2"),
        json!({
            "signer_name": "丁老板",
            "items": [{"order_item_id": blocked.order_item_id, "qty_received": 10}],
            "recovery_items": [{"recovery_product_id": product_id, "qty": 20}],
            "actual_collected_cent": 28000,
            "pay_channel": "cash",
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用商品签收应 422：{body}"
    );
    assert_eq!(body["code"], "RECOVERY_PRODUCT_DISABLED");
    assert_eq!(
        body["details"][0]["field"],
        "recovery_items[0].recovery_product_id"
    );
    assert_eq!(fx.sign_count(&blocked.task_no).await, 0);
    assert_eq!(
        fx.task_status(&blocked.task_no).await,
        ("delivering".to_owned(), Some(fx.courier.courier_id))
    );
    assert_eq!(fx.order_status(&blocked.order_no).await, "delivering");
}

async fn send_as(
    router: &Router,
    method: Method,
    uri: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    let payload = if body.is_null() {
        Body::empty()
    } else {
        builder = builder.header("content-type", "application/json");
        Body::from(body.to_string())
    };
    let request = builder.body(payload).expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}
