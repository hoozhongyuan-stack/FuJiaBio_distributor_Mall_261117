//! M3-05 配送任务生命周期（真实数据库）。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_05_delivery -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-05 DoD）：
//! - U74 派单：任务与订单同向进入 `pending_delivery`，责任人/派单人/时间落库，审计 1 条；
//! - U75 发布 → 抢单：大厅不再出现该任务，`mine` 只返回本人任务，pool/mine 不串；
//! - U100 配送身份停用后旧会话进厅 403 `IDENTITY_DISABLED`，且不返回任何任务行；
//! - U107 100 名配送员并发抢 1 单：恰 1 人成功，其余 409 且顶层带
//!   `current_status` + `allowed_actions`；
//! - U108 派单与发布并发：只有一个成功，不出现「待抢单又已有责任人」；
//! - U120 同一责任人重复抢单：200 返回首次结果，`assigned_at` 不变；
//! - U121 同键重复发布/派单：不产生第二条记录与第二条审计；
//! - D3 撤销发布、D6 开始配送（非责任人 403）、大厅行不含成本/提成/预估配送费、
//!   后台列表按 `cost.view` 双条件决定是否下发预估配送费。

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
use tokio::task::JoinSet;
use tower::ServiceExt;

const PASSWORD: &str = "M3-delivery-pass";

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

/// 配送员夹具（身份 + 档案 + 会话）。
struct CourierFixture {
    courier_id: i64,
    identity_id: i64,
    token: String,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    staff: String,
    staff_readonly: String,
    staff_cost: String,
    warehouse_id: i64,
    area_id: i64,
    customer_id: i64,
    sku_id: i64,
    unit_id: i64,
    user_id: i64,
    couriers: Vec<CourierFixture>,
}

impl Fixture {
    /// 种一张订单（不建配送任务），返回 `(order_no, order_id)`。
    async fn seed_order(&self, suffix: &str, status: &str) -> (String, i64) {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 46800, 46800, now() + interval '1 day')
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
                payment_method, status, goods_amount_cent, payable_cent,
                receiver, receiver_phone, receiver_address, delivery_area_id, expected_slot)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', $6, 46800, 46800,
                     '丁老板', '13900001111', '上海市浦东新区 M5 路 1 号', $7, 'am')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.user_id)
        .bind(self.warehouse_id)
        .bind(status)
        .bind(self.area_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        sqlx::query(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M3 配送测试品', '500ml×12', '箱', 12, 10, 120, 4680, 'base',
                     46800, 46800, 300)",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.unit_id)
        .execute(&self.pool)
        .await
        .expect("种订单行");

        (order_no, order_id)
    }

    /// 种一张订单 + 一个配送任务（订单与任务状态保持一致）。
    async fn seed_task(
        &self,
        suffix: &str,
        status: &str,
        courier_id: Option<i64>,
    ) -> (String, String) {
        let (order_no, order_id) = self.seed_order(suffix, status).await;
        let task_no = format!("PS2026{}{suffix}", self.tag);

        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, grab_published_at)
             VALUES ($1, $2, $3, $4, $5,
                     CASE WHEN $4 = 'pending_grab' THEN now() ELSE NULL END)",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(status)
        .bind(courier_id)
        .execute(&self.pool)
        .await
        .expect("种配送任务");

        (order_no, task_no)
    }

    async fn task_status(&self, task_no: &str) -> (String, Option<i64>) {
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(task_no)
            .fetch_one(&self.pool)
            .await
            .expect("读任务")
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
    }

    async fn audit_count(&self, task_no: &str, event: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs a
               JOIN delivery_tasks t ON t.id = a.object_id
              WHERE a.object_type = 'delivery_task' AND a.action = $1 AND t.task_no = $2",
        )
        .bind(event)
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读审计")
    }

    async fn task_count_for_order(&self, order_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM delivery_tasks t
               JOIN orders o ON o.id = t.order_id
              WHERE o.order_no = $1",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读任务数")
    }

    async fn set_courier_status(&self, courier_id: i64, status: &str) {
        sqlx::query("UPDATE couriers SET status = $2 WHERE id = $1")
            .bind(courier_id)
            .bind(status)
            .execute(&self.pool)
            .await
            .expect("改配送员状态");
    }

    async fn set_identity_status(&self, identity_id: i64, status: &str) {
        sqlx::query("UPDATE identities SET status = $2 WHERE id = $1")
            .bind(identity_id)
            .bind(status)
            .execute(&self.pool)
            .await
            .expect("改身份状态");
    }

    /// 转单申请 `(status, from, to, reason, decided_at)`。
    async fn transfer_row(
        &self,
        request_id: i64,
    ) -> (
        String,
        i64,
        i64,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
    ) {
        sqlx::query_as(
            "SELECT status, from_courier_id, to_courier_id, reason, decided_at
               FROM transfer_requests WHERE id = $1",
        )
        .bind(request_id)
        .fetch_one(&self.pool)
        .await
        .expect("读转单申请")
    }

    async fn pending_transfer_count(&self, task_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM transfer_requests r
               JOIN delivery_tasks t ON t.id = r.task_id
              WHERE t.task_no = $1 AND r.status = 'pending'",
        )
        .bind(task_no)
        .fetch_one(&self.pool)
        .await
        .expect("读待确认转单数")
    }

    async fn transfer_audit_count(&self, request_id: i64, event: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_logs
              WHERE object_type = 'transfer_request' AND object_id = $1 AND action = $2",
        )
        .bind(request_id)
        .bind(event)
        .fetch_one(&self.pool)
        .await
        .expect("读转单审计")
    }

    async fn set_collected(&self, task_no: &str, cent: i64) {
        sqlx::query("UPDATE delivery_tasks SET collected_cent = $2 WHERE task_no = $1")
            .bind(task_no)
            .bind(cent)
            .execute(&self.pool)
            .await
            .expect("改代收金额");
    }
}

async fn action(
    router: &Router,
    method: Method,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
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

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let (status, _, body) = action(router, Method::POST, uri, token, Some(key), Some(body)).await;
    (status, body)
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let (status, _, body) = action(router, Method::GET, uri, token, None, None).await;
    (status, body)
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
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

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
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

/// 建一个员工账号（身份 + 凭据 + 权限组）。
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
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, $3)
         RETURNING id",
    )
    .bind(format!("M3-delivery-group-{suffix}-{tag}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");

    let login_name = format!("m3_del_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_delivery_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M3DL{suffix}{tag}"))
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

/// 建配送员（用户 + 身份 + 档案 + 会话），返回夹具。
async fn add_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let token = format!("m3-delivery-{tag}-courier-{index}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_courier_{tag}_{index}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS{tag}{index:03}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("配送员{index}"))
    .bind(format!("139{tag}{index:04}"))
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
    }
}

async fn fixture(tag: &str, courier_count: usize) -> Option<Fixture> {
    let url = database_url()?;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 配送仓', false)
         RETURNING id",
    )
    .bind(format!("M3WH5{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let area_id: i64 =
        sqlx::query_scalar("INSERT INTO delivery_areas (name) VALUES ($1) RETURNING id")
            .bind(format!("M3片区{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送区域");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3配送分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 配送测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PT5{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU5{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 4680) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种销售单位");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_customer5_{tag}"))
            .bind(format!("139{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3KH5{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("M3 配送客户{tag}"))
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let (staff_login_name, user_id) = add_staff(
        &pool,
        tag,
        "manage",
        vec![
            "delivery.manage".to_owned(),
            "order.edit".to_owned(),
            "order.view".to_owned(),
        ],
        false,
    )
    .await;
    let (readonly_login, _) =
        add_staff(&pool, tag, "readonly", vec!["order.view".to_owned()], false).await;
    let (cost_login, _) = add_staff(
        &pool,
        tag,
        "cost",
        vec![
            "delivery.manage".to_owned(),
            "cost.view".to_owned(),
            "order.view".to_owned(),
        ],
        true,
    )
    .await;

    let mut couriers = Vec::with_capacity(courier_count);
    for index in 0..courier_count {
        couriers.push(add_courier(&pool, tag, index).await);
    }

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &staff_login_name).await;
    let staff_readonly = staff_login(&router, &readonly_login).await;
    let staff_cost = staff_login(&router, &cost_login).await;

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        staff,
        staff_readonly,
        staff_cost,
        warehouse_id,
        area_id,
        customer_id,
        sku_id,
        unit_id,
        user_id,
        couriers,
    })
}

/// 按前缀清理本用例造的数据（外键顺序）；审计与状态流水只追加，删不掉就靠唯一后缀隔离。
async fn cleanup(pool: &PgPool, tag: &str) {
    let statements = [
        format!("DELETE FROM delivery_tasks WHERE task_no LIKE 'PS2026%{tag}%'"),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026%{tag}%')"
        ),
        format!("DELETE FROM orders WHERE order_no LIKE 'XS2026%{tag}%'"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name = 'M3 配送客户{tag}')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}%'))"
        ),
        format!("DELETE FROM customers WHERE company_name = 'M3 配送客户{tag}'"),
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}%')"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_del\\_%{tag}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}%' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}%')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}%'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'M3-delivery-group-%{tag}'"),
        format!("DELETE FROM delivery_areas WHERE name = 'M3片区{tag}'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M3SKU5{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M3SKU5{tag}'"),
        format!("DELETE FROM products WHERE code = 'M3PT5{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3配送分类{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M3WH5{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// U74：派单把任务与订单同向推进，并写审计与订单流水。
#[tokio::test]
async fn u74_assign_moves_task_and_order() {
    let tag = format!("u74{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let courier = &fx.couriers[0];
    let (order_no, task_no) = fx.seed_task("a", "pending_assign", None).await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign"),
        json!({"courier_id": courier.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{body}");
    assert_eq!(body["status"], "pending_delivery");
    assert_eq!(body["courier_id"], courier.courier_id);
    assert_eq!(body["courier_name"], "配送员0");

    let (task_status, task_courier) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(task_courier, Some(courier.courier_id));
    assert_eq!(fx.order_status(&order_no).await, "pending_delivery");
    assert_eq!(fx.audit_count(&task_no, "delivery.task.assigned").await, 1);

    // 同键同参重放：200 首次结果，不新增审计。
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign"),
        json!({"courier_id": courier.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200");
    assert_eq!(fx.audit_count(&task_no, "delivery.task.assigned").await, 1);

    // 换键重复派单但配送员一致：自然幂等短路返回成功，不重复写审计。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign-2"),
        json!({"courier_id": courier.courier_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "同配送员重复派单应自然幂等成功：{body}"
    );
    assert_eq!(body["status"], "pending_delivery");
    assert_eq!(body["courier_id"], courier.courier_id);
    assert_eq!(fx.audit_count(&task_no, "delivery.task.assigned").await, 1);

    // 换配送员重复派单：任务已不是待分配，409 且顶层带状态与动作。
    let other = &fx.couriers[1];
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign-3"),
        json!({"courier_id": other.courier_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "换配送员重复派单应 409：{body}"
    );
    assert_eq!(body["current_status"], "pending_delivery");
    assert!(body["allowed_actions"].is_array());
}

/// U75：发布 → 抢单；大厅与我的配送互不串，行内不含成本/提成/预估配送费。
#[tokio::test]
async fn u75_publish_grab_and_pool_isolation() {
    let tag = format!("u75{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (order_a, task_a) = fx.seed_task("a", "pending_assign", None).await;
    let (_, task_b) = fx.seed_task("b", "pending_assign", None).await;
    let (_, task_c) = fx
        .seed_task("c", "pending_delivery", Some(e.courier_id))
        .await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_a}/publish"),
        &fx.staff,
        &format!("m3-{tag}-publish"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{body}");
    assert_eq!(body["status"], "pending_grab");
    assert_eq!(fx.order_status(&order_a).await, "pending_grab");

    let (status, pool) = get(&fx.router, "/api/v1/delivery-tasks?scope=pool", &f.token).await;
    assert_eq!(status, StatusCode::OK, "大厅读取失败：{pool}");
    let pool_tasks = pool["items"].as_array().expect("大厅返回 items 数组");
    let names: Vec<&str> = pool_tasks
        .iter()
        .filter_map(|task| task["task_no"].as_str())
        .collect();
    assert!(names.contains(&task_a.as_str()), "大厅应出现待抢单任务");
    assert!(!names.contains(&task_b.as_str()), "未发布任务不得进大厅");
    assert!(!names.contains(&task_c.as_str()), "已派单任务不得进大厅");
    let row = pool_tasks
        .iter()
        .find(|task| task["task_no"] == task_a.as_str())
        .expect("大厅行");
    assert_eq!(row["customer_company"], format!("M3 配送客户{tag}"));
    assert_eq!(row["receiver"], "丁老板");
    assert_eq!(row["receiver_phone"], "13900001111");
    assert_eq!(row["receiver_address"], "上海市浦东新区 M5 路 1 号");
    assert!(
        row.get("estimated_delivery_fee_cent").is_none(),
        "大厅行不得下发预估配送费：{row}"
    );
    let raw = row.to_string();
    assert!(
        !raw.contains("cost") && !raw.contains("commission"),
        "大厅行含成本/提成：{raw}"
    );

    // 抢单前 mine 为空（该配送员名下无任务）。
    let (status, mine) = get(&fx.router, "/api/v1/delivery-tasks?scope=mine", &f.token).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        mine["items"]
            .as_array()
            .expect("items 数组")
            .iter()
            .all(|task| task["task_no"] != task_a.as_str()),
        "抢单前 mine 不应有该任务"
    );

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_a}/grab"),
        &f.token,
        &format!("m3-{tag}-grab"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "抢单失败：{body}");
    assert_eq!(body["status"], "pending_delivery");
    assert_eq!(body["courier_id"], f.courier_id);
    assert_eq!(fx.order_status(&order_a).await, "pending_delivery");

    let (_, pool) = get(&fx.router, "/api/v1/delivery-tasks?scope=pool", &f.token).await;
    assert!(
        pool["items"]
            .as_array()
            .expect("items 数组")
            .iter()
            .all(|task| task["task_no"] != task_a.as_str()),
        "抢单后大厅不得再出现该任务"
    );

    let (_, mine_f) = get(&fx.router, "/api/v1/delivery-tasks?scope=mine", &f.token).await;
    let mine_f = mine_f["items"].as_array().expect("items 数组");
    assert!(
        mine_f.iter().any(|task| task["task_no"] == task_a.as_str()),
        "抢单后 mine 应出现该任务"
    );
    assert!(
        mine_f.iter().all(|task| task["task_no"] != task_c.as_str()),
        "mine 不得串入他人任务"
    );

    let (_, mine_e) = get(&fx.router, "/api/v1/delivery-tasks?scope=mine", &e.token).await;
    let mine_e = mine_e["items"].as_array().expect("items 数组");
    assert!(
        mine_e.iter().any(|task| task["task_no"] == task_c.as_str()),
        "本人任务应出现在 mine"
    );
    assert!(
        mine_e.iter().all(|task| task["task_no"] != task_a.as_str()),
        "mine 不得串入他人任务"
    );
}

/// U100 / U101：停用配送身份拒绝进厅；非配送身份与缺权限的后台请求 403。
#[tokio::test]
async fn u100_disabled_courier_identity_cannot_enter_pool() {
    let tag = format!("u100{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (_, task) = fx.seed_task("a", "pending_assign", None).await;

    // 无 delivery.manage：发布/派单/后台列表全部 403。
    for uri in [
        format!("/api/v1/delivery-tasks/{task}/publish"),
        format!("/api/v1/delivery-tasks/{task}/assign"),
    ] {
        let (status, body) = post(
            &fx.router,
            &uri,
            &fx.staff_readonly,
            &format!("m3-{tag}-ro-{}", uri.len()),
            json!({"courier_id": e.courier_id}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "缺权限应 403：{body}");
    }
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/delivery-tasks",
        &fx.staff_readonly,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 员工身份不是配送员：大厅 403，不返回任何任务行。
    let (status, body) = get(&fx.router, "/api/v1/delivery-tasks?scope=pool", &fx.staff).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "员工不得进配送大厅：{body}");
    assert!(body.get("task_no").is_none() && body.get("items").is_none());

    // 发布后停用配送身份：旧会话下一请求即 403 IDENTITY_DISABLED，且无任务行。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task}/publish"),
        &fx.staff,
        &format!("m3-{tag}-publish"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{body}");

    sqlx::query("UPDATE identities SET status = 'disabled' WHERE id = $1")
        .bind(f.identity_id)
        .execute(&fx.pool)
        .await
        .expect("停用配送身份");
    let (status, body) = get(&fx.router, "/api/v1/delivery-tasks?scope=pool", &f.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "停用身份应 403：{body}");
    assert_eq!(body["code"], "IDENTITY_DISABLED");
    assert!(body.get("items").is_none() && body.get("task_no").is_none());

    // 身份恢复但配送员档案停用：同样拒绝进厅。
    sqlx::query("UPDATE identities SET status = 'active' WHERE id = $1")
        .bind(f.identity_id)
        .execute(&fx.pool)
        .await
        .expect("恢复配送身份");
    sqlx::query("UPDATE couriers SET status = 'disabled' WHERE id = $1")
        .bind(f.courier_id)
        .execute(&fx.pool)
        .await
        .expect("停用配送员档案");
    let (status, body) = get(&fx.router, "/api/v1/delivery-tasks?scope=pool", &f.token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "档案停用应 403：{body}");
    assert_eq!(body["code"], "IDENTITY_DISABLED");
}

/// U107：100 名配送员并发抢 1 单，恰 1 人成功。
#[tokio::test]
async fn u107_concurrent_grab_has_single_winner() {
    let tag = format!("u107{}", run_suffix());
    let Some(fx) = fixture(&tag, 100).await else {
        return;
    };
    let (order_no, task_no) = fx.seed_task("a", "pending_grab", None).await;

    let mut set = JoinSet::new();
    for (index, courier) in fx.couriers.iter().enumerate() {
        let router = fx.router.clone();
        let token = courier.token.clone();
        let task_no = task_no.clone();
        let key = format!("m3-{tag}-grab-{index}");
        set.spawn(async move {
            let (status, body) = post(
                &router,
                &format!("/api/v1/delivery-tasks/{task_no}/grab"),
                &token,
                &key,
                json!({}),
            )
            .await;
            (index, status, body)
        });
    }

    let mut winners = Vec::new();
    let mut conflicts = 0;
    while let Some(result) = set.join_next().await {
        let (index, status, body) = result.expect("并发任务不 panic");
        match status {
            StatusCode::OK => winners.push(index),
            StatusCode::CONFLICT => {
                assert_eq!(body["code"], "STATE_CONFLICT");
                assert!(
                    body["current_status"].is_string(),
                    "409 必须带 current_status"
                );
                assert!(
                    body["allowed_actions"].is_array(),
                    "409 必须带 allowed_actions"
                );
                conflicts += 1;
            }
            other => panic!("非预期状态码 {other}：{body}"),
        }
    }
    assert_eq!(winners.len(), 1, "100 人抢 1 单只能 1 人成功");
    assert_eq!(conflicts, 99, "其余 99 人应 409");

    let winner = &fx.couriers[winners[0]];
    let (task_status, task_courier) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(task_courier, Some(winner.courier_id));
    assert_eq!(fx.order_status(&order_no).await, "pending_delivery");
    let assigned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delivery_tasks WHERE task_no = $1 AND courier_id IS NOT NULL",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务责任人");
    assert_eq!(assigned, 1, "任务只能有一个责任人");
}

/// U108：派单与发布并发，只允许一方成功。
#[tokio::test]
async fn u108_publish_and_assign_race_has_single_winner() {
    let tag = format!("u108{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let e = &fx.couriers[0];
    let (order_no, task_no) = fx.seed_task("a", "pending_assign", None).await;

    let router = fx.router.clone();
    let staff = fx.staff.clone();
    let publish_key = format!("m3-{tag}-publish");
    let publish_task = task_no.clone();
    let publish = tokio::spawn(async move {
        post(
            &router,
            &format!("/api/v1/delivery-tasks/{publish_task}/publish"),
            &staff,
            &publish_key,
            json!({}),
        )
        .await
    });

    let router = fx.router.clone();
    let staff = fx.staff.clone();
    let assign_key = format!("m3-{tag}-assign");
    let assign_task = task_no.clone();
    let courier_id = e.courier_id;
    let assign = tokio::spawn(async move {
        post(
            &router,
            &format!("/api/v1/delivery-tasks/{assign_task}/assign"),
            &staff,
            &assign_key,
            json!({"courier_id": courier_id}),
        )
        .await
    });

    let (publish_status, publish_body) = publish.await.expect("发布任务");
    let (assign_status, assign_body) = assign.await.expect("派单任务");
    let successes = [publish_status, assign_status]
        .iter()
        .filter(|status| **status == StatusCode::OK)
        .count();
    assert_eq!(
        successes, 1,
        "并发只能一方成功：发布={publish_body} 派单={assign_body}"
    );
    let loser = if publish_status == StatusCode::OK {
        assign_body
    } else {
        publish_body
    };
    assert_eq!(loser["code"], "STATE_CONFLICT");

    let (task_status, task_courier) = fx.task_status(&task_no).await;
    match task_status.as_str() {
        "pending_grab" => assert_eq!(task_courier, None, "待抢单不得已有责任人"),
        "pending_delivery" => assert_eq!(task_courier, Some(courier_id)),
        other => panic!("非预期任务状态 {other}"),
    }
    assert_eq!(fx.order_status(&order_no).await, task_status);
}

/// U120 + U121：重复抢单返回首次结果；同键重复发布/派单不重复写审计。
#[tokio::test]
async fn u120_u121_idempotent_grab_publish_and_assign() {
    let tag = format!("u121{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let f = &fx.couriers[0];
    let (_, task_no) = fx.seed_task("a", "pending_assign", None).await;

    let publish_key = format!("m3-{tag}-publish");
    let (status, first) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/publish"),
        &fx.staff,
        &publish_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{first}");
    let published_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT grab_published_at FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读发布时间");

    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/publish"),
        &fx.staff,
        &publish_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200");
    assert_eq!(replay, first, "同键重放必须返回首次响应");
    assert_eq!(fx.audit_count(&task_no, "delivery.task.published").await, 1);
    let published_after: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT grab_published_at FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读发布时间");
    assert_eq!(published_at, published_after, "重放不得改写发布时间");

    // 抢单后同人重复抢：200 首次结果，assigned_at 不变。
    let (status, grabbed) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/grab"),
        &f.token,
        &format!("m3-{tag}-grab"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "抢单失败：{grabbed}");
    let assigned_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT assigned_at FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读派单时间");
    let (status, again) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/grab"),
        &f.token,
        &format!("m3-{tag}-grab-again"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复抢单应 200：{again}");
    assert_eq!(again["courier_id"], f.courier_id);
    let assigned_after: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT assigned_at FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读派单时间");
    assert_eq!(assigned_at, assigned_after, "重复抢单不得改写 assigned_at");

    // 同键重复派单：200 首次结果，审计仍只有 1 条。
    let (_, assign_task) = fx.seed_task("b", "pending_assign", None).await;
    let assign_key = format!("m3-{tag}-assign");
    let (status, first) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{assign_task}/assign"),
        &fx.staff,
        &assign_key,
        json!({"courier_id": f.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{first}");
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{assign_task}/assign"),
        &fx.staff,
        &assign_key,
        json!({"courier_id": f.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重复派单应 200：{replay}");
    assert_eq!(replay, first, "同键重放必须返回首次响应");
    assert_eq!(
        fx.audit_count(&assign_task, "delivery.task.assigned").await,
        1,
        "同键重复派单不得重复写审计"
    );
}

/// D3/D6：撤销发布与开始配送；非责任人 403。
#[tokio::test]
async fn unpublish_and_start_follow_state_machine() {
    let tag = format!("d3d6{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (order_no, task_no) = fx.seed_task("a", "pending_assign", None).await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/publish"),
        &fx.staff,
        &format!("m3-{tag}-publish"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{body}");

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
        &fx.staff,
        &format!("m3-{tag}-unpublish"),
        json!({"reason": "调度调整"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤销发布失败：{body}");
    assert_eq!(body["status"], "pending_assign");
    assert_eq!(fx.order_status(&order_no).await, "pending_assign");

    // 空原因 422。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
        &fx.staff,
        &format!("m3-{tag}-unpublish-empty"),
        json!({"reason": ""}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空原因应 422：{body}"
    );

    // 派单 → 非责任人开始 403 → 责任人开始成功。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign"),
        json!({"courier_id": e.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{body}");

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &f.token,
        &format!("m3-{tag}-start-f"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非责任人应 403：{body}");
    assert!(body.get("task_no").is_none(), "403 不得返回任务摘要");

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &e.token,
        &format!("m3-{tag}-start-e"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "责任人开始配送失败：{body}");
    assert_eq!(body["status"], "delivering");
    assert_eq!(fx.order_status(&order_no).await, "delivering");

    // 重复开始：200 返回当前事实。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &e.token,
        &format!("m3-{tag}-start-e-again"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复开始应 200：{body}");
    assert_eq!(body["status"], "delivering");
}

/// 后台列表：C17 收件资料全量；预估配送费只在成本双条件满足时下发。
#[tokio::test]
async fn admin_list_hides_fee_without_cost_permission() {
    let tag = format!("adm{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let (_, task_no) = fx.seed_task("a", "pending_assign", None).await;

    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-tasks?warehouse_id={}",
            fx.warehouse_id
        ),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台列表失败：{body}");
    let item = body["items"]
        .as_array()
        .expect("items 数组")
        .iter()
        .find(|task| task["task_no"] == task_no.as_str())
        .expect("后台列表应含本任务");
    assert_eq!(item["receiver"], "丁老板");
    assert_eq!(item["receiver_phone"], "13900001111");
    assert_eq!(item["receiver_address"], "上海市浦东新区 M5 路 1 号");
    assert!(
        item.get("estimated_delivery_fee_cent").is_none(),
        "无 cost.view 不得下发配送费：{item}"
    );

    let (status, body) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/delivery-tasks?warehouse_id={}",
            fx.warehouse_id
        ),
        &fx.staff_cost,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "成本权限列表失败：{body}");
    let item = body["items"]
        .as_array()
        .expect("items 数组")
        .iter()
        .find(|task| task["task_no"] == task_no.as_str())
        .expect("后台列表应含本任务");
    assert_eq!(
        item["estimated_delivery_fee_cent"], 3000,
        "成本双条件满足时应下发预估配送费（3 元/箱 × 10 箱）"
    );
}

/// 前置 1/6（M1）：配送员档案停用、绑定身份停用都返回 422，任务与订单不变。
#[tokio::test]
async fn assign_rejects_disabled_courier_and_identity() {
    let tag = format!("asg{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let e = &fx.couriers[0];

    // 档案停用。
    let (order_no, task_no) = fx.seed_task("a", "pending_assign", None).await;
    fx.set_courier_status(e.courier_id, "disabled").await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign-disabled"),
        json!({"courier_id": e.courier_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用应 422：{body}"
    );
    assert_eq!(body["code"], "COURIER_UNAVAILABLE");
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_assign", "任务不得推进");
    assert!(courier_id.is_none(), "不得写入责任人");
    assert_eq!(fx.order_status(&order_no).await, "pending_assign");
    fx.set_courier_status(e.courier_id, "active").await;

    // 绑定身份停用。
    let (order_no, task_no) = fx.seed_task("b", "pending_assign", None).await;
    fx.set_identity_status(e.identity_id, "disabled").await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign-identity-disabled"),
        json!({"courier_id": e.courier_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "身份停用应 422：{body}"
    );
    assert_eq!(body["code"], "COURIER_UNAVAILABLE");
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_assign");
    assert!(courier_id.is_none());
    assert_eq!(fx.order_status(&order_no).await, "pending_assign");
    fx.set_identity_status(e.identity_id, "active").await;
}

/// 前置 1/6（M1）：停用事务未提交时派单必须阻塞，提交后读到 `disabled` 返回 422。
///
/// 另一连接先 `UPDATE couriers`（持行锁并写入新版本）但不提交；派单在
/// `FOR SHARE` 复读配送员时排队，提交后复读拿到 `disabled` → 422、任务不推进。
/// 约束力：去掉同事务 `FOR SHARE` 复读（改回只读预检结果）后，派单不会等这条
/// 未提交的更新，会直接 200 把任务推进到 `pending_delivery`，本用例立刻变红。
#[tokio::test]
async fn assign_waits_for_uncommitted_disable_then_fails() {
    let tag = format!("race{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let e = &fx.couriers[0];
    let (order_no, task_no) = fx.seed_task("a", "pending_assign", None).await;

    let mut disable = fx.pool.begin().await.expect("开停用事务");
    sqlx::query("UPDATE couriers SET status = 'disabled' WHERE id = $1")
        .bind(e.courier_id)
        .execute(&mut *disable)
        .await
        .expect("停用配送员（不提交）");

    let assign_uri = format!("/api/v1/delivery-tasks/{task_no}/assign");
    let assign_key = format!("m3-{tag}-race-assign");
    let courier_id = e.courier_id;
    let router = fx.router.clone();
    let staff = fx.staff.clone();
    let mut assign = tokio::spawn(async move {
        post(
            &router,
            &assign_uri,
            &staff,
            &assign_key,
            json!({"courier_id": courier_id}),
        )
        .await
    });

    // 停用事务持锁期间派单不得返回：它必须等 `couriers` 行锁。
    let early = tokio::time::timeout(Duration::from_millis(500), &mut assign).await;
    assert!(
        early.is_err(),
        "停用事务未提交时派单必须阻塞在 couriers 行锁上，实际已返回"
    );
    let (task_status, courier) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_assign", "阻塞期间任务不得推进");
    assert!(courier.is_none());

    disable.commit().await.expect("提交停用事务");
    let (status, body) = assign.await.expect("派单任务不得 panic");
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用先落地应 422：{body}"
    );
    assert_eq!(body["code"], "COURIER_UNAVAILABLE");
    let (task_status, courier) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_assign", "派单失败不得推进任务");
    assert!(courier.is_none(), "不得写入已停用的配送员");
    assert_eq!(fx.order_status(&order_no).await, "pending_assign");

    fx.set_courier_status(e.courier_id, "active").await;
}

/// 前置 2/6：撤销发布与抢单并发，恰一方成功且状态组合合法。
#[tokio::test]
async fn unpublish_and_grab_race_has_single_winner() {
    let tag = format!("urg{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let e = &fx.couriers[0];
    let (_, task_no) = fx.seed_task("a", "pending_grab", None).await;

    let unpublish_uri = format!("/api/v1/delivery-tasks/{task_no}/unpublish");
    let unpublish_key = format!("m3-{tag}-race-unpublish");
    let grab_uri = format!("/api/v1/delivery-tasks/{task_no}/grab");
    let grab_key = format!("m3-{tag}-race-grab");
    let unpublish = post(
        &fx.router,
        &unpublish_uri,
        &fx.staff,
        &unpublish_key,
        json!({"reason": "调度调整"}),
    );
    let grab = post(&fx.router, &grab_uri, &e.token, &grab_key, json!({}));
    let ((unpublish_status, unpublish_body), (grab_status, grab_body)) =
        tokio::join!(unpublish, grab);

    let wins =
        i32::from(unpublish_status == StatusCode::OK) + i32::from(grab_status == StatusCode::OK);
    assert_eq!(wins, 1, "撤销与抢单只允许一方成功");
    assert_eq!(wins, 1, "撤销与抢单只允许一方成功");
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    if grab_status == StatusCode::OK {
        assert_eq!(unpublish_status, StatusCode::CONFLICT, "{unpublish_body}");
        assert_eq!(task_status, "pending_delivery");
        assert_eq!(courier_id, Some(e.courier_id));
        assert_eq!(grab_body["status"], "pending_delivery");
    } else {
        assert_eq!(grab_status, StatusCode::CONFLICT, "{grab_body}");
        assert_eq!(task_status, "pending_assign", "撤销赢后不得有责任人");
        assert!(courier_id.is_none());
        assert_eq!(unpublish_body["status"], "pending_assign");
    }
}

/// 前置 3/6：已抢单/已派单后撤销发布返回 409，顶层带状态与动作集。
#[tokio::test]
async fn unpublish_rejects_after_grab_or_assign() {
    let tag = format!("u409{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let e = &fx.couriers[0];

    // 待分配直接撤销：409 且顶层允许发布/派单。
    let (_, task_no) = fx.seed_task("a", "pending_assign", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
        &fx.staff,
        &format!("m3-{tag}-unpublish-assign"),
        json!({"reason": "尚未发布"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "未发布应 409：{body}");
    assert_eq!(body["current_status"], "pending_assign");
    let actions = body["allowed_actions"].as_array().expect("顶层动作集");
    assert!(actions.iter().any(|action| action == "publish"));
    assert!(actions.iter().any(|action| action == "assign"));

    // 已抢单后撤销：409 pending_delivery。
    let (_, task_no) = fx.seed_task("b", "pending_assign", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/publish"),
        &fx.staff,
        &format!("m3-{tag}-publish-b"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{body}");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/grab"),
        &e.token,
        &format!("m3-{tag}-grab-b"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "抢单失败：{body}");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
        &fx.staff,
        &format!("m3-{tag}-unpublish-b"),
        json!({"reason": "已有人抢单"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已抢单应 409：{body}");
    assert_eq!(body["current_status"], "pending_delivery");
    assert!(body.get("allowed_actions").is_some());

    // 已派单后撤销：409 pending_delivery。
    let (_, task_no) = fx.seed_task("c", "pending_assign", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.staff,
        &format!("m3-{tag}-assign-c"),
        json!({"courier_id": e.courier_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{body}");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
        &fx.staff,
        &format!("m3-{tag}-unpublish-c"),
        json!({"reason": "已派单"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已派单应 409：{body}");
    assert_eq!(body["current_status"], "pending_delivery");
}

/// 前置 4/6：撤销原因超过 200 字返回 422。
#[tokio::test]
async fn unpublish_rejects_reason_over_200_chars() {
    let tag = format!("long{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let (_, task_no) = fx.seed_task("a", "pending_grab", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
        &fx.staff,
        &format!("m3-{tag}-long"),
        json!({"reason": "调".repeat(201)}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let (task_status, _) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_grab", "校验失败不得改任务");
}

/// 前置 5/6：未知任务号在发布/撤销/派单/抢单/开始上均 404。
#[tokio::test]
async fn unknown_task_no_returns_404_for_all_actions() {
    let tag = format!("nf{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };
    let e = &fx.couriers[0];
    let task_no = format!("PS-NOT-EXIST-{tag}");

    let cases = [
        (
            "publish",
            post(
                &fx.router,
                &format!("/api/v1/delivery-tasks/{task_no}/publish"),
                &fx.staff,
                &format!("m3-{tag}-nf-publish"),
                json!({}),
            )
            .await,
        ),
        (
            "unpublish",
            post(
                &fx.router,
                &format!("/api/v1/delivery-tasks/{task_no}/unpublish"),
                &fx.staff,
                &format!("m3-{tag}-nf-unpublish"),
                json!({"reason": "未知任务"}),
            )
            .await,
        ),
        (
            "assign",
            post(
                &fx.router,
                &format!("/api/v1/delivery-tasks/{task_no}/assign"),
                &fx.staff,
                &format!("m3-{tag}-nf-assign"),
                json!({"courier_id": e.courier_id}),
            )
            .await,
        ),
        (
            "grab",
            post(
                &fx.router,
                &format!("/api/v1/delivery-tasks/{task_no}/grab"),
                &e.token,
                &format!("m3-{tag}-nf-grab"),
                json!({}),
            )
            .await,
        ),
        (
            "start",
            post(
                &fx.router,
                &format!("/api/v1/delivery-tasks/{task_no}/start"),
                &e.token,
                &format!("m3-{tag}-nf-start"),
                json!({}),
            )
            .await,
        ),
    ];
    for (name, (status, body)) in cases {
        assert_eq!(status, StatusCode::NOT_FOUND, "{name} 应 404：{body}");
        assert_eq!(body["code"], "NOT_FOUND", "{name}");
    }
}

/// 前置 6/6：D8 在待付款取消入口是幂等空操作；不允许取消时不碰任务。
#[tokio::test]
async fn d8_cancel_pending_payment_is_noop_for_tasks() {
    let tag = format!("d8{}", run_suffix());
    let Some(fx) = fixture(&tag, 1).await else {
        return;
    };

    // 待付款订单没有配送任务：取消后仍为 0，且不报错。
    let (order_no, _) = fx.seed_order("a", "pending_payment").await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/cancel"),
        &fx.staff,
        &format!("m3-{tag}-cancel"),
        json!({"reason": "客户取消"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待付款取消失败：{body}");
    assert_eq!(fx.order_status(&order_no).await, "cancelled");
    assert_eq!(
        fx.task_count_for_order(&order_no).await,
        0,
        "D8 在无任务时必须是空操作"
    );

    // 已出库订单调 cancel 被拒，任务同样不变。
    let (order_no, task_no) = fx.seed_task("b", "pending_assign", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/cancel"),
        &fx.staff,
        &format!("m3-{tag}-cancel-outbound"),
        json!({"reason": "已出库"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已出库取消应 409：{body}");
    assert_eq!(body["code"], "CANCELLATION_NOT_ALLOWED");
    let (task_status, _) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_assign", "被拒的取消不得改任务");
}

/// U76：配送员申请 → 接收方接受，责任人换人，原责任人立即 403。
#[tokio::test]
async fn u76_transfer_apply_and_accept_moves_owner() {
    let tag = format!("u76{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply"),
        json!({"to_courier_id": f.courier_id, "reason": "临时有事"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请转单失败：{body}");
    assert_eq!(body["status"], "pending");
    let request_id = body["request_id"].as_i64().expect("申请 id");
    let (row_status, from, to, reason, decided) = fx.transfer_row(request_id).await;
    assert_eq!(row_status, "pending");
    assert_eq!(from, e.courier_id);
    assert_eq!(to, f.courier_id);
    assert_eq!(reason, "临时有事");
    assert!(decided.is_none(), "待确认申请不得有决定时间");
    assert_eq!(fx.pending_transfer_count(&task_no).await, 1);

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{request_id}/accept"),
        &f.token,
        &format!("m3-{tag}-accept"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "接受转单失败：{body}");
    assert_eq!(body["status"], "pending_delivery");
    assert_eq!(body["courier_id"], f.courier_id);
    let (row_status, _, _, _, decided) = fx.transfer_row(request_id).await;
    assert_eq!(row_status, "accepted");
    assert!(decided.is_some(), "接受后必须有决定时间");
    assert_eq!(fx.pending_transfer_count(&task_no).await, 0);
    assert_eq!(
        fx.transfer_audit_count(request_id, "delivery.transfer.accepted")
            .await,
        1
    );

    // 原责任人立即失去开始配送权限（403，不返回任务摘要）。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &e.token,
        &format!("m3-{tag}-start-e"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "原责任人应 403：{body}");
    assert!(body.get("task_no").is_none());

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &f.token,
        &format!("m3-{tag}-start-f"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新责任人开始失败：{body}");
    assert_eq!(body["status"], "delivering");
}

/// U77：后台强制转单立即生效，原 pending 申请置 `expired`，审计 1 条。
#[tokio::test]
async fn u77_staff_force_transfer_expires_pending_request() {
    let tag = format!("u77{}", run_suffix());
    let Some(fx) = fixture(&tag, 3).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let g = &fx.couriers[2];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply"),
        json!({"to_courier_id": f.courier_id, "reason": "想让 F 送"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请失败：{body}");
    let old_request = body["request_id"].as_i64().expect("申请 id");

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.staff,
        &format!("m3-{tag}-force"),
        json!({"to_courier_id": g.courier_id, "reason": "调度调整", "force": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "强制转单失败：{body}");
    assert_eq!(body["status"], "accepted");
    let forced_request = body["request_id"].as_i64().expect("强制申请 id");
    assert_ne!(forced_request, old_request);

    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(courier_id, Some(g.courier_id), "强制转单必须立即换人");
    let (old_status, _, _, _, old_decided) = fx.transfer_row(old_request).await;
    assert_eq!(old_status, "expired", "原待确认申请必须失效");
    assert!(old_decided.is_some());
    let (new_status, _, _, _, new_decided) = fx.transfer_row(forced_request).await;
    assert_eq!(new_status, "accepted");
    assert!(new_decided.is_some());
    assert_eq!(
        fx.transfer_audit_count(forced_request, "delivery.transfer.forced")
            .await,
        1,
        "强制转单审计必须恰好 1 条"
    );

    // 原责任人失去权限；新责任人可开始配送。
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &e.token,
        &format!("m3-{tag}-start-e"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &g.token,
        &format!("m3-{tag}-start-g"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新责任人开始失败：{body}");

    // 已开始配送后强制转单超范围：409。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.staff,
        &format!("m3-{tag}-force-started"),
        json!({"to_courier_id": f.courier_id, "reason": "已出车", "force": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已开始不得强制转单：{body}");
    assert_eq!(body["current_status"], "delivering");

    // 无 delivery.manage 的后台账号不能强制转单。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.staff_readonly,
        &format!("m3-{tag}-force-forbidden"),
        json!({"to_courier_id": f.courier_id, "reason": "越权", "force": true}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// T1 边界：状态不允许、已代收、接收方不可用、非责任人、转给自己、重复申请。
#[tokio::test]
async fn transfer_create_rules_are_enforced() {
    let tag = format!("t1{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];

    // 待分配不能强制转单：409 顶层状态与动作集（force 仅限待配送且未开始）。
    let (_, task_no) = fx.seed_task("a", "pending_assign", None).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &fx.staff,
        &format!("m3-{tag}-assign"),
        json!({"to_courier_id": f.courier_id, "reason": "未派单", "force": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "待分配应 409：{body}");
    assert_eq!(body["code"], "TRANSFER_NOT_ALLOWED");
    assert_eq!(body["current_status"], "pending_assign");
    assert!(body["allowed_actions"].is_array());

    // 已代收不能转单。
    let (_, task_no) = fx
        .seed_task("b", "pending_delivery", Some(e.courier_id))
        .await;
    fx.set_collected(&task_no, 100).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-collected"),
        json!({"to_courier_id": f.courier_id, "reason": "已代收"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已代收应 409：{body}");
    assert_eq!(body["code"], "TRANSFER_NOT_ALLOWED");
    fx.set_collected(&task_no, 0).await;

    // 接收方停用：422。
    fx.set_courier_status(f.courier_id, "disabled").await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-unavailable"),
        json!({"to_courier_id": f.courier_id, "reason": "给停用的人"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用应 422：{body}"
    );
    assert_eq!(body["code"], "COURIER_UNAVAILABLE");
    fx.set_courier_status(f.courier_id, "active").await;

    // 转给自己：422。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-self"),
        json!({"to_courier_id": e.courier_id, "reason": "给自己"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED");

    // 非责任人申请：403。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &f.token,
        &format!("m3-{tag}-not-owner"),
        json!({"to_courier_id": e.courier_id, "reason": "越权"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.get("task_no").is_none());

    // 第一条申请成功；第二条（不同键）被 pending 挡住，仍只有 1 条 pending。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-first"),
        json!({"to_courier_id": f.courier_id, "reason": "第一次"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-second"),
        json!({"to_courier_id": f.courier_id, "reason": "第二次"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复申请应 409：{body}");
    assert_eq!(body["code"], "TRANSFER_NOT_ALLOWED");
    assert_eq!(fx.pending_transfer_count(&task_no).await, 1);
}

/// U99 / T3–T4：非接收方接受 403；拒绝与撤回按操作者落终态；终态不能再接受。
#[tokio::test]
async fn u99_transfer_decisions_are_actor_scoped() {
    let tag = format!("u99t{}", run_suffix());
    let Some(fx) = fixture(&tag, 3).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let g = &fx.couriers[2];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    // 不存在的申请 404。
    let (status, body) = post(
        &fx.router,
        "/api/v1/transfer-requests/999999999/accept",
        &f.token,
        &format!("m3-{tag}-missing"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply-1"),
        json!({"to_courier_id": f.courier_id, "reason": "转给 F"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = body["request_id"].as_i64().expect("申请 id");

    // 非接收方接受：403。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{first}/accept"),
        &g.token,
        &format!("m3-{tag}-accept-g"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // 接收方拒绝：任务仍归 E。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{first}/reject"),
        &f.token,
        &format!("m3-{tag}-reject"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒绝失败：{body}");
    assert_eq!(body["status"], "rejected");
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(courier_id, Some(e.courier_id));

    // 终态再接受：409。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{first}/accept"),
        &f.token,
        &format!("m3-{tag}-accept-rejected"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["current_status"], "pending_delivery");

    // 申请人撤回。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply-2"),
        json!({"to_courier_id": f.courier_id, "reason": "撤回测试"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let second = body["request_id"].as_i64().expect("申请 id");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{second}/reject"),
        &e.token,
        &format!("m3-{tag}-withdraw"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{body}");
    assert_eq!(body["status"], "withdrawn");
    let (row_status, _, _, _, decided) = fx.transfer_row(second).await;
    assert_eq!(row_status, "withdrawn");
    assert!(decided.is_some());
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(courier_id, Some(e.courier_id));
}

/// 拒绝/撤回鉴权顺序：先判操作者身份（非接收方/申请人 403 且不泄露状态），再判 pending（409）。
#[tokio::test]
async fn reject_checks_actor_before_transfer_state() {
    let tag = format!("u99ro{}", run_suffix());
    let Some(fx) = fixture(&tag, 3).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let g = &fx.couriers[2];

    let apply = |suffix: &'static str, task_no: String| {
        let tag = tag.clone();
        let token = e.token.clone();
        let to = f.courier_id;
        let router = fx.router.clone();
        async move {
            let (status, body) = post(
                &router,
                &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
                &token,
                &format!("m3-{tag}-apply-{suffix}"),
                json!({"to_courier_id": to, "reason": "鉴权顺序"}),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "发起转单失败：{body}");
            body["request_id"].as_i64().expect("申请 id")
        }
    };

    // accepted：接收方接受。
    let (_, accepted_task) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;
    let accepted_id = apply("accepted", accepted_task).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{accepted_id}/accept"),
        &f.token,
        &format!("m3-{tag}-accept"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "接受失败：{body}");

    // rejected：接收方拒绝。
    let (_, rejected_task) = fx
        .seed_task("b", "pending_delivery", Some(e.courier_id))
        .await;
    let rejected_id = apply("rejected", rejected_task).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{rejected_id}/reject"),
        &f.token,
        &format!("m3-{tag}-reject"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拒绝失败：{body}");

    // withdrawn：申请人撤回。
    let (_, withdrawn_task) = fx
        .seed_task("c", "pending_delivery", Some(e.courier_id))
        .await;
    let withdrawn_id = apply("withdrawn", withdrawn_task).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{withdrawn_id}/reject"),
        &e.token,
        &format!("m3-{tag}-withdraw"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{body}");

    let terminal = [
        (accepted_id, "accepted"),
        (rejected_id, "rejected"),
        (withdrawn_id, "withdrawn"),
    ];

    // 非接收方也非申请人：三种终态一律 403，不泄露状态字段。
    for (request_id, label) in terminal {
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/transfer-requests/{request_id}/reject"),
            &g.token,
            &format!("m3-{tag}-other-{label}"),
            json!({}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 状态下非当事方应 403：{body}"
        );
        assert_eq!(body["code"], "FORBIDDEN");
        assert!(body.get("current_status").is_none(), "{body}");
        assert!(body.get("allowed_actions").is_none(), "{body}");
        assert!(body.get("status").is_none(), "{body}");
    }

    // 接收方/申请人在终态仍按状态冲突返回 409，顶层带 current_status。
    for (request_id, label) in terminal {
        for (role, courier) in [("receiver", f), ("applicant", e)] {
            let (status, body) = post(
                &fx.router,
                &format!("/api/v1/transfer-requests/{request_id}/reject"),
                &courier.token,
                &format!("m3-{tag}-{role}-{label}"),
                json!({}),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::CONFLICT,
                "{label} 状态下 {role} 应 409：{body}"
            );
            assert_eq!(body["code"], "STATE_CONFLICT");
            assert_eq!(body["current_status"], "pending_delivery");
        }
    }
}

/// U109：接受与撤回并发，恰一方成功，终态唯一且不外溢第二条 pending。
#[tokio::test]
async fn u109_accept_and_withdraw_race_has_single_winner() {
    let tag = format!("u109{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply"),
        json!({"to_courier_id": f.courier_id, "reason": "并发测试"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let request_id = body["request_id"].as_i64().expect("申请 id");

    let accept_uri = format!("/api/v1/transfer-requests/{request_id}/accept");
    let accept_key = format!("m3-{tag}-accept");
    let withdraw_uri = format!("/api/v1/transfer-requests/{request_id}/reject");
    let withdraw_key = format!("m3-{tag}-withdraw");
    let accept = post(&fx.router, &accept_uri, &f.token, &accept_key, json!({}));
    let withdraw = post(
        &fx.router,
        &withdraw_uri,
        &e.token,
        &withdraw_key,
        json!({}),
    );
    let ((accept_status, accept_body), (withdraw_status, withdraw_body)) =
        tokio::join!(accept, withdraw);

    let wins =
        i32::from(accept_status == StatusCode::OK) + i32::from(withdraw_status == StatusCode::OK);
    assert_eq!(wins, 1, "接受与撤回只允许一方成功");
    let (row_status, _, _, _, _) = fx.transfer_row(request_id).await;
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    if accept_status == StatusCode::OK {
        assert_eq!(withdraw_status, StatusCode::CONFLICT, "{withdraw_body}");
        assert_eq!(row_status, "accepted");
        assert_eq!(task_status, "pending_delivery");
        assert_eq!(courier_id, Some(f.courier_id));
        assert_eq!(accept_body["courier_id"], f.courier_id);
    } else {
        assert_eq!(accept_status, StatusCode::CONFLICT, "{accept_body}");
        assert_eq!(row_status, "withdrawn");
        assert_eq!(task_status, "pending_delivery");
        assert_eq!(courier_id, Some(e.courier_id));
        assert_eq!(withdraw_body["status"], "withdrawn");
    }
    assert_eq!(fx.pending_transfer_count(&task_no).await, 0);
}

/// 强制转单与开始配送并发：恰一方成功（开始赢则强制 409；强制赢则开始 403）。
#[tokio::test]
async fn force_transfer_and_start_race_has_single_winner() {
    let tag = format!("fsr{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    let force_uri = format!("/api/v1/delivery-tasks/{task_no}/transfer-requests");
    let force_key = format!("m3-{tag}-force");
    let start_uri = format!("/api/v1/delivery-tasks/{task_no}/start");
    let start_key = format!("m3-{tag}-start");
    let force = post(
        &fx.router,
        &force_uri,
        &fx.staff,
        &force_key,
        json!({"to_courier_id": f.courier_id, "reason": "调度", "force": true}),
    );
    let start = post(&fx.router, &start_uri, &e.token, &start_key, json!({}));
    let ((force_status, force_body), (start_status, start_body)) = tokio::join!(force, start);

    let wins =
        i32::from(force_status == StatusCode::CREATED) + i32::from(start_status == StatusCode::OK);
    assert_eq!(wins, 1, "强制转单与开始配送只允许一方成功");
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    if force_status == StatusCode::CREATED {
        assert_eq!(start_status, StatusCode::FORBIDDEN, "{start_body}");
        assert_eq!(task_status, "pending_delivery");
        assert_eq!(courier_id, Some(f.courier_id));
        assert_eq!(force_body["status"], "accepted");
    } else {
        assert_eq!(force_status, StatusCode::CONFLICT, "{force_body}");
        assert_eq!(task_status, "delivering");
        assert_eq!(courier_id, Some(e.courier_id));
        assert_eq!(start_body["status"], "delivering");
    }
}

/// 幂等：同键同参重放首次结果；同键改参 409；接受重放不重复换人。
#[tokio::test]
async fn transfer_idempotency_is_actor_scoped() {
    let tag = format!("tid{}", run_suffix());
    let Some(fx) = fixture(&tag, 2).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;
    let key = format!("m3-{tag}-create");

    let (status, first) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &key,
        json!({"to_courier_id": f.courier_id, "reason": "幂等"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let request_id = first["request_id"].as_i64().expect("申请 id");

    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &key,
        json!({"to_courier_id": f.courier_id, "reason": "幂等"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "同键重放应 201：{replay}");
    assert_eq!(replay["request_id"], first["request_id"]);

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &key,
        json!({"to_courier_id": f.courier_id, "reason": "改参数"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键改参应 409：{body}");
    assert_eq!(body["code"], "IDEMPOTENCY_KEY_REUSED");
    assert_eq!(fx.pending_transfer_count(&task_no).await, 1);

    let accept_key = format!("m3-{tag}-accept");
    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{request_id}/accept"),
        &f.token,
        &accept_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/transfer-requests/{request_id}/accept"),
        &f.token,
        &accept_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "接受重放应 200：{replay}");
    assert_eq!(replay, accepted);
    let (_, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(courier_id, Some(f.courier_id), "重放不得再次换人");
}

/// 强制转单与接受并发：任务行锁串行化，强制恒成功；接受 200 或 409，
/// 终态责任人恒为强制目标，且不留 pending 申请。
#[tokio::test]
async fn force_transfer_and_accept_race_has_single_owner() {
    let tag = format!("fsa{}", run_suffix());
    let Some(fx) = fixture(&tag, 3).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let g = &fx.couriers[2];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/transfer-requests"),
        &e.token,
        &format!("m3-{tag}-apply"),
        json!({"to_courier_id": f.courier_id, "reason": "临时有事"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请失败：{body}");
    let request_id = body["request_id"].as_i64().expect("申请 id");

    let force_uri = format!("/api/v1/delivery-tasks/{task_no}/transfer-requests");
    let force_key = format!("m3-{tag}-force");
    let accept_uri = format!("/api/v1/transfer-requests/{request_id}/accept");
    let accept_key = format!("m3-{tag}-accept");
    let force = post(
        &fx.router,
        &force_uri,
        &fx.staff,
        &force_key,
        json!({"to_courier_id": g.courier_id, "reason": "调度", "force": true}),
    );
    let accept = post(&fx.router, &accept_uri, &f.token, &accept_key, json!({}));
    let ((force_status, force_body), (accept_status, accept_body)) = tokio::join!(force, accept);

    assert_eq!(
        force_status,
        StatusCode::CREATED,
        "强制转单在待配送且未开始时恒成功：{force_body}"
    );
    assert_eq!(force_body["status"], "accepted");
    assert_eq!(force_body["to_courier_id"], g.courier_id);

    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery");
    assert_eq!(courier_id, Some(g.courier_id), "终态责任人必须是强制目标");
    assert_eq!(
        fx.pending_transfer_count(&task_no).await,
        0,
        "不得残留待确认申请"
    );

    let (row_status, _, _, _, decided) = fx.transfer_row(request_id).await;
    assert!(decided.is_some(), "旧申请必须落到终态时间");
    match accept_status {
        // 接受先赢：旧申请 accepted，随后强制把责任人换到 G。
        StatusCode::OK => {
            assert_eq!(row_status, "accepted");
            assert_eq!(accept_body["courier_id"], f.courier_id);
        }
        // 强制先赢：旧申请被置 expired，接受读到非 pending → 409 平铺状态。
        StatusCode::CONFLICT => {
            assert_eq!(row_status, "expired");
            assert_eq!(accept_body["code"], "STATE_CONFLICT");
            assert_eq!(accept_body["current_status"], "pending_delivery");
        }
        other => {
            panic!("强制与接受并发只允许 201+200 或 201+409，实际 {other}：{accept_body}")
        }
    }
}

/// 并发双申请：同一任务两条不同申请同时提交，恰一条 201、另一条 409，
/// 库里只留一条 pending（任务行锁串行化 + `ux_transfer_pending` 兜底）。
#[tokio::test]
async fn concurrent_transfer_applies_leave_single_pending() {
    let tag = format!("dap{}", run_suffix());
    let Some(fx) = fixture(&tag, 3).await else {
        return;
    };
    let e = &fx.couriers[0];
    let f = &fx.couriers[1];
    let g = &fx.couriers[2];
    let (_, task_no) = fx
        .seed_task("a", "pending_delivery", Some(e.courier_id))
        .await;

    let apply_uri = format!("/api/v1/delivery-tasks/{task_no}/transfer-requests");
    let apply_f_key = format!("m3-{tag}-apply-f");
    let apply_g_key = format!("m3-{tag}-apply-g");
    let to_f = post(
        &fx.router,
        &apply_uri,
        &e.token,
        &apply_f_key,
        json!({"to_courier_id": f.courier_id, "reason": "给 F"}),
    );
    let to_g = post(
        &fx.router,
        &apply_uri,
        &e.token,
        &apply_g_key,
        json!({"to_courier_id": g.courier_id, "reason": "给 G"}),
    );
    let ((status_f, body_f), (status_g, body_g)) = tokio::join!(to_f, to_g);

    let wins =
        i32::from(status_f == StatusCode::CREATED) + i32::from(status_g == StatusCode::CREATED);
    assert_eq!(wins, 1, "同一任务并发申请只允许一条 pending");
    let (loser_status, loser_body) = if status_f == StatusCode::CREATED {
        (status_g, &body_g)
    } else {
        (status_f, &body_f)
    };
    assert_eq!(loser_status, StatusCode::CONFLICT, "{loser_body}");
    assert_eq!(loser_body["code"], "TRANSFER_NOT_ALLOWED");
    assert_eq!(loser_body["current_status"], "pending_delivery");
    assert_eq!(fx.pending_transfer_count(&task_no).await, 1);
    let (task_status, courier_id) = fx.task_status(&task_no).await;
    assert_eq!(task_status, "pending_delivery", "申请不换人");
    assert_eq!(courier_id, Some(e.courier_id));
}
