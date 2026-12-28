//! M1「目录、客户与定价」端到端验收（需要真实数据库）。
//!
//! 开启方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m1_features -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 一个用例串起 9 条验收，避免多个测试并行争用同一批数据：
//! U01 审核通过前所有渠道无报价、驳回后重提；U02 扫码不改归属、交接留记录、
//! 前业务员无法代客；U04 只设箱价时瓶价独立回落；U18 打卡只收现场拍照、跟进独立；
//! U19 支付方式取交集；U20 82/85/90 三级回退；U24 分组按账号计 2；
//! U32 批量改价跳过专属价、预览原值→新值→来源、重复不叠加；
//! U39 期初导入整批事务、失败行可下载、2,400 瓶 / 7,800 元 / 3.25 元可复现。
//! 另外核对「列表 / 搜索 / 详情 / 分享 / 购物车」五处价格一致脱敏。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::auth::hash_password;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ADMIN_LOGIN: &str = "m1_admin";
const ADMIN_PASSWORD: &str = "M1-admin-pass";
const SALES_A_LOGIN: &str = "m1_sales_a";
const SALES_B_LOGIN: &str = "m1_sales_b";
const SALES_PASSWORD: &str = "M1-sales-pass";
const LIMITED_LOGIN: &str = "m1_limited";
const LIMITED_PASSWORD: &str = "M1-limited-pass";
const NOWHERE_LOGIN: &str = "m1_nowhere";
const NOWHERE_PASSWORD: &str = "M1-nowhere-pass";
const PHONE_A: &str = "13900010001";
const PHONE_B: &str = "13900010002";
const PHONE_C: &str = "13900010003";

const PRODUCT_NAME: &str = "M1果汁";

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

/// 统一 HTTP 调用：只拼请求、读响应，不做断言。
async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    acting_customer_id: Option<i64>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(customer_id) = acting_customer_id {
        builder = builder.header("X-Acting-Customer-Id", customer_id.to_string());
    }
    let request = builder
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("构造请求");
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

/// 读纯文本响应（CSV 下载）。
async fn call_text(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::empty()).expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

async fn staff_login(router: &Router, login_name: &str, password: &str) -> String {
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("登录响应带 token").to_owned()
}

async fn mini_login(router: &Router, phone: &str) -> (String, i64) {
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/mini/login",
        None,
        None,
        Some(json!({"phone": phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "小程序登录失败：{body}");
    (
        body["token"].as_str().expect("token").to_owned(),
        body["identity_id"].as_i64().expect("identity_id"),
    )
}

/// 种一个权限组，返回组 id。
async fn seed_group(
    pool: &PgPool,
    name: &str,
    permissions: &[&str],
    customer_scope: &str,
    can_view_cost: bool,
    all_warehouses: bool,
    warehouse_ids: &[i64],
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, $2, $3, 'all', $4, $5, $6)
         ON CONFLICT (name) DO UPDATE SET
           customer_scope = EXCLUDED.customer_scope,
           permissions = EXCLUDED.permissions,
           can_view_cost = EXCLUDED.can_view_cost,
           all_warehouses = EXCLUDED.all_warehouses,
           warehouse_ids = EXCLUDED.warehouse_ids
         RETURNING id",
    )
    .bind(name)
    .bind(all_warehouses)
    .bind(warehouse_ids.to_vec())
    .bind(customer_scope)
    .bind(
        permissions
            .iter()
            .map(|p| (*p).to_owned())
            .collect::<Vec<_>>(),
    )
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组")
}

/// 种一个可登录身份（staff / salesperson），返回身份 id。
async fn seed_login(
    pool: &PgPool,
    openid: &str,
    code: &str,
    kind: &str,
    login_name: &str,
    password: &str,
    group_id: i64,
) -> i64 {
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (openid) VALUES ($1)
         ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid
         RETURNING id",
    )
    .bind(openid)
    .fetch_one(pool)
    .await
    .expect("种用户");

    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, $2, $3)
         ON CONFLICT (code) DO UPDATE SET user_id = EXCLUDED.user_id, kind = EXCLUDED.kind
         RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(code)
    .fetch_one(pool)
    .await
    .expect("种身份");

    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (identity_id) DO UPDATE SET
           login_name = EXCLUDED.login_name,
           password_hash = EXCLUDED.password_hash,
           group_id = EXCLUDED.group_id",
    )
    .bind(identity_id)
    .bind(login_name)
    .bind(hash_password(password).expect("口令摘要"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种凭据");

    identity_id
}

/// 清理本用例造的数据（按外键顺序）。
async fn cleanup(pool: &PgPool) {
    let statements = [
        "DELETE FROM cart_items WHERE cart_id IN (SELECT id FROM carts WHERE owner_user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390001%' OR openid LIKE 'm1_%'))",
        "DELETE FROM carts WHERE owner_user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390001%' OR openid LIKE 'm1_%')",
        "DELETE FROM customer_visit_checkins WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM customer_follow_ups WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM salesperson_invite_hits WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM salesperson_invites WHERE salesperson_identity_id IN \
           (SELECT id FROM identities WHERE code LIKE 'M1YWY%')",
        "DELETE FROM customer_ownership_changes WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM customer_opening_balances WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM customer_prices WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM customer_addresses WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390001%')",
        "DELETE FROM import_rows WHERE batch_id IN \
           (SELECT id FROM import_batches WHERE created_by_user_id IN \
              (SELECT id FROM users WHERE openid = 'm1_admin'))",
        "DELETE FROM import_batches WHERE created_by_user_id IN \
           (SELECT id FROM users WHERE openid = 'm1_admin')",
        "DELETE FROM files WHERE storage_key LIKE 'm1-%'",
        "DELETE FROM stock_movements WHERE sku_id IN \
           (SELECT id FROM skus WHERE code LIKE 'M1SKU%')",
        "DELETE FROM stock_balances WHERE sku_id IN \
           (SELECT id FROM skus WHERE code LIKE 'M1SKU%')",
        "DELETE FROM customers WHERE phone LIKE '1390001%'",
        "DELETE FROM sessions WHERE user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390001%' OR openid LIKE 'm1_%')",
        "DELETE FROM principal_auth_version WHERE identity_id IN \
           (SELECT id FROM identities WHERE code LIKE 'M1%' OR user_id IN \
              (SELECT id FROM users WHERE phone LIKE '1390001%' OR openid LIKE 'm1_%'))",
        "DELETE FROM staff_credentials WHERE login_name LIKE 'm1_%'",
        "DELETE FROM identities WHERE code LIKE 'M1%' OR user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390001%' OR openid LIKE 'm1_%')",
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN \
           (SELECT id FROM sku_units WHERE sku_id IN \
              (SELECT id FROM skus WHERE code LIKE 'M1SKU%'))",
        "DELETE FROM sku_units WHERE sku_id IN \
           (SELECT id FROM skus WHERE code LIKE 'M1SKU%')",
        "DELETE FROM skus WHERE code LIKE 'M1SKU%'",
        "DELETE FROM products WHERE code LIKE 'M1PT%'",
        "DELETE FROM categories WHERE name LIKE 'M1%'",
        "DELETE FROM customer_levels WHERE name LIKE 'M1%'",
        "DELETE FROM warehouses WHERE code LIKE 'M1%'",
        "DELETE FROM users WHERE openid LIKE 'm1_%' OR phone LIKE '1390001%'",
        "DELETE FROM rate_limit_counters WHERE subject LIKE 'login:m1_%'",
        "DELETE FROM document_sequence WHERE prefix = 'IM'",
    ];
    for statement in statements {
        let _ = sqlx::query(statement).execute(pool).await;
    }
}

/// 在详情响应里按换算倍数取销售单位。
fn detail_unit(detail: &Value, factor: i64) -> &Value {
    detail["skus"]
        .as_array()
        .expect("skus")
        .iter()
        .flat_map(|sku| sku["units"].as_array().expect("units"))
        .find(|unit| unit["factor_to_base"].as_i64() == Some(factor))
        .expect("销售单位存在")
}

fn assert_price(unit: &Value, cent: i64, source: &str) {
    assert_eq!(unit["price_cent"].as_i64(), Some(cent), "价格不符：{unit}");
    assert_eq!(
        unit["price_source"].as_str(),
        Some(source),
        "价格来源不符：{unit}"
    );
}

async fn quote(router: &Router, token: Option<&str>, items: Value) -> (StatusCode, Value) {
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/v1/pricing/quote",
        token,
        None,
        Some(json!({ "items": items })),
    )
    .await;
    (status, body)
}

fn quote_amount(body: &Value, sku_unit_id: i64) -> (i64, String) {
    let line = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|line| line["sku_unit_id"].as_i64() == Some(sku_unit_id))
        .expect("报价行存在");
    (
        line["unit_price_cent"].as_i64().expect("单价"),
        line["price_source"].as_str().expect("来源").to_owned(),
    )
}

#[tokio::test]
async fn m1_end_to_end() {
    let Some(url) = database_url() else {
        return;
    };

    // 失败时把服务端错误细节打到测试输出，便于定位。
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool).await;

    // 编码带运行序号：库存流水只追加、应用角色删不掉，重复跑不能撞编码（R4）。
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 1_000_000)
        .unwrap_or(0);
    let product_code = format!("M1PT{run}");
    let sku_code = format!("M1SKU{run}");
    let product2_code = format!("M1PT2{run}");
    let product2_sku_code = format!("M1SKU2{run}");
    let category_name = format!("M1饮料{run}");
    let level_name = format!("M1-九折{run}");
    let warehouse_code = format!("M1WH{run}");

    // ---------- 种子：管理员 / 两名业务员 ----------
    let admin_group = seed_group(
        &pool,
        "M1-admin-group",
        &[
            "customer.view",
            "customer.approve",
            "customer.edit",
            "price.view",
            "price.edit",
            "catalog.edit",
            "import.execute",
            "cost.view",
            "sales.edit",
            "order.view",
        ],
        "all",
        true,
        true,
        &[],
    )
    .await;
    seed_login(
        &pool,
        "m1_admin",
        "M1SP0001",
        "staff",
        ADMIN_LOGIN,
        ADMIN_PASSWORD,
        admin_group,
    )
    .await;

    // 业务员权限组：客户范围「本人客户」，用于验证 U02 交接后原业务员失去代客能力。
    let sales_group = seed_group(
        &pool,
        "M1-sales-group",
        &[
            "sales.edit",
            "customer.view",
            "price.view",
            "order.view",
            "order.edit",
        ],
        "own",
        false,
        true,
        &[],
    )
    .await;
    let sales_a = seed_login(
        &pool,
        "m1_sales_a",
        "M1YWY0001",
        "salesperson",
        SALES_A_LOGIN,
        SALES_PASSWORD,
        sales_group,
    )
    .await;
    let sales_b = seed_login(
        &pool,
        "m1_sales_b",
        "M1YWY0002",
        "salesperson",
        SALES_B_LOGIN,
        SALES_PASSWORD,
        sales_group,
    )
    .await;

    // 期初库存仓库（不设默认仓，避免与既有默认仓冲突）。
    sqlx::query(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M1 期初仓', false)
         ON CONFLICT (code) DO NOTHING",
    )
    .bind(&warehouse_code)
    .execute(&pool)
    .await
    .expect("种仓库");

    // 第二个仓库：用于验证「受限仓库组只能看到授权仓库」（安全复核：范围没落地）。
    let warehouse2_code = format!("M1WH2{run}");
    sqlx::query(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M1 第二仓', false)
         ON CONFLICT (code) DO NOTHING",
    )
    .bind(&warehouse2_code)
    .execute(&pool)
    .await
    .expect("种第二个仓库");
    let warehouse_id: i64 = sqlx::query_scalar("SELECT id FROM warehouses WHERE code = $1")
        .bind(&warehouse_code)
        .fetch_one(&pool)
        .await
        .expect("仓库 id");

    // 受限仓库组：只看得到上面第一个仓库，成本字段可见（can_view_cost=true）。
    let limited_group = seed_group(
        &pool,
        "M1-limited-warehouse",
        &["price.view", "cost.view", "customer.view"],
        "all",
        true,
        false,
        &[warehouse_id],
    )
    .await;
    seed_login(
        &pool,
        "m1_limited",
        "M1SP0002",
        "staff",
        LIMITED_LOGIN,
        LIMITED_PASSWORD,
        limited_group,
    )
    .await;

    // 受限但没有授权仓库：必须 fail-closed（403），不能退化成「看全部仓库」。
    let empty_group = seed_group(
        &pool,
        "M1-empty-warehouse",
        &["price.view", "cost.view"],
        "all",
        true,
        false,
        &[],
    )
    .await;
    seed_login(
        &pool,
        "m1_nowhere",
        "M1SP0003",
        "staff",
        NOWHERE_LOGIN,
        NOWHERE_PASSWORD,
        empty_group,
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        b2b_core::ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());
    let admin = staff_login(&router, ADMIN_LOGIN, ADMIN_PASSWORD).await;

    // ---------- 目录种子：等级 / 分类 / 两个商品 ----------
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        None,
        Some(
            json!({"name": level_name.clone(), "discount_bps": 900, "sort_no": 1, "active": true}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级失败：{body}");
    let level_id = body["level_id"].as_i64().expect("level_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/categories",
        Some(&admin),
        None,
        Some(json!({"name": category_name.clone(), "sort_no": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建分类失败：{body}");
    let category_id = body["category_id"].as_i64().expect("category_id");

    let cover_file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ('m1-cover-1', 'public', 'image/png', 1024, 'm1-sha-cover-1') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("种公开封面文件");

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&admin),
        None,
        Some(json!({
            "code": product_code,
            "name": PRODUCT_NAME,
            "category_id": category_id,
            "status": "on",
            "detail_html": "<p>M1 果汁详情</p>",
            "image_keys": [cover_file_id.to_string()],
            "skus": [{
                "code": sku_code,
                "spec_text": "500ml",
                "base_unit": "瓶",
                "weight_kg": 0.5,
                "units": [
                    {"unit_name": "瓶", "factor_to_base": 1, "base_price_cent": 10000, "min_order_qty": 1},
                    {"unit_name": "箱", "factor_to_base": 12, "base_price_cent": 108000, "min_order_qty": 1}
                ]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建商品失败：{body}");
    let product_id = body["product_id"].as_i64().expect("product_id");

    let (status, _, detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "商品详情失败：{detail}");
    let bottle_unit = detail_unit(&detail, 1)["sku_unit_id"].as_i64().expect("瓶");
    let box_unit = detail_unit(&detail, 12)["sku_unit_id"]
        .as_i64()
        .expect("箱");

    // 只给「瓶」设置指定等级价 85 元；「箱」保持按 9 折自动计算（97.2 元/箱）。
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/sku-units/{bottle_unit}/level-prices/{level_id}"),
        Some(&admin),
        None,
        Some(json!({"amount_cent": 8500})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设置等级价失败：{body}");

    // U20 用的第二个商品：基础价 100 元的单瓶规格。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&admin),
        None,
        Some(json!({
            "code": product2_code,
            "name": "M1苏打水",
            "category_id": category_id,
            "status": "on",
            "skus": [{
                "code": product2_sku_code,
                "spec_text": "330ml",
                "base_unit": "瓶",
                "weight_kg": 0.33,
                "units": [
                    {"unit_name": "瓶", "factor_to_base": 1, "base_price_cent": 10000}
                ]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建第二个商品失败：{body}");
    let product2_id = body["product_id"].as_i64().expect("product_id");
    let (status, _, detail2) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product2_id}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二个商品详情失败：{detail2}");
    let product2_unit = detail_unit(&detail2, 1)["sku_unit_id"]
        .as_i64()
        .expect("瓶");

    // ---------- 分享页（游客）与列表：审核前一律无报价 ----------
    let (status, _, guest_detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "分享页失败：{guest_detail}");
    assert!(
        detail_unit(&guest_detail, 1)["price_cent"].is_null()
            && detail_unit(&guest_detail, 12)["price_cent"].is_null(),
        "游客分享页不得出现任何采购报价（U01）：{guest_detail}"
    );

    let (status, _, guest_list) = call(
        &router,
        Method::GET,
        "/api/v1/products?keyword=M1%E6%9E%9C%E6%B1%81",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "游客列表失败：{guest_list}");
    let guest_item = guest_list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["code"].as_str() == Some(product_code.as_str()))
        .expect("商品在列表里");
    assert!(
        guest_item["price_range_cent"].is_null(),
        "游客列表不得返回价格区间（U01）：{guest_item}"
    );

    // ---------- U01：注册 → 驳回 → 重提 → 通过 ----------
    let (customer_a_token, identity_a) = mini_login(&router, PHONE_A).await;

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "尚未申请应无档案：{body}");

    let application = json!({
        "company_name": "M1甲商贸",
        "store_short_name": "甲店",
        "group_name": "M1甲集团",
        "contact_name": "甲老板",
        "phone": PHONE_A
    });
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&customer_a_token),
        None,
        Some(application.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交申请失败：{body}");
    assert_eq!(body["status"].as_str(), Some("pending"));
    let customer_a = body["customer_id"].as_i64().expect("customer_id");

    // 待审核：列表 / 详情 / 报价 / 购物车四处均无报价。
    let (status, _, pending_detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        detail_unit(&pending_detail, 1)["price_cent"].is_null(),
        "待审核客户详情不得有报价（U01）：{pending_detail}"
    );

    let (status, pending_quote) = quote(
        &router,
        Some(&customer_a_token),
        json!([{"sku_unit_id": bottle_unit, "qty": 1}]),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "待审核报价应被拒：{pending_quote}"
    );
    assert_eq!(
        pending_quote["code"].as_str(),
        Some("CUSTOMER_DISABLED"),
        "待审核报价错误码：{pending_quote}"
    );

    let (status, _, pending_cart) = call(
        &router,
        Method::GET,
        "/api/v1/cart",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "待审核购物车失败：{pending_cart}");
    assert_eq!(pending_cart["price_visible"].as_bool(), Some(false));

    // 驳回 → 客户看到原因，仍无报价。
    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&admin),
        None,
        Some(json!({"decision": "reject", "reject_reason": "营业执照缺失"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "驳回失败：{body}");
    assert_eq!(body["status"].as_str(), Some("rejected"));

    let (status, _, me) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["status"].as_str(), Some("rejected"));
    assert_eq!(me["reject_reason"].as_str(), Some("营业执照缺失"));

    // 重提：仍是同一份档案，状态回到 pending。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&customer_a_token),
        None,
        Some(application),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重提失败：{body}");
    assert_eq!(body["status"].as_str(), Some("pending"));
    assert_eq!(
        body["customer_id"].as_i64(),
        Some(customer_a),
        "重提不得新建档案"
    );

    // 通过：指定等级、仅开放货到付款、分配业务员 A（同时生成一条归属记录）。
    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&admin),
        None,
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"],
            "salesperson_id": sales_a
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{body}");
    assert_eq!(body["status"].as_str(), Some("approved"));
    assert_eq!(body["ownership_changed"].as_bool(), Some(true));

    // 通过后正确取价：瓶 85 元（指定等级价）、箱 97.2 元（9 折自动）。
    let (status, _, approved_detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_price(detail_unit(&approved_detail, 1), 8500, "level_fixed");
    assert_price(detail_unit(&approved_detail, 12), 97200, "level_discount");

    let (status, _, me) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["status"].as_str(), Some("approved"));
    assert_eq!(me["level_id"].as_i64(), Some(level_id));
    assert_eq!(me["discount_bps"].as_i64(), Some(900));

    // ---------- U19：支付方式取「店铺启用 ∩ 客户获准」 ----------
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me/payment-methods",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["payment_methods"], json!(["cod"]));

    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/customers/{customer_a}/payment-methods"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["payment_methods"], json!(["cod"]));

    // 批量开放两种方式：客户获准集合变为两种。
    let (status, _, body) = call(
        &router,
        Method::PUT,
        "/api/v1/admin/customers/payment-methods",
        Some(&admin),
        None,
        Some(json!({"customer_ids": [customer_a], "payment_methods": ["cod", "online"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批量支付方式失败：{body}");
    assert_eq!(body["affected"].as_i64(), Some(1));
    assert_eq!(body["payment_methods"], json!(["cod", "online"]));

    // 店铺在线支付未启用：客户自购与后台看到仍是交集（仅 cod）。
    let (status, _, self_methods) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me/payment-methods",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(self_methods["payment_methods"], json!(["cod"]));

    let (status, _, staff_methods) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/customers/{customer_a}/payment-methods"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(staff_methods["payment_methods"], json!(["cod"]));

    // 店铺启用在线支付后，两边同时变为两种（仍按交集展示）；随后立即恢复原设置。
    sqlx::query("UPDATE shop_settings SET online_pay_enabled = true WHERE id = 1")
        .execute(&pool)
        .await
        .expect("启用店铺在线支付");
    let (_, _, self_both) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me/payment-methods",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    let (_, _, staff_both) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/customers/{customer_a}/payment-methods"),
        Some(&admin),
        None,
        None,
    )
    .await;
    sqlx::query("UPDATE shop_settings SET online_pay_enabled = false WHERE id = 1")
        .execute(&pool)
        .await
        .expect("恢复店铺在线支付设置");
    assert_eq!(self_both["payment_methods"], json!(["cod", "online"]));
    assert_eq!(staff_both["payment_methods"], json!(["cod", "online"]));

    // ---------- U02：扫码不改归属；后台交接留记录；原业务员失去代客 ----------
    let sales_a_token = staff_login(&router, SALES_A_LOGIN, SALES_PASSWORD).await;
    let sales_b_token = staff_login(&router, SALES_B_LOGIN, SALES_PASSWORD).await;

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/sales/invites",
        Some(&sales_b_token),
        None,
        Some(json!({"share_target": "product", "share_ref": product_code})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建邀请失败：{body}");
    let invite_token = body["token"].as_str().expect("token").to_owned();

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/invites/{invite_token}/resolve"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "扫码失败：{body}");
    assert_eq!(body["salesperson_id"].as_i64(), Some(sales_b));
    assert_eq!(
        body["ownership_changed"].as_bool(),
        Some(false),
        "扫码不得改归属"
    );
    assert_eq!(body["current_owner_id"].as_i64(), Some(sales_a));

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/transfer"),
        Some(&admin),
        None,
        Some(json!({"to_salesperson_id": sales_b, "reason": "片区调整"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "交接失败：{body}");
    assert_eq!(body["salesperson_id"].as_i64(), Some(sales_b));

    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/customers/{customer_a}/ownership-changes"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属记录查询失败：{body}");
    let changes = body["items"].as_array().expect("items");
    assert!(
        changes.iter().any(|change| {
            change["from_salesperson_id"].as_i64() == Some(sales_a)
                && change["to_salesperson_id"].as_i64() == Some(sales_b)
        }),
        "交接必须有记录（U02）：{body}"
    );

    // 原业务员代客被拒；新业务员可以。
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/products?keyword=M1%E6%9E%9C%E6%B1%81",
        Some(&sales_a_token),
        Some(customer_a),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "原业务员不应还能代客：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/products?keyword=M1%E6%9E%9C%E6%B1%81",
        Some(&sales_b_token),
        Some(customer_a),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新业务员代客失败：{body}");

    // 本人客户范围下，列表只含自己名下客户。
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/customers",
        Some(&sales_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["page"]["total"].as_i64(),
        Some(0),
        "原业务员不应再看到该客户：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/customers",
        Some(&sales_b_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["page"]["total"].as_i64(),
        Some(1),
        "新业务员应看到该客户：{body}"
    );

    // ---------- U04：只设置箱价，瓶价独立回退 ----------
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/customers/{customer_a}/prices"),
        Some(&admin),
        None,
        Some(json!({"sku_unit_id": box_unit, "amount_cent": 100000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设置箱专属价失败：{body}");

    let (status, _, after_box) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_price(detail_unit(&after_box, 12), 100000, "customer");
    assert_price(detail_unit(&after_box, 1), 8500, "level_fixed");

    // ---------- 五处一致：列表 / 搜索 / 详情 / 分享 / 购物车 ----------
    let (status, _, list_body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products?category_id={category_id}"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "列表失败：{list_body}");
    let list_item = list_body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["code"].as_str() == Some(product_code.as_str()))
        .expect("列表里有该商品");
    assert_eq!(
        list_item["price_range_cent"],
        json!({"min": 8500, "max": 100000}),
        "列表价格区间：{list_item}"
    );

    let (status, _, search_body) = call(
        &router,
        Method::GET,
        "/api/v1/products?keyword=M1%E6%9E%9C%E6%B1%81",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "搜索失败：{search_body}");
    let search_item = search_body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["code"].as_str() == Some(product_code.as_str()))
        .expect("搜索结果里有该商品");
    assert_eq!(
        search_item["price_range_cent"], list_item["price_range_cent"],
        "搜索与列表必须同价（五处一致）"
    );

    let (status, quote_body) = quote(
        &router,
        Some(&customer_a_token),
        json!([
            {"sku_unit_id": bottle_unit, "qty": 2},
            {"sku_unit_id": box_unit, "qty": 1}
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "报价失败：{quote_body}");
    assert_eq!(quote_amount(&quote_body, bottle_unit).0, 8500);
    assert_eq!(quote_amount(&quote_body, box_unit).0, 100000);

    // 分享页（无会话）始终无价：不能因为同商品已有客户专属价就泄露。
    let (status, _, share_body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        detail_unit(&share_body, 1)["price_cent"].is_null()
            && detail_unit(&share_body, 12)["price_cent"].is_null(),
        "分享页不得出现价格：{share_body}"
    );

    // 购物车：先造购物车行，再与详情/报价比对。
    let user_a: i64 = sqlx::query_scalar("SELECT user_id FROM identities WHERE id = $1")
        .bind(identity_a)
        .fetch_one(&pool)
        .await
        .expect("取客户账号");
    let cart_id: i64 = sqlx::query_scalar(
        "INSERT INTO carts (owner_user_id, acting_customer_id) VALUES ($1, NULL) RETURNING id",
    )
    .bind(user_a)
    .fetch_one(&pool)
    .await
    .expect("种购物车");
    sqlx::query(
        "INSERT INTO cart_items (cart_id, sku_unit_id, qty) VALUES ($1, $2, 2), ($1, $3, 1)",
    )
    .bind(cart_id)
    .bind(bottle_unit)
    .bind(box_unit)
    .execute(&pool)
    .await
    .expect("种购物车行");

    let (status, _, cart_body) = call(
        &router,
        Method::GET,
        "/api/v1/cart",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "购物车失败：{cart_body}");
    assert_eq!(cart_body["price_visible"].as_bool(), Some(true));
    let cart_items = cart_body["items"].as_array().expect("items");
    let cart_bottle = cart_items
        .iter()
        .find(|item| item["sku_unit_id"].as_i64() == Some(bottle_unit))
        .expect("购物车瓶行");
    let cart_box = cart_items
        .iter()
        .find(|item| item["sku_unit_id"].as_i64() == Some(box_unit))
        .expect("购物车箱行");
    assert_eq!(cart_bottle["unit_price_cent"].as_i64(), Some(8500));
    assert_eq!(cart_box["unit_price_cent"].as_i64(), Some(100000));
    assert_eq!(
        cart_body["goods_amount_cent"].as_i64(),
        Some(2 * 8500 + 100000),
        "购物车合计：{cart_body}"
    );

    // ---------- U20：82 → 85 → 90 三级回退 ----------
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/sku-units/{product2_unit}/level-prices/{level_id}"),
        Some(&admin),
        None,
        Some(json!({"amount_cent": 8500})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设置指定等级价失败：{body}");
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/customers/{customer_a}/prices"),
        Some(&admin),
        None,
        Some(json!({"sku_unit_id": product2_unit, "amount_cent": 8200})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设置专属价失败：{body}");

    let (status, body) = quote(
        &router,
        Some(&customer_a_token),
        json!([{"sku_unit_id": product2_unit, "qty": 1}]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "报价失败：{body}");
    assert_eq!(
        quote_amount(&body, product2_unit),
        (8200, "customer".to_owned())
    );

    let (status, _, body) = call(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/customers/{customer_a}/prices/{product2_unit}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "清空专属价失败：{body}");
    assert_eq!(body["removed"].as_bool(), Some(true));

    let (status, body) = quote(
        &router,
        Some(&customer_a_token),
        json!([{"sku_unit_id": product2_unit, "qty": 1}]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        quote_amount(&body, product2_unit),
        (8500, "level_fixed".to_owned()),
        "清空专属价应回退到指定等级价（U20）"
    );

    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/sku-units/{product2_unit}/level-prices/{level_id}"),
        Some(&admin),
        None,
        Some(json!({"amount_cent": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "清空等级价失败：{body}");

    let (status, body) = quote(
        &router,
        Some(&customer_a_token),
        json!([{"sku_unit_id": product2_unit, "qty": 1}]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        quote_amount(&body, product2_unit),
        (9000, "level_discount".to_owned()),
        "清空等级价应回退到 9 折自动价（U20）"
    );

    // ---------- U32：批量改价（跳过专属价 / 原值→新值→来源 / 不叠加） ----------
    let bulk = json!({"mode": "discount", "value": 900, "include_existing": false});
    let (status, _, preview) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/prices/bulk-preview"),
        Some(&admin),
        None,
        Some(bulk.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批量预览失败：{preview}");
    let rows = preview["rows"].as_array().expect("rows");
    let bottle_row = rows
        .iter()
        .find(|row| row["sku_unit_id"].as_i64() == Some(bottle_unit))
        .expect("瓶行");
    assert_eq!(bottle_row["original_amount_cent"].as_i64(), Some(8500));
    assert_eq!(bottle_row["original_source"].as_str(), Some("level_fixed"));
    assert_eq!(bottle_row["new_amount_cent"].as_i64(), Some(7650));
    assert_eq!(bottle_row["new_source"].as_str(), Some("customer"));
    assert_eq!(bottle_row["skipped"].as_bool(), Some(false));

    let box_row = rows
        .iter()
        .find(|row| row["sku_unit_id"].as_i64() == Some(box_unit))
        .expect("箱行");
    assert_eq!(
        box_row["skipped"].as_bool(),
        Some(true),
        "已有专属价默认跳过：{box_row}"
    );
    assert!(box_row["new_amount_cent"].is_null());
    assert!(
        box_row["skip_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("已有专属价")),
        "跳过原因：{box_row}"
    );

    let (status, _, applied) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/prices/bulk-apply"),
        Some(&admin),
        None,
        Some(bulk.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批量应用失败：{applied}");
    assert!(
        applied["written_count"].as_i64().unwrap_or(0) >= 2,
        "至少写入瓶与第二个商品：{applied}"
    );

    let (status, _, after_bulk) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_price(detail_unit(&after_bulk, 1), 7650, "customer");
    assert_price(detail_unit(&after_bulk, 12), 100000, "customer");

    // 再预览：瓶已有专属价，默认跳过；箱也仍跳过。
    let (status, _, preview2) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/prices/bulk-preview"),
        Some(&admin),
        None,
        Some(bulk),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let bottle_again = preview2["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["sku_unit_id"].as_i64() == Some(bottle_unit))
        .expect("瓶行");
    assert_eq!(bottle_again["skipped"].as_bool(), Some(true));

    // 显式覆盖：基数仍是等级价，重复执行结果相同（不叠加）。
    let overwrite = json!({"mode": "discount", "value": 900, "include_existing": true});
    let (status, _, first) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/prices/bulk-apply"),
        Some(&admin),
        None,
        Some(overwrite.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "覆盖式批量失败：{first}");
    let (status, _, second) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/prices/bulk-apply"),
        Some(&admin),
        None,
        Some(overwrite),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复覆盖失败：{second}");
    // 只比对「新值」：原值会随上一次写入变化，但基数固定为等级价，新值不得叠加。
    let new_values = |preview: &Value| -> Vec<(i64, i64)> {
        preview["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                (
                    row["sku_unit_id"].as_i64().expect("sku_unit_id"),
                    row["new_amount_cent"].as_i64().expect("new_amount_cent"),
                )
            })
            .collect()
    };
    assert_eq!(
        new_values(&first),
        new_values(&second),
        "重复批量不得叠加（U32）"
    );
    let overwritten = new_values(&second);
    assert!(
        overwritten.contains(&(bottle_unit, 7650)),
        "瓶仍为首次批量结果：{second}"
    );
    assert!(
        overwritten.contains(&(box_unit, 87480)),
        "箱按等级价 97.2 元再 9 折 = 87.48 元：{second}"
    );

    let (status, _, overview) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/customers/{customer_a}/prices"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "一客一价概览失败：{overview}");
    let customer_prices = overview["customer_prices"]
        .as_array()
        .expect("customer_prices");
    assert!(customer_prices.len() >= 3, "专属价应已写入多行：{overview}");

    // ---------- U18：打卡只收现场拍照；文字跟进独立 ----------
    // 真实上传口径：private、created_by=上传业务员、owner_type/owner_id 为空。
    let private_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'image/jpeg', 1024, $2,
                 (SELECT user_id FROM identities WHERE id = $3))
         RETURNING id",
    )
    .bind(format!("m1-visit-private-{run}"))
    .bind(format!("m1hash1{run}"))
    .bind(sales_b)
    .fetch_one(&pool)
    .await
    .expect("种私密照片");
    let public_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'public', 'image/jpeg', 1024, $2,
                 (SELECT user_id FROM identities WHERE id = $3))
         RETURNING id",
    )
    .bind(format!("m1-visit-public-{run}"))
    .bind(format!("m1hash2{run}"))
    .bind(sales_b)
    .fetch_one(&pool)
    .await
    .expect("种公开照片");

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/sales/visits",
        Some(&sales_b_token),
        None,
        Some(json!({
            "customer_id": customer_a,
            "latitude": 31.2304,
            "longitude": 121.4737,
            "photo_file_id": private_file,
            "source": "album"
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "相册不得打卡：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/sales/visits",
        Some(&sales_b_token),
        None,
        Some(json!({
            "customer_id": customer_a,
            "latitude": 31.2304,
            "longitude": 121.4737,
            "photo_file_id": public_file
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非私密照片不得打卡：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/sales/visits",
        Some(&sales_b_token),
        None,
        Some(json!({
            "customer_id": customer_a,
            "latitude": 31.2304,
            "longitude": 121.4737,
            "photo_file_id": private_file,
            "source": "camera",
            "address_text": "门店门口"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "现场拍照打卡失败：{body}");
    let visit_id = body["visit_id"].as_i64().expect("visit_id");
    assert_eq!(body["photo_file_id"].as_i64(), Some(private_file));

    // 原业务员对已交接客户打卡被拒（归属校验）。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/sales/visits",
        Some(&sales_a_token),
        None,
        Some(json!({
            "customer_id": customer_a,
            "latitude": 31.2304,
            "longitude": 121.4737,
            "photo_file_id": private_file
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "非归属业务员不得打卡：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/sales/visits?customer_id={customer_a}"),
        Some(&sales_b_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "打卡列表失败：{body}");
    assert!(
        body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["visit_id"].as_i64() == Some(visit_id)),
        "打卡记录应可查：{body}"
    );

    // 跟进只要求客户与文字，不依赖相机/定位。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/sales/follow-ups",
        Some(&sales_b_token),
        None,
        Some(json!({"customer_id": customer_a, "content": "客户反馈下周补货"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跟进失败：{body}");
    let follow_up_id = body["follow_up_id"].as_i64().expect("follow_up_id");

    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/sales/follow-ups?customer_id={customer_a}"),
        Some(&sales_b_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["follow_up_id"].as_i64() == Some(follow_up_id)),
        "跟进记录应可查：{body}"
    );

    // ---------- 客户地址（归属本人，默认地址唯一） ----------
    let (status, _, first_address) = call(
        &router,
        Method::POST,
        "/api/v1/customers/me/addresses",
        Some(&customer_a_token),
        None,
        Some(json!({
            "receiver": "甲老板",
            "phone": PHONE_A,
            "province": "上海市",
            "city": "上海市",
            "district": "浦东新区",
            "detail": "张江路 1 号",
            "is_default": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新增地址失败：{first_address}");
    let address_one = first_address["address_id"].as_i64().expect("address_id");
    assert_eq!(first_address["is_default"].as_bool(), Some(true));

    let (status, _, second_address) = call(
        &router,
        Method::POST,
        "/api/v1/customers/me/addresses",
        Some(&customer_a_token),
        None,
        Some(json!({
            "receiver": "甲店长",
            "phone": PHONE_A,
            "province": "上海市",
            "city": "上海市",
            "district": "徐汇区",
            "detail": "漕溪路 2 号"
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "新增第二个地址失败：{second_address}"
    );
    let address_two = second_address["address_id"].as_i64().expect("address_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/customers/me/addresses/{address_two}/default"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "设默认地址失败：{body}");
    assert_eq!(body["is_default"].as_bool(), Some(true));

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me/addresses",
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let addresses = body.as_array().expect("地址数组");
    assert_eq!(addresses.len(), 2);
    assert_eq!(
        addresses
            .iter()
            .filter(|address| address["is_default"].as_bool() == Some(true))
            .count(),
        1,
        "默认地址必须唯一：{body}"
    );
    assert_eq!(
        addresses
            .iter()
            .find(|address| address["address_id"].as_i64() == Some(address_one))
            .expect("第一个地址")["is_default"]
            .as_bool(),
        Some(false)
    );

    let (status, _, body) = call(
        &router,
        Method::DELETE,
        &format!("/api/v1/customers/me/addresses/{address_two}"),
        Some(&customer_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "删除地址失败：{body}");

    // ---------- U24：同公司两家门店各自成账号，统计按账号计 2 ----------
    let (token_b, _) = mini_login(&router, PHONE_B).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token_b),
        None,
        Some(json!({
            "company_name": "M1乙门店",
            "store_short_name": "乙店",
            "group_name": "M1公司",
            "contact_name": "乙店长",
            "phone": PHONE_B
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "乙店申请失败：{body}");
    let customer_b = body["customer_id"].as_i64().expect("customer_id");
    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_b}/review"),
        Some(&admin),
        None,
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "乙店审核失败：{body}");

    let (token_c, _) = mini_login(&router, PHONE_C).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token_c),
        None,
        Some(json!({
            "company_name": "M1丙门店",
            "store_short_name": "丙店",
            "group_name": "M1公司",
            "contact_name": "丙店长",
            "phone": PHONE_C
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "丙店申请失败：{body}");
    let customer_c = body["customer_id"].as_i64().expect("customer_id");
    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_c}/review"),
        Some(&admin),
        None,
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "丙店审核失败：{body}");

    assert_ne!(customer_b, customer_c, "两家门店必须各自成账号");
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/customers/stats?group_name=M1%E5%85%AC%E5%8F%B8",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "分组统计失败：{body}");
    assert_eq!(
        body["customer_count"].as_i64(),
        Some(2),
        "成交客户数按账号计 2（U24）：{body}"
    );

    // ---------- U39：期初导入（2,400 瓶 / 7,800 元 / 3.25 元） ----------
    for cost in ["36.00", "42.00"] {
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/api/v1/admin/imports",
            Some(&admin),
            None,
            Some(json!({
                "kind": "opening_stock",
                "rows": [{
                    "warehouse_code": warehouse_code.clone(),
                    "sku_code": sku_code.clone(),
                    "unit_name": "箱",
                    "qty": 100,
                    "unit_cost_yuan": cost
                }]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "期初导入失败：{body}");
        assert_eq!(
            body["succeeded"].as_bool(),
            Some(true),
            "导入应整批成功：{body}"
        );
        assert_eq!(body["success_rows"].as_i64(), Some(1));
    }

    let (status, _, stock) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/inventory/stock?sku_code={sku_code}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "库存报表失败：{stock}");
    let on_hand = stock["on_hand_total"].as_i64().expect("on_hand_total");
    let cost_total = stock["cost_value_cent_total"]
        .as_i64()
        .expect("cost_value_cent_total");
    assert_eq!(on_hand, 2400, "两批 100 箱 × 12 瓶 = 2,400 瓶：{stock}");
    assert_eq!(
        cost_total, 780_000,
        "3,600 元 + 4,200 元 = 7,800 元：{stock}"
    );
    assert_eq!(cost_total / on_hand, 325, "加权均价 3.25 元/瓶：{stock}");
    assert_eq!(
        stock["sales_order_count"].as_i64(),
        Some(0),
        "不迁移历史订单"
    );

    let movements = stock["movements"].as_array().expect("movements");
    assert_eq!(movements.len(), 2, "两次导入各一条期初流水：{stock}");
    for movement in movements {
        assert_eq!(movement["kind"].as_str(), Some("opening"));
        assert_eq!(movement["ref_type"].as_str(), Some("opening_import_row"));
        assert_eq!(movement["qty_delta"].as_i64(), Some(1200));
    }
    let amounts: Vec<i64> = movements
        .iter()
        .map(|movement| movement["amount_cent"].as_i64().unwrap_or_default())
        .collect();
    assert!(
        amounts.contains(&360_000) && amounts.contains(&420_000),
        "流水金额：{stock}"
    );

    // 失败批次：整批回滚、失败行可下载、库存不变。
    let (status, _, failed) = call(
        &router,
        Method::POST,
        "/api/v1/admin/imports",
        Some(&admin),
        None,
        Some(json!({
            "kind": "opening_stock",
            "rows": [
                {"warehouse_code": warehouse_code.clone(), "sku_code": sku_code.clone(), "unit_name": "箱", "qty": 10, "unit_cost_yuan": "30.00"},
                {"warehouse_code": warehouse_code.clone(), "sku_code": format!("M1NOPE{run}"), "unit_name": "箱", "qty": 1, "unit_cost_yuan": "10.00"}
            ]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "导入请求本身应成功返回结果：{failed}"
    );
    assert_eq!(
        failed["succeeded"].as_bool(),
        Some(false),
        "有失败行不得算成功：{failed}"
    );
    assert_eq!(
        failed["success_rows"].as_i64(),
        Some(0),
        "整批回滚后成功行数为 0"
    );
    let failed_rows = failed["failed"].as_array().expect("failed");
    assert_eq!(failed_rows.len(), 1);
    assert_eq!(failed_rows[0]["row_no"].as_i64(), Some(2));
    let batch_no = failed["batch_no"].as_str().expect("batch_no").to_owned();

    let (status, _, stock_after) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/inventory/stock?sku_code={sku_code}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        stock_after["on_hand_total"].as_i64(),
        Some(2400),
        "失败批次的成功行也不得落库（整批事务）：{stock_after}"
    );

    let (status, _, detail_batch) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/imports/{batch_no}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "导入批次详情失败：{detail_batch}");
    assert_eq!(detail_batch["status"].as_str(), Some("failed"));
    assert_eq!(detail_batch["failed_rows"].as_i64(), Some(1));

    let (status, headers, csv) = call_text(
        &router,
        Method::GET,
        &format!("/api/v1/admin/imports/{batch_no}/failed-rows.csv"),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "失败行下载失败：{csv}");
    assert_eq!(
        headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/csv; charset=utf-8")
    );
    assert!(csv.starts_with("row_no,reason,payload"), "CSV 表头：{csv}");
    assert!(csv.lines().count() == 2, "只导出失败行：{csv}");
    assert!(
        csv.lines().any(|line| line.starts_with("2,")),
        "失败行号：{csv}"
    );
    assert!(csv.contains("规格编码/销售单位不存在"), "失败原因：{csv}");

    // ---------- 安全复核：受限范围组（现有用例全程管理员，这里单独覆盖） ----------
    // 第二个仓库再放一批：同一规格两个仓库，受限组只应看到授权仓库。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/imports",
        Some(&admin),
        None,
        Some(json!({
            "kind": "opening_stock",
            "rows": [{
                "warehouse_code": warehouse2_code.clone(),
                "sku_code": sku_code.clone(),
                "unit_name": "箱",
                "qty": 10,
                "unit_cost_yuan": "30.00"
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二仓期初导入失败：{body}");
    assert_eq!(body["succeeded"].as_bool(), Some(true), "{body}");

    let limited = staff_login(&router, LIMITED_LOGIN, LIMITED_PASSWORD).await;
    let (status, _, scoped) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/inventory/stock?sku_code={sku_code}"),
        Some(&limited),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受限组库存报表失败：{scoped}");
    let balances = scoped["balances"].as_array().expect("balances");
    assert_eq!(balances.len(), 1, "受限组只能看到授权仓库：{scoped}");
    assert_eq!(balances[0]["warehouse_id"].as_i64(), Some(warehouse_id));
    assert_eq!(
        scoped["on_hand_total"].as_i64(),
        Some(2400),
        "受限组不得累计范围外仓库的库存：{scoped}"
    );
    assert_eq!(
        scoped["cost_value_cent_total"].as_i64(),
        Some(780_000),
        "受限组成本金额同样只算授权仓库：{scoped}"
    );
    let scoped_movements = scoped["movements"].as_array().expect("movements");
    assert_eq!(scoped_movements.len(), 2, "范围外的流水不得返回：{scoped}");
    for movement in scoped_movements {
        assert_eq!(
            movement["warehouse_id"].as_i64(),
            Some(warehouse_id),
            "受限组不得看到其他仓库的流水：{scoped}"
        );
    }

    // 管理员对照：两个仓库都可见，证明上面的「1 行」确实是过滤出来的。
    let (status, _, all) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/inventory/stock?sku_code={sku_code}"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(all["balances"].as_array().expect("balances").len(), 2);
    assert_eq!(
        all["on_hand_total"].as_i64(),
        Some(2520),
        "管理员看到 2,400 + 120 瓶：{all}"
    );
    assert_eq!(
        all["cost_value_cent_total"].as_i64(),
        Some(810_000),
        "管理员看到 7,800 元 + 300 元：{all}"
    );

    // 空仓库集合 fail-closed：受限但没有授权仓库 → 403，不返回任何库存。
    let nowhere = staff_login(&router, NOWHERE_LOGIN, NOWHERE_PASSWORD).await;
    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/inventory/stock?sku_code={sku_code}"),
        Some(&nowhere),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "受限组没有授权仓库时必须拒绝：{body}"
    );
    assert_eq!(body["code"], "FORBIDDEN");

    // 客户统计：`own` 范围只统计自己名下客户（甲集团客户已交接给业务员 B）。
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/customers/stats?group_name=M1%E7%94%B2%E9%9B%86%E5%9B%A2",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "管理员分组统计失败：{body}");
    assert_eq!(body["customer_count"].as_i64(), Some(1), "{body}");

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/customers/stats?group_name=M1%E7%94%B2%E9%9B%86%E5%9B%A2",
        Some(&sales_a_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员分组统计失败：{body}");
    assert_eq!(
        body["customer_count"].as_i64(),
        Some(0),
        "本人范围不得统计别人名下客户：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/customers/stats?group_name=M1%E7%94%B2%E9%9B%86%E5%9B%A2",
        Some(&sales_b_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员 B 分组统计失败：{body}");
    assert_eq!(
        body["customer_count"].as_i64(),
        Some(1),
        "交接后归业务员 B，本人范围应计 1：{body}"
    );

    cleanup(&pool).await;
}
