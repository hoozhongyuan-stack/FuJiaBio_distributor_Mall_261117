//! 四项契约阻塞（真实数据库，契约 + 后端切片）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test contract_unblock_4 -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//!
//! 覆盖：
//! 1) 首页公告条：`/admin/notices` 权限/校验/审计 + `/home-layout` 的 `notices` 槽位、
//!    旧数据无公告返回空数组、启用时间窗/停用过滤；
//! 2) 订单筛选：`GET /orders` 日期区间按店铺时区（`SHOP_TZ_OFFSET_MINUTES`）换算 + 关键词
//!    （订单号/收货人/手机号）+ 客户隔离 + 非法参数 422 + 空结果 E2；
//! 3) 商品详情与加购：`ProductSummary` 补 `sku_unit_id` 等 + `GET /products/{id}` 返回规格/单位/
//!    库存/等级价/起订量/`can_add_to_cart` + 直接用摘要 `sku_unit_id` 加购 + 游客脱敏/404；
//! 4) 配送：`GET /delivery-tasks` 服务端分页 `{items, meta}`；配送员端收益口径
//!    `courier_fee_cent`（未签收预估、已签收实际、无 `estimated_delivery_fee_cent`/成本字段）；
//!    后台 `cost_visible()` 双条件裁剪保持不变。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

#[path = "support/unique_mobile.rs"]
mod unique_mobile;

use unique_mobile::unique_mobile;

const PASSWORD: &str = "CU4-pass";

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

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.expect("路由可用");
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
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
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

async fn get(router: &Router, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::GET, uri, token, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, token, body).await
}

async fn put(
    router: &Router,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::PUT, uri, token, body).await
}

async fn post_key(
    router: &Router,
    uri: &str,
    token: Option<&str>,
    key: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("idempotency-key", key);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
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
         VALUES ($1, true, '{}', 'all', 'all', $2, $3, NULL) RETURNING id",
    )
    .bind(format!("CU4-group-{tag}-{suffix}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("cu4_{tag}_{suffix}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("cu4_staff_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("CU4ST{tag}{suffix}"))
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
    let (status, body) = post(
        router,
        "/api/v1/auth/staff/login",
        None,
        Some(json!({"login_name": login_name, "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

struct CustomerFixture {
    customer_id: i64,
    user_id: i64,
    token: String,
}

async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    level_id: Option<i64>,
) -> CustomerFixture {
    let phone = unique_mobile("135");
    let token = format!("cu4-customer-{tag}-{suffix}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("cu4_customer_{tag}_{suffix}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("CU4KH{tag}{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '联系人', $4, 'approved', true, true, now())
         RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("CU4 客户{tag}{suffix}"))
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种客户");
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
    .expect("种客户会话");
    CustomerFixture {
        customer_id,
        user_id,
        token,
    }
}

struct CourierFixture {
    courier_id: i64,
    token: String,
}

async fn seed_courier(pool: &PgPool, tag: &str, index: usize) -> CourierFixture {
    let phone = unique_mobile("137");
    let token = format!("cu4-courier-{tag}-{index}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("cu4_courier_{tag}_{index}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("CU4PS{tag}{index}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("配送员{index}{tag}"))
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
    CourierFixture { courier_id, token }
}

fn make_router(adapter: Arc<PgAdapter>, shop_tz: ShopTimeZone) -> Router {
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        shop_tz,
        b2b_app::config::Environment::Development,
    );
    b2b_app::build_router(state)
}

async fn fixture() -> (PgPool, Router) {
    let url = database_url();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let router = make_router(adapter, ShopTimeZone::default_cn());
    (pool, router)
}

fn encode_query(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 种一个分类 + 在架商品 + 在架规格 + 两个可售单位（瓶 / 箱），可选库存。
struct SeededProduct {
    product_id: i64,
    sku_id: i64,
    bottle_unit_id: i64,
    box_unit_id: i64,
}

async fn seed_product(
    pool: &PgPool,
    tag: &str,
    warehouse_id: Option<i64>,
    on_hand: Option<i64>,
) -> SeededProduct {
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("CU4 分类{tag}"))
            .fetch_one(pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status, detail_html)
         VALUES ($1, $2, $3, 'on', '<p>CU4 详情</p>') RETURNING id",
    )
    .bind(format!("CU4P{tag}"))
    .bind(format!("CU4 商品{tag}"))
    .bind(category_id)
    .fetch_one(pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("CU4S{tag}"))
    .fetch_one(pool)
    .await
    .expect("种规格");
    let bottle_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units
           (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
         VALUES ($1, '瓶', 1, 10000, 2, true, 'on') RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("种瓶单位");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units
           (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
         VALUES ($1, '箱', 12, 108000, 1, true, 'on') RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("种箱单位");
    if let (Some(warehouse_id), Some(qty)) = (warehouse_id, on_hand) {
        sqlx::query(
            "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
             VALUES ($1, $2, $3, 2, 100) ON CONFLICT (warehouse_id, sku_id)
             DO UPDATE SET on_hand = EXCLUDED.on_hand, reserved = EXCLUDED.reserved",
        )
        .bind(warehouse_id)
        .bind(sku_id)
        .bind(qty)
        .execute(pool)
        .await
        .expect("种库存");
    }
    SeededProduct {
        product_id,
        sku_id,
        bottle_unit_id,
        box_unit_id,
    }
}

#[allow(clippy::too_many_arguments)]
async fn seed_order(
    pool: &PgPool,
    customer: &CustomerFixture,
    warehouse_id: i64,
    product: &SeededProduct,
    order_no: &str,
    status: &str,
    placed_at: DateTime<Utc>,
    receiver: &str,
    receiver_phone: &str,
    delivery_fee_unit_cent: i64,
) -> (i64, i64) {
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 48000, 48000, now() + interval '1 day') RETURNING id",
    )
    .bind(customer.customer_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent,
            receiver, receiver_phone, receiver_address, placed_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'cod', $6, 48000, 48000, 0,
                 $7, $8, '上海市浦东新区 CU4 路 4 号', $9)
         RETURNING id",
    )
    .bind(order_no)
    .bind(quote_id)
    .bind(customer.customer_id)
    .bind(customer.user_id)
    .bind(warehouse_id)
    .bind(status)
    .bind(receiver)
    .bind(receiver_phone)
    .bind(placed_at)
    .fetch_one(pool)
    .await
    .expect("种订单");
    let order_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent)
         VALUES ($1, $2, $3, 'CU4 测试品', '500ml×12', '箱', 12, 10, 120,
                 4800, 'base', 48000, 48000, $4)
         RETURNING id",
    )
    .bind(order_id)
    .bind(product.sku_id)
    .bind(product.box_unit_id)
    .bind(delivery_fee_unit_cent)
    .fetch_one(pool)
    .await
    .expect("种订单行");
    (order_id, order_item_id)
}

// ---------------------------------------------------------------------------
// 1) 首页公告条
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn notice_slot_admin_crud_and_home_layout() {
    let tag = format!("n{}", run_suffix());
    let (pool, router) = fixture().await;

    let decorator_login = add_staff(
        &pool,
        &tag,
        "decorate",
        vec!["marketing.decorate".to_owned()],
        false,
    )
    .await;
    let viewer_login = add_staff(
        &pool,
        &tag,
        "viewer",
        vec!["marketing.view".to_owned()],
        false,
    )
    .await;
    let customer = seed_customer(&pool, &tag, "n", None).await;
    let decorator = staff_login(&router, &decorator_login).await;
    let viewer = staff_login(&router, &viewer_login).await;

    // 不依赖 DELETE 权限：仅按本套件前缀下线历史公告，再验证「旧数据/无公告」返回空数组。
    sqlx::query(
        "UPDATE notices SET status = 'disabled' WHERE title LIKE '%CU4%' OR link_ref LIKE '%CU4%'",
    )
    .execute(&pool)
    .await
    .expect("按前缀下线历史公告");

    let (status, layout) = get(&router, "/api/v1/home-layout", Some(&customer.token)).await;
    assert_eq!(status, StatusCode::OK, "首页布局失败：{layout}");
    assert_eq!(
        layout["notices"],
        json!([]),
        "无公告数据时 /home-layout 必须返回空数组 notices=[]"
    );

    // 鉴权：未登录 401；缺 marketing.decorate 403。
    let (status, body) = get(&router, "/api/v1/admin/notices", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "未登录应 401：{body}");
    let (status, body) = get(&router, "/api/v1/admin/notices", Some(&viewer)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无装修权限应 403：{body}");
    // 极大 page 的 offset 饱和：公告列表 page_size 上限 50，不得回绕为负导致 500。
    let (status, body) = get(
        &router,
        "/api/v1/admin/notices?page=9223372036854775807&page_size=50",
        Some(&decorator),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "极大 page 不得 500：{body}");
    assert_eq!(body["items"], json!([]));

    // 校验 422：空标题 / 非法链接类型 / url 缺 link_ref。
    let (status, body) = post(
        &router,
        "/api/v1/admin/notices",
        Some(&decorator),
        Some(json!({"title": "   ", "status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "title");
    let (status, body) = post(
        &router,
        "/api/v1/admin/notices",
        Some(&decorator),
        Some(json!({"title": "公告", "link_type": "wechat", "status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "link_type");
    let (status, body) = post(
        &router,
        "/api/v1/admin/notices",
        Some(&decorator),
        Some(json!({"title": "公告", "link_type": "url", "link_ref": "", "status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "link_ref");
    // link_ref 超 500 字必须 422（不得落库撞 CHECK 变成 500）。
    let long_link = format!("https://example.com/{}", "a".repeat(490));
    let (status, body) = post(
        &router,
        "/api/v1/admin/notices",
        Some(&decorator),
        Some(json!({
            "title": "超长链接",
            "link_type": "url",
            "link_ref": long_link,
            "status": "disabled",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "link_ref");

    // 新建启用公告（未来时间窗，title/link_ref 含 HTML 标签 → 写入时纯文本清洗）→ 首页可见。
    let title = format!("CU4 公告 {tag}");
    let raw_title = format!("<b>{title}</b>");
    let expected_link = format!("https://example.com/{tag}");
    let raw_link = format!("https://example.com/<b>{tag}</b>");
    let (status, created) = post(
        &router,
        "/api/v1/admin/notices",
        Some(&decorator),
        Some(json!({
            "title": raw_title,
            "link_type": "url",
            "link_ref": raw_link,
            "sort_no": 1,
            "status": "enabled",
            "start_at": Utc::now() - chrono::Duration::hours(1),
            "end_at": Utc::now() + chrono::Duration::days(1),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建公告失败：{created}");
    assert_eq!(created["title"], title.as_str(), "公告标题应清洗为纯文本");
    assert_eq!(
        created["link_ref"],
        expected_link.as_str(),
        "公告链接应清洗为纯文本"
    );
    let notice_id = created["id"].as_i64().expect("notice id");
    // created_by 记录真实操作者（非 null）。
    let creator: Option<i64> = sqlx::query_scalar("SELECT created_by FROM notices WHERE id = $1")
        .bind(notice_id)
        .fetch_one(&pool)
        .await
        .expect("读公告创建人");
    let expected_creator: i64 = sqlx::query_scalar(
        "SELECT u.id FROM users u
           JOIN identities i ON i.user_id = u.id
           JOIN staff_credentials sc ON sc.identity_id = i.id
          WHERE sc.login_name = $1",
    )
    .bind(&decorator_login)
    .fetch_one(&pool)
    .await
    .expect("读装修员工用户 id");
    assert_eq!(
        creator,
        Some(expected_creator),
        "created_by 必须记录真实操作者"
    );

    // 新建停用公告 → 首页不可见。
    let (status, disabled) = post(
        &router,
        "/api/v1/admin/notices",
        Some(&decorator),
        Some(json!({"title": format!("CU4 停用 {tag}"), "status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建停用公告失败：{disabled}");
    let disabled_id = disabled["id"].as_i64().expect("disabled id");

    // 直接种一条已过期但状态 enabled 的公告（时间窗过滤）。
    let expired_id: i64 = sqlx::query_scalar(
        "INSERT INTO notices (title, status, start_at, end_at)
         VALUES ($1, 'enabled', now() - interval '2 days', now() - interval '1 day') RETURNING id",
    )
    .bind(format!("CU4 过期 {tag}"))
    .fetch_one(&pool)
    .await
    .expect("种过期公告");

    // 直写脏数据（绕过写入清洗）验证输出侧防御性再清洗（public + admin detail）。
    let dirty_id: i64 = sqlx::query_scalar(
        "INSERT INTO notices (title, link_type, link_ref, status, start_at, end_at)
         VALUES ($1, 'url', $2, 'enabled', now() - interval '1 hour', now() + interval '1 day')
         RETURNING id",
    )
    .bind(format!("<b>CU4 脏标题 {tag}</b>"))
    .bind(format!("https://example.com/<i>{tag}</i>"))
    .fetch_one(&pool)
    .await
    .expect("种脏公告");

    let (status, layout) = get(&router, "/api/v1/home-layout", Some(&customer.token)).await;
    assert_eq!(status, StatusCode::OK, "首页布局失败：{layout}");
    let notices = layout["notices"].as_array().expect("notices 数组");
    let dirty_public = notices
        .iter()
        .find(|item| item["id"] == dirty_id)
        .expect("脏公告应出现");
    assert_eq!(dirty_public["title"], format!("CU4 脏标题 {tag}").as_str());
    assert_eq!(
        dirty_public["link_ref"],
        format!("https://example.com/{tag}").as_str()
    );
    let (status, dirty_admin) = get(
        &router,
        &format!("/api/v1/admin/notices/{dirty_id}"),
        Some(&decorator),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dirty_admin}");
    assert_eq!(dirty_admin["title"], format!("CU4 脏标题 {tag}").as_str());
    assert_eq!(
        dirty_admin["link_ref"],
        format!("https://example.com/{tag}").as_str()
    );
    assert!(
        notices.iter().any(|item| item["id"] == notice_id
            && item["title"] == title.as_str()
            && item["link_ref"] == expected_link.as_str()),
        "启用且在时间窗内的公告应出现在 /home-layout（纯文本）：{layout}"
    );
    assert!(
        notices.iter().all(|item| item["id"] != disabled_id),
        "停用公告不得出现在 /home-layout"
    );
    assert!(
        notices.iter().all(|item| item["id"] != expired_id),
        "已过期公告不得出现在 /home-layout"
    );

    // 详情 / 404 / 状态机 409 / 编辑夹带状态 409。
    let (status, detail) = get(
        &router,
        &format!("/api/v1/admin/notices/{notice_id}"),
        Some(&decorator),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["title"], title.as_str());
    let (status, body) = get(&router, "/api/v1/admin/notices/999999999", Some(&decorator)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = put(
        &router,
        &format!("/api/v1/admin/notices/{notice_id}"),
        Some(&decorator),
        Some(json!({"title": "改标题", "status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "编辑夹带状态应 409：{body}");
    assert_eq!(body["current_status"], "enabled");
    assert_eq!(body["allowed_actions"], json!(["set_status"]));
    let updated_title = format!("CU4 公告改 {tag}");
    let (status, body) = put(
        &router,
        &format!("/api/v1/admin/notices/{notice_id}"),
        Some(&decorator),
        Some(
            json!({"title": updated_title, "status": "enabled", "link_type": "none", "sort_no": 2}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["title"], updated_title.as_str());

    let (status, body) = post(
        &router,
        &format!("/api/v1/admin/notices/{notice_id}/status"),
        Some(&decorator),
        Some(json!({"status": "online"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = post(
        &router,
        &format!("/api/v1/admin/notices/{notice_id}/status"),
        Some(&decorator),
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "disabled");
    let (status, body) = post(
        &router,
        &format!("/api/v1/admin/notices/{notice_id}/status"),
        Some(&decorator),
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同状态重复设置应 409：{body}");
    assert_eq!(body["current_status"], "disabled");
    let (status, layout) = get(&router, "/api/v1/home-layout", Some(&customer.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        layout["notices"]
            .as_array()
            .expect("notices")
            .iter()
            .all(|item| item["id"] != notice_id),
        "下线公告不得出现在 /home-layout"
    );

    // 审计：notice.created / notice.updated / notice.status_changed 落库。
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT action FROM audit_logs
          WHERE object_type = 'notice' AND object_id = $1 ORDER BY action",
    )
    .bind(notice_id)
    .fetch_all(&pool)
    .await
    .expect("读审计");
    assert_eq!(
        actions,
        vec![
            "notice.created".to_owned(),
            "notice.status_changed".to_owned(),
            "notice.updated".to_owned(),
        ]
    );
}

// ---------------------------------------------------------------------------
// 2) 订单列表筛选（日期区间按店铺时区 + 关键词）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn order_list_date_range_keyword_and_timezone() {
    let tag = format!("o{}", run_suffix());
    let (pool, router) = fixture().await;
    let customer = seed_customer(&pool, &tag, "a", None).await;
    let other = seed_customer(&pool, &tag, "b", None).await;
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'CU4 订单仓', false) RETURNING id",
    )
    .bind(format!("CU4OW{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let product = seed_product(&pool, &tag, None, None).await;

    // UTC+8 业务日边界：
    // order1 = 2026-12-17T16:00Z = 本地 2026-12-18 00:00
    // order2 = 2026-12-18T15:59:59Z = 本地 2026-12-18 23:59:59
    // order3 = 2026-12-18T16:00Z = 本地 2026-12-19 00:00
    let order1_no = format!("CU4O1{tag}");
    let order2_no = format!("CU4O2{tag}");
    let order3_no = format!("CU4O3{tag}");
    let other_no = format!("CU4OB{tag}");
    seed_order(
        &pool,
        &customer,
        warehouse_id,
        &product,
        &order1_no,
        "pending_print",
        utc("2026-12-17T16:00:00Z"),
        "张三",
        "13800001111",
        0,
    )
    .await;
    seed_order(
        &pool,
        &customer,
        warehouse_id,
        &product,
        &order2_no,
        "pending_print",
        utc("2026-12-18T15:59:59Z"),
        "李四",
        "13800002222",
        0,
    )
    .await;
    seed_order(
        &pool,
        &customer,
        warehouse_id,
        &product,
        &order3_no,
        "completed",
        utc("2026-12-18T16:00:00Z"),
        "王五",
        "13900003333",
        0,
    )
    .await;
    // 另一客户同日同收货人：不得因关键词/日期被串看。
    seed_order(
        &pool,
        &other,
        warehouse_id,
        &product,
        &other_no,
        "pending_print",
        utc("2026-12-18T04:00:00Z"),
        "张三",
        "13800001111",
        0,
    )
    .await;

    // 未登录 401。
    let (status, body) = get(&router, "/api/v1/orders", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // 日期区间（店铺时区 +8）：12-18 当日命中 order1/order2，不含 order3 与别人订单。
    let (status, body) = get(
        &router,
        "/api/v1/orders?date_from=2026-12-18&date_to=2026-12-18",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 2, "12-18 业务日应命中 2 单：{body}");
    let nos: Vec<&str> = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["order_no"].as_str())
        .collect();
    assert!(nos.contains(&order1_no.as_str()) && nos.contains(&order2_no.as_str()));
    assert!(!nos.contains(&order3_no.as_str()));
    assert!(!nos.contains(&other_no.as_str()), "不得串看他人的订单");

    // 12-19 当日只命中 order3。
    let (status, body) = get(
        &router,
        "/api/v1/orders?date_from=2026-12-19&date_to=2026-12-19",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 1, "{body}");
    assert_eq!(body["items"][0]["order_no"], order3_no.as_str());

    // 仅 date_from：12-19 起只命中 order3。
    let (status, body) = get(
        &router,
        "/api/v1/orders?date_from=2026-12-19",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 1, "{body}");

    // 仅 date_to：12-17 当日无单（order1 是本地 12-18）。
    let (status, body) = get(
        &router,
        "/api/v1/orders?date_to=2026-12-17",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 0, "UTC 日期不得误当业务日：{body}");

    // 关键词：订单号 / 收货人 / 手机号。
    for (keyword, expected) in [
        (order2_no.as_str(), order2_no.as_str()),
        ("李四", order2_no.as_str()),
        ("13900003333", order3_no.as_str()),
    ] {
        let uri = format!("/api/v1/orders?keyword={}", encode_query(keyword));
        let (status, body) = get(&router, &uri, Some(&customer.token)).await;
        assert_eq!(status, StatusCode::OK, "关键词 {keyword} 失败：{body}");
        assert_eq!(
            body["page"]["total"], 1,
            "关键词 {keyword} 应命中 1 单：{body}"
        );
        assert_eq!(body["items"][0]["order_no"], expected);
    }

    // 关键词「张三」只返回自己的 order1，不串看他人同收货人订单。
    let (status, body) = get(
        &router,
        "/api/v1/orders?keyword=%E5%BC%A0%E4%B8%89",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 1, "{body}");
    assert_eq!(body["items"][0]["order_no"], order1_no.as_str());

    // 无结果 E2：筛选无匹配返回空 items + total=0。
    let (status, body) = get(
        &router,
        "/api/v1/orders?keyword=%E4%B8%8D%E5%AD%98%E5%9C%A8%E7%9A%84%E5%85%B3%E9%94%AE%E8%AF%8D",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 0);
    assert_eq!(body["items"], json!([]));

    // 组合：状态 + 日期 + 关键词。
    let (status, body) = get(
        &router,
        "/api/v1/orders?customer_status=completed&date_from=2026-12-18&date_to=2026-12-19&keyword=%E7%8E%8B%E4%BA%94",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["page"]["total"], 1, "{body}");
    assert_eq!(body["items"][0]["order_no"], order3_no.as_str());

    // 极大 page 的 offset 饱和（不得回绕为负导致 500），计数不受影响。
    let (status, body) = get(
        &router,
        "/api/v1/orders?page=9223372036854775807&page_size=50",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "极大 page 不得 500：{body}");
    assert_eq!(body["page"]["total"], 3, "计数不受 offset 影响");
    assert_eq!(body["items"], json!([]));

    // 非法参数 422。
    let (status, body) = get(
        &router,
        "/api/v1/orders?date_from=2026-13-01",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "date_from");
    let (status, body) = get(
        &router,
        "/api/v1/orders?date_from=2026-12-20&date_to=2026-12-18",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "date_to");
    let long_keyword = "x".repeat(51);
    let (status, body) = get(
        &router,
        &format!("/api/v1/orders?keyword={long_keyword}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "keyword");

    // 时区配置确实来自 ShopTimeZone（而非写死 UTC）：同一订单在 UTC 时区下属于 12-17。
    let adapter = Arc::new(
        PgAdapter::connect(&database_url(), 4)
            .await
            .expect("适配器"),
    );
    let utc_router = make_router(
        adapter,
        ShopTimeZone::from_offset_minutes(0).expect("UTC 合法"),
    );
    let (status, body) = get(
        &utc_router,
        "/api/v1/orders?date_from=2026-12-17&date_to=2026-12-17",
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["order_no"] == order1_no.as_str()),
        "UTC 时区下 order1 属于 12-17 业务日：{body}"
    );
}

// ---------------------------------------------------------------------------
// 3) 商品详情与加购
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn product_summary_sku_unit_detail_and_add_to_cart() {
    let tag = format!("p{}", run_suffix());
    let (pool, router) = fixture().await;
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'CU4 商品仓', false) RETURNING id",
    )
    .bind(format!("CU4PW{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 900) RETURNING id",
    )
    .bind(format!("CU4等级{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种等级");
    let product = seed_product(&pool, &tag, Some(warehouse_id), Some(10)).await;
    sqlx::query(
        "INSERT INTO sku_level_prices (sku_unit_id, level_id, amount_cent, coupon_allowed)
         VALUES ($1, $2, 8500, true)",
    )
    .bind(product.bottle_unit_id)
    .bind(level_id)
    .execute(&pool)
    .await
    .expect("种等级价");
    let customer = seed_customer(&pool, &tag, "p", Some(level_id)).await;

    // 另一个商品：商品在架但销售单位已停售 → 不可加购（摘要 sku_unit_id=null）。
    let cat2: i64 = sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
        .bind(format!("CU4 分类2{tag}"))
        .fetch_one(&pool)
        .await
        .expect("种分类2");
    let product2_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, $2, $3, 'on') RETURNING id",
    )
    .bind(format!("CU4P2{tag}"))
    .bind(format!("CU4 停售单位商品{tag}"))
    .bind(cat2)
    .fetch_one(&pool)
    .await
    .expect("种商品2");
    let sku2: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '1L', '瓶', 'on') RETURNING id",
    )
    .bind(product2_id)
    .bind(format!("CU4S2{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格2");
    let unit2: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, status)
         VALUES ($1, '瓶', 1, 5000, 'off') RETURNING id",
    )
    .bind(sku2)
    .fetch_one(&pool)
    .await
    .expect("种停售单位");

    // 摘要（游客）：含 sku_unit_id 等可加购字段，但不返回价格。
    let keyword = encode_query(&format!("CU4 商品{tag}"));
    let (status, list) = get(
        &router,
        &format!("/api/v1/products?keyword={keyword}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "商品列表失败：{list}");
    let item = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["product_id"] == product.product_id)
        .expect("列表包含商品");
    assert_eq!(
        item["sku_unit_id"], product.bottle_unit_id,
        "默认可加购单位：{item}"
    );
    assert_eq!(item["sku_id"], product.sku_id);
    assert_eq!(item["unit_name"], "瓶");
    assert_eq!(item["min_order_qty"], 2);
    assert_eq!(item["can_add_to_cart"], true);
    assert!(
        item.get("price_range_cent").is_none() || item["price_range_cent"].is_null(),
        "游客列表不得返回价格：{item}"
    );
    // 原有字段保持兼容。
    for field in [
        "product_id",
        "name",
        "code",
        "cover_url",
        "status",
        "sku_count",
    ] {
        assert!(
            item.get(field).is_some(),
            "ProductSummary 缺原有字段 {field}: {item}"
        );
    }

    // 不可加购商品：sku_unit_id=null，can_add_to_cart=false。
    let keyword2 = encode_query(&format!("CU4 停售单位商品{tag}"));
    let (status, list2) = get(
        &router,
        &format!("/api/v1/products?keyword={keyword2}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list2}");
    let item2 = list2["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["product_id"] == product2_id)
        .expect("列表包含商品2");
    assert!(item2["sku_unit_id"].is_null(), "{item2}");
    assert_eq!(item2["can_add_to_cart"], false);

    // 详情（游客）：规格/单位/库存/起订量/可加购标识齐全；价格脱敏。
    let (status, guest_detail) = get(
        &router,
        &format!("/api/v1/products/{}", product.product_id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "商品详情失败：{guest_detail}");
    assert_eq!(guest_detail["category_name"], format!("CU4 分类{tag}"));
    assert_eq!(guest_detail["status"], "on");
    let units = guest_detail["skus"][0]["units"].as_array().expect("units");
    assert_eq!(units.len(), 2);
    let bottle = units
        .iter()
        .find(|unit| unit["sku_unit_id"] == product.bottle_unit_id)
        .expect("瓶单位");
    assert!(
        bottle["base_price_cent"].is_null(),
        "游客/未审核不得返回基础价：{bottle}"
    );
    assert_eq!(bottle["min_order_qty"], 2);
    assert_eq!(bottle["can_add_to_cart"], true);
    assert_eq!(bottle["estimated_weight_gram"], 500);
    assert!(
        bottle["price_cent"].is_null(),
        "游客详情价格必须为 null：{bottle}"
    );
    assert!(bottle.get("price_source").is_none() || bottle["price_source"].is_null());
    assert!(
        bottle["stock_available"].is_null(),
        "游客不返回库存：{bottle}"
    );

    // 详情（审核通过客户）：客户/等级价 + 可用库存。
    let (status, detail) = get(
        &router,
        &format!("/api/v1/products/{}", product.product_id),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户商品详情失败：{detail}");
    let units = detail["skus"][0]["units"].as_array().expect("units");
    let bottle = units
        .iter()
        .find(|unit| unit["sku_unit_id"] == product.bottle_unit_id)
        .expect("瓶单位");
    assert_eq!(bottle["base_price_cent"], 10000, "客户可见基础价：{bottle}");
    assert_eq!(bottle["price_cent"], 8500, "等级指定价：{bottle}");
    assert_eq!(bottle["price_source"], "level_fixed");
    assert_eq!(bottle["stock_available"], 8, "10 - 2 = 8：{bottle}");
    let carton = units
        .iter()
        .find(|unit| unit["sku_unit_id"] == product.box_unit_id)
        .expect("箱单位");
    assert_eq!(carton["price_cent"], 97200, "9 折自动：{carton}");
    assert_eq!(carton["price_source"], "level_discount");
    assert_eq!(carton["stock_available"], 8);

    // 停售单位不再从公开详情返回（过滤 sku.on_sale && unit.on_sale && unit.sellable）。
    let (status, detail2) = get(
        &router,
        &format!("/api/v1/products/{product2_id}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail2}");
    let detail2_units: Vec<Value> = detail2["skus"]
        .as_array()
        .map(|skus| {
            skus.iter()
                .flat_map(|sku| sku["units"].as_array().cloned().unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        detail2_units
            .iter()
            .all(|unit| unit["sku_unit_id"].as_i64() != Some(unit2)),
        "停售单位不得从公开详情返回：{detail2}"
    );

    // 不存在的商品 404。
    let (status, body) = get(&router, "/api/v1/products/999999999", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 直接用摘要里的 sku_unit_id + min_order_qty 加购。
    let (status, cart) = post(
        &router,
        "/api/v1/cart/items",
        Some(&customer.token),
        Some(json!({"sku_unit_id": item["sku_unit_id"], "qty": item["min_order_qty"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "按摘要 sku_unit_id 加购失败：{cart}"
    );
    let line = cart["items"]
        .as_array()
        .expect("cart items")
        .iter()
        .find(|line| line["sku_unit_id"] == product.bottle_unit_id)
        .expect("购物车应包含加购单位");
    assert_eq!(line["qty"], 2);
    assert_eq!(line["unit_price_cent"], 8500);
    assert_eq!(line["min_order_met"], true);
}

// ---------------------------------------------------------------------------
// 4) 配送分页 + 配送员收益口径单笔配送费
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn delivery_tasks_pagination_and_courier_fee_visibility() {
    let tag = format!("d{}", run_suffix());
    let (pool, router) = fixture().await;
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'CU4 配送仓', false) RETURNING id",
    )
    .bind(format!("CU4DW{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let product = seed_product(&pool, &tag, None, None).await;
    let customer = seed_customer(&pool, &tag, "d", None).await;
    let courier1 = seed_courier(&pool, &tag, 1).await;
    let courier2 = seed_courier(&pool, &tag, 2).await;

    let no_cost_login = add_staff(
        &pool,
        &tag,
        "nocost",
        vec!["delivery.manage".to_owned()],
        false,
    )
    .await;
    let cost_login = add_staff(
        &pool,
        &tag,
        "cost",
        vec!["delivery.manage".to_owned(), "cost.view".to_owned()],
        true,
    )
    .await;
    let staff_no_cost = staff_login(&router, &no_cost_login).await;
    let staff_cost = staff_login(&router, &cost_login).await;

    // 业务规则：配送员收益 200 分/箱；订单行成本口径配送费快照另为 300 分/箱（两者独立）。
    sqlx::query(
        "INSERT INTO delivery_fee_rules (sku_unit_id, amount_cent) VALUES ($1, 200)
         ON CONFLICT (sku_unit_id) DO UPDATE SET amount_cent = EXCLUDED.amount_cent",
    )
    .bind(product.box_unit_id)
    .execute(&pool)
    .await
    .expect("种配送费规则");
    let configured_income = 200 * 10;

    // 3 个待抢单任务（大厅分页）：每单收益快照 2000 分（订单行成本口径预估 300×10=3000 分）。
    let mut pool_tasks = Vec::new();
    for index in 0..3 {
        let order_no = format!("CU4PD{index}{tag}");
        let (order_id, _) = seed_order(
            &pool,
            &customer,
            warehouse_id,
            &product,
            &order_no,
            "pending_grab",
            Utc::now(),
            "丁老板",
            "13900004444",
            300,
        )
        .await;
        let task_no = format!("CU4PS{index}{tag}");
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, grab_published_at, courier_fee_cent)
             VALUES ($1, $2, $3, 'pending_grab', now(), $4)",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(warehouse_id)
        .bind(configured_income)
        .execute(&pool)
        .await
        .expect("种待抢单任务");
        pool_tasks.push(task_no);
    }

    // courier1 的 5 个任务：
    // - 待配送（收益快照 2000 / 成本预估 3000）
    // - 配送中（收益快照 2000）
    // - 已完成（收益快照 2000 / 成本实际计提 2400）
    // - 已取消（配置了 2000，但未履约收益必须为 0）
    // - 待配送未配置收益（NULL，不得拿成本值顶替）
    let mut mine_pending = String::new();
    let mut mine_delivering = String::new();
    let mut mine_completed = String::new();
    let mut mine_cancelled = String::new();
    let mut mine_unconfigured = String::new();
    let specs: [(&str, Option<i64>, i64, &str); 5] = [
        ("pending_delivery", Some(configured_income), 0, "pending"),
        ("delivering", Some(configured_income), 0, "delivering"),
        ("completed", Some(configured_income), 2400, "completed"),
        ("cancelled", Some(configured_income), 0, "cancelled"),
        ("pending_delivery", None, 0, "unconfigured"),
    ];
    for (index, (status, income, actual_fee, label)) in specs.iter().enumerate() {
        let order_no = format!("CU4PM{index}{tag}");
        let order_status = if *status == "cancelled" {
            "cancelled"
        } else {
            status
        };
        let (order_id, _) = seed_order(
            &pool,
            &customer,
            warehouse_id,
            &product,
            &order_no,
            order_status,
            Utc::now(),
            "丁老板",
            "13900004444",
            300,
        )
        .await;
        let task_no = format!("CU4PM{index}{tag}");
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, signed_at,
                delivery_fee_cent, courier_fee_cent)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(warehouse_id)
        .bind(status)
        .bind(courier1.courier_id)
        .bind((*status == "completed").then(Utc::now))
        .bind(actual_fee)
        .bind(income)
        .execute(&pool)
        .await
        .expect("种本人任务");
        match *label {
            "pending" => mine_pending = task_no,
            "delivering" => mine_delivering = task_no,
            "completed" => mine_completed = task_no,
            "cancelled" => mine_cancelled = task_no,
            _ => mine_unconfigured = task_no,
        }
    }

    // 未登录 401；非法 scope/status 422。
    let (status, body) = get(&router, "/api/v1/delivery-tasks?scope=pool", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, body) = get(
        &router,
        "/api/v1/delivery-tasks?scope=bad",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&status=bad",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // 大厅分页：对象 {items, meta}；page1 2 条、page2 至少含第 3 条，三单不重不漏。
    let (status, page1) = get(
        &router,
        "/api/v1/delivery-tasks?scope=pool&page=1&page_size=2",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "大厅分页失败：{page1}");
    assert_eq!(page1["meta"]["page"], 1);
    assert_eq!(page1["meta"]["page_size"], 2);
    let total = page1["meta"]["total"].as_i64().expect("total");
    assert!(total >= 3, "大厅总数应至少含本用例 3 单：{page1}");
    let items1 = page1["items"].as_array().expect("items");
    assert_eq!(items1.len(), 2, "page_size=2 应返回 2 条：{page1}");
    let (status, page2) = get(
        &router,
        "/api/v1/delivery-tasks?scope=pool&page=2&page_size=2",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    let items2 = page2["items"].as_array().expect("items");
    for item in items1.iter().chain(items2.iter()) {
        assert!(item.get("courier_fee_estimated").is_none());
        assert!(
            item.get("estimated_delivery_fee_cent").is_none(),
            "配送员端不得下发成本可见性字段 estimated_delivery_fee_cent：{item}"
        );
        let raw = item.to_string();
        assert!(
            !raw.contains("cost") && !raw.contains("margin") && !raw.contains("commission"),
            "配送员端不得泄露成本/毛利/提成：{raw}"
        );
    }
    assert_ne!(items1[0]["task_no"], items2[0]["task_no"], "分页不得重复");
    // 大厅可能包含同套件其他用例的任务；用 page_size=100 覆盖并校验本用例 3 单的收益快照。
    let (status, pool_all) = get(
        &router,
        "/api/v1/delivery-tasks?scope=pool&page=1&page_size=100",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pool_all}");
    let pool_all_items = pool_all["items"].as_array().expect("items");
    for task_no in &pool_tasks {
        let row = pool_all_items
            .iter()
            .find(|item| item["task_no"] == task_no.as_str())
            .unwrap_or_else(|| panic!("大厅应包含本用例任务 {task_no}"));
        assert_eq!(
            row["courier_fee_cent"], configured_income,
            "配送员收益取任务独立快照，不得取成本预估 3000：{row}"
        );
        assert!(row.get("estimated_delivery_fee_cent").is_none());
    }

    // 我的配送分页：总数精确 5（计数不受 page_size 截断影响）。
    let (status, mine_page1) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=1&page_size=2",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mine_page1}");
    assert_eq!(mine_page1["meta"]["total"], 5);
    let mine_items1 = mine_page1["items"].as_array().expect("items");
    assert_eq!(mine_items1.len(), 2);
    let (status, mine_page2) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=2&page_size=2",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mine_page2}");
    let mine_items2 = mine_page2["items"].as_array().expect("items");
    assert_eq!(mine_items2.len(), 2);
    let (status, mine_page3) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=3&page_size=2",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mine_page3}");
    let mine_items3 = mine_page3["items"].as_array().expect("items");
    assert_eq!(mine_items3.len(), 1);
    let all_mine: Vec<&Value> = mine_items1
        .iter()
        .chain(mine_items2.iter())
        .chain(mine_items3.iter())
        .collect();
    let mut mine_nos: Vec<&str> = all_mine
        .iter()
        .filter_map(|item| item["task_no"].as_str())
        .collect();
    mine_nos.sort_unstable();
    let mut expected_nos = vec![
        mine_pending.as_str(),
        mine_delivering.as_str(),
        mine_completed.as_str(),
        mine_cancelled.as_str(),
        mine_unconfigured.as_str(),
    ];
    expected_nos.sort_unstable();
    assert_eq!(mine_nos, expected_nos, "分页覆盖全部本人任务且不重复");
    let row_of = |task_no: &str| -> &Value {
        all_mine
            .iter()
            .copied()
            .find(|item| item["task_no"] == task_no)
            .unwrap_or_else(|| panic!("分页结果缺少 {task_no}"))
    };
    // 收益独立来源：已完成收益快照 2000，而不是成本实际 2400/预估 3000。
    assert_eq!(
        row_of(&mine_completed)["courier_fee_cent"],
        configured_income
    );
    assert_eq!(row_of(&mine_pending)["courier_fee_cent"], configured_income);
    // 已取消 → 0。
    assert_eq!(row_of(&mine_cancelled)["courier_fee_cent"], 0);
    // 未配置规则 → null（不拿成本值顶替）。
    assert!(
        row_of(&mine_unconfigured)["courier_fee_cent"].is_null(),
        "未配置收益规则必须返回 null：{}",
        row_of(&mine_unconfigured)
    );
    for item in &all_mine {
        assert!(item.get("courier_fee_estimated").is_none());
        assert!(
            item.get("estimated_delivery_fee_cent").is_none(),
            "配送员端不得下发成本可见性字段：{item}"
        );
    }

    // 状态筛选 + 分页。
    let (status, completed_only) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&status=completed&page=1&page_size=20",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{completed_only}");
    assert_eq!(completed_only["meta"]["total"], 1);
    assert_eq!(
        completed_only["items"][0]["task_no"],
        mine_completed.as_str()
    );

    // page_size 上限 100；page/page_size 的 0/负数按项目既有风格归一，超大 offset 安全返回空页。
    let (status, capped) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=1&page_size=500",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{capped}");
    assert_eq!(capped["meta"]["page_size"], 100);
    let (status, zero_size) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=1&page_size=0",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{zero_size}");
    assert_eq!(zero_size["meta"]["page_size"], 20);
    assert_eq!(zero_size["meta"]["total"], 5);
    let (status, negative_size) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=1&page_size=-5",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{negative_size}");
    assert_eq!(negative_size["meta"]["page_size"], 20);
    assert_eq!(negative_size["meta"]["total"], 5);
    let (status, zero_page) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=0&page_size=1",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{zero_page}");
    assert_eq!(zero_page["meta"]["page"], 1);
    assert_eq!(zero_page["meta"]["total"], 5);
    assert_eq!(zero_page["items"].as_array().expect("items").len(), 1);
    let (status, negative_page) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=-3&page_size=1",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{negative_page}");
    assert_eq!(negative_page["meta"]["page"], 1);
    let (status, huge_page) = get(
        &router,
        "/api/v1/delivery-tasks?scope=mine&page=9223372036854775807&page_size=100",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{huge_page}");
    assert_eq!(huge_page["meta"]["total"], 5, "超大 offset 不影响计数");
    assert_eq!(huge_page["items"], json!([]), "超大 offset 返回空页");

    // pool 非 pending_grab 状态 → 空页（不放开为全部任务），meta 仍齐全。
    let (status, empty_pool) = get(
        &router,
        "/api/v1/delivery-tasks?scope=pool&status=delivering&page=1&page_size=10",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty_pool}");
    assert_eq!(empty_pool["items"], json!([]));
    assert_eq!(empty_pool["meta"]["total"], 0);
    assert_eq!(empty_pool["meta"]["page_size"], 10);

    // 详情：收益口径可见，成本字段不可见；非责任人 403、不存在 404、客户 403。
    let (status, detail) = get(
        &router,
        &format!("/api/v1/delivery-tasks/{mine_completed}"),
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "任务详情失败：{detail}");
    assert_eq!(detail["courier_fee_cent"], configured_income);
    assert!(detail.get("courier_fee_estimated").is_none());
    assert!(
        detail.get("estimated_delivery_fee_cent").is_none(),
        "详情不得下发成本可见性字段：{detail}"
    );
    let raw = detail.to_string();
    assert!(
        !raw.contains("cost") && !raw.contains("margin") && !raw.contains("commission"),
        "详情不得泄露成本/毛利/提成：{raw}"
    );
    let (status, body) = get(
        &router,
        &format!("/api/v1/delivery-tasks/{mine_completed}"),
        Some(&courier2.token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非责任人 403：{body}");
    let (status, body) = get(
        &router,
        "/api/v1/delivery-tasks/CU4-NOT-EXISTS",
        Some(&courier1.token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = get(
        &router,
        &format!("/api/v1/delivery-tasks/{mine_completed}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不得读配送任务：{body}");

    // 后台 cost_visible() 双条件裁剪保持不变：
    // 无 cost.view / can_view_cost=false → 无 estimated_delivery_fee_cent；有双条件 → 可见。
    let (status, admin_no_cost) = get(
        &router,
        &format!(
            "/api/v1/admin/delivery-tasks?courier_id={}&page_size=100",
            courier1.courier_id
        ),
        Some(&staff_no_cost),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{admin_no_cost}");
    let admin_row = admin_no_cost["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["task_no"] == mine_pending.as_str())
        .expect("后台列表包含本人任务");
    assert!(
        admin_row.get("estimated_delivery_fee_cent").is_none(),
        "无 cost.view 双条件不得返回预估配送费：{admin_row}"
    );
    assert!(
        admin_row.get("courier_fee_cent").is_none(),
        "后台视图不返回配送员收益字段：{admin_row}"
    );

    let (status, admin_cost) = get(
        &router,
        &format!(
            "/api/v1/admin/delivery-tasks?courier_id={}&page_size=100",
            courier1.courier_id
        ),
        Some(&staff_cost),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{admin_cost}");
    let admin_row_cost = admin_cost["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["task_no"] == mine_pending.as_str())
        .expect("后台列表包含本人任务");
    assert_eq!(
        admin_row_cost["estimated_delivery_fee_cent"], 3000,
        "cost.view + can_view_cost 双条件应返回预估配送费：{admin_row_cost}"
    );
    assert!(
        admin_row_cost.get("courier_fee_cent").is_none(),
        "后台视图不返回配送员收益字段：{admin_row_cost}"
    );

    let (status, admin_detail_cost) = get(
        &router,
        &format!("/api/v1/admin/delivery-tasks/{mine_completed}"),
        Some(&staff_cost),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{admin_detail_cost}");
    assert_eq!(admin_detail_cost["estimated_delivery_fee_cent"], 3000);
    assert_eq!(admin_detail_cost["delivery_fee_cent"], 2400);
    let (status, admin_detail_no_cost) = get(
        &router,
        &format!("/api/v1/admin/delivery-tasks/{mine_completed}"),
        Some(&staff_no_cost),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{admin_detail_no_cost}");
    assert!(
        admin_detail_no_cost
            .get("estimated_delivery_fee_cent")
            .is_none()
    );
    assert!(admin_detail_no_cost.get("delivery_fee_cent").is_none());
}

/// 同一任务在 pool / detail / sign-preview / sign / delivery-fees 的收益数字必须一致（独立收益快照），
/// 且配送员响应不出现成本口径字段；后台成本口径保持不变。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn courier_income_consistent_across_pool_detail_sign_preview_and_fees() {
    let tag = format!("c{}", run_suffix());
    let (pool, router) = fixture().await;
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'CU4 收益一致仓', false) RETURNING id",
    )
    .bind(format!("CU4CW{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let product = seed_product(&pool, &tag, None, None).await;
    let customer = seed_customer(&pool, &tag, "c", None).await;
    let courier = seed_courier(&pool, &tag, 1).await;
    let cost_login = add_staff(
        &pool,
        &tag,
        "costc",
        vec!["delivery.manage".to_owned(), "cost.view".to_owned()],
        true,
    )
    .await;
    let staff_cost = staff_login(&router, &cost_login).await;

    let order_no = format!("CU4CO{tag}");
    let (order_id, order_item_id) = seed_order(
        &pool,
        &customer,
        warehouse_id,
        &product,
        &order_no,
        "pending_grab",
        Utc::now(),
        "收益一致收货人",
        "13900007777",
        300,
    )
    .await;
    let task_no = format!("CU4CT{tag}");
    let configured_income = 2_000_i64;
    sqlx::query(
        "INSERT INTO delivery_tasks
           (task_no, order_id, warehouse_id, status, grab_published_at, courier_fee_cent)
         VALUES ($1, $2, $3, 'pending_grab', now(), $4)",
    )
    .bind(&task_no)
    .bind(order_id)
    .bind(warehouse_id)
    .bind(configured_income)
    .execute(&pool)
    .await
    .expect("种任务");

    // 1) pool 与 detail：收益快照 2000，无成本字段。
    let (status, pool_body) = get(
        &router,
        "/api/v1/delivery-tasks?scope=pool&page=1&page_size=100",
        Some(&courier.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pool_body}");
    let pool_row = pool_body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|row| row["task_no"] == task_no.as_str())
        .expect("pool 包含任务");
    assert_eq!(pool_row["courier_fee_cent"], configured_income);
    assert!(pool_row.get("estimated_delivery_fee_cent").is_none());

    // 2) 抢单 → 领货（开始配送）；抢单后责任人才可读 detail。
    let (status, grabbed) = post_key(
        &router,
        &format!("/api/v1/delivery-tasks/{task_no}/grab"),
        Some(&courier.token),
        &format!("grab-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "抢单失败：{grabbed}");
    let (status, detail_body) = get(
        &router,
        &format!("/api/v1/delivery-tasks/{task_no}"),
        Some(&courier.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail_body}");
    assert_eq!(detail_body["courier_fee_cent"], configured_income);
    assert!(detail_body.get("estimated_delivery_fee_cent").is_none());
    assert!(detail_body.get("delivery_fee_cent").is_none());
    let (status, started) = post_key(
        &router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        Some(&courier.token),
        &format!("start-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");

    // 3) sign-preview：收益快照 2000，不出现成本字段。
    let (status, preview) = post_key(
        &router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign-preview"),
        Some(&courier.token),
        &format!("preview-{tag}"),
        Some(json!({"items": [{"order_item_id": order_item_id, "qty_received": 10}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "试算失败：{preview}");
    assert_eq!(preview["courier_fee_cent"], configured_income);
    assert!(preview.get("delivery_fee_cent").is_none());
    assert!(
        preview["billable_qty"][0]
            .get("unit_delivery_fee_cent")
            .is_none()
    );
    assert!(
        preview["billable_qty"][0]
            .get("delivery_fee_configured")
            .is_none()
    );
    let preview_raw = preview.to_string();
    assert!(
        !preview_raw.contains("cost") && !preview_raw.contains("margin"),
        "试算响应不得出现成本/毛利字段：{preview_raw}"
    );

    // 4) sign：收益快照仍为 2000（不是成本 3000），无 delivery_fee_cent。
    let (status, signed) = post_key(
        &router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        Some(&courier.token),
        &format!("sign-{tag}"),
        Some(json!({
            "signer_name": "收益一致收货人",
            "items": [{"order_item_id": order_item_id, "qty_received": 10}],
            "actual_collected_cent": 48_000,
            "pay_channel": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{signed}");
    assert_eq!(signed["courier_fee_cent"], configured_income);
    assert!(signed.get("delivery_fee_cent").is_none());
    let signed_raw = signed.to_string();
    assert!(
        !signed_raw.contains("cost") && !signed_raw.contains("margin"),
        "签收响应不得出现成本/毛利字段：{signed_raw}"
    );

    // 5) delivery-fees：同任务同一收益数字。
    let month = ShopTimeZone::default_cn()
        .business_date(Utc::now())
        .format("%Y-%m")
        .to_string();
    let (status, fees) = get(
        &router,
        &format!("/api/v1/couriers/me/delivery-fees?month={month}"),
        Some(&courier.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送收益失败：{fees}");
    let fee_row = fees["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|row| row["task_no"] == task_no.as_str())
        .expect("我的收益包含任务");
    assert_eq!(fee_row["courier_fee_cent"], configured_income);
    assert!(fee_row.get("delivery_fee_cent").is_none());
    assert_eq!(fees["total_cent"], configured_income);

    // 6) 后台成本口径保持不变：预估/实际成本 3000，且不返回 courier_fee_cent。
    let (status, admin_detail) = get(
        &router,
        &format!("/api/v1/admin/delivery-tasks/{task_no}"),
        Some(&staff_cost),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台详情失败：{admin_detail}");
    assert_eq!(admin_detail["estimated_delivery_fee_cent"], 3_000);
    assert_eq!(admin_detail["delivery_fee_cent"], 3_000);
    assert!(admin_detail.get("courier_fee_cent").is_none());
}
