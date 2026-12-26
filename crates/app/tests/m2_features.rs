//! M2「交易主链」端到端验收入口（需要真实数据库）。
//!
//! 开启方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m2_features -- --include-ignored --nocapture
//! ```
//! 必须设置 `B2B_TEST_DATABASE_URL`；未设置直接 panic（fail-closed，CI 的 sqlx job 会显式注入）。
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
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ADMIN_LOGIN: &str = "m2_admin";
const ADMIN_PASSWORD: &str = "M2-admin-pass";
const SALES_A_LOGIN: &str = "m2_sales_a";
const SALES_B_LOGIN: &str = "m2_sales_b";
const SALES_PASSWORD: &str = "M2-sales-pass";

/// 店铺设置是全局单行：本二进制里的用例会临时打开在线支付，
/// 必须进程内串行执行并在结束时还原，避免并发用例互相看到中间态。
static SETTINGS_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

async fn lock_settings() -> tokio::sync::MutexGuard<'static, ()> {
    SETTINGS_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m2_features 必须设置 B2B_TEST_DATABASE_URL（fail-closed，不得静默跳过）"),
    }
}

async fn connect() -> PgPool {
    let url = database_url();
    PgPool::connect(&url).await.expect("连接测试库")
}

/// 0004 基线：报价版本列、在途支付唯一索引、多券表与通知表。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn m2_0004_baseline_schema_is_in_place() {
    let pool = connect().await;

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
    send(router, builder, body).await
}

/// 带 `Idempotency-Key` 的调用（提交订单等命令必须带）。
async fn call_with_idem(
    router: &Router,
    uri: &str,
    token: &str,
    acting_customer_id: Option<i64>,
    idempotency_key: &str,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", idempotency_key);
    if let Some(customer_id) = acting_customer_id {
        builder = builder.header("X-Acting-Customer-Id", customer_id.to_string());
    }
    send(router, builder, body).await
}

async fn send(
    router: &Router,
    builder: axum::http::request::Builder,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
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
///
/// 同一测试二进制里的用例并行跑，共用一套前缀会互相删数据；因此按
/// （手机号前缀、openid 前缀、编号前缀）三件套隔离。
async fn cleanup(pool: &PgPool, phone: &str, openid: &str, code: &str) {
    let statements = [
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN (SELECT id FROM orders \
             WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM order_coupons WHERE order_id IN (SELECT id FROM orders \
             WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM reservations WHERE order_id IN (SELECT id FROM orders \
             WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM stock_movements WHERE ref_type = 'order' AND ref_id IN \
             (SELECT id FROM orders WHERE customer_id IN \
              (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders \
             WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM orders WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM coupon_instances WHERE customer_id IN \
             (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM coupon_levels WHERE coupon_id IN (SELECT id FROM coupons WHERE name LIKE '{code}%')"
        ),
        format!(
            "DELETE FROM coupon_scopes WHERE coupon_id IN (SELECT id FROM coupons WHERE name LIKE '{code}%')"
        ),
        format!("DELETE FROM coupons WHERE name LIKE '{code}%'"),
        format!("DELETE FROM idempotency_keys WHERE scope = 'order.submit' AND key LIKE '{code}%'"),
        format!(
            "DELETE FROM stock_balances WHERE sku_id IN \
             (SELECT id FROM skus WHERE code LIKE '{code}SKU%')"
        ),
        format!(
            "DELETE FROM quote_items WHERE quote_id IN (SELECT id FROM quotes \
             WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}'))"
        ),
        format!(
            "DELETE FROM quotes WHERE customer_id IN (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM cart_items WHERE cart_id IN (SELECT id FROM carts WHERE owner_user_id IN \
             (SELECT id FROM users WHERE phone LIKE '{phone}' OR openid LIKE '{openid}%'))"
        ),
        format!(
            "DELETE FROM carts WHERE owner_user_id IN \
             (SELECT id FROM users WHERE phone LIKE '{phone}' OR openid LIKE '{openid}%')"
        ),
        format!(
            "DELETE FROM customer_ownership_changes WHERE customer_id IN \
             (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM customer_prices WHERE customer_id IN \
             (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!(
            "DELETE FROM customer_addresses WHERE customer_id IN \
             (SELECT id FROM customers WHERE phone LIKE '{phone}')"
        ),
        format!("DELETE FROM customers WHERE phone LIKE '{phone}'"),
        format!(
            "DELETE FROM sessions WHERE user_id IN \
             (SELECT id FROM users WHERE phone LIKE '{phone}' OR openid LIKE '{openid}%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN \
             (SELECT id FROM identities WHERE code LIKE '{code}%' OR user_id IN \
                (SELECT id FROM users WHERE phone LIKE '{phone}' OR openid LIKE '{openid}%'))"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE '{openid}%'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '{code}%' OR user_id IN \
             (SELECT id FROM users WHERE phone LIKE '{phone}' OR openid LIKE '{openid}%')"
        ),
        format!(
            "DELETE FROM sku_level_prices WHERE sku_unit_id IN \
             (SELECT id FROM sku_units WHERE sku_id IN \
                (SELECT id FROM skus WHERE code LIKE '{code}SKU%'))"
        ),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE '{code}SKU%')"
        ),
        format!("DELETE FROM skus WHERE code LIKE '{code}SKU%'"),
        format!("DELETE FROM products WHERE code LIKE '{code}PT%'"),
        format!("DELETE FROM categories WHERE name LIKE '{code}%'"),
        format!("DELETE FROM customer_levels WHERE name LIKE '{code}%'"),
        format!("DELETE FROM warehouses WHERE code LIKE '{code}WH%'"),
        format!("DELETE FROM users WHERE openid LIKE '{openid}%' OR phone LIKE '{phone}'"),
        format!("DELETE FROM rate_limit_counters WHERE subject LIKE 'login:{openid}%'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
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
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn m2_cart_and_quote() {
    let url = database_url();
    let _settings = lock_settings().await;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");

    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 1_000_000)
        .unwrap_or(0);
    // 追加型表（订单/流水/审计）对运行账号禁止 DELETE，固定手机号会撞上同一 job
    // 上一次执行留下的已审核客户（CI 的 `--tests` 步骤会再跑一遍本文件），
    // 于是「提交申请」只能 upsert 到 approved，后续审核必 409。
    // 与 `m2_submit_order` 同口径：手机号按本次运行生成，cleanup 只扫本次前缀。
    // 前缀取 `1399` + 6 位 run：`m2_submit_order` 的号段是 `139` + 8 位（恒以
    // `13900` 开头），m0/m1 用 1390001/1390004/1390005，均与本前缀不重叠。
    let phone_prefix = format!("1399{run:06}");
    let phone_a = format!("{phone_prefix}1");
    let phone_b = format!("{phone_prefix}2");
    cleanup(&pool, &format!("{phone_prefix}%"), "m2_", "M2").await;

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
    let token_a = mini_login(&router, &phone_a).await;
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
            "phone": phone_a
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
    let token_b = mini_login(&router, &phone_b).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token_b),
        None,
        Some(json!({
            "company_name": "M2乙商贸",
            "contact_name": "乙老板",
            "phone": phone_b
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

    // ---------- U58 代客写路径授权收口（第四轮复核） ----------
    // 非归属业务员 / all+self 业务员 / 零权限 Staff 带代客头：加购、取价、报价、下单全部 403，
    // 且购物车行 / 报价 / 订单 / 幂等键增量为 0；归属业务员（sales.edit + 本人客户）正向通过。
    let allself_group = seed_group(
        &pool,
        &format!("M2-sales-allself-{run}"),
        &["sales.edit", "customer.view", "order.view"],
        "all",
    )
    .await;
    sqlx::query("UPDATE permission_groups SET salesperson_scope = 'self' WHERE id = $1")
        .bind(allself_group)
        .execute(&pool)
        .await
        .expect("all+self 权限组");
    let allself_login = format!("m2_sales_c_{run}");
    seed_login(
        &pool,
        &format!("m2_sales_c_{run}"),
        &format!("M2YWY3{run}"),
        "salesperson",
        &allself_login,
        SALES_PASSWORD,
        allself_group,
    )
    .await;
    let zero_group = seed_group(&pool, &format!("M2-zero-{run}"), &[], "all").await;
    let zero_login = format!("m2_zero_{run}");
    let zero_identity = seed_login(
        &pool,
        &format!("m2_zero_{run}"),
        &format!("M2ZERO{run}"),
        "staff",
        &zero_login,
        SALES_PASSWORD,
        zero_group,
    )
    .await;
    let allself_token = staff_login(&router, &allself_login, SALES_PASSWORD).await;
    let zero_token = staff_login(&router, &zero_login, SALES_PASSWORD).await;

    let sku_for_stock: i64 = sqlx::query_scalar("SELECT sku_id FROM sku_units WHERE id = $1")
        .bind(box_unit)
        .fetch_one(&pool)
        .await
        .expect("读销售单位所属 SKU");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 100, 0, 100.0)
         ON CONFLICT (warehouse_id, sku_id) DO UPDATE
           SET on_hand = GREATEST(stock_balances.on_hand, 100),
               cost_value = GREATEST(stock_balances.cost_value, 100.0)",
    )
    .bind(warehouse_id)
    .bind(sku_for_stock)
    .execute(&pool)
    .await
    .expect("确保代客正向下单库存");

    let count_cart_lines = |pool: &PgPool, customer_id: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM cart_items ci
                   JOIN carts ca ON ca.id = ci.cart_id
                  WHERE ca.acting_customer_id = $1",
            )
            .bind(customer_id)
            .fetch_one(&pool)
            .await
            .expect("统计代客购物车行")
        }
    };
    let count_quotes = |pool: &PgPool, customer_id: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM quotes WHERE customer_id = $1")
                .bind(customer_id)
                .fetch_one(&pool)
                .await
                .expect("统计客户报价")
        }
    };
    let count_orders = |pool: &PgPool, customer_id: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM orders WHERE customer_id = $1")
                .bind(customer_id)
                .fetch_one(&pool)
                .await
                .expect("统计客户订单")
        }
    };
    let cart_before = count_cart_lines(&pool, customer_a).await;
    let quotes_before = count_quotes(&pool, customer_a).await;
    let orders_before = count_orders(&pool, customer_a).await;

    let mut bad_keys = Vec::new();
    for (label, token) in [
        ("sales-b", &sales_b),
        ("all-self", &allself_token),
        ("zero-staff", &zero_token),
    ] {
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/api/v1/cart/items",
            Some(token),
            Some(customer_a),
            Some(json!({"sku_unit_id": box_unit, "qty": 1})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客加购应 403：{body}"
        );
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/api/v1/pricing/quote",
            Some(token),
            Some(customer_a),
            Some(json!({"items": [{"sku_unit_id": box_unit, "qty": 1}]})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客取价应 403：{body}"
        );
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/api/v1/quotes",
            Some(token),
            Some(customer_a),
            Some(json!({
                "warehouse_id": warehouse_id,
                "items": [{"sku_unit_id": box_unit, "qty": 1}]
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客报价应 403：{body}"
        );
        let key = format!("m2-assist-deny-{label}-{run}");
        let (status, _, body) = call_with_idem(
            &router,
            "/api/v1/orders",
            token,
            Some(customer_a),
            &key,
            Some(json!({"quote_id": 1, "payment_method": "cod"})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{label} 代客下单应 403：{body}"
        );
        bad_keys.push(key);
    }

    // 零权限 Staff 即使是客户归属人也不得代客写（缺现有权限码 sales.edit，不得绕开）。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(zero_identity)
        .bind(customer_a)
        .execute(&pool)
        .await
        .expect("客户临时归属零权限员工");
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&zero_token),
        Some(customer_a),
        Some(json!({"sku_unit_id": box_unit, "qty": 1})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "零权限归属 Staff 代客加购也应 403：{body}"
    );
    let zero_owner_key = format!("m2-assist-deny-zero-owner-{run}");
    let (status, _, body) = call_with_idem(
        &router,
        "/api/v1/orders",
        &zero_token,
        Some(customer_a),
        &zero_owner_key,
        Some(json!({"quote_id": 1, "payment_method": "cod"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "零权限归属 Staff 代客下单也应 403：{body}"
    );
    bad_keys.push(zero_owner_key);
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(sales_a)
        .bind(customer_a)
        .execute(&pool)
        .await
        .expect("恢复客户归属 sales_a");

    assert_eq!(
        count_cart_lines(&pool, customer_a).await,
        cart_before,
        "越权代客不得新增购物车行"
    );
    assert_eq!(
        count_quotes(&pool, customer_a).await,
        quotes_before,
        "越权代客不得新增报价"
    );
    assert_eq!(
        count_orders(&pool, customer_a).await,
        orders_before,
        "越权代客不得新增订单"
    );
    for key in &bad_keys {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM idempotency_keys WHERE scope = 'order.submit' AND key = $1",
        )
        .bind(key)
        .fetch_one(&pool)
        .await
        .expect("统计越权下单幂等键");
        assert_eq!(count, 0, "越权下单不得占幂等键 {key}");
    }

    // 归属业务员 A 正向：加购 / 报价 / 下单全链路通过。
    let self_address = call(
        &router,
        Method::POST,
        "/api/v1/customers/me/addresses",
        Some(&token_a),
        None,
        Some(json!({
            "receiver": "甲老板",
            "phone": phone_a,
            "province": "上海市",
            "city": "上海市",
            "district": "浦东新区",
            "detail": "M2 代客路 1 号",
            "is_default": true
        })),
    )
    .await;
    assert_eq!(
        self_address.0,
        StatusCode::OK,
        "种客户地址失败：{}",
        self_address.2
    );
    let self_address_id = self_address.2["address_id"].as_i64().expect("address_id");
    let (status, _, cart_ok) = call(
        &router,
        Method::POST,
        "/api/v1/cart/items",
        Some(&sales_a_token),
        Some(customer_a),
        Some(json!({"sku_unit_id": box_unit, "qty": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属业务员代客加购失败：{cart_ok}");
    assert!(
        !cart_ok["items"].as_array().expect("items").is_empty(),
        "代客加购应写入目标客户的车：{cart_ok}"
    );
    let (status, _, quote_ok) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&sales_a_token),
        Some(customer_a),
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": self_address_id,
            "items": [{"sku_unit_id": box_unit, "qty": 2}],
            "expected_slot": "am"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属业务员代客报价失败：{quote_ok}");
    let quote_ok_id = quote_ok["quote_id"].as_i64().expect("quote_id");
    let quote_ok_version = quote_ok["quote_version"]
        .as_str()
        .expect("version")
        .to_owned();
    let (status, _, order_ok) = call_with_idem(
        &router,
        "/api/v1/orders",
        &sales_a_token,
        Some(customer_a),
        &format!("m2-assist-ok-{run}"),
        Some(json!({
            "quote_id": quote_ok_id,
            "payment_method": "cod",
            "quote_version": quote_ok_version,
            "expected_slot": "am"
        })),
    )
    .await;
    assert!(
        status == StatusCode::CREATED || status == StatusCode::OK,
        "归属业务员代客下单失败：{order_ok}"
    );
    assert!(
        order_ok["order_no"].is_string(),
        "归属业务员代客下单应返回订单号：{order_ok}"
    );
    assert_eq!(
        count_cart_lines(&pool, customer_a).await,
        cart_before + 1,
        "归属业务员代客应新增 1 条购物车行"
    );
    assert_eq!(
        count_quotes(&pool, customer_a).await,
        quotes_before + 1,
        "归属业务员代客应新增 1 张报价"
    );
    assert_eq!(
        count_orders(&pool, customer_a).await,
        orders_before + 1,
        "归属业务员代客应新增 1 张订单"
    );

    // 客户本人不受影响：自己的购物车与取价仍可用。
    let (status, _, self_cart) = call(
        &router,
        Method::GET,
        "/api/v1/cart",
        Some(&token_a),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户本人读车失败：{self_cart}");
    let (status, _, self_quote) = call(
        &router,
        Method::POST,
        "/api/v1/pricing/quote",
        Some(&token_a),
        None,
        Some(json!({"items": [{"sku_unit_id": box_unit, "qty": 1}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户本人取价失败：{self_quote}");

    // ---------- /admin/orders 分页参数：非整数/重复键 JSON 422；越界夹紧 200 ----------
    for (raw_query, field) in [
        ("page=abc", "page"),
        ("page=", "page"),
        ("page=%201", "page"),
        ("page_size=abc", "page_size"),
        ("page=1&page=2", "page"),
        ("page_size=1&page_size=2", "page_size"),
    ] {
        let (status, _, body) = call(
            &router,
            Method::GET,
            &format!("/api/v1/admin/orders?{raw_query}"),
            Some(&admin),
            None,
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "/admin/orders?{raw_query} 应为 JSON 422：{body}"
        );
        assert_eq!(body["code"].as_str(), Some("VALIDATION_FAILED"), "{body}");
        assert_eq!(
            body["details"][0]["field"].as_str(),
            Some(field),
            "/admin/orders?{raw_query} 字段定位：{body}"
        );
        assert!(
            body.get("request_id").is_some(),
            "必须为统一错误信封：{body}"
        );
    }
    let (status, _, clamped) = call(
        &router,
        Method::GET,
        "/api/v1/admin/orders?page=0&page_size=999",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "越界分页应夹紧为 200：{clamped}");
    assert_eq!(clamped["page"]["page"], 1);
    assert_eq!(clamped["page"]["page_size"], 50);

    // ---------- /admin/orders status / placed_from / placed_to 过滤（手工解析与 serde 同行为） ----------
    let filter_order_no = order_ok["order_no"].as_str().expect("订单号");
    let filter_status = order_ok["status"].as_str().expect("订单状态");
    let now = Utc::now();
    let next_day = (now + chrono::Duration::days(1))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let prev_day = (now - chrono::Duration::days(1))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let future_day = (now + chrono::Duration::days(3))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let past_day = (now - chrono::Duration::days(3))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();

    // 合法值命中：status、placed_from/placed_to、与 order_no 叠加。
    for raw_query in [
        format!("order_no={filter_order_no}&status={filter_status}"),
        format!("order_no={filter_order_no}&placed_from={prev_day}&placed_to={next_day}"),
        format!(
            "order_no={filter_order_no}&status={filter_status}&placed_from={prev_day}&placed_to={next_day}"
        ),
    ] {
        let (status, _, body) = call(
            &router,
            Method::GET,
            &format!("/api/v1/admin/orders?{raw_query}"),
            Some(&admin),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "合法过滤应 200：{raw_query} {body}");
        assert_eq!(
            body["page"]["total"], 1,
            "合法过滤应命中：{raw_query} {body}"
        );
        assert_eq!(body["items"][0]["order_no"], filter_order_no);
    }
    // 无匹配为空：错误状态 / 未来起点 / 过去终点 / 叠加后无匹配。
    for raw_query in [
        format!("order_no={filter_order_no}&status=cancelled"),
        format!("order_no={filter_order_no}&placed_from={future_day}"),
        format!("order_no={filter_order_no}&placed_to={past_day}"),
        format!(
            "order_no={filter_order_no}&status=cancelled&placed_from={prev_day}&placed_to={next_day}"
        ),
    ] {
        let (status, _, body) = call(
            &router,
            Method::GET,
            &format!("/api/v1/admin/orders?{raw_query}"),
            Some(&admin),
            None,
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "无匹配过滤应 200：{raw_query} {body}"
        );
        assert_eq!(body["page"]["total"], 0, "无匹配应为空：{raw_query} {body}");
    }
    // 任意 status 字符串按过滤值处理（与旧 serde 一致，不 422）。
    let (status, _, unknown_status) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/orders?order_no={filter_order_no}&status=not_a_real_status"),
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "未知 status 按过滤无匹配：{unknown_status}"
    );
    assert_eq!(unknown_status["page"]["total"], 0);
    // 非法时间格式：统一 JSON 422 字段定位。
    let (status, _, bad_date) = call(
        &router,
        Method::GET,
        "/api/v1/admin/orders?placed_from=not-a-date",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad_date}");
    assert_eq!(bad_date["code"].as_str(), Some("VALIDATION_FAILED"));
    assert_eq!(
        bad_date["details"][0]["field"].as_str(),
        Some("placed_from")
    );

    pool.close().await;
}

/// 订单用例专用账号（与购物车/报价用例完全隔离，避免并行跑测试时互删数据）。
const ORDER_ADMIN_LOGIN: &str = "m3_admin";
const ORDER_SALES_LOGIN: &str = "m3_sales";
const ORDER_PASSWORD: &str = "M3-order-pass";

/// M2-06 提交订单：状态分支、多券落库、幂等与失败无残留。
///
/// 覆盖 U43（在线 → 待付款）、U44（COD → 待打印）、U45（券后 0 元 → 待打印 + 券核销）、
/// U50（库存不足、无残留且报价仍可用）、U51（改价 → `QUOTE_CHANGED`）、
/// U52（过期 → `QUOTE_EXPIRED`）、U63（同键并发只出一单）、U65（同键不同参 409）、
/// U67（`order_coupons` 落库与 `sort_no`）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn m2_submit_order() {
    let url = database_url();
    let _settings = lock_settings().await;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, "1390003%", "m3_", "M3").await;

    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() % 1_000_000)
        .unwrap_or(0);
    let product_code = format!("M3PT{run}");
    let sku_code = format!("M3SKU{run}");
    let category_name = format!("M3订单{run}");
    let level_name = format!("M3订单等级{run}");
    let warehouse_code = format!("M3WH{run}");

    // ---------- 种子：管理员 / 业务员 / 仓库 ----------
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
            "order.edit",
            "sales.edit",
        ],
        "all",
    )
    .await;
    seed_login(
        &pool,
        "m3_admin",
        "M3SP0001",
        "staff",
        ORDER_ADMIN_LOGIN,
        ORDER_PASSWORD,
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
    let salesperson = seed_login(
        &pool,
        "m3_sales",
        "M3YWY0001",
        "salesperson",
        ORDER_SALES_LOGIN,
        ORDER_PASSWORD,
        sales_group,
    )
    .await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 订单仓', false)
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
    let admin = staff_login(&router, ORDER_ADMIN_LOGIN, ORDER_PASSWORD).await;

    // ---------- 目录与库存：箱 5200 分 / 瓶 500 分，库存 26 瓶 ----------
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
            "name": "M3矿泉水",
            "category_id": category_id,
            "status": "on",
            "skus": [{
                "code": sku_code,
                "spec_text": "550ml",
                "base_unit": "瓶",
                "weight_kg": 0.55,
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

    let sku_id: i64 = sqlx::query_scalar("SELECT id FROM skus WHERE code = $1")
        .bind(&sku_code)
        .fetch_one(&pool)
        .await
        .expect("读 sku_id");
    // 余额与成本必须同时非零（ck_stock_zero_balance_zero_value）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value)
         VALUES ($1, $2, 26, 26.0)
         ON CONFLICT (warehouse_id, sku_id) DO UPDATE
           SET on_hand = 26, reserved = 0, cost_value = 26.0",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");

    // ---------- 客户：申请 → 审核通过（cod + online）→ 收货地址 ----------
    // 追加型表（订单/流水）对运行账号禁止 DELETE，历史行删不掉；
    // 因此手机号按本次运行生成，避免撞上上一次运行留下的客户。
    let order_phone = format!("139{:08}", run % 100_000_000);
    let token = mini_login(&router, &order_phone).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/customers/applications",
        Some(&token),
        None,
        Some(json!({
            "company_name": "M3丙商贸",
            "store_short_name": "丙店",
            "group_name": "M3丙集团",
            "contact_name": "丙老板",
            "phone": order_phone.clone()
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交申请失败：{body}");
    let customer_id = body["customer_id"].as_i64().expect("customer_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/customers/{customer_id}/review"),
        Some(&admin),
        None,
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod", "online"],
            "salesperson_id": salesperson
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{body}");

    let (status, _, address) = call(
        &router,
        Method::POST,
        "/api/v1/customers/me/addresses",
        Some(&token),
        None,
        Some(json!({
            "receiver": "丙老板",
            "phone": order_phone.clone(),
            "province": "上海市",
            "city": "上海市",
            "district": "浦东新区",
            "detail": "M3 路 1 号",
            "is_default": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建地址失败：{address}");
    let address_id = address["address_id"].as_i64().expect("address_id");

    // ---------- 报价：2 箱 + 3 瓶 = 27 瓶（库存只有 26） ----------
    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [
                {"sku_unit_id": box_unit, "qty": 2},
                {"sku_unit_id": bottle_unit, "qty": 3}
            ],
            "expected_slot": "am"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "生成报价失败：{quote}");
    let quote_super = quote["quote_id"].as_i64().expect("quote_id");
    let version_super = quote["quote_version"]
        .as_str()
        .expect("quote_version")
        .to_owned();
    assert_eq!(quote["goods_amount_cent"].as_i64(), Some(11900));

    // ---------- U50：库存不足（27 > 26）→ 422 + 逐行缺口，且无残留 ----------
    let (status, _, body) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &format!("m3-u50-{run}"),
        Some(json!({
            "quote_id": quote_super,
            "payment_method": "cod",
            "quote_version": version_super,
            "expected_slot": "am"
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "库存不足应 422：{body}"
    );
    assert_eq!(body["code"].as_str(), Some("STOCK_INSUFFICIENT"));
    let gaps = body["details"].as_array().expect("details");
    assert_eq!(gaps.len(), 1, "同一规格合并成一行缺口：{body}");
    assert_eq!(gaps[0]["field"].as_str(), Some("sku_id"));
    assert!(
        gaps[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("缺 1")),
        "缺口必须是 1 瓶：{body}"
    );
    let orders_for_quote: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orders WHERE quote_id = $1")
            .bind(quote_super)
            .fetch_one(&pool)
            .await
            .expect("读订单数");
    assert_eq!(orders_for_quote, 0, "失败不得留下订单（U50）");
    let reserved_super: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("读预留");
    assert_eq!(reserved_super, 0, "失败不得留下预留");
    let quote_status: String = sqlx::query_scalar("SELECT status FROM quotes WHERE id = $1")
        .bind(quote_super)
        .fetch_one(&pool)
        .await
        .expect("读报价状态");
    assert_eq!(quote_status, "open", "失败不得消费报价（U50）");
    let idem_left: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
        .bind(format!("m3-u50-{run}"))
        .fetch_one(&pool)
        .await
        .expect("读幂等键");
    assert_eq!(idem_left, 0, "失败必须回滚幂等占位");

    // ---------- U44：补足库存后用同一张报价提交 COD → 直接待打印 ----------
    sqlx::query(
        "UPDATE stock_balances SET on_hand = 100, cost_value = 100.0
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("补库存");

    let cod_key = format!("m3-u44-{run}");
    let cod_body = json!({
        "quote_id": quote_super,
        "payment_method": "cod",
        "quote_version": version_super,
        "expected_slot": "am",
        "remark": "M2-06 COD"
    });
    let (status, _, order) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &cod_key,
        Some(cod_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "COD 下单失败：{order}");
    assert_eq!(
        order["status"].as_str(),
        Some("pending_print"),
        "COD 不进待付款（U44）"
    );
    assert_eq!(order["customer_status"].as_str(), Some("pending_shipment"));
    assert_eq!(order["payment_method"].as_str(), Some("cod"));
    assert_eq!(order["pay_deadline_at"], Value::Null, "COD 无支付截止");
    assert_eq!(order["payable_cent"].as_i64(), Some(11900));
    assert_eq!(order["items"].as_array().expect("items").len(), 2);
    let order_no = order["order_no"].as_str().expect("order_no").to_owned();

    let (db_status, db_deadline, db_payable): (String, Option<DateTime<Utc>>, i64) =
        sqlx::query_as(
            "SELECT status, pay_deadline_at, payable_cent FROM orders WHERE quote_id = $1",
        )
        .bind(quote_super)
        .fetch_one(&pool)
        .await
        .expect("读订单行");
    assert_eq!(db_status, "pending_print");
    assert!(db_deadline.is_none());
    assert_eq!(db_payable, 11900);

    let order_id: i64 = sqlx::query_scalar("SELECT id FROM orders WHERE quote_id = $1")
        .bind(quote_super)
        .fetch_one(&pool)
        .await
        .expect("读订单 id");
    let status_logs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM order_status_logs WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&pool)
            .await
            .expect("读状态流水");
    assert_eq!(status_logs, 1, "首条状态流水必须落库（U43/U44）");

    let active_reservations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations WHERE order_id = $1 AND status = 'active'",
    )
    .bind(order_id)
    .fetch_one(&pool)
    .await
    .expect("读预留");
    assert_eq!(active_reservations, 1, "同一规格合并成一组预留");
    let reserved_after: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(reserved), 0)::bigint FROM stock_balances WHERE warehouse_id = $1",
    )
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("读预留");
    assert_eq!(reserved_after, 27, "预订量 = 2×12 + 3（U50 口径）");

    let outbox_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE event_type = 'order.submitted' AND aggregate_id = $1",
    )
    .bind(order_id)
    .fetch_one(&pool)
    .await
    .expect("读 outbox");
    assert_eq!(outbox_events, 1, "提交事件必须落 outbox");

    let consumed: String = sqlx::query_scalar("SELECT status FROM quotes WHERE id = $1")
        .bind(quote_super)
        .fetch_one(&pool)
        .await
        .expect("读报价状态");
    assert_eq!(consumed, "consumed", "落单后报价必须置 consumed");

    // ---------- U63：同键重放返回首次订单（200），不产生第二单 ----------
    let (status, _, replay) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &cod_key,
        Some(cod_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replay}");
    assert_eq!(replay["order_no"].as_str(), Some(order_no.as_str()));
    let orders_after_replay: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orders WHERE quote_id = $1")
            .bind(quote_super)
            .fetch_one(&pool)
            .await
            .expect("读订单数");
    assert_eq!(orders_after_replay, 1, "重放不得生成第二单（U63）");

    // ---------- U65：同键不同参 → 409 ----------
    let mut changed_body = cod_body.clone();
    changed_body["payment_method"] = json!("online");
    let (status, _, body) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &cod_key,
        Some(changed_body),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键不同参应 409：{body}");
    assert_eq!(body["code"].as_str(), Some("IDEMPOTENCY_KEY_REUSED"));

    // ---------- 报价已消费：换键再提交同一张 → 409（顶层 current_status） ----------
    let (status, _, body) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &format!("m3-consumed-{run}"),
        Some(cod_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "已消费报价应 409：{body}");
    assert_eq!(body["code"].as_str(), Some("STATE_CONFLICT"));
    assert_eq!(body["current_status"].as_str(), Some("consumed"));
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

    // ---------- U43：在线支付 → 待付款 + 支付截止 ----------
    sqlx::query("UPDATE shop_settings SET online_pay_enabled = true WHERE id = 1")
        .execute(&pool)
        .await
        .expect("打开在线支付");
    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [{"sku_unit_id": box_unit, "qty": 1}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "在线报价失败：{quote}");
    let quote_online = quote["quote_id"].as_i64().expect("quote_id");
    let (status, _, order) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &format!("m3-u43-{run}"),
        Some(json!({"quote_id": quote_online, "payment_method": "online"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "在线下单失败：{order}");
    assert_eq!(order["status"].as_str(), Some("pending_payment"));
    assert_eq!(order["customer_status"].as_str(), Some("pending_payment"));
    assert!(
        order["pay_deadline_at"].is_string(),
        "在线订单必须有支付截止：{order}"
    );
    let deadline_ahead: bool =
        sqlx::query_scalar("SELECT pay_deadline_at > placed_at FROM orders WHERE quote_id = $1")
            .bind(quote_online)
            .fetch_one(&pool)
            .await
            .expect("读支付截止");
    assert!(deadline_ahead, "支付截止必须晚于下单时间");

    // ---------- U45 + U67：券后应付 0 → 待打印、券核销、order_coupons 落库 ----------
    let coupon_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO coupons
          (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
           per_user_limit, valid_from, valid_to, status)
        VALUES ($1, 'no_threshold', 5200, 0, 10, 9, 1, 5,
                now() - interval '1 day', now() + interval '1 day', 'active')
        RETURNING id
        "#,
    )
    .bind(format!("M3满减{run}"))
    .fetch_one(&pool)
    .await
    .expect("造券活动");
    sqlx::query("INSERT INTO coupon_levels (coupon_id, level_id) VALUES ($1, $2)")
        .bind(coupon_id)
        .bind(level_id)
        .execute(&pool)
        .await
        .expect("券适用等级");
    let coupon_instance: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO coupon_instances (coupon_id, customer_id, status, source, claimed_at, expires_at)
        VALUES ($1, $2, 'available', 'self', now(), now() + interval '1 day')
        RETURNING id
        "#,
    )
    .bind(coupon_id)
    .bind(customer_id)
    .fetch_one(&pool)
    .await
    .expect("造券实例");

    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [{"sku_unit_id": box_unit, "qty": 1}],
            "coupon_instance_ids": [coupon_instance]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "带券报价失败：{quote}");
    assert_eq!(quote["discount_cent"].as_i64(), Some(5200));
    assert_eq!(quote["payable_cent"].as_i64(), Some(0));
    assert_eq!(
        quote["coupons"][0]["sort_no"].as_i64(),
        Some(1),
        "首张券 sort_no 从 1 开始：{quote}"
    );
    let quote_coupon = quote["quote_id"].as_i64().expect("quote_id");

    let (status, _, order) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &format!("m3-u45-{run}"),
        Some(json!({"quote_id": quote_coupon, "payment_method": "online"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "券后 0 元下单失败：{order}");
    assert_eq!(
        order["status"].as_str(),
        Some("pending_print"),
        "券后应付 0 直接待打印（U45）"
    );
    assert_eq!(order["payable_cent"].as_i64(), Some(0));
    assert_eq!(order["coupons"].as_array().expect("coupons").len(), 1);
    assert_eq!(order["coupons"][0]["discount_cent"].as_i64(), Some(5200));

    let (instance_status, used_order): (String, Option<i64>) =
        sqlx::query_as("SELECT status, used_order_id FROM coupon_instances WHERE id = $1")
            .bind(coupon_instance)
            .fetch_one(&pool)
            .await
            .expect("读券状态");
    assert_eq!(instance_status, "used", "券后 0 元当场核销（U45）");
    let coupon_order_id: i64 = sqlx::query_scalar("SELECT id FROM orders WHERE quote_id = $1")
        .bind(quote_coupon)
        .fetch_one(&pool)
        .await
        .expect("读订单 id");
    assert_eq!(used_order, Some(coupon_order_id));

    let (sort_no, discount): (i32, i64) =
        sqlx::query_as("SELECT sort_no, discount_cent FROM order_coupons WHERE order_id = $1")
            .bind(coupon_order_id)
            .fetch_one(&pool)
            .await
            .expect("读 order_coupons");
    assert_eq!(sort_no, 1, "order_coupons.sort_no 必须与报价一致（U67）");
    assert_eq!(discount, 5200);

    // ---------- U63（并发）：同键 5 次并发提交只生成一单 ----------
    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [{"sku_unit_id": box_unit, "qty": 1}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "并发用例报价失败：{quote}");
    let quote_concurrent = quote["quote_id"].as_i64().expect("quote_id");
    let concurrent_body = json!({"quote_id": quote_concurrent, "payment_method": "cod"});
    let concurrent_key = format!("m3-u63-{run}");
    let mut handles = Vec::new();
    for _ in 0..5 {
        let router = router.clone();
        let token = token.clone();
        let body = concurrent_body.clone();
        let key = concurrent_key.clone();
        handles.push(tokio::spawn(async move {
            call_with_idem(&router, "/api/v1/orders", &token, None, &key, Some(body)).await
        }));
    }
    let mut order_nos = Vec::new();
    for handle in handles {
        let (status, _, body) = handle.await.expect("并发任务");
        assert!(
            matches!(status, StatusCode::CREATED | StatusCode::OK),
            "并发提交必须都成功或重放：{status} {body}"
        );
        order_nos.push(body["order_no"].as_str().expect("order_no").to_owned());
    }
    order_nos.sort();
    order_nos.dedup();
    assert_eq!(order_nos.len(), 1, "同键并发只允许一个订单号（U63）");
    let concurrent_orders: i64 =
        sqlx::query_scalar("SELECT count(*) FROM orders WHERE quote_id = $1")
            .bind(quote_concurrent)
            .fetch_one(&pool)
            .await
            .expect("读订单数");
    assert_eq!(concurrent_orders, 1, "并发只生成一单（U63）");

    // ---------- U51：改价后旧报价提交 → 409 QUOTE_CHANGED ----------
    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [{"sku_unit_id": bottle_unit, "qty": 6}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改价前报价失败：{quote}");
    let quote_changed = quote["quote_id"].as_i64().expect("quote_id");
    let old_version = quote["quote_version"]
        .as_str()
        .expect("quote_version")
        .to_owned();

    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/customers/{customer_id}/prices"),
        Some(&admin),
        None,
        Some(json!({"sku_unit_id": bottle_unit, "amount_cent": 600, "coupon_allowed": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改专属价失败：{body}");

    let (status, _, body) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &format!("m3-u51-{run}"),
        Some(json!({
            "quote_id": quote_changed,
            "payment_method": "cod",
            "quote_version": old_version
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "改价后应 409：{body}");
    assert_eq!(body["code"].as_str(), Some("QUOTE_CHANGED"));
    assert_eq!(body["current_status"].as_str(), Some("changed"));
    assert!(
        body["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .iter()
            .any(|action| action.as_str() == Some("requote")),
        "409 必须平铺 allowed_actions：{body}"
    );
    let changed_orders: i64 = sqlx::query_scalar("SELECT count(*) FROM orders WHERE quote_id = $1")
        .bind(quote_changed)
        .fetch_one(&pool)
        .await
        .expect("读订单数");
    assert_eq!(changed_orders, 0, "QUOTE_CHANGED 不得生成订单");

    // ---------- U52：报价过期 → 409 QUOTE_EXPIRED ----------
    let (status, _, quote) = call(
        &router,
        Method::POST,
        "/api/v1/quotes",
        Some(&token),
        None,
        Some(json!({
            "warehouse_id": warehouse_id,
            "address_id": address_id,
            "items": [{"sku_unit_id": box_unit, "qty": 1}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "过期用例报价失败：{quote}");
    let quote_expired = quote["quote_id"].as_i64().expect("quote_id");
    sqlx::query("UPDATE quotes SET expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(quote_expired)
        .execute(&pool)
        .await
        .expect("把报价改成已过期");

    let (status, _, body) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        None,
        &format!("m3-u52-{run}"),
        Some(json!({"quote_id": quote_expired, "payment_method": "cod"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "过期报价应 409：{body}");
    assert_eq!(body["code"].as_str(), Some("QUOTE_EXPIRED"));
    assert_eq!(body["current_status"].as_str(), Some("expired"));
    let expired_orders: i64 = sqlx::query_scalar("SELECT count(*) FROM orders WHERE quote_id = $1")
        .bind(quote_expired)
        .fetch_one(&pool)
        .await
        .expect("读订单数");
    assert_eq!(expired_orders, 0, "过期报价不得生成订单（U52）");

    // ---------- 券端点（M2-12/13 前端依赖）：授权、创建、领券幂等、状态机 ----------
    // `GET /warehouses` 契约声明了 401：仓库属经营数据，匿名一律拒绝。
    let (status, _, body) =
        call(&router, Method::GET, "/api/v1/warehouses", None, None, None).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "匿名访问仓库必须 401（与契约一致）：{body}"
    );
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/warehouses",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "登录后应能取仓库列表：{body}");
    assert!(
        body.as_array().is_some_and(|rows| rows
            .iter()
            .any(|row| row["warehouse_id"].as_i64() == Some(warehouse_id))),
        "仓库列表必须包含本用例造的仓库：{body}"
    );
    // 「M2-admin-group」被同文件的其它用例并行改写，这里用独立权限组与账号验证 marketing.*，
    // 避免用例之间互相覆盖权限而出现假 403。
    let marketing_group = seed_group(
        &pool,
        "M2-marketing-group",
        &["order.view", "marketing.view", "marketing.edit"],
        "all",
    )
    .await;
    seed_login(
        &pool,
        "m3_mkt",
        "M3SP0003",
        "staff",
        "m3_mkt",
        ORDER_PASSWORD,
        marketing_group,
    )
    .await;
    // 从此处起 `admin` 指向具备 marketing.* 的账号（后面只剩券端点断言）。
    let admin = staff_login(&router, "m3_mkt", ORDER_PASSWORD).await;

    let plain_group = seed_group(&pool, "M2-no-marketing", &["order.view"], "all").await;
    seed_login(
        &pool,
        "m3_plain",
        "M3SP0002",
        "staff",
        "m3_plain",
        ORDER_PASSWORD,
        plain_group,
    )
    .await;
    let plain = staff_login(&router, "m3_plain", ORDER_PASSWORD).await;
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/coupons",
        Some(&plain),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 marketing.view 必须 403，不能只靠前端隐藏：{body}"
    );

    let (status, _, created) = call(
        &router,
        Method::POST,
        "/api/v1/admin/coupons",
        Some(&admin),
        None,
        Some(json!({
            "name": format!("M3后台券{run}"),
            "kind": "threshold",
            "face_cent": 800,
            "threshold_cent": 3000,
            "total_qty": 5,
            "per_user_limit": 1,
            "valid_from": "2026-01-01T00:00:00Z",
            "valid_to": "2099-01-01T00:00:00Z",
            "level_ids": [level_id],
            "category_ids": []
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建券配置失败：{created}");
    assert_eq!(
        created["status"].as_str(),
        Some("draft"),
        "新建必须落 draft"
    );
    assert_eq!(created["remaining_qty"].as_i64(), Some(5), "可发余量=总量");
    let created_id = created["coupon_id"].as_i64().expect("coupon_id");

    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/coupons",
        Some(&admin),
        None,
        Some(json!({
            "name": format!("M3坏券{run}"),
            "kind": "threshold",
            "face_cent": 0,
            "total_qty": 5,
            "valid_from": "2026-01-01T00:00:00Z",
            "valid_to": "2099-01-01T00:00:00Z",
            "level_ids": [level_id]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "面额 0 必须 422：{body}"
    );
    assert!(
        body["details"]
            .as_array()
            .expect("details 数组")
            .iter()
            .any(|item| item["field"].as_str() == Some("face_cent")),
        "422 必须指明字段：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/admin/coupons?status=draft",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台券列表失败：{body}");
    assert!(
        body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["coupon_id"].as_i64() == Some(created_id)),
        "草稿列表必须包含刚建的券：{body}"
    );

    // 客户自领：同键重放同一张，不重复扣减余量（R7）。
    let claim_key = format!("m3-claim-{run}");
    let (status, _, first) = call_with_idem(
        &router,
        &format!("/api/v1/coupons/{coupon_id}/claim"),
        &token,
        None,
        &claim_key,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "自领券失败：{first}");
    let claimed_instance = first["coupon_instance_id"].as_i64().expect("券实例 id");
    assert_eq!(first["status"].as_str(), Some("available"));
    let (status, _, replay) = call_with_idem(
        &router,
        &format!("/api/v1/coupons/{coupon_id}/claim"),
        &token,
        None,
        &claim_key,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replay}");
    assert_eq!(
        replay["coupon_instance_id"].as_i64(),
        Some(claimed_instance),
        "同键必须重放同一张券，不得重复领取"
    );
    let remaining: i32 = sqlx::query_scalar("SELECT remaining_qty FROM coupons WHERE id = $1")
        .bind(coupon_id)
        .fetch_one(&pool)
        .await
        .expect("读券余量");
    assert_eq!(remaining, 8, "同键重放不得重复扣减余量");

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/coupons/{coupon_id}/claim"),
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "领券缺 Idempotency-Key 必须 422：{body}"
    );

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/customers/me/coupons?status=available",
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的券失败：{body}");
    assert!(
        body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["coupon_instance_id"].as_i64() == Some(claimed_instance)),
        "可用券列表必须含刚领的券：{body}"
    );

    // 状态机：启用 → 暂停 → 启用 → 结束；结束是终态，再启用 409 且平铺顶层字段。
    for (next, expected) in [("paused", "paused"), ("active", "active")] {
        let (status, _, body) = call(
            &router,
            Method::PUT,
            &format!("/api/v1/admin/coupons/{coupon_id}/status"),
            Some(&admin),
            None,
            Some(json!({ "status": next })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "改状态到 {next} 失败：{body}");
        assert_eq!(body["status"].as_str(), Some(expected));
    }
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/coupons/{coupon_id}/status"),
        Some(&admin),
        None,
        Some(json!({ "status": "ended" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "结束券配置失败：{body}");
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/coupons/{coupon_id}/status"),
        Some(&admin),
        None,
        Some(json!({ "status": "active" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "结束态再启用必须 409：{body}");
    assert_eq!(body["code"].as_str(), Some("STATE_CONFLICT"));
    assert_eq!(body["current_status"].as_str(), Some("ended"));
    assert!(
        body["allowed_actions"]
            .as_array()
            .expect("allowed_actions")
            .is_empty(),
        "终态不得给出后继动作：{body}"
    );

    // ---------- M2-14 压测：并发抢最后一批库存，成功数不得越过可用量 ----------
    let stock_sku: i64 = sqlx::query_scalar("SELECT sku_id FROM sku_units WHERE id = $1")
        .bind(bottle_unit)
        .fetch_one(&pool)
        .await
        .expect("读销售单位对应 SKU");
    let (on_hand_before, reserved_before): (i64, i64) = sqlx::query_as(
        "SELECT on_hand, reserved FROM stock_balances WHERE sku_id = $1 AND warehouse_id = $2",
    )
    .bind(stock_sku)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("读库存行");
    let available = on_hand_before - reserved_before;
    assert!(available > 0, "压测前必须还有可用库存，实际 {available}");

    let burst = (available + 4) as usize;
    let mut tasks = Vec::with_capacity(burst);
    for index in 0..burst {
        let router = router.clone();
        let token = token.clone();
        let key = format!("m3-burst-{run}-{index}");
        tasks.push(tokio::spawn(async move {
            let (status, _, quote) = call(
                &router,
                Method::POST,
                "/api/v1/quotes",
                Some(&token),
                None,
                Some(json!({
                    "warehouse_id": warehouse_id,
                    "address_id": address_id,
                    "items": [{"sku_unit_id": bottle_unit, "qty": 1}]
                })),
            )
            .await;
            if status != StatusCode::OK {
                return (status, false);
            }
            let quote_id = quote["quote_id"].as_i64().unwrap_or_default();
            let (status, _, body) = call_with_idem(
                &router,
                "/api/v1/orders",
                &token,
                None,
                &key,
                Some(json!({"quote_id": quote_id, "payment_method": "cod"})),
            )
            .await;
            if status != StatusCode::CREATED {
                eprintln!("并发下单失败：{status} {body}");
            }
            (status, status == StatusCode::CREATED)
        }));
    }

    let mut created = 0_i64;
    for task in tasks {
        let (status, ok) = task.await.expect("并发任务不得 panic");
        if ok {
            created += 1;
        } else {
            assert!(
                status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::CONFLICT,
                "并发下单失败只允许 422/409，实际 {status}"
            );
        }
    }
    assert_eq!(
        created, available,
        "并发抢库存必须恰好成交可用量（不超卖也不漏卖）：可用 {available}，成交 {created}"
    );
    let (on_hand, reserved): (i64, i64) = sqlx::query_as(
        "SELECT on_hand, reserved FROM stock_balances WHERE sku_id = $1 AND warehouse_id = $2",
    )
    .bind(stock_sku)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("读库存行");
    assert!(
        on_hand - reserved >= 0,
        "压测后不得出现负可用（on_hand={on_hand}, reserved={reserved}）"
    );
    assert_eq!(on_hand, on_hand_before, "领单只锁库存，不得改动 on_hand");
    assert_eq!(
        reserved - reserved_before,
        created,
        "预留增量必须等于成交数量（每单 1 件）"
    );

    // ---------- 多 SKU 混合并发：下单预留与出库并行，部分不足必须整单回滚 ----------
    // 两个新 SKU（A/B）初始在手 12 / 8；先种 4 张待出库双 SKU 订单占住各 4 件预留，
    // 于是提交侧可用量 A=8、B=4。随后并发执行 4 次出库 + 10 次双 SKU 下单：
    // - 出库只消耗各自订单的预留（on_hand 与 reserved 同减），不改变可用量；
    // - 下单侧最多 4 单成功（受 B 可用量限制），其余 6 单在 B 行不足时整单回滚，
    //   先锁住的 A 行预留不得残留（sku 升序保证 A 先写、B 后失败）。
    // 上方券端点段把 `admin` 切到了 marketing 账号；建商品仍用原管理员（catalog.edit）。
    let catalog_admin = staff_login(&router, ORDER_ADMIN_LOGIN, ORDER_PASSWORD).await;
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&catalog_admin),
        None,
        Some(json!({
            "code": format!("M3PTA{run}"),
            "name": "M3并发甲",
            "category_id": category_id,
            "status": "on",
            "skus": [{
                "code": format!("M3SKUA{run}"),
                "spec_text": "1L",
                "base_unit": "瓶",
                "weight_kg": 0.5,
                "units": [{"unit_name": "件", "factor_to_base": 1, "base_price_cent": 1000, "min_order_qty": 1}]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建混合并发 SKU A 失败：{body}");
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&catalog_admin),
        None,
        Some(json!({
            "code": format!("M3PTB{run}"),
            "name": "M3并发乙",
            "category_id": category_id,
            "status": "on",
            "skus": [{
                "code": format!("M3SKUB{run}"),
                "spec_text": "2L",
                "base_unit": "瓶",
                "weight_kg": 1.0,
                "units": [{"unit_name": "件", "factor_to_base": 1, "base_price_cent": 2000, "min_order_qty": 1}]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建混合并发 SKU B 失败：{body}");
    let (sku_a, unit_a): (i64, i64) = sqlx::query_as(
        "SELECT s.id, u.id FROM skus s JOIN sku_units u ON u.sku_id = s.id WHERE s.code = $1",
    )
    .bind(format!("M3SKUA{run}"))
    .fetch_one(&pool)
    .await
    .expect("读 SKU A");
    let (sku_b, unit_b): (i64, i64) = sqlx::query_as(
        "SELECT s.id, u.id FROM skus s JOIN sku_units u ON u.sku_id = s.id WHERE s.code = $1",
    )
    .bind(format!("M3SKUB{run}"))
    .fetch_one(&pool)
    .await
    .expect("读 SKU B");
    assert!(
        sku_a < sku_b,
        "A 必须先于 B 加锁，才能覆盖「先写 A、B 不足后整单回滚」路径"
    );
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
         VALUES ($1, $2, 12, 0, 12.0, 1), ($1, $3, 8, 0, 8.0, 1)
         ON CONFLICT (warehouse_id, sku_id) DO UPDATE
           SET on_hand = EXCLUDED.on_hand, reserved = 0, cost_value = EXCLUDED.cost_value",
    )
    .bind(warehouse_id)
    .bind(sku_a)
    .bind(sku_b)
    .execute(&pool)
    .await
    .expect("种混合并发库存");

    let mixed_group = seed_group(
        &pool,
        "M3-mixed-outbound-group",
        &["outbound.confirm", "order.view"],
        "all",
    )
    .await;
    let mixed_login = format!("m3_mixed_{run}");
    seed_login(
        &pool,
        &mixed_login,
        &format!("M3MX{run}"),
        "staff",
        &mixed_login,
        ADMIN_PASSWORD,
        mixed_group,
    )
    .await;
    let mixed_admin = staff_login(&router, &mixed_login, ADMIN_PASSWORD).await;

    let mut outbound_orders = Vec::new();
    for index in 0..4 {
        let (status, _, quote) = call(
            &router,
            Method::POST,
            "/api/v1/quotes",
            Some(&token),
            None,
            Some(json!({
                "warehouse_id": warehouse_id,
                "address_id": address_id,
                "items": [
                    {"sku_unit_id": unit_a, "qty": 1},
                    {"sku_unit_id": unit_b, "qty": 1}
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "混合并发种子报价失败：{quote}");
        let quote_id = quote["quote_id"].as_i64().expect("quote_id");
        let (status, _, order) = call_with_idem(
            &router,
            "/api/v1/orders",
            &token,
            None,
            &format!("m3-mix-out-{run}-{index}"),
            Some(json!({"quote_id": quote_id, "payment_method": "cod"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "混合并发种子订单失败：{order}");
        let order_no = order["order_no"].as_str().expect("order_no").to_owned();
        sqlx::query("UPDATE orders SET status = 'pending_outbound' WHERE order_no = $1")
            .bind(&order_no)
            .execute(&pool)
            .await
            .expect("置待出库");
        outbound_orders.push(order_no);
    }

    let mut outbound_tasks = Vec::new();
    for (index, order_no) in outbound_orders.into_iter().enumerate() {
        let router = router.clone();
        let mixed_admin = mixed_admin.clone();
        let key = format!("m3-mix-ob-{run}-{index}");
        outbound_tasks.push(tokio::spawn(async move {
            let (status, _, body) = call_with_idem(
                &router,
                &format!("/api/v1/orders/{order_no}/outbound"),
                &mixed_admin,
                None,
                &key,
                None,
            )
            .await;
            (status, body)
        }));
    }
    let mut submit_tasks = Vec::new();
    for index in 0..10 {
        let router = router.clone();
        let token = token.clone();
        let key = format!("m3-mix-sub-{run}-{index}");
        submit_tasks.push(tokio::spawn(async move {
            let (status, _, quote) = call(
                &router,
                Method::POST,
                "/api/v1/quotes",
                Some(&token),
                None,
                Some(json!({
                    "warehouse_id": warehouse_id,
                    "address_id": address_id,
                    "items": [
                        {"sku_unit_id": unit_a, "qty": 1},
                        {"sku_unit_id": unit_b, "qty": 1}
                    ]
                })),
            )
            .await;
            if status != StatusCode::OK {
                return (status, quote);
            }
            let quote_id = quote["quote_id"].as_i64().unwrap_or_default();
            let (status, _, body) = call_with_idem(
                &router,
                "/api/v1/orders",
                &token,
                None,
                &key,
                Some(json!({"quote_id": quote_id, "payment_method": "cod"})),
            )
            .await;
            (status, body)
        }));
    }

    for task in outbound_tasks {
        let (status, body) = task.await.expect("并发出库任务不得 panic");
        assert_eq!(
            status,
            StatusCode::OK,
            "混合并发中的出库必须成功（出现 40P01/500 说明锁序异常）：{body}"
        );
    }
    let mut mixed_created = 0_i64;
    let mut mixed_rejected = 0_i64;
    for task in submit_tasks {
        let (status, body) = task.await.expect("并发下单任务不得 panic");
        if status == StatusCode::CREATED {
            mixed_created += 1;
        } else {
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "并发下单失败只允许库存不足 422：{body}"
            );
            assert_eq!(
                body["code"].as_str(),
                Some("STOCK_INSUFFICIENT"),
                "部分 SKU 不足必须整单拒绝：{body}"
            );
            mixed_rejected += 1;
        }
    }
    assert_eq!(
        mixed_created, 4,
        "B 可用量只有 4，必须恰好成交 4 单（不超卖也不漏卖）"
    );
    assert_eq!(mixed_rejected, 6, "其余 6 单必须整单失败");

    for (label, sku_id, expected_on_hand, expected_reserved) in
        [("A", sku_a, 8_i64, 4_i64), ("B", sku_b, 4_i64, 4_i64)]
    {
        let (on_hand, reserved): (i64, i64) = sqlx::query_as(
            "SELECT on_hand, reserved FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(warehouse_id)
        .bind(sku_id)
        .fetch_one(&pool)
        .await
        .expect("读混合并发库存");
        assert_eq!(
            (on_hand, reserved),
            (expected_on_hand, expected_reserved),
            "SKU {label} 出库与预留结算不符"
        );
        assert!(on_hand - reserved >= 0, "SKU {label} 不得出现负可用");
        let active: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM reservations
              WHERE warehouse_id = $1 AND sku_id = $2 AND status = 'active'",
        )
        .bind(warehouse_id)
        .bind(sku_id)
        .fetch_one(&pool)
        .await
        .expect("读 active 预留");
        assert_eq!(
            active, 4,
            "SKU {label} 只应留下 4 单成功预留；失败订单必须先写的另一行也不得残留"
        );
        let (reserved_moved, qty_moved): (i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(reserved_delta), 0)::bigint,
                    COALESCE(SUM(qty_delta), 0)::bigint
               FROM stock_movements
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(warehouse_id)
        .bind(sku_id)
        .fetch_one(&pool)
        .await
        .expect("读混合并发流水");
        assert_eq!(
            reserved_moved, expected_reserved,
            "SKU {label} 锁定流水合计必须等于余额预留"
        );
        assert_eq!(
            qty_moved,
            expected_on_hand - if label == "A" { 12 } else { 8 },
            "SKU {label} 出库流水必须与在手变化一致"
        );
    }

    // 还原店铺开关，避免影响其它用例（默认 online 关闭）。
    sqlx::query("UPDATE shop_settings SET online_pay_enabled = false WHERE id = 1")
        .execute(&pool)
        .await
        .expect("还原在线支付开关");

    pool.close().await;
}
