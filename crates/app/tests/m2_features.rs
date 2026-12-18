//! M2「交易主链」端到端验收入口（需要真实数据库）。
//!
//! 开启方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m2_features -- --nocapture
//! ```
//! 未设置时整条测试跳过（CI 的 sqlx job 会显式注入）。
//!
//! M2-00 只建立入口与 0004 基线证据，业务用例（U05/U06/U09/U23/U27/U33/U41–U70）
//! 随切片 M2-02 起逐条补进本文件；此处先守住「迁移到位的结构事实」，
//! 避免后续切片在错误的结构假设上开工。
//!
//! 本切片（M2-02 + M2-03）落地的用例：
//! - U41 加购合并 / 改量换单位 / 删除（含删除幂等、同规格不同单位不合并）；
//! - U58 业务员代客越权（非归属业务员加购与报价一律 403）；
//! - U42 报价快照、版本摘要稳定、只算不占（预留与券不变）；
//! - U51 改价后版本摘要变化（提交时据此判 `QUOTE_CHANGED`）；
//! - U52 过期报价查询 409 `QUOTE_EXPIRED`（顶层 `current_status`）。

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

const ADMIN_LOGIN: &str = "m2_admin";
const ADMIN_PASSWORD: &str = "M2-admin-pass";
const SALES_A_LOGIN: &str = "m2_sales_a";
const SALES_B_LOGIN: &str = "m2_sales_b";
const SALES_PASSWORD: &str = "M2-sales-pass";
const PHONE_A: &str = "13900020001";
const PHONE_B: &str = "13900020002";

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

async fn connect() -> Option<PgPool> {
    let url = database_url()?;
    Some(PgPool::connect(&url).await.expect("连接测试库"))
}

/// 0004 基线：报价版本列、在途支付唯一索引、多券表与通知表。
#[tokio::test]
async fn m2_0004_baseline_schema_is_in_place() {
    let Some(pool) = connect().await else {
        return;
    };

    let version_hash_type: Option<String> = sqlx::query_scalar(
        "SELECT data_type FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = 'quotes' AND column_name = 'version_hash'",
    )
    .fetch_optional(&pool)
    .await
    .expect("查询 quotes.version_hash");
    assert_eq!(version_hash_type.as_deref(), Some("text"));

    let inflight_index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
          WHERE schemaname = 'public' AND indexname = 'ux_payments_inflight'",
    )
    .fetch_optional(&pool)
    .await
    .expect("查询 ux_payments_inflight");
    let inflight_index = inflight_index.expect("0004 必须建立 ux_payments_inflight");
    assert!(inflight_index.contains("UNIQUE INDEX"));
    assert!(inflight_index.contains("WHERE (status"));

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables
          WHERE table_schema = 'public' AND table_name = ANY($1)",
    )
    .bind(
        ["order_coupons", "notifications", "notification_untouched"]
            .map(str::to_owned)
            .to_vec(),
    )
    .fetch_all(&pool)
    .await
    .expect("查询 0004 新增表");
    for expected in ["order_coupons", "notifications", "notification_untouched"] {
        assert!(
            tables.iter().any(|name| name == expected),
            "缺少 0004 表 {expected}：{tables:?}"
        );
    }

    // 单券唯一索引必须已被替换，否则多券在库层就写不进去。
    let legacy_unique: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_indexes
          WHERE schemaname = 'public'
            AND indexname IN ('ux_coupon_instance_occupied_order', 'ux_coupon_instance_used_order')",
    )
    .fetch_one(&pool)
    .await
    .expect("查询旧单券索引");
    assert_eq!(legacy_unique, 0, "0001 的单券唯一索引必须已替换");

    pool.close().await;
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

async fn mini_login(router: &Router, phone: &str) -> String {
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
    body["token"].as_str().expect("token").to_owned()
}

/// 种一个权限组，返回组 id。
async fn seed_group(pool: &PgPool, name: &str, permissions: &[&str], customer_scope: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', $2, $3, false)
         ON CONFLICT (name) DO UPDATE SET
           customer_scope = EXCLUDED.customer_scope,
           permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(name)
    .bind(customer_scope)
    .bind(
        permissions
            .iter()
            .map(|p| (*p).to_owned())
            .collect::<Vec<_>>(),
    )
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
        "DELETE FROM quote_items WHERE quote_id IN (SELECT id FROM quotes WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390002%'))",
        "DELETE FROM quotes WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390002%')",
        "DELETE FROM cart_items WHERE cart_id IN (SELECT id FROM carts WHERE owner_user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390002%' OR openid LIKE 'm2_%'))",
        "DELETE FROM carts WHERE owner_user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390002%' OR openid LIKE 'm2_%')",
        "DELETE FROM customer_ownership_changes WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390002%')",
        "DELETE FROM customer_prices WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390002%')",
        "DELETE FROM customer_addresses WHERE customer_id IN \
           (SELECT id FROM customers WHERE phone LIKE '1390002%')",
        "DELETE FROM customers WHERE phone LIKE '1390002%'",
        "DELETE FROM sessions WHERE user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390002%' OR openid LIKE 'm2_%')",
        "DELETE FROM principal_auth_version WHERE identity_id IN \
           (SELECT id FROM identities WHERE code LIKE 'M2%' OR user_id IN \
              (SELECT id FROM users WHERE phone LIKE '1390002%' OR openid LIKE 'm2_%'))",
        "DELETE FROM staff_credentials WHERE login_name LIKE 'm2_%'",
        "DELETE FROM identities WHERE code LIKE 'M2%' OR user_id IN \
           (SELECT id FROM users WHERE phone LIKE '1390002%' OR openid LIKE 'm2_%')",
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN \
           (SELECT id FROM sku_units WHERE sku_id IN \
              (SELECT id FROM skus WHERE code LIKE 'M2SKU%'))",
        "DELETE FROM sku_units WHERE sku_id IN \
           (SELECT id FROM skus WHERE code LIKE 'M2SKU%')",
        "DELETE FROM skus WHERE code LIKE 'M2SKU%'",
        "DELETE FROM products WHERE code LIKE 'M2PT%'",
        "DELETE FROM categories WHERE name LIKE 'M2%'",
        "DELETE FROM customer_levels WHERE name LIKE 'M2%'",
        "DELETE FROM warehouses WHERE code LIKE 'M2WH%'",
        "DELETE FROM users WHERE openid LIKE 'm2_%' OR phone LIKE '1390002%'",
        "DELETE FROM rate_limit_counters WHERE subject LIKE 'login:m2_%'",
    ];
    for statement in statements {
        let _ = sqlx::query(statement).execute(pool).await;
    }
}

fn detail_unit(detail: &Value, factor: i64) -> &Value {
    detail["skus"]
        .as_array()
        .expect("skus")
        .iter()
        .flat_map(|sku| sku["units"].as_array().expect("units"))
        .find(|unit| unit["factor_to_base"].as_i64() == Some(factor))
        .expect("销售单位存在")
}

/// M2-02 购物车写入 + M2-03 报价单据化（U41/U42/U51/U52/U58）。
#[tokio::test]
async fn m2_cart_and_quote() {
    let Some(url) = database_url() else {
        return;
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool).await;

    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 1_000_000)
        .unwrap_or(0);
    let product_code = format!("M2PT{run}");
    let sku_code = format!("M2SKU{run}");
    let category_name = format!("M2饮料{run}");
    let level_name = format!("M2基础{run}");
    let warehouse_code = format!("M2WH{run}");

    // ---------- 种子：管理员 / 两名业务员 / 仓库 ----------
    let admin_group = seed_group(
        &pool,
        "M2-admin-group",
        &[
            "customer.view",
            "customer.approve",
            "customer.edit",
            "price.view",
            "price.edit",
            "catalog.edit",
            "order.view",
            "sales.edit",
        ],
        "all",
    )
    .await;
    seed_login(
        &pool,
        "m2_admin",
        "M2SP0001",
        "staff",
        ADMIN_LOGIN,
        ADMIN_PASSWORD,
        admin_group,
    )
    .await;

    let sales_group = seed_group(
        &pool,
        "M2-sales-group",
        &["sales.edit", "customer.view", "order.view"],
        "own",
    )
    .await;
    let sales_a = seed_login(
        &pool,
        "m2_sales_a",
        "M2YWY0001",
        "salesperson",
        SALES_A_LOGIN,
        SALES_PASSWORD,
        sales_group,
    )
    .await;
    seed_login(
        &pool,
        "m2_sales_b",
        "M2YWY0002",
        "salesperson",
        SALES_B_LOGIN,
        SALES_PASSWORD,
        sales_group,
    )
    .await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M2 交易仓', false)
         RETURNING id",
    )
    .bind(&warehouse_code)
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        b2b_core::ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());
    let admin = staff_login(&router, ADMIN_LOGIN, ADMIN_PASSWORD).await;

    // ---------- 目录种子：等级 + 分类 + 商品（箱 5200 分、瓶 500 分） ----------
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        None,
        Some(json!({"name": level_name, "discount_bps": 1000, "sort_no": 1, "active": true})),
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
        Some(json!({"name": category_name, "sort_no": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建分类失败：{body}");
    let category_id = body["category_id"].as_i64().expect("category_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&admin),
        None,
        Some(json!({
            "code": product_code,
            "name": "M2果汁",
            "category_id": category_id,
            "status": "on",
            "skus": [{
                "code": sku_code,
                "spec_text": "500ml",
                "base_unit": "瓶",
                "weight_kg": 0.5,
                "units": [
                    {"unit_name": "瓶", "factor_to_base": 1, "base_price_cent": 500, "min_order_qty": 6},
                    {"unit_name": "箱", "factor_to_base": 12, "base_price_cent": 5200, "min_order_qty": 1}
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

    // ---------- 客户甲：申请 → 通过 → 归属业务员 A + 支付方式 ----------
    let token_a = mini_login(&router, PHONE_A).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token_a),
        None,
        Some(json!({
            "company_name": "M2甲商贸",
            "store_short_name": "甲店",
            "group_name": "M2甲集团",
            "contact_name": "甲老板",
            "phone": PHONE_A
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交申请失败：{body}");
    let customer_a = body["customer_id"].as_i64().expect("customer_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&admin),
        None,
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod", "online"],
            "salesperson_id": sales_a
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{body}");

    // 支付方式随审核落库；报价的 payment_methods 取「店铺启用 ∩ 客户获准」。

    // 客户乙：用于越权读取甲的报价。
    let token_b = mini_login(&router, PHONE_B).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token_b),
        None,
        Some(json!({
            "company_name": "M2乙商贸",
            "contact_name": "乙老板",
            "phone": PHONE_B
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "乙提交申请失败：{body}");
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
    assert_eq!(status, StatusCode::OK, "乙审核失败：{body}");

    // ---------- U41：加购合并 / 改量换单位 / 删除 ----------
    let (status, _, cart) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&token_a),
        None,
        Some(json!({"sku_unit_id": box_unit, "qty": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "加购失败：{cart}");
    assert_eq!(cart["items"].as_array().expect("items").len(), 1);
    assert_eq!(cart["items"][0]["qty"].as_i64(), Some(1));
    assert_eq!(cart["items"][0]["unit_price_cent"].as_i64(), Some(5200));
    assert_eq!(cart["goods_amount_cent"].as_i64(), Some(5200));
    let item_id = cart["items"][0]["item_id"].as_i64().expect("item_id");

    let (status, _, cart) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&token_a),
        None,
        Some(json!({"sku_unit_id": box_unit, "qty": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "二次加购失败：{cart}");
    assert_eq!(
        cart["items"].as_array().expect("items").len(),
        1,
        "同规格同单位必须合并成一行（U41）：{cart}"
    );
    assert_eq!(cart["items"][0]["qty"].as_i64(), Some(2));
    assert_eq!(cart["goods_amount_cent"].as_i64(), Some(10400));

    // 同规格不同单位不合并：加一瓶 → 两行。
    let (status, _, cart) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&token_a),
        None,
        Some(json!({"sku_unit_id": bottle_unit, "qty": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "加瓶失败：{cart}");
    assert_eq!(
        cart["items"].as_array().expect("items").len(),
        2,
        "同规格不同单位必须是两行（M2-02）：{cart}"
    );

    // 改量 + 换单位：2 箱 → 2 瓶，单价按瓶价重算。
    let (status, _, cart) = call(
        &router,
        Method::PATCH,
        &format!("/api/v1/cart/items/{item_id}"),
        Some(&token_a),
        None,
        Some(json!({"qty": 2, "sku_unit_id": bottle_unit})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "换单位失败：{cart}"
    );
    // 瓶行已存在：不静默合并，交回前端决定改哪一行。
    assert_eq!(cart["code"].as_str(), Some("VALIDATION_FAILED"));
    assert_eq!(cart["details"][0]["field"].as_str(), Some("sku_unit_id"));

    // 换到未被占用的单位（箱）只改数量到 3。
    let (status, _, cart) = call(
        &router,
        Method::PATCH,
        &format!("/api/v1/cart/items/{item_id}"),
        Some(&token_a),
        None,
        Some(json!({"qty": 3})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改量失败：{cart}");
    let box_line = cart["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|line| line["item_id"].as_i64() == Some(item_id))
        .expect("箱行存在");
    assert_eq!(box_line["qty"].as_i64(), Some(3));
    assert_eq!(box_line["unit_price_cent"].as_i64(), Some(5200));
    assert_eq!(box_line["line_amount_cent"].as_i64(), Some(15600));

    // 数量 0：422。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&token_a),
        None,
        Some(json!({"sku_unit_id": box_unit, "qty": 0})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "数量 0 应被拒：{body}"
    );

    // 空请求（qty 与 sku_unit_id 都不给）→ 422，字段定位到 qty。
    let (status, _, body) = call(
        &router,
        Method::PATCH,
        &format!("/api/v1/cart/items/{item_id}"),
        Some(&token_a),
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空改单应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"].as_str(), Some("qty"));

    // 不存在（或不属于本车）的行 → 404，不泄露他人行的存在性。
    let (status, _, body) = call(
        &router,
        Method::PATCH,
        "/api/v1/cart/items/999999999",
        Some(&token_a),
        None,
        Some(json!({"qty": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "跨车改单应 404：{body}");

    // 删除 + 重复删除都必须 204（幂等）。
    let (status, _, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/v1/cart/items/{item_id}"),
        Some(&token_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "删除失败");
    let (status, _, _) = call(
        &router,
        Method::DELETE,
        &format!("/api/v1/cart/items/{item_id}"),
        Some(&token_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "重复删除必须幂等 204");

    // 客户乙读不到甲的行（代客隔离）：乙自己的车是空的。
    let (status, _, cart_b) = call(
        &router,
        Method::GET,
        "/api/v1/cart",
        Some(&token_b),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "乙读购物车失败：{cart_b}");
    assert!(
        cart_b["items"].as_array().expect("items").is_empty(),
        "乙不得看到甲的购物车行（U58）：{cart_b}"
    );

    // ---------- U58：非归属业务员代客一律 403 ----------
    let sales_b = staff_login(&router, SALES_B_LOGIN, SALES_PASSWORD).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&sales_b),
        Some(customer_a),
        Some(json!({"sku_unit_id": box_unit, "qty": 1})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "业务员 B 代客加购应 403：{body}"
    );
    assert_eq!(body["code"].as_str(), Some("FORBIDDEN"));

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/cart",
        Some(&sales_b),
        Some(customer_a),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "业务员 B 代客读车应 403：{body}"
    );

    // 归属业务员 A 代客可用，且写入的是甲的车。
    let sales_a_token = staff_login(&router, SALES_A_LOGIN, SALES_PASSWORD).await;
    let (status, _, cart) = call(
        &router,
        Method::GET,
        "/api/v1/cart",
        Some(&sales_a_token),
        Some(customer_a),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员 A 代客读车失败：{cart}");
    assert!(
        cart["items"].as_array().expect("items").is_empty(),
        "甲的车已被清空：{cart}"
    );

    // ---------- U42：报价单据化（只算不占） ----------
    let reserved_before: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("读预留");
    let coupons_before: i64 = sqlx::query_scalar("SELECT count(*) FROM coupon_instances")
        .fetch_one(&pool)
        .await
        .expect("读券实例");

    let quote_body = json!({
        "warehouse_id": warehouse_id,
        "items": [
            {"sku_unit_id": box_unit, "qty": 2},
            {"sku_unit_id": bottle_unit, "qty": 2}
        ],
        "expected_slot": "am"
    });
    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token_a),
        None,
        Some(quote_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "生成报价失败：{quote}");
    let quote_id = quote["quote_id"].as_i64().expect("quote_id");
    let version = quote["quote_version"]
        .as_str()
        .expect("quote_version")
        .to_owned();
    assert_eq!(
        version.len(),
        64,
        "版本摘要必须是 SHA-256 十六进制：{quote}"
    );
    assert_eq!(quote["goods_amount_cent"].as_i64(), Some(11400));
    assert_eq!(quote["discount_cent"].as_i64(), Some(0));
    assert_eq!(quote["payable_cent"].as_i64(), Some(11400));
    assert_eq!(quote["min_order_gap_cent"].as_i64(), Some(0));
    assert!(quote["expires_at"].is_string(), "必须返回有效期：{quote}");
    assert!(
        quote["payment_methods"]
            .as_array()
            .expect("payment_methods")
            .iter()
            .any(|method| method.as_str() == Some("cod")),
        "支付方式取交集（U19）：{quote}"
    );
    let lines = quote["items"].as_array().expect("items");
    assert_eq!(lines.len(), 2);
    let line_amount = |unit: i64| -> i64 {
        lines
            .iter()
            .find(|line| line["sku_unit_id"].as_i64() == Some(unit))
            .expect("报价行存在")["line_amount_cent"]
            .as_i64()
            .expect("行金额")
    };
    assert_eq!(line_amount(box_unit), 10400, "2 箱 = 10400 分：{quote}");
    assert_eq!(line_amount(bottle_unit), 1000, "2 瓶 = 1000 分：{quote}");

    // 有效期与版本在两次查询之间保持一致。
    let (status, _, quote_again) = call(
        &router,
        Method::GET,
        &format!("/api/v1/quotes/{quote_id}"),
        Some(&token_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "查询报价失败：{quote_again}");
    assert_eq!(
        quote_again["quote_version"].as_str(),
        Some(version.as_str()),
        "同一报价两次查询版本必须一致（U42）"
    );
    assert_eq!(
        quote_again["expires_at"].as_str(),
        quote["expires_at"].as_str()
    );

    // 只算不占：预留与券实例都没有变化。
    let reserved_after: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("读预留");
    let coupons_after: i64 = sqlx::query_scalar("SELECT count(*) FROM coupon_instances")
        .fetch_one(&pool)
        .await
        .expect("读券实例");
    assert_eq!(reserved_before, reserved_after, "报价不得锁库存（U42）");
    assert_eq!(coupons_before, coupons_after, "报价不得占券（U42）");

    let stored_version: String =
        sqlx::query_scalar("SELECT version_hash FROM quotes WHERE id = $1")
            .bind(quote_id)
            .fetch_one(&pool)
            .await
            .expect("读版本摘要");
    assert_eq!(stored_version, version, "报价版本必须落库");

    // 越权：乙查甲的报价 → 403 且不带摘要。
    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/quotes/{quote_id}"),
        Some(&token_b),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "越权查报价应 403：{body}");
    assert!(
        body["goods_amount_cent"].is_null(),
        "越权不得返回报价摘要：{body}"
    );

    // 未知仓库 → 422 字段级错误。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token_a),
        None,
        Some(json!({
            "warehouse_id": 0,
            "items": [{"sku_unit_id": box_unit, "qty": 2}]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "未知仓库应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"].as_str(), Some("warehouse_id"));

    // 券能力未上线前，带券请求明确拒绝而不是静默按无券算。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token_a),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "items": [{"sku_unit_id": box_unit, "qty": 2}],
            "coupon_instance_ids": [1]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "带券应 422：{body}"
    );
    assert_eq!(body["code"].as_str(), Some("COUPON_UNAVAILABLE"));

    // ---------- U51：改价后版本摘要变化 ----------
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/customers/{customer_a}/prices"),
        Some(&admin),
        None,
        Some(json!({"sku_unit_id": bottle_unit, "amount_cent": 600, "coupon_allowed": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改专属价失败：{body}");

    let (status, _, quote_new) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token_a),
        None,
        Some(quote_body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改价后重新报价失败：{quote_new}");
    assert_eq!(quote_new["goods_amount_cent"].as_i64(), Some(11600));
    let new_version = quote_new["quote_version"].as_str().expect("version");
    assert_ne!(
        new_version, version,
        "改价后版本摘要必须变化，提交时才能判 QUOTE_CHANGED（U51）"
    );

    // ---------- U52：过期报价查询 409（顶层 current_status） ----------
    let quote_new_id = quote_new["quote_id"].as_i64().expect("quote_id");
    sqlx::query("UPDATE quotes SET expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(quote_new_id)
        .execute(&pool)
        .await
        .expect("把报价改成已过期");

    let (status, _, body) = call(
        &router,
        Method::GET,
        &format!("/api/v1/quotes/{quote_new_id}"),
        Some(&token_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "过期报价应 409：{body}");
    assert_eq!(body["code"].as_str(), Some("QUOTE_EXPIRED"));
    assert_eq!(body["current_status"].as_str(), Some("expired"));
    assert!(
        body["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .iter()
            .any(|action| action.as_str() == Some("requote")),
        "409 必须平铺 allowed_actions：{body}"
    );
    assert!(
        body.get("details").is_none_or(Value::is_null),
        "409 不带 details：{body}"
    );

    pool.close().await;
}
