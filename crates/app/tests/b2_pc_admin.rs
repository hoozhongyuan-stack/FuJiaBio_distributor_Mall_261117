//! B2 PC 后台返工真库用例（fail-closed：未设置 B2B_TEST_DATABASE_URL 时显式 panic）。
//!
//! 运行方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test b2_pc_admin -- --include-ignored --nocapture
//! ```
//!
//! 覆盖：
//! 1) 批量上下架幂等与部分成功（同键重放审计计数不变、同键改 body 409、201 条 422、重复 id 拒收）；
//! 2) 分类删除 409 双分支（有子分类 / 被商品引用）+ 财务 amount 成本双条件 null 化；
//! 3) 销售收款 net_total_cent 与客户对账 net_paid_cent 相等；
//! 4) 商品 PUT 价格旁路收回（仅 catalog.edit 改价/清空等级价被拒）；
//! 5) 批量上下架并发请求不占死小连接池。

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
use sqlx::{PgPool, Row};
use tower::ServiceExt;

const PASSWORD: &str = "B2-PC-ADMIN-pass";

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn run_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{nanos}{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

fn chrome_bin() -> String {
    if let Ok(bin) = std::env::var("CHROME_BIN") {
        if !bin.trim().is_empty() {
            return bin;
        }
    }
    for candidate in [
        "/opt/google/chrome/chrome",
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
        "/usr/local/bin/chromium",
    ] {
        if std::path::Path::new(candidate).exists() {
            return candidate.to_owned();
        }
    }
    panic!("未找到 Chrome，可设置 CHROME_BIN 指向可执行文件");
}

fn dom_attr(dom: &str, name: &str) -> String {
    let needle = format!("{name}=\"");
    let start = dom
        .find(&needle)
        .map(|index| index + needle.len())
        .unwrap_or_else(|| panic!("Chrome 输出缺少属性 {name}：{dom}"));
    let end = dom[start..]
        .find('"')
        .map(|index| start + index)
        .unwrap_or_else(|| panic!("Chrome 属性 {name} 未闭合：{dom}"));
    dom[start..end].to_owned()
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
    idempotency_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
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

async fn get_text(router: &Router, uri: &str, token: Option<&str>) -> (StatusCode, String) {
    let mut builder = Request::builder().method(Method::GET).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::empty()).expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由可用");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

async fn build_router(url: &str, max_connections: u32) -> (Arc<PgAdapter>, Router) {
    let adapter = Arc::new(
        PgAdapter::connect(url, max_connections)
            .await
            .expect("连接适配器"),
    );
    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    (adapter, b2b_app::build_router(state))
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: &[&str],
    can_view_cost: bool,
) -> (i64, i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, $3, NULL) RETURNING id",
    )
    .bind(format!("B2-group-{tag}-{suffix}"))
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("b2_{tag}_{suffix}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b2_staff_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!(
        "B2ST{tag}{}",
        &suffix[suffix.len().saturating_sub(10)..]
    ))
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
    (user_id, identity_id, login_name)
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let (status, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn seed_category(pool: &PgPool, name: &str, parent_id: Option<i64>) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO categories (name, parent_id, sort_no, hidden)
         VALUES ($1, $2, 0, false) RETURNING id",
    )
    .bind(name)
    .bind(parent_id)
    .fetch_one(pool)
    .await
    .expect("种分类")
}

async fn seed_product(
    pool: &PgPool,
    code: &str,
    name: &str,
    category_id: i64,
    status: &str,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(code)
    .bind(name)
    .bind(category_id)
    .bind(status)
    .fetch_one(pool)
    .await
    .expect("种商品")
}

async fn seed_product_with_price(
    pool: &PgPool,
    suffix: &str,
    category_id: i64,
) -> (i64, i64, i64, i64) {
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("B2-level-{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户等级");
    let product_id = seed_product(
        pool,
        &format!("B2-P-{suffix}"),
        &format!("B2 商品 {suffix}"),
        category_id,
        "on",
    )
    .await;
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, base_unit, status)
         VALUES ($1, $2, '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("B2-SKU-{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种 SKU");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units
           (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
         VALUES ($1, '瓶', 1, 1000, 1, true, 'on') RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("种销售单位");
    sqlx::query(
        "INSERT INTO sku_level_prices (sku_unit_id, level_id, amount_cent, coupon_allowed)
         VALUES ($1, $2, 900, true)",
    )
    .bind(unit_id)
    .bind(level_id)
    .execute(pool)
    .await
    .expect("种等级价");
    (product_id, sku_id, unit_id, level_id)
}

async fn seed_warehouse(pool: &PgPool, code: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, address, manager, phone, status, is_default)
         VALUES ($1, $1, '', '', '', 'active', false) RETURNING id",
    )
    .bind(code)
    .fetch_one(pool)
    .await
    .expect("种仓库")
}

async fn seed_customer_with_order(pool: &PgPool, suffix: &str, warehouse_id: i64) -> (i64, i64) {
    let openid = format!("b2_cust_{suffix}");
    let phone = format!("138{}", &suffix[suffix.len().saturating_sub(8)..]);
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(&openid)
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B2CU{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status)
         VALUES ($1, $2, $3, 'approved') RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("B2 客户 {suffix}"))
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种客户");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, acting_user_id, channel, warehouse_id,
            goods_amount_cent, discount_cent, payable_cent, price_snapshot, expires_at)
         VALUES ($1, $2, 'self', $3, 10000, 0, 10000, '{}'::jsonb, now() + interval '1 hour')
         RETURNING id",
    )
    .bind(customer_id)
    .bind(user_id)
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, discount_cent, payable_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', 'completed',
                 10000, 0, 10000, '测试收货人', $6, '测试地址')
         RETURNING id",
    )
    .bind(format!("B2-ORD-{suffix}"))
    .bind(quote_id)
    .bind(customer_id)
    .bind(user_id)
    .bind(warehouse_id)
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种订单");
    (customer_id, order_id)
}

async fn seed_courier(pool: &PgPool, suffix: &str) -> i64 {
    let phone = format!("139{}", &suffix[suffix.len().saturating_sub(8)..]);
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("b2_courier_{suffix}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B2CO{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("B2配送员{suffix}"))
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种配送员档案")
}

async fn cleanup(pool: &PgPool, suffix: &str) {
    let like = format!("%{suffix}%");
    for sql in [
        "DELETE FROM transfer_variances WHERE transfer_id IN
           (SELECT id FROM transfers WHERE transfer_no LIKE $1)",
        "DELETE FROM transfer_items WHERE transfer_id IN
           (SELECT id FROM transfers WHERE transfer_no LIKE $1)",
        "DELETE FROM transfers WHERE transfer_no LIKE $1",
        "DELETE FROM cash_ledger_entries WHERE event_key LIKE $1 OR note LIKE $1",
        "DELETE FROM order_items WHERE order_id IN
           (SELECT o.id FROM orders o JOIN customers c ON c.id = o.customer_id
             WHERE c.phone LIKE $1 OR c.company_name LIKE $1)",
        "DELETE FROM paper_receipts WHERE note_id IN
           (SELECT id FROM delivery_notes WHERE note_no LIKE $1)",
        "DELETE FROM delivery_notes WHERE note_no LIKE $1",
        "DELETE FROM delivery_tasks WHERE task_no LIKE $1",
        "DELETE FROM orders WHERE order_no LIKE $1",
        "DELETE FROM quotes WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1 OR company_name LIKE $1)",
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN
           (SELECT su.id FROM sku_units su JOIN skus s ON s.id = su.sku_id WHERE s.code LIKE $1)",
        "DELETE FROM sku_level_prices WHERE level_id IN
           (SELECT id FROM customer_levels WHERE name LIKE $1)",
        "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM skus WHERE code LIKE $1",
        "DELETE FROM products WHERE code LIKE $1",
        "DELETE FROM categories WHERE name LIKE $1 AND parent_id IS NOT NULL",
        "DELETE FROM categories WHERE name LIKE $1",
        "DELETE FROM customer_levels WHERE name LIKE $1",
        "DELETE FROM customers WHERE phone LIKE $1 OR company_name LIKE $1",
        "DELETE FROM idempotency_keys WHERE key LIKE $1",
        "DELETE FROM audit_logs WHERE after_data::text LIKE $1 OR before_data::text LIKE $1",
        "DELETE FROM sessions WHERE user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM principal_auth_version WHERE identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1 OR user_id IN
              (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1))",
        "DELETE FROM staff_credentials WHERE login_name LIKE $1",
        "DELETE FROM couriers WHERE identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1 OR user_id IN
              (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1))",
        "DELETE FROM identities WHERE code LIKE $1 OR user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM users WHERE openid LIKE $1 OR phone LIKE $1",
        "DELETE FROM permission_groups WHERE name LIKE $1",
        "DELETE FROM warehouses WHERE code LIKE $1",
        "DELETE FROM files WHERE storage_key LIKE $1",
    ] {
        let _ = sqlx::query(sql).bind(&like).execute(pool).await;
    }
}

async fn audit_count(pool: &PgPool, action: &str, object_type: &str, object_id: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = $1 AND object_type = $2 AND object_id = $3 AND result = 'ok'",
    )
    .bind(action)
    .bind(object_type)
    .bind(object_id)
    .fetch_one(pool)
    .await
    .expect("统计审计")
}

#[tokio::test]
#[ignore]
async fn batch_status_idempotency_partial_success_and_limits() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (user_id, _identity_id, login) =
        add_staff(&pool, "batch", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;

    let category_id = seed_category(&pool, &format!("B2-cat-{suffix}"), None).await;
    let p1 = seed_product(
        &pool,
        &format!("B2-P1-{suffix}"),
        "批量一",
        category_id,
        "on",
    )
    .await;
    let p2 = seed_product(
        &pool,
        &format!("B2-P2-{suffix}"),
        "批量二",
        category_id,
        "off",
    )
    .await;
    let p3 = seed_product(
        &pool,
        &format!("B2-P3-{suffix}"),
        "批量三",
        category_id,
        "on",
    )
    .await;
    let missing = p3 + 9_000_000;

    // Idempotency-Key 必填。
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        None,
        Some(json!({"items": [{"product_id": p1, "status": "off"}]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺少幂等键应 422：{body}"
    );

    // 上限 200：201 条 422。
    let over_limit: Vec<Value> = (0..201)
        .map(|index| json!({"product_id": 50_000_000 + index, "status": "off"}))
        .collect();
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&format!("b2-over-{suffix}")),
        Some(json!({"items": over_limit})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "201 条应 422：{body}"
    );

    // 同批重复 product_id 拒收。
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&format!("b2-dup-{suffix}")),
        Some(json!({"items": [
            {"product_id": p1, "status": "off"},
            {"product_id": p1, "status": "on"}
        ]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重复商品应 422：{body}"
    );

    let key = format!("b2-main-{suffix}");
    let body = json!({"items": [
        {"product_id": p1, "status": "off"},
        {"product_id": p2, "status": "off"},
        {"product_id": missing, "status": "off"},
        {"product_id": p3, "status": "bogus"}
    ]});
    let (status, first) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批量上下架失败：{first}");
    assert_eq!(first["total"].as_u64(), Some(4));
    assert_eq!(first["succeeded"].as_array().map(Vec::len), Some(2));
    let failed = first["failed"].as_array().expect("failed 数组");
    assert_eq!(failed.len(), 2, "部分失败：{failed:?}");
    let missing_failure = failed
        .iter()
        .find(|item| item["product_id"].as_i64() == Some(missing))
        .expect("不存在商品进入 failed");
    assert_eq!(missing_failure["code"], "NOT_FOUND");
    let invalid_failure = failed
        .iter()
        .find(|item| item["product_id"].as_i64() == Some(p3))
        .expect("非法状态进入 failed");
    assert_eq!(invalid_failure["code"], "VALIDATION_FAILED");
    let reason = invalid_failure["reason"].as_str().unwrap_or("");
    assert!(
        reason.contains("status") && !reason.contains("Internal"),
        "Validation reason 应给准确字段说明：{reason}"
    );

    let p1_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(p1)
        .fetch_one(&pool)
        .await
        .unwrap();
    let p3_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(p3)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(p1_status, "off");
    assert_eq!(p3_status, "on");

    // 状态未变化短路：p2 原本 off，不写 status_changed 审计；p1 写 1 条；p3 非法不写。
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p2).await,
        0
    );
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p3).await,
        0
    );

    let batch_audit_count = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs
              WHERE action = 'catalog.product.batch_status' AND actor_user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("统计整批审计")
    };
    assert_eq!(batch_audit_count().await, 1);
    let batch_row = sqlx::query(
        "SELECT after_data FROM audit_logs
          WHERE action = 'catalog.product.batch_status' AND actor_user_id = $1
          ORDER BY id DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .expect("读取整批审计");
    let after_data: Value = batch_row.try_get("after_data").expect("after_data");
    assert_eq!(after_data["total"], 4);
    assert_eq!(after_data["succeeded_count"], 2);
    assert_eq!(after_data["failed_count"], 2);
    assert_eq!(
        after_data["idempotency_key_sha256"].as_str().map(str::len),
        Some(64)
    );
    let failed_items = after_data["failed_items"].as_array().expect("failed_items");
    assert!(failed_items
        .iter()
        .any(|item| item["product_id"].as_i64() == Some(missing) && item["code"] == "NOT_FOUND"));

    // 同键同参重放：返回首次响应，审计计数不变（不重复执行/不重复写审计）。
    let (status, replay) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重放应 200：{replay}");
    assert_eq!(replay, first);
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p1).await,
        1
    );
    assert_eq!(batch_audit_count().await, 1);

    // 同键改 body -> 409。
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(json!({"items": [{"product_id": p1, "status": "on"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键不同参应 409：{body}");
    assert_eq!(body["code"], "IDEMPOTENCY_KEY_REUSED");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn category_delete_conflicts_and_finance_amount_cost_gate() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_cat_user, _cat_identity, cat_login) =
        add_staff(&pool, "cat", &suffix, &["catalog.edit"], false).await;
    let cat_token = staff_login(&router, &cat_login).await;

    // 分支 1：有子分类。
    let parent = seed_category(&pool, &format!("B2-parent-{suffix}"), None).await;
    let _child = seed_category(&pool, &format!("B2-child-{suffix}"), Some(parent)).await;
    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/categories/{parent}"),
        Some(&cat_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "父分类被引用应 409：{body}");
    assert_eq!(body["current_status"], "in_use");
    assert_eq!(body["allowed_actions"], json!([]));

    // 分支 2：被商品引用。
    let in_use = seed_category(&pool, &format!("B2-inuse-{suffix}"), None).await;
    let _product = seed_product(
        &pool,
        &format!("B2-CAT-P-{suffix}"),
        "占位商品",
        in_use,
        "on",
    )
    .await;
    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/categories/{in_use}"),
        Some(&cat_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "分类被商品引用应 409：{body}");
    assert_eq!(body["current_status"], "in_use");

    // 财务 amount 成本双条件：1) 有 cost.view 但 can_view_cost=false -> null；
    // 2) can_view_cost=true 但无 cost.view -> null；3) 两者同时满足 -> 非 null。
    let wh_from = seed_warehouse(&pool, &format!("B2-WF-{suffix}")).await;
    let wh_to = seed_warehouse(&pool, &format!("B2-WT-{suffix}")).await;
    let finance_cat = seed_category(&pool, &format!("B2-fincat-{suffix}"), None).await;
    let (product_id, sku_id, _unit_id, _level_id) =
        seed_product_with_price(&pool, &format!("fin-{suffix}"), finance_cat).await;
    let _ = product_id;
    let transfer_no = format!("B2-TR-{suffix}");
    let transfer_id: i64 = sqlx::query_scalar(
        "INSERT INTO transfers
           (transfer_no, from_warehouse_id, to_warehouse_id, business_date, status, out_confirmed_at)
         VALUES ($1, $2, $3, current_date, 'in_transit', now()) RETURNING id",
    )
    .bind(&transfer_no)
    .bind(wh_from)
    .bind(wh_to)
    .fetch_one(&pool)
    .await
    .expect("种调拨单");
    let item_id: i64 = sqlx::query_scalar(
        "INSERT INTO transfer_items
           (transfer_id, line_no, sku_id, qty, unit_cost, amount, qty_variance)
         VALUES ($1, 1, $2, 1, 500.00000000, 500.00000000, 1) RETURNING id",
    )
    .bind(transfer_id)
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种调拨明细");
    sqlx::query(
        "INSERT INTO transfer_variances
           (transfer_id, transfer_item_id, kind, qty, amount, reason)
         VALUES ($1, $2, 'loss', 1, 500.00000000, $3)",
    )
    .bind(transfer_id)
    .bind(item_id)
    .bind(format!("差异 {suffix}"))
    .execute(&pool)
    .await
    .expect("种差异核销");

    let (_u1, _i1, login_without_flag) = add_staff(
        &pool,
        "fin1",
        &suffix,
        &["finance.reconcile", "cost.view"],
        false,
    )
    .await;
    let token_without_flag = staff_login(&router, &login_without_flag).await;
    let (_u2, _i2, login_without_perm) =
        add_staff(&pool, "fin2", &suffix, &["finance.reconcile"], true).await;
    let token_without_perm = staff_login(&router, &login_without_perm).await;
    let (_u3, _i3, login_full) = add_staff(
        &pool,
        "fin3",
        &suffix,
        &["finance.reconcile", "cost.view"],
        true,
    )
    .await;
    let token_full = staff_login(&router, &login_full).await;

    let uri = format!("/api/v1/admin/finance/variance-register?transfer_no={transfer_no}");
    let (status, body) = call(
        &router,
        Method::GET,
        &uri,
        Some(&token_without_flag),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "财务差异列表失败：{body}");
    assert_eq!(body["meta"]["total"], 1);
    assert!(
        body["items"][0]["amount"].is_null(),
        "can_view_cost=false 时 amount 必须 null：{body}"
    );

    let (status, body) = call(
        &router,
        Method::GET,
        &uri,
        Some(&token_without_perm),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "财务差异列表失败：{body}");
    assert!(
        body["items"][0]["amount"].is_null(),
        "缺 cost.view 时 amount 必须 null：{body}"
    );

    let (status, body) = call(&router, Method::GET, &uri, Some(&token_full), None, None).await;
    assert_eq!(status, StatusCode::OK, "财务差异列表失败：{body}");
    assert_eq!(body["items"][0]["amount"], "500.00000000");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn sales_receipts_net_total_matches_customer_reconciliation_net_paid() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "recon", &suffix, &["finance.reconcile"], true).await;
    let token = staff_login(&router, &login).await;

    let warehouse_id = seed_warehouse(&pool, &format!("B2-WR-{suffix}")).await;
    let (customer_id, order_id) = seed_customer_with_order(&pool, &suffix, warehouse_id).await;

    for (kind, amount, direction, seq) in [
        ("payment", 10_000_i64, "in", "p"),
        ("remitted", -2_000_i64, "out", "t"),
        ("refund_offset", -1_000_i64, "out", "r"),
    ] {
        sqlx::query(
            "INSERT INTO cash_ledger_entries
               (subject_type, customer_id, order_id, warehouse_id, business_date,
                kind, amount_cent, direction, source_type, note, event_key)
             VALUES ('customer', $1, $2, $3, current_date, $4, $5, $6, 'manual', $7, $8)",
        )
        .bind(customer_id)
        .bind(order_id)
        .bind(warehouse_id)
        .bind(kind)
        .bind(amount)
        .bind(direction)
        .bind(format!("B2 台账 {suffix} {kind}"))
        .bind(format!("b2:{suffix}:{seq}"))
        .execute(&pool)
        .await
        .expect("种资金台账");
    }

    let (status, receipts) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/finance/sales-receipts?customer_id={customer_id}"),
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "销售收款失败：{receipts}");
    let net_total_cent = receipts["summary"]["net_total_cent"]
        .as_i64()
        .expect("net_total_cent");

    let (status, reconciliation) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/reconciliations/customers?subject_id={customer_id}"),
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户对账失败：{reconciliation}");
    let row = reconciliation["items"]
        .as_array()
        .and_then(|items| items.first())
        .expect("客户对账行");
    let net_paid_cent = row["net_paid_cent"].as_i64().expect("net_paid_cent");
    assert_eq!(
        net_total_cent, net_paid_cent,
        "销售收款与客户对账净额必须一致"
    );
    assert_eq!(net_total_cent, 11_000);

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn product_put_price_change_requires_price_edit() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_u1, _i1, login_catalog) =
        add_staff(&pool, "price1", &suffix, &["catalog.edit"], false).await;
    let token_catalog = staff_login(&router, &login_catalog).await;
    let (_u2, _i2, login_price) = add_staff(
        &pool,
        "price2",
        &suffix,
        &["catalog.edit", "price.edit"],
        false,
    )
    .await;
    let token_price = staff_login(&router, &login_price).await;

    let category_id = seed_category(&pool, &format!("B2-pricecat-{suffix}"), None).await;
    let (product_id, sku_id, unit_id, level_id) =
        seed_product_with_price(&pool, &format!("price-{suffix}"), category_id).await;
    let uri = format!("/api/v1/admin/products/{product_id}");

    let payload_with = |base_price: i64, level_amount: Option<i64>| {
        json!({
            "name": format!("B2 价格商品 {suffix}"),
            "category_id": category_id,
            "detail_html": "<p onclick=\"evil()\">ok</p><script>alert(1)</script>",
            "skus": [{
                "sku_id": sku_id,
                "base_unit": "瓶",
                "units": [{
                    "sku_unit_id": unit_id,
                    "unit_name": "瓶",
                    "factor_to_base": 1,
                    "base_price_cent": base_price,
                    "min_order_qty": 1,
                    "sellable": true,
                    "level_prices": [{
                        "level_id": level_id,
                        "amount_cent": level_amount,
                        "coupon_allowed": true
                    }]
                }]
            }]
        })
    };

    // 只有 catalog.edit 改基础价 -> 403，且价格未变。
    let (status, body) = call(
        &router,
        Method::PUT,
        &uri,
        Some(&token_catalog),
        None,
        Some(payload_with(1200, Some(900))),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 price.edit 改价应 403：{body}"
    );
    let base_price: i64 = sqlx::query_scalar("SELECT base_price_cent FROM sku_units WHERE id = $1")
        .bind(unit_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(base_price, 1000);

    // 只有 catalog.edit 清空等级价（null）-> 403，等级价行仍在。
    let (status, body) = call(
        &router,
        Method::PUT,
        &uri,
        Some(&token_catalog),
        None,
        Some(payload_with(1000, None)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 price.edit 清空等级价应 403：{body}"
    );
    let level_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sku_level_prices WHERE sku_unit_id = $1 AND level_id = $2)",
    )
    .bind(unit_id)
    .bind(level_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(level_exists);

    // 不改价：catalog.edit 可编辑；detail_html 被白名单清洗。
    let (status, body) = call(
        &router,
        Method::PUT,
        &uri,
        Some(&token_catalog),
        None,
        Some(payload_with(1000, Some(900))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "不改价应允许：{body}");
    let detail = body["detail_html"].as_str().unwrap_or("");
    assert!(detail.contains("<p>ok</p>"), "保留安全标签：{detail}");
    assert!(
        !detail.contains("onclick") && !detail.contains("script"),
        "剥离危险内容：{detail}"
    );

    // 图片键只接受校验过的公开 file_id。
    let (status, body) = call(
        &router,
        Method::PUT,
        &uri,
        Some(&token_catalog),
        None,
        Some(json!({
            "name": format!("B2 价格商品 {suffix}"),
            "category_id": category_id,
            "image_keys": ["not-a-file-id"]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法图片键应 422：{body}"
    );

    // 有 price.edit：改价成功。
    let (status, body) = call(
        &router,
        Method::PUT,
        &uri,
        Some(&token_price),
        None,
        Some(payload_with(1200, Some(900))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "有 price.edit 改价应成功：{body}");
    let base_price: i64 = sqlx::query_scalar("SELECT base_price_cent FROM sku_units WHERE id = $1")
        .bind(unit_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(base_price, 1200);

    // 有 price.edit：清空等级价成功。
    let (status, body) = call(
        &router,
        Method::PUT,
        &uri,
        Some(&token_price),
        None,
        Some(payload_with(1200, None)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "有 price.edit 清空等级价应成功：{body}"
    );
    let level_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sku_level_prices WHERE sku_unit_id = $1 AND level_id = $2)",
    )
    .bind(unit_id)
    .bind(level_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!level_exists, "等级价应被清空");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn audit_view_bootstrap_staff_gating_and_log_redaction() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    // 引导账号：同时持有 admin.identity + admin.permission，自身不持有 audit.view。
    let (bootstrap_user, _bootstrap_identity, bootstrap_login) = add_staff(
        &pool,
        "boot",
        &suffix,
        &["admin.identity", "admin.permission"],
        false,
    )
    .await;
    let bootstrap_token = staff_login(&router, &bootstrap_login).await;

    let (_target_user, _target_identity, target_login) =
        add_staff(&pool, "audtgt", &suffix, &[], false).await;
    let target_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&target_login)
            .fetch_one(&pool)
            .await
            .expect("取目标组");
    let target_token = staff_login(&router, &target_login).await;

    // 未授予 audit.view 时 403。
    let (status, _) = call(
        &router,
        Method::GET,
        "/api/v1/admin/audit-logs",
        Some(&target_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 引导账号向非本组 Staff 目标组受控授予 audit.view。
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group_id}/permissions"),
        Some(&bootstrap_token),
        None,
        Some(json!({"permissions": ["audit.view"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "引导账号首次授予 audit.view 失败：{body}"
    );
    // 授权变更 bump auth_version：旧会话失效，必须重新登录。
    let target_token = staff_login(&router, &target_login).await;

    // 含非 Staff 身份的组禁止授予 audit.view。
    let (_ns_user, ns_identity, ns_login) = add_staff(&pool, "audns", &suffix, &[], false).await;
    let ns_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&ns_login)
            .fetch_one(&pool)
            .await
            .expect("取非 Staff 组");
    sqlx::query("UPDATE identities SET kind = 'salesperson' WHERE id = $1")
        .bind(ns_identity)
        .execute(&pool)
        .await
        .expect("改非 Staff 身份");
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{ns_group_id}/permissions"),
        Some(&bootstrap_token),
        None,
        Some(json!({"permissions": ["audit.view"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "非 Staff 组不得授予 audit.view：{body}"
    );

    // 读取日志：列表默认不返回 before_data/after_data，详情脱敏 PII/密钥并 null 化成本字段。
    let action = format!("b2.test.audit.{suffix}");
    let audit_id: i64 = sqlx::query_scalar(
        "INSERT INTO audit_logs
           (actor_user_id, actor_identity, action, object_type, object_id,
            before_data, after_data, result, request_id)
         VALUES ($1, 'staff:test', $2, 'test', 1,
                 $3::jsonb, $4::jsonb, 'ok', $5)
         RETURNING id",
    )
    .bind(bootstrap_user)
    .bind(&action)
    .bind(json!([{"phone": "13912345678"}]).to_string())
    .bind(
        json!({
            "phone": "13800138000",
            "payment_account": "6222020200001234567",
            "api_key": "k",
            "unit_cost_cent": 123,
            "amount_cent": 999
        })
        .to_string(),
    )
    .bind(format!("b2-req-{suffix}"))
    .fetch_one(&pool)
    .await
    .expect("种日志");

    let (status, list) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs?action={action}"),
        Some(&target_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "操作日志列表失败：{list}");
    let row = &list["items"][0];
    assert!(
        row.get("before_data").is_none(),
        "列表不应返回 before_data：{row}"
    );
    assert!(
        row.get("after_data").is_none(),
        "列表不应返回 after_data：{row}"
    );

    let (status, detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/admin/audit-logs/{audit_id}"),
        Some(&target_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "操作日志详情失败：{detail}");
    assert_eq!(detail["after_data"]["phone"], "138****8000");
    assert_eq!(detail["after_data"]["payment_account"], "****4567");
    assert_eq!(detail["after_data"]["api_key"], "***");
    assert!(
        detail["after_data"]["unit_cost_cent"].is_null(),
        "成本字段置 null：{detail}"
    );
    assert_eq!(detail["after_data"]["amount_cent"], 999);
    assert_eq!(detail["before_data"][0]["phone"], "139****5678");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn batch_status_concurrent_requests_do_not_starve_small_pool() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    // 小连接池（2）：旧模型外层事务横跨逐条子事务会占满连接池导致池超时。
    let (_adapter, router) = build_router(&url, 2).await;

    let (_user_id, _identity_id, login) = add_staff(
        &pool,
        "pool",
        &suffix,
        &["catalog.edit", "catalog.view"],
        false,
    )
    .await;
    let token = staff_login(&router, &login).await;

    let category_id = seed_category(&pool, &format!("B2-poolcat-{suffix}"), None).await;
    let mut product_ids = Vec::new();
    // 24 个请求各 3 个商品，初始状态 on/off 混排；目标状态与初始相反，保证每批同时覆盖上线与下线。
    for index in 0..72 {
        let initial = if index % 2 == 0 { "on" } else { "off" };
        product_ids.push(
            seed_product(
                &pool,
                &format!("B2-POOL-{suffix}-{index}"),
                &format!("并发商品 {index}"),
                category_id,
                initial,
            )
            .await,
        );
    }

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let background_error: Arc<std::sync::Mutex<Option<String>>> =
        Arc::new(std::sync::Mutex::new(None));
    let background_reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut readers = Vec::new();
    for _ in 0..4 {
        let router = router.clone();
        let token = token.clone();
        let stop = Arc::clone(&stop);
        let background_error = Arc::clone(&background_error);
        let background_reads = Arc::clone(&background_reads);
        readers.push(tokio::spawn(async move {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let (status, body) = call(
                    &router,
                    Method::GET,
                    "/api/v1/admin/products?page=1&page_size=10",
                    Some(&token),
                    None,
                    None,
                )
                .await;
                background_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if status != StatusCode::OK {
                    *background_error.lock().expect("锁") =
                        Some(format!("背景普通读失败 {status}: {body}"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }));
    }

    let mut handles = Vec::new();
    for index in 0..24 {
        let router = router.clone();
        let token = token.clone();
        let key = format!("b2-pool-{suffix}-{index}");
        let items: Vec<Value> = (0..3)
            .map(|offset| {
                let position = index * 3 + offset;
                let target = if position % 2 == 0 { "off" } else { "on" };
                json!({"product_id": product_ids[position], "status": target})
            })
            .collect();
        handles.push(tokio::spawn(async move {
            call(
                &router,
                Method::POST,
                "/api/v1/admin/products/batch-status",
                Some(&token),
                Some(&key),
                Some(json!({"items": items})),
            )
            .await
        }));
    }
    let results = tokio::time::timeout(Duration::from_secs(40), async {
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.await.expect("并发任务完成"));
        }
        results
    })
    .await
    .expect("24 个不同键并发批量请求必须在连接池不占死的情况下快速完成");
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for reader in readers {
        reader.await.expect("背景读任务完成");
    }
    assert!(
        background_error.lock().expect("锁").is_none(),
        "背景普通读不得被批量请求饿死：{:?}",
        background_error.lock().expect("锁")
    );
    assert!(
        background_reads.load(std::sync::atomic::Ordering::Relaxed) > 0,
        "背景普通读必须实际执行"
    );
    for (status, body) in results {
        assert_eq!(status, StatusCode::OK, "并发批量请求不应池超时：{body}");
        assert_eq!(body["total"], 3);
        assert_eq!(body["failed"].as_array().map(Vec::len), Some(0));
    }
    for index in 0..24 {
        let key = format!("b2-pool-{suffix}-{index}");
        let has_24 = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM idempotency_keys WHERE key = $1 AND response_code = 200",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查幂等响应");
        assert_eq!(has_24, 1, "24 个不同键都应有 200 响应记录：{key}");
    }

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_detail_html_single_sanitize_url_and_tag_stack_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "detail", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-detailcat-{suffix}"), None).await;
    let png_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ($1, 'public', 'image/png', 10, 'x') RETURNING id",
    )
    .bind(format!("b2-detail-{suffix}.png"))
    .fetch_one(&pool)
    .await
    .expect("种图片文件");

    let input = format!(
        r#"<p>A & B &amp; C &lt;tag&gt; 1 < 2 > 0</p><div><p>open</p></div><a href="/\evil.example/x">bad</a><a href="&#47;&#47;evil.example/slash">bad2</a><a href="&sol;&sol;evil.example/sol">bad3</a><a href="&#92;evil.example/bs">bad4</a><a href="&bsol;evil.example/bsol">bad5</a><a href="https://ok.example/?a=1&amp;b=2">ok</a><img src="https://evil.example/x.png"><img src="/api/v1/files/{png_id}" alt="a &amp; b"><div><p>tail"#
    );
    let expected = format!(
        "<p>A &amp; B &amp; C &lt;tag&gt; 1 &lt; 2 &gt; 0</p><div><p>open</p></div><a rel=\"noopener noreferrer\">bad</a><a rel=\"noopener noreferrer\">bad2</a><a rel=\"noopener noreferrer\">bad3</a><a rel=\"noopener noreferrer\">bad4</a><a rel=\"noopener noreferrer\">bad5</a><a href=\"https://ok.example/?a=1&amp;b=2\" rel=\"noopener noreferrer\">ok</a><img src=\"/api/v1/files/{png_id}\" alt=\"a &amp; b\"><div><p>tail</p></div>"
    );

    let (status, created) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&token),
        None,
        Some(json!({
            "code": format!("B2-DET-{suffix}"),
            "name": "详情清洗真库",
            "category_id": category_id,
            "status": "on",
            "detail_html": input,
            "image_keys": [png_id.to_string()],
            "skus": [{
                "code": format!("B2-DETSKU-{suffix}"),
                "spec_text": "1L",
                "base_unit": "瓶",
                "weight_kg": 0.5,
                "units": [{
                    "unit_name": "瓶",
                    "factor_to_base": 1,
                    "base_price_cent": 1000,
                    "min_order_qty": 1
                }]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建商品失败：{created}");
    let product_id = created["product_id"].as_i64().expect("product_id");

    let stored: String = sqlx::query_scalar("SELECT detail_html FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品详情");
    assert_eq!(stored, expected, "写入侧只清洗一次并保留实体/补齐标签");
    assert!(!stored.contains("evil.example"), "危险 URL 必须剔除");
    assert!(!stored.contains("&amp;amp;"), "不得双重转义");

    let (status, detail) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "公开详情失败：{detail}");
    assert_eq!(
        detail["detail_html"], expected,
        "公开详情不得再次清洗/二次转义"
    );
    assert!(!detail.to_string().contains("&amp;amp;"));

    // 读侧安全兜底：直接注入库内脏行（绕过写侧清洗），公开详情不得匿名直出脚本/事件/危险协议，
    // 同时不改写原文（库内仍是脏行，安全原文不被二次转义）。
    let dirty = r#"<p>安全原文 &amp; 保留</p><script>alert('stored-xss')</script><img src="javascript:alert(1)" onerror="evil()"><a href="java&#115;cript:alert(1)">bad</a><a href="/ok">fine</a>"#;
    sqlx::query("UPDATE products SET detail_html = $2 WHERE id = $1")
        .bind(product_id)
        .bind(dirty)
        .execute(&pool)
        .await
        .expect("注入库内脏行");
    let (status, public_dirty) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "匿名公开详情失败：{public_dirty}");
    let rendered = public_dirty["detail_html"].as_str().unwrap_or("");
    assert!(!rendered.to_ascii_lowercase().contains("<script"));
    assert!(!rendered.contains("stored-xss"));
    assert!(!rendered.contains("onerror"));
    assert!(!rendered.to_ascii_lowercase().contains("javascript:"));
    assert!(
        rendered.contains("<p>安全原文 &amp; 保留</p>"),
        "安全原文不得改写：{rendered}"
    );
    assert!(rendered.contains("href=\"/ok\""));
    let still_dirty: String = sqlx::query_scalar("SELECT detail_html FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查原文");
    assert_eq!(still_dirty, dirty, "读侧兜底不得回写改写库内原文");

    cleanup(&pool, &suffix).await;
}

/// P2-1：客户对账列表分页真库断言——`page=2` 的 OFFSET 与 SQL 绑定、跨页行集必须一致
/// （`list_customer_reconciliation` 同时服务列表端点与异步导出 worker，不能只靠 helper 单测）。
#[tokio::test]
#[ignore]
async fn customer_reconciliation_list_page_two_offset_and_cross_page_rows_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "reconpage", &suffix, &["finance.reconcile"], true).await;
    let token = staff_login(&router, &login).await;
    let warehouse_id = seed_warehouse(&pool, &format!("B2-RPW-{suffix}")).await;
    let (customer_id, _first_order_id) =
        seed_customer_with_order(&pool, &suffix, warehouse_id).await;
    let customer_user_id: i64 = sqlx::query_scalar(
        "SELECT i.user_id FROM customers c JOIN identities i ON i.id = c.identity_id WHERE c.id = $1",
    )
    .bind(customer_id)
    .fetch_one(&pool)
    .await
    .expect("客户用户 id");

    // 造 1002 笔订单 + 台账：列表 page_size 归一化上限为 100，page=2 必须按 100 偏移（100 行），
    // 末页 page=11 剩 2 行；同时验证 page_size=1000 被夹到 100 后 row 集仍与 OFFSET=100 口径一致。
    sqlx::query(
        r#"
        WITH q AS (
            INSERT INTO quotes
              (customer_id, acting_user_id, channel, warehouse_id,
               goods_amount_cent, discount_cent, payable_cent, price_snapshot, expires_at)
            SELECT $1, $2, 'self', $3, 10000, 0, 10000, '{}'::jsonb, now() + interval '1 hour'
              FROM generate_series(1, 1002)
            RETURNING id
        ), qn AS (
            SELECT id, row_number() OVER (ORDER BY id) AS rn FROM q
        ), o AS (
            INSERT INTO orders
              (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
               payment_method, status, goods_amount_cent, discount_cent, payable_cent,
               receiver, receiver_phone, receiver_address)
            SELECT 'B2-EXP-' || $4 || '-' || lpad(rn::text, 4, '0'),
                   qn.id, $1, $2, 'self', $3, 'online', 'completed',
                   10000, 0, 10000, '批量收货人', '13800000000', '批量地址'
              FROM qn
            RETURNING id, order_no
        )
        INSERT INTO cash_ledger_entries
          (subject_type, customer_id, order_id, warehouse_id, business_date,
           kind, amount_cent, direction, source_type, note, event_key)
        SELECT 'customer', $1, o.id, $3, current_date, 'payment', 10000, 'in',
               'manual', 'B2 exp ' || $4, 'b2exp:' || $4 || ':' || o.order_no
          FROM o
        "#,
    )
    .bind(customer_id)
    .bind(customer_user_id)
    .bind(warehouse_id)
    .bind(&suffix)
    .execute(&pool)
    .await
    .expect("批量种订单与台账");

    let event_like = format!("b2exp:{suffix}:%");
    let mut page2_expected: Vec<i64> = Vec::new();
    let mut seen_ids: Vec<i64> = Vec::new();
    for (page, offset, expected_len) in [(1_i64, 0_i64, 100_usize), (2, 100, 100), (11, 1000, 2)] {
        let expected_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT o.id FROM cash_ledger_entries e JOIN orders o ON o.id = e.order_id
              WHERE e.customer_id = $1 AND e.event_key LIKE $2
              ORDER BY o.id DESC LIMIT $3 OFFSET $4",
        )
        .bind(customer_id)
        .bind(&event_like)
        .bind(100_i64)
        .bind(offset)
        .fetch_all(&pool)
        .await
        .expect("直查列表分页期望 id");
        assert_eq!(expected_ids.len(), expected_len, "直查 page={page} 行数");

        let (status, body) = call(
            &router,
            Method::GET,
            &format!(
                "/api/v1/admin/reconciliations/customers?subject_id={customer_id}&page={page}&page_size=100"
            ),
            Some(&token),
            None,
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "客户对账列表 page={page} 失败：{body}"
        );
        assert_eq!(body["page"]["page"].as_i64(), Some(page));
        assert_eq!(body["page"]["page_size"].as_i64(), Some(100));
        assert_eq!(body["page"]["total"].as_i64(), Some(1002));
        let actual_ids: Vec<i64> = body["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["order_id"].as_i64().expect("order_id"))
            .collect();
        assert_eq!(
            actual_ids, expected_ids,
            "page={page} 行集必须与 SQL LIMIT 100/OFFSET 一致"
        );
        if page == 2 {
            page2_expected = expected_ids;
        }
        seen_ids.extend(actual_ids);
    }
    seen_ids.sort_unstable();
    seen_ids.dedup();
    assert_eq!(seen_ids.len(), 202, "跨页行集不得重复或遗漏");

    // 旧导出 URL 口径回归：列表收到 page_size=1000 会归一化到上限 100，
    // OFFSET 必须按归一化后的 100 计算（若误按 1000 偏移只会返回 2 行）。
    let (status, body) = call(
        &router,
        Method::GET,
        &format!(
            "/api/v1/admin/reconciliations/customers?subject_id={customer_id}&page=2&page_size=1000"
        ),
        Some(&token),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "客户对账 page_size=1000 失败：{body}"
    );
    assert_eq!(body["page"]["page"].as_i64(), Some(2));
    assert_eq!(body["page"]["page_size"].as_i64(), Some(100));
    assert_eq!(body["page"]["total"].as_i64(), Some(1002));
    let actual_ids: Vec<i64> = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["order_id"].as_i64().expect("order_id"))
        .collect();
    assert_eq!(
        actual_ids, page2_expected,
        "page_size=1000 归一化为 100 后，page=2 必须按 100 偏移"
    );

    cleanup(&pool, &suffix).await;
}

/// B6 下线收口：三个旧同步导出端点净删除（有权限也 404）；两个 P1-1 保留端点仍 200。
#[tokio::test]
#[ignore]
async fn b6_removed_sync_exports_are_404_and_retained_exports_work_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) = add_staff(
        &pool,
        "export",
        &suffix,
        &[
            "finance.reconcile",
            "export.execute",
            "commission.settle",
            "delivery_fee.settle",
        ],
        true,
    )
    .await;
    let token = staff_login(&router, &login).await;

    for uri in [
        "/api/v1/admin/orders/export",
        "/api/v1/admin/reconciliations/customers/export",
        "/api/v1/admin/reconciliations/suppliers/export",
    ] {
        let (status, body) = get_text(&router, uri, Some(&token)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "B6 已下线 {uri} 必须 404：{body}"
        );
    }
    for uri in [
        "/api/v1/admin/commission/settlements/export",
        "/api/v1/admin/delivery-fee/settlements/export",
    ] {
        let (status, csv) = get_text(&router, uri, Some(&token)).await;
        assert_eq!(status, StatusCode::OK, "P1-1 保留的 {uri} 应 200：{csv}");
        assert!(
            csv.starts_with("settlement_no,subject_id,period_start,period_end,status"),
            "{uri} CSV 表头不符：{csv}"
        );
    }

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_7_image_keys_reject_pdf_and_dedupe_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, _identity_id, login) =
        add_staff(&pool, "imgkey", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-imgcat-{suffix}"), None).await;

    let png_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ($1, 'public', 'image/png', 10, 'x') RETURNING id",
    )
    .bind(format!("b2-img-{suffix}.png"))
    .fetch_one(&pool)
    .await
    .expect("种 PNG");
    let pdf_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ($1, 'public', 'application/pdf', 10, 'x') RETURNING id",
    )
    .bind(format!("b2-img-{suffix}.pdf"))
    .fetch_one(&pool)
    .await
    .expect("种 PDF");

    let product_body = |key: i64| {
        json!({
            "code": format!("B2-IMG-{suffix}"),
            "name": "图片键校验",
            "category_id": category_id,
            "status": "on",
            "image_keys": [key.to_string()],
            "skus": [{
                "code": format!("B2-IMGSKU-{suffix}"),
                "spec_text": "1L",
                "base_unit": "瓶",
                "weight_kg": 0.5,
                "units": [{
                    "unit_name": "瓶",
                    "factor_to_base": 1,
                    "base_price_cent": 1000,
                    "min_order_qty": 1
                }]
            }]
        })
    };
    let (status, rejected) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&token),
        None,
        Some(product_body(pdf_id)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "公开 PDF 不得作为商品图片落库：{rejected}"
    );
    assert_eq!(rejected["code"], "VALIDATION_FAILED");
    let pdf_products: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM products WHERE code = $1 AND image_keys @> ARRAY[$2::text]",
    )
    .bind(format!("B2-IMG-{suffix}"))
    .bind(pdf_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("直查 PDF 是否落库");
    assert_eq!(pdf_products, 0, "被拒 PDF 不得落库");

    let mut body = product_body(png_id);
    body["image_keys"] = json!([png_id.to_string(), png_id.to_string()]);
    let (status, created) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&token),
        None,
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "PNG 图片键应通过：{created}");
    let product_id = created["product_id"].as_i64().expect("product_id");
    let stored: Vec<String> = sqlx::query_scalar("SELECT image_keys FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查 image_keys");
    assert_eq!(stored, vec![png_id.to_string()], "image_keys 必须去重");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_6_batch_5xx_releases_placeholder_and_retry_succeeds_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, _identity_id, login) =
        add_staff(&pool, "release", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-relcat-{suffix}"), None).await;
    let product_id = seed_product(
        &pool,
        &format!("B2-REL-{suffix}"),
        "释放路径商品",
        category_id,
        "on",
    )
    .await;

    // 通过测试库注入一条损坏数据（image_keys 含 NULL），使生产读路径解码失败返回 500。
    sqlx::query("UPDATE products SET image_keys = ARRAY[NULL]::text[] WHERE id = $1")
        .bind(product_id)
        .execute(&pool)
        .await
        .expect("注入损坏字段");
    let key = format!("b2-release-{suffix}");
    let body = json!({"items": [{"product_id": product_id, "status": "off"}]});
    let (status, failed) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "应触发 5xx：{failed}"
    );
    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查占位");
    assert_eq!(leaked, 0, "5xx 释放路径必须把幂等占位删除并提交");

    // 修复数据后同键重试应直接成功，而不是永远 409 processing。
    sqlx::query("UPDATE products SET image_keys = '{}'::text[] WHERE id = $1")
        .bind(product_id)
        .execute(&pool)
        .await
        .expect("修复字段");
    let (status, retried) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "释放后同键重试应成功：{retried}");
    assert_eq!(retried["succeeded"].as_array().map(Vec::len), Some(1));
    let stored_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品状态");
    assert_eq!(stored_status, "off");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_6_idempotency_short_lease_processing_conflict_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, _identity_id, login) =
        add_staff(&pool, "lease", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-leascat-{suffix}"), None).await;
    let product_id = seed_product(
        &pool,
        &format!("B2-LEASE-{suffix}"),
        "租约商品",
        category_id,
        "on",
    )
    .await;

    // 另开连接锁住商品行，让首个批量请求在 item 更新上等待，形成真实处理窗口。
    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM products WHERE id = $1 FOR UPDATE")
        .bind(product_id)
        .execute(&mut *lock_tx)
        .await
        .expect("锁商品行");

    let key = format!("b2-lease-{suffix}");
    let body = json!({"items": [{"product_id": product_id, "status": "off"}]});
    let first = {
        let router = router.clone();
        let token = token.clone();
        let key = key.clone();
        let body = body.clone();
        tokio::spawn(async move {
            call(
                &router,
                Method::POST,
                "/api/v1/admin/products/batch-status",
                Some(&token),
                Some(&key),
                Some(body),
            )
            .await
        })
    };
    let mut claimed = false;
    for _ in 0..200 {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM idempotency_keys WHERE key = $1 AND response_code IS NULL",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查未完成占位");
        if count > 0 {
            claimed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(claimed, "首个请求必须在处理窗口内落库短租约占位");

    let (lease_seconds, response_code): (f64, Option<i32>) = sqlx::query_as(
        "SELECT extract(epoch FROM (expires_at - created_at))::float8, response_code
           FROM idempotency_keys WHERE key = $1",
    )
    .bind(&key)
    .fetch_one(&pool)
    .await
    .expect("直查租约");
    assert!(response_code.is_none());
    assert!(
        lease_seconds > 50.0 && lease_seconds <= 60.5,
        "未完成占位必须是 60s 短租约（覆盖 30s 单条上限）而不是 7 天：{lease_seconds}s"
    );

    // 并发同键返回 409 processing + allowed_actions=["retry"]，不能误判为幂等键复用。
    let (status, concurrent) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "并发同键必须 409：{concurrent}"
    );
    assert_eq!(concurrent["code"], "STATE_CONFLICT");
    assert_eq!(concurrent["current_status"], "processing");
    assert_eq!(concurrent["allowed_actions"], json!(["retry"]));

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, done) = first.await.expect("首个请求完成");
    assert_eq!(status, StatusCode::OK, "首请求完成后应 200：{done}");
    assert_eq!(
        done["succeeded"].as_array().map(Vec::len),
        Some(1),
        "首请求必须真正成功一条：{done}"
    );
    assert_eq!(done["failed"].as_array().map(Vec::len), Some(0));
    let changed_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品状态");
    assert_eq!(
        changed_status, "off",
        "不能只断言首请求 200，至少要确认状态真实变更"
    );
    let (stored_code, remaining_seconds): (i32, f64) = sqlx::query_as(
        "SELECT response_code, extract(epoch FROM (expires_at - now()))::float8
           FROM idempotency_keys WHERE key = $1",
    )
    .bind(&key)
    .fetch_one(&pool)
    .await
    .expect("直查回填后的保留期");
    assert_eq!(stored_code, 200);
    assert!(
        remaining_seconds > 6.0 * 86_400.0,
        "回填响应后应延长为 7 天保留期：{remaining_seconds}s"
    );

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_6_expired_placeholder_is_taken_over_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, identity_id, login) =
        add_staff(&pool, "takeover", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-takecat-{suffix}"), None).await;
    let product_id = seed_product(
        &pool,
        &format!("B2-TAKE-{suffix}"),
        "租约接管商品",
        category_id,
        "on",
    )
    .await;

    // 模拟进程中断遗留的过期未完成占位（生产路径同表同字段，租约已过期）。
    let key = format!("b2-takeover-{suffix}");
    let stale_id: i64 = sqlx::query_scalar(
        "INSERT INTO idempotency_keys
           (scope, key, actor_identity_id, request_hash, expires_at)
         VALUES ('catalog.product.batch_status', $1, $2, 'stale-hash', now() - interval '1 second')
         RETURNING id",
    )
    .bind(&key)
    .bind(identity_id)
    .fetch_one(&pool)
    .await
    .expect("种过期占位");

    let (status, taken) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(json!({"items": [{"product_id": product_id, "status": "off"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "过期占位应被后续请求接管：{taken}");
    assert_eq!(taken["failed"].as_array().map(Vec::len), Some(0));

    let (new_id, response_code, retention): (i64, Option<i32>, bool) = sqlx::query_as(
        "SELECT id, response_code, expires_at > now() + interval '6 days'
           FROM idempotency_keys
          WHERE scope = 'catalog.product.batch_status' AND key = $1 AND actor_identity_id = $2",
    )
    .bind(&key)
    .bind(identity_id)
    .fetch_one(&pool)
    .await
    .expect("直查接管后的占位");
    assert_ne!(new_id, stale_id, "过期占位应被替换为新占位");
    assert_eq!(response_code, Some(200));
    assert!(retention, "回填后保留期应延长到 7 天");
    let stored_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品状态");
    assert_eq!(stored_status, "off");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_6_lease_lost_returns_controlled_conflict_without_touching_new_claim_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, identity_id, login) =
        add_staff(&pool, "lost", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-lostcat-{suffix}"), None).await;
    let product_id = seed_product(
        &pool,
        &format!("B2-LOST-{suffix}"),
        "租约丢失商品",
        category_id,
        "on",
    )
    .await;

    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM products WHERE id = $1 FOR UPDATE")
        .bind(product_id)
        .execute(&mut *lock_tx)
        .await
        .expect("锁商品行");

    let key = format!("b2-lost-{suffix}");
    let body = json!({"items": [{"product_id": product_id, "status": "off"}]});
    let first = {
        let router = router.clone();
        let token = token.clone();
        let key = key.clone();
        let body = body.clone();
        tokio::spawn(async move {
            call(
                &router,
                Method::POST,
                "/api/v1/admin/products/batch-status",
                Some(&token),
                Some(&key),
                Some(body),
            )
            .await
        })
    };
    let mut old_claim: Option<(i64, String)> = None;
    for _ in 0..200 {
        let row: Option<(i64, String)> = sqlx::query_as(
            "SELECT id, request_hash FROM idempotency_keys
              WHERE key = $1 AND response_code IS NULL",
        )
        .bind(&key)
        .fetch_optional(&pool)
        .await
        .expect("直查占位");
        if let Some(row) = row {
            old_claim = Some(row);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (claim_a, request_hash) = old_claim.expect("首个请求应已占位");

    // 模拟租约被后来者接管：旧占位行被替换为新的行 id（同键同参的新持有者）。
    sqlx::query("DELETE FROM idempotency_keys WHERE id = $1")
        .bind(claim_a)
        .execute(&pool)
        .await
        .expect("删除旧占位模拟接管");
    let claim_b: i64 = sqlx::query_scalar(
        "INSERT INTO idempotency_keys
           (scope, key, actor_identity_id, request_hash, expires_at)
         VALUES ('catalog.product.batch_status', $1, $2, $3, now() + interval '60 seconds')
         RETURNING id",
    )
    .bind(&key)
    .bind(identity_id)
    .bind(&request_hash)
    .fetch_one(&pool)
    .await
    .expect("插入新占位");
    assert_ne!(claim_a, claim_b);

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, lost) = first.await.expect("首个请求完成");
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "租约丢失必须受控 409，不得泛化 500 或 200 覆盖新占位：{lost}"
    );
    assert_eq!(lost["code"], "STATE_CONFLICT");
    assert_eq!(lost["current_status"], "processing");
    assert_eq!(lost["allowed_actions"], json!(["retry"]));

    // 新占位必须原封不动：A 的回填/释放都不得作用于 B 的行。
    let (row_id, response_code, response_body, row_count): (i64, Option<i32>, Option<Value>, i64) =
        sqlx::query_as(
            "SELECT id, response_code, response_body,
                    (SELECT count(*) FROM idempotency_keys WHERE key = $1)
               FROM idempotency_keys WHERE key = $1",
        )
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查新占位");
    assert_eq!(row_id, claim_b, "A 不得删除/替换 B 的占位行");
    assert_eq!(row_count, 1);
    assert!(
        response_code.is_none() && response_body.is_none(),
        "A 的响应绝不能写进 B 的行：code={response_code:?} body={response_body:?}"
    );

    // B 过期后同键重试可正常收敛并真实变更状态（且不产生第二行）。
    sqlx::query(
        "UPDATE idempotency_keys SET expires_at = now() - interval '1 second' WHERE id = $1",
    )
    .bind(claim_b)
    .execute(&pool)
    .await
    .expect("令 B 过期");
    let (status, retried) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "过期后同键重试应成功：{retried}");
    assert_eq!(retried["succeeded"].as_array().map(Vec::len), Some(1));
    let stored_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品状态");
    assert_eq!(stored_status, "off");
    let final_code: Option<i32> =
        sqlx::query_scalar("SELECT response_code FROM idempotency_keys WHERE key = $1")
            .bind(&key)
            .fetch_one(&pool)
            .await
            .expect("直查最终回填");
    assert_eq!(final_code, Some(200));

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_4_batch_db_lock_timeout_aborts_releases_and_returns_503_with_retry_after_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, _identity_id, login) =
        add_staff(&pool, "lock", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-lockcat-{suffix}"), None).await;
    let product_id = seed_product(
        &pool,
        &format!("B2-LOCK-{suffix}"),
        "锁超时商品",
        category_id,
        "on",
    )
    .await;

    // 外部事务锁住商品行，让批量 item 事务真实触发 55P03（lock_timeout=5s）。
    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM products WHERE id = $1 FOR UPDATE")
        .bind(product_id)
        .execute(&mut *lock_tx)
        .await
        .expect("锁商品行");

    let key = format!("b2-lock-{suffix}");
    let body = json!({"items": [{"product_id": product_id, "status": "off"}]});
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/admin/products/batch-status")
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", key.as_str())
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由可用");
    let status = response.status();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let failed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "55P03 应返回受控 503（不带 409 current_status）：{failed}"
    );
    assert_eq!(failed["code"], "DB_LOCK_TIMEOUT");
    assert_eq!(failed["retry_after_seconds"], 1);
    assert_eq!(
        retry_after.as_deref(),
        Some("1"),
        "必须带 Retry-After 响应头"
    );
    assert!(failed.get("current_status").is_none());
    assert!(failed.get("allowed_actions").is_none());

    // 不得把瞬时 DB 超时当业务失败 200 缓存进 failed[]：占位已释放，无 response_body。
    let cached: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查占位");
    assert_eq!(cached, 0, "DB 瞬时超时必须释放占位且不得缓存失败响应");
    let still_on: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品状态");
    assert_eq!(still_on, "on");

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, retried) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "锁释放后同键重试应成功：{retried}");
    assert_eq!(retried["succeeded"].as_array().map(Vec::len), Some(1));
    assert_eq!(retried["failed"].as_array().map(Vec::len), Some(0));
    let stored_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查商品状态");
    assert_eq!(stored_status, "off");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn b1_category_put_omitted_parent_and_icon_keep_previous_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let (_user_id, _identity_id, login) =
        add_staff(&pool, "catput", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let parent_id = seed_category(&pool, &format!("B2-parent-{suffix}"), None).await;

    let (status, created) = call(
        &router,
        Method::POST,
        "/api/v1/admin/categories",
        Some(&token),
        None,
        Some(json!({
            "name": format!("B2-child-{suffix}"),
            "parent_id": parent_id,
            "icon_key": "icon/leaf.png",
            "sort_no": 7,
            "hidden": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建分类失败：{created}");
    let category_id = created["category_id"].as_i64().expect("category_id");
    assert_eq!(created["parent_id"], parent_id);
    assert_eq!(created["icon_key"], "icon/leaf.png");
    assert_eq!(created["sort_no"], 7);

    // PUT 只带 name：parent_id/icon_key/sort_no/hidden 全部保留原值。
    let (status, renamed) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/categories/{category_id}"),
        Some(&token),
        None,
        Some(json!({"name": format!("B2-child-renamed-{suffix}")})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "只改名失败：{renamed}");
    assert_eq!(
        renamed["parent_id"], parent_id,
        "省略 parent_id 必须保留原父级"
    );
    assert_eq!(
        renamed["icon_key"], "icon/leaf.png",
        "省略 icon_key 必须保留原图标"
    );
    assert_eq!(renamed["sort_no"], 7);
    assert_eq!(renamed["hidden"], false);

    // PUT 只改排序/隐藏：parent_id/icon_key 仍保留。
    let (status, updated) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/categories/{category_id}"),
        Some(&token),
        None,
        Some(json!({
            "name": format!("B2-child-renamed-{suffix}"),
            "sort_no": 9,
            "hidden": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改排序失败：{updated}");
    assert_eq!(updated["parent_id"], parent_id);
    assert_eq!(updated["icon_key"], "icon/leaf.png");
    assert_eq!(updated["sort_no"], 9);
    assert_eq!(updated["hidden"], true);

    let (stored_parent, stored_icon): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT parent_id, icon_key FROM categories WHERE id = $1")
            .bind(category_id)
            .fetch_one(&pool)
            .await
            .expect("直查分类");
    assert_eq!(stored_parent, Some(parent_id));
    assert_eq!(stored_icon.as_deref(), Some("icon/leaf.png"));

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn b1_public_product_sku_count_excludes_soft_off_sku_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;
    let category_id = seed_category(&pool, &format!("B2-skunum-{suffix}"), None).await;
    let product_id = seed_product(
        &pool,
        &format!("B2-SKUNUM-{suffix}"),
        &format!("计数组商品 {suffix}"),
        category_id,
        "on",
    )
    .await;
    for (suffix2, status) in [("A", "on"), ("B", "off")] {
        let sku_id: i64 = sqlx::query_scalar(
            "INSERT INTO skus (product_id, code, base_unit, status)
             VALUES ($1, $2, '瓶', $3) RETURNING id",
        )
        .bind(product_id)
        .bind(format!("B2-SKUNUM-{suffix}-{suffix2}"))
        .bind(status)
        .fetch_one(&pool)
        .await
        .expect("种 SKU");
        sqlx::query(
            "INSERT INTO sku_units
               (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
             VALUES ($1, '瓶', 1, 1000, 1, true, $2)",
        )
        .bind(sku_id)
        .bind(status)
        .execute(&pool)
        .await
        .expect("种单位");
    }
    let (status, list) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products?keyword={suffix}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "公开列表失败：{list}");
    let item = list["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["product_id"].as_i64() == Some(product_id))
        })
        .expect("列表应包含商品");
    assert_eq!(
        item["sku_count"], 1,
        "sku_count 只计在用 SKU，不得计入软停用 SKU：{item}"
    );

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn p1_detail_html_readonly_html5_vectors_and_chrome_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "rochrome", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-rocat-{suffix}"), None).await;

    let (status, created) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products",
        Some(&token),
        None,
        Some(json!({
            "code": format!("B2-RO-{suffix}"),
            "name": "读侧兜底 Chrome 验证",
            "category_id": category_id,
            "status": "on",
            "detail_html": "<p>安全原文</p>",
            "skus": [{
                "code": format!("B2-ROSKU-{suffix}"),
                "spec_text": "1L",
                "base_unit": "瓶",
                "weight_kg": 0.5,
                "units": [{
                    "unit_name": "瓶",
                    "factor_to_base": 1,
                    "base_price_cent": 1000,
                    "min_order_qty": 1
                }]
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建商品失败：{created}");
    let product_id = created["product_id"].as_i64().expect("product_id");

    let payload = concat!(
        r#"<img/src=x/onerror="window.__b2_xss=(window.__b2_xss||0)+1">"#,
        r#"<img/src/onerror="window.__b2_xss=(window.__b2_xss||0)+1">"#,
        r#"<img/src=x/ onerror="window.__b2_xss=(window.__b2_xss||0)+1">"#,
        r#"<img src=x/ onerror="window.__b2_xss=(window.__b2_xss||0)+1">"#,
        r#"<a/href="javascript:window.__b2_xss=(window.__b2_xss||0)+1">x</a>"#,
        r#"<svg/onload="window.__b2_xss=(window.__b2_xss||0)+1"></svg>"#,
        r#"<IMG/SRC=x/ ONERROR="window.__b2_xss=(window.__b2_xss||0)+1">"#,
        r#"<SVG/ONLOAD="window.__b2_xss=(window.__b2_xss||0)+1"></SVG>"#,
        r#"<base href="https://example.com/sub/">"#,
        r#"<a id="cart-link" href="cart.html">去购物车</a>"#,
        // find_tag_end 返回 None 的 VT/NBSP 组合：不得把后续 onerror 标签原样输出。
        "<p title=\"\u{0b}><img/src/onerror=alert(1)>",
        "<p title=\"\u{00a0}><img/src/onerror=alert(1)>",
        // VT/NBSP/全角空格不是 HTML5 空白：不能误入引号态吞掉 `>`、onerror 或 base。
        "<p title=\u{0b}\"><img src=x onerror=\"window.__b2_xss=(window.__b2_xss||0)+1\">",
        "<p title=\u{00a0}\"><img src=x onerror=\"window.__b2_xss=(window.__b2_xss||0)+1\">",
        "<p title=\u{3000}\"><base href=\"https://example.com/sub/\"><a id=\"fw-cart-link\" href=\"cart.html\">去购物车</a>",
    );
    sqlx::query("UPDATE products SET detail_html = $2 WHERE id = $1")
        .bind(product_id)
        .bind(payload)
        .execute(&pool)
        .await
        .expect("注入库内脏行");

    let (status, public) = call(
        &router,
        Method::GET,
        &format!("/api/v1/products/{product_id}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "匿名公开详情失败：{public}");
    let rendered = public["detail_html"].as_str().unwrap_or("");
    assert!(
        !rendered.to_ascii_lowercase().contains("<base"),
        "base 标签必须剥掉：{rendered}"
    );
    assert!(
        !rendered.to_ascii_lowercase().contains("onload"),
        "onload 必须剥掉：{rendered}"
    );
    assert!(
        rendered.contains(r#"<a id="cart-link" href="cart.html">去购物车</a>"#),
        "安全链接应保留：{rendered}"
    );
    let still: String = sqlx::query_scalar("SELECT detail_html FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&pool)
        .await
        .expect("直查原文");
    assert_eq!(still, payload, "读侧兜底不得回写改写库内原文");

    // 在真实 Chrome 中挂载匿名详情输出，断言事件不执行、document.baseURI 不被改。
    let chrome = chrome_bin();
    let dir = std::env::temp_dir().join(format!("b2-detail-chrome-{suffix}"));
    std::fs::create_dir_all(&dir).expect("创建 Chrome 临时目录");
    let harness_path = dir.join("harness.html");
    let harness = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
<div id="detail">{rendered}</div>
<script>
window.__b2_xss = window.__b2_xss || 0;
window.addEventListener('load', function () {{
  setTimeout(function () {{
    var link = document.getElementById('cart-link');
    document.body.setAttribute('data-b2-xss', String(window.__b2_xss || 0));
    document.body.setAttribute('data-b2-base', document.baseURI);
    document.body.setAttribute('data-b2-href', link ? link.href : '');
  }}, 100);
}});
</script></body></html>"#
    );
    std::fs::write(&harness_path, harness).expect("写 Chrome harness");
    let output = std::process::Command::new(&chrome)
        .arg("--headless=new")
        .arg("--no-sandbox")
        .arg("--disable-gpu")
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg("--virtual-time-budget=3000")
        .arg("--dump-dom")
        .arg(format!("file://{}", harness_path.display()))
        .output()
        .expect("启动 Chrome");
    assert!(
        output.status.success(),
        "Chrome 运行失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dom = String::from_utf8_lossy(&output.stdout);
    assert!(
        dom.contains(r#"data-b2-xss="0""#),
        "Chrome 中 onerror/onload 被执行：{dom}"
    );
    let base = dom_attr(&dom, "data-b2-base");
    assert!(
        base.starts_with("file://"),
        "document.baseURI 被改写：{base}"
    );
    assert!(
        !base.contains("example.com"),
        "document.baseURI 不得指向 base 标签目标：{base}"
    );
    let href = dom_attr(&dom, "data-b2-href");
    assert!(
        href.starts_with("file://") && href.ends_with("/cart.html"),
        "站内链接解析基准被改写：{href}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn b2_batch_assign_rejects_duplicate_task_nos_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "dupassign", &suffix, &["delivery.manage"], false).await;
    let token = staff_login(&router, &login).await;
    let warehouse_id = seed_warehouse(&pool, &format!("B2-DUPW-{suffix}")).await;
    let (_customer_id, order_id) = seed_customer_with_order(&pool, &suffix, warehouse_id).await;
    let task_no = format!("B2-DUPTASK-{suffix}");
    sqlx::query(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign')",
    )
    .bind(&task_no)
    .bind(order_id)
    .bind(warehouse_id)
    .execute(&pool)
    .await
    .expect("种配送任务");

    let key = format!("b2-dup-assign-{suffix}");
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/admin/delivery-tasks/batch-assign",
        Some(&token),
        Some(&key),
        Some(json!({"task_nos": [task_no, task_no], "courier_id": 1})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "同批重复任务号应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let details = body["details"].as_array().expect("details 数组");
    assert!(
        details.iter().any(|detail| {
            detail["field"] == "task_nos"
                && detail["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("重复"))
        }),
        "重复任务号原因缺失：{body}"
    );

    let (stored_status, stored_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&pool)
            .await
            .expect("直查任务");
    assert_eq!(stored_status, "pending_assign");
    assert_eq!(stored_courier, None, "重复拒收不得派单");
    let idem_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key LIKE $1")
            .bind(format!("{key}%"))
            .fetch_one(&pool)
            .await
            .expect("直查幂等键");
    assert_eq!(idem_rows, 0, "校验失败不得落幂等占位");
    let audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'delivery.task.batch_assign' AND after_data::text LIKE $1",
    )
    .bind(format!("%{suffix}%"))
    .fetch_one(&pool)
    .await
    .expect("直查整批审计");
    assert_eq!(audits, 0);

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn b2_batch_confirm_rejects_duplicate_receipt_ids_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "dupreceipt", &suffix, &["receipt.confirm"], false).await;
    let token = staff_login(&router, &login).await;
    let warehouse_id = seed_warehouse(&pool, &format!("B2-DUPW-{suffix}")).await;
    let (_customer_id, order_id) = seed_customer_with_order(&pool, &suffix, warehouse_id).await;
    let note_no = format!("B2-DUPNOTE-{suffix}");
    let note_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_notes (note_no, order_id, status)
         VALUES ($1, $2, 'active') RETURNING id",
    )
    .bind(&note_no)
    .bind(order_id)
    .fetch_one(&pool)
    .await
    .expect("种送货单");
    let receipt_id: i64 = sqlx::query_scalar(
        "INSERT INTO paper_receipts (note_id, copy_kind, page_no, status)
         VALUES ($1, 'finance', 1, 'pending') RETURNING id",
    )
    .bind(note_id)
    .fetch_one(&pool)
    .await
    .expect("种回单");

    let key = format!("b2-dup-receipt-{suffix}");
    let (status, body) = call(
        &router,
        Method::POST,
        "/api/v1/paper-receipts/batch-confirm",
        Some(&token),
        Some(&key),
        Some(json!({"receipt_ids": [receipt_id, receipt_id]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "同批重复回单 id 应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let details = body["details"].as_array().expect("details 数组");
    assert!(
        details.iter().any(|detail| {
            detail["field"] == "receipt_ids"
                && detail["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("重复"))
        }),
        "重复回单 id 原因缺失：{body}"
    );

    let (stored_status, received_is_null): (String, bool) =
        sqlx::query_as("SELECT status, received_at IS NULL FROM paper_receipts WHERE id = $1")
            .bind(receipt_id)
            .fetch_one(&pool)
            .await
            .expect("直查回单");
    assert_eq!(stored_status, "pending");
    assert!(received_is_null, "重复拒收不得登记回单");
    let idem_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key LIKE $1")
            .bind(format!("{key}%"))
            .fetch_one(&pool)
            .await
            .expect("直查幂等键");
    assert_eq!(idem_rows, 0, "校验失败不得落幂等占位");
    let audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'receipt.batch_confirm' AND after_data::text LIKE $1",
    )
    .bind(format!("%{suffix}%"))
    .fetch_one(&pool)
    .await
    .expect("直查整批审计");
    assert_eq!(audits, 0);

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn batch_assign_5xx_retry_converges_without_duplicate_audit_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (user_id, _identity_id, login) =
        add_staff(&pool, "asrretry", &suffix, &["delivery.manage"], false).await;
    let token = staff_login(&router, &login).await;
    let warehouse_id = seed_warehouse(&pool, &format!("B2-ASRW-{suffix}")).await;
    let (_c1, order1) = seed_customer_with_order(&pool, &format!("{suffix}1"), warehouse_id).await;
    let (_c2, order2) = seed_customer_with_order(&pool, &format!("{suffix}2"), warehouse_id).await;
    for order_id in [order1, order2] {
        sqlx::query("UPDATE orders SET status = 'pending_assign' WHERE id = $1")
            .bind(order_id)
            .execute(&pool)
            .await
            .expect("改订单为待派单");
    }
    let task_no1 = format!("B2-ASRT-{suffix}-1");
    let task_no2 = format!("B2-ASRT-{suffix}-2");
    let task_id1: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign') RETURNING id",
    )
    .bind(&task_no1)
    .bind(order1)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种任务1");
    let task_id2: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign') RETURNING id",
    )
    .bind(&task_no2)
    .bind(order2)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种任务2");
    let courier_id = seed_courier(&pool, &suffix).await;

    // 外部事务锁住第 2 条订单行，让第 2 条派单真实触发 55P03（lock_timeout=5s）。
    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM orders WHERE id = $1 FOR UPDATE")
        .bind(order2)
        .execute(&mut *lock_tx)
        .await
        .expect("锁第 2 条订单");

    let key = format!("b2-asr-retry-{suffix}");
    let body = json!({"task_nos": [task_no1, task_no2], "courier_id": courier_id});
    let (status, failed) = call(
        &router,
        Method::POST,
        "/api/v1/admin/delivery-tasks/batch-assign",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "第 2 条 55P03 应返回 503：{failed}"
    );
    assert_eq!(failed["code"], "DB_LOCK_TIMEOUT");
    assert!(failed.get("current_status").is_none());

    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查外层占位");
    assert_eq!(leaked, 0, "5xx 释放路径必须删除外层占位");
    let inner_saved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE key LIKE $1 AND response_code = 200",
    )
    .bind(format!("{key}:%"))
    .fetch_one(&pool)
    .await
    .expect("直查内层幂等键");
    assert_eq!(inner_saved, 1, "第 1 条已提交响应应保留在内层幂等键");

    let (task1_status, task1_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE id = $1")
            .bind(task_id1)
            .fetch_one(&pool)
            .await
            .expect("直查任务1");
    assert_eq!(task1_status, "pending_delivery");
    assert_eq!(task1_courier, Some(courier_id));
    let (task2_status, task2_courier): (String, Option<i64>) =
        sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE id = $1")
            .bind(task_id2)
            .fetch_one(&pool)
            .await
            .expect("直查任务2");
    assert_eq!(task2_status, "pending_assign");
    assert_eq!(task2_courier, None);
    let order1_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order1)
        .fetch_one(&pool)
        .await
        .expect("直查订单1");
    assert_eq!(order1_status, "pending_delivery");
    let order2_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
        .bind(order2)
        .fetch_one(&pool)
        .await
        .expect("直查订单2");
    assert_eq!(order2_status, "pending_assign");
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id2).await,
        0
    );
    let batch_audits = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs
              WHERE action = 'delivery.task.batch_assign' AND actor_user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("统计整批审计")
    };
    assert_eq!(batch_audits().await, 0);

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, retried) = call(
        &router,
        Method::POST,
        "/api/v1/admin/delivery-tasks/batch-assign",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "释放后同键同体重试应收敛：{retried}"
    );
    assert_eq!(retried["total"].as_u64(), Some(2));
    assert_eq!(retried["succeeded"].as_array().map(Vec::len), Some(2));
    assert_eq!(retried["failed"].as_array().map(Vec::len), Some(0));
    for task_id in [task_id1, task_id2] {
        let (task_status, task_courier): (String, Option<i64>) =
            sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE id = $1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("直查任务");
        assert_eq!(task_status, "pending_delivery");
        assert_eq!(task_courier, Some(courier_id));
    }
    for order_id in [order1, order2] {
        let order_status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&pool)
            .await
            .expect("直查订单");
        assert_eq!(order_status, "pending_delivery");
    }
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id2).await,
        1
    );
    assert_eq!(batch_audits().await, 1);
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events
          WHERE event_type = 'delivery.assigned' AND payload->>'task_no' LIKE $1",
    )
    .bind(format!("B2-ASRT-{suffix}-%"))
    .fetch_one(&pool)
    .await
    .expect("直查派单事件");
    assert_eq!(events, 2, "两条派单事件各入队一次");

    let (status, replay) = call(
        &router,
        Method::POST,
        "/api/v1/admin/delivery-tasks/batch-assign",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同体重放应 200：{replay}");
    assert_eq!(replay, retried);
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id2).await,
        1
    );
    assert_eq!(batch_audits().await, 1);

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn batch_assign_expired_takeover_same_body_short_circuit_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (user_id, identity_id, login) =
        add_staff(&pool, "asrtake", &suffix, &["delivery.manage"], false).await;
    let token = staff_login(&router, &login).await;
    let warehouse_id = seed_warehouse(&pool, &format!("B2-ASTW-{suffix}")).await;
    let (_c1, order1) = seed_customer_with_order(&pool, &format!("{suffix}1"), warehouse_id).await;
    let (_c2, order2) = seed_customer_with_order(&pool, &format!("{suffix}2"), warehouse_id).await;
    for order_id in [order1, order2] {
        sqlx::query("UPDATE orders SET status = 'pending_assign' WHERE id = $1")
            .bind(order_id)
            .execute(&pool)
            .await
            .expect("改订单为待派单");
    }
    let task_no1 = format!("B2-ASTT-{suffix}-1");
    let task_no2 = format!("B2-ASTT-{suffix}-2");
    let task_id1: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign') RETURNING id",
    )
    .bind(&task_no1)
    .bind(order1)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种任务1");
    let task_id2: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign') RETURNING id",
    )
    .bind(&task_no2)
    .bind(order2)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种任务2");
    let courier_id = seed_courier(&pool, &suffix).await;

    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM orders WHERE id = $1 FOR UPDATE")
        .bind(order2)
        .execute(&mut *lock_tx)
        .await
        .expect("锁第 2 条订单");

    let key = format!("b2-ast-takeover-{suffix}");
    let body = json!({"task_nos": [task_no1, task_no2], "courier_id": courier_id});
    let (status, failed) = call(
        &router,
        Method::POST,
        "/api/v1/admin/delivery-tasks/batch-assign",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "第 2 条 55P03 应返回 503：{failed}"
    );
    assert_eq!(failed["code"], "DB_LOCK_TIMEOUT");

    // 从第 1 条内层键取回外层请求哈希，再模拟「外层占位过期 + 内层键缺失」的跨代接管。
    let inner_key: String = sqlx::query_scalar(
        "SELECT key FROM idempotency_keys WHERE key LIKE $1 AND response_code = 200 LIMIT 1",
    )
    .bind(format!("{key}:%"))
    .fetch_one(&pool)
    .await
    .expect("读取内层键");
    let hash = inner_key
        .strip_prefix(&format!("{key}:"))
        .and_then(|rest| rest.rsplit_once(':').map(|(hash, _)| hash.to_owned()))
        .expect("内层键应包含外层请求哈希");
    sqlx::query("DELETE FROM idempotency_keys WHERE key LIKE $1")
        .bind(format!("{key}:%"))
        .execute(&pool)
        .await
        .expect("删除内层键模拟跨代不命中");
    sqlx::query(
        "INSERT INTO idempotency_keys
           (scope, key, actor_identity_id, request_hash, expires_at)
         VALUES ('delivery.task.batch_assign', $1, $2, $3, now() - interval '1 second')",
    )
    .bind(&key)
    .bind(identity_id)
    .bind(&hash)
    .execute(&pool)
    .await
    .expect("种同 body 过期外层占位");

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, taken_over) = call(
        &router,
        Method::POST,
        "/api/v1/admin/delivery-tasks/batch-assign",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "同 body 租约过期接管重试应成功：{taken_over}"
    );
    assert_eq!(taken_over["total"].as_u64(), Some(2));
    assert_eq!(taken_over["succeeded"].as_array().map(Vec::len), Some(2));
    assert_eq!(taken_over["failed"].as_array().map(Vec::len), Some(0));
    for task_id in [task_id1, task_id2] {
        let (task_status, task_courier): (String, Option<i64>) =
            sqlx::query_as("SELECT status, courier_id FROM delivery_tasks WHERE id = $1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("直查任务");
        assert_eq!(task_status, "pending_delivery");
        assert_eq!(task_courier, Some(courier_id));
    }
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id2).await,
        1
    );
    let batch_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'delivery.task.batch_assign' AND actor_user_id = $1",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .expect("统计整批审计");
    assert_eq!(batch_audits, 1);
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events
          WHERE event_type = 'delivery.assigned' AND payload->>'task_no' LIKE $1",
    )
    .bind(format!("B2-ASTT-{suffix}-%"))
    .fetch_one(&pool)
    .await
    .expect("直查派单事件");
    assert_eq!(events, 2, "两条派单事件各入队一次");

    // 单条派单自然幂等短路：任务已是 pending_delivery 且同一配送员，新键重试仍成功且不重复审计。
    let single_key = format!("b2-ast-single-{suffix}");
    let (status, single) = call(
        &router,
        Method::POST,
        &format!("/api/v1/delivery-tasks/{task_no1}/assign"),
        Some(&token),
        Some(&single_key),
        Some(json!({"courier_id": courier_id})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "单条重复派单同配送员应自然幂等成功：{single}"
    );
    assert_eq!(single["status"], "pending_delivery");
    assert_eq!(single["courier_id"], courier_id);
    assert_eq!(
        audit_count(&pool, "delivery.task.assigned", "delivery_task", task_id1).await,
        1
    );
    let events_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events
          WHERE event_type = 'delivery.assigned' AND payload->>'task_no' LIKE $1",
    )
    .bind(format!("B2-ASTT-{suffix}-%"))
    .fetch_one(&pool)
    .await
    .expect("直查派单事件");
    assert_eq!(events_after, 2, "自然幂等短路不得重复入队事件");

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn batch_status_5xx_retry_converges_without_duplicate_audit_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (user_id, _identity_id, login) =
        add_staff(&pool, "bsrretry", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;
    let category_id = seed_category(&pool, &format!("B2-BSRCAT-{suffix}"), None).await;
    let p1 = seed_product(
        &pool,
        &format!("B2-BSRP1-{suffix}"),
        "收敛商品一",
        category_id,
        "on",
    )
    .await;
    let p2 = seed_product(
        &pool,
        &format!("B2-BSRP2-{suffix}"),
        "收敛商品二",
        category_id,
        "on",
    )
    .await;

    // 外部事务锁住第 2 个商品行，让第 2 条上下架真实触发 55P03。
    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM products WHERE id = $1 FOR UPDATE")
        .bind(p2)
        .execute(&mut *lock_tx)
        .await
        .expect("锁第 2 个商品");

    let key = format!("b2-bsr-retry-{suffix}");
    let body = json!({"items": [
        {"product_id": p1, "status": "off"},
        {"product_id": p2, "status": "off"}
    ]});
    let (status, failed) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "第 2 条 55P03 应返回 503：{failed}"
    );
    assert_eq!(failed["code"], "DB_LOCK_TIMEOUT");

    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查外层占位");
    assert_eq!(leaked, 0, "5xx 释放路径必须删除外层占位");
    let inner_saved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE key LIKE $1 AND response_code = 200",
    )
    .bind(format!("{key}:%"))
    .fetch_one(&pool)
    .await
    .expect("直查内层幂等键");
    assert_eq!(inner_saved, 1, "第 1 条已提交响应应保留在内层幂等键");
    let p1_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(p1)
        .fetch_one(&pool)
        .await
        .expect("直查商品1");
    let p2_status: String = sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
        .bind(p2)
        .fetch_one(&pool)
        .await
        .expect("直查商品2");
    assert_eq!(p1_status, "off");
    assert_eq!(p2_status, "on");
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p2).await,
        0
    );
    let batch_audits = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs
              WHERE action = 'catalog.product.batch_status' AND actor_user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("统计整批审计")
    };
    assert_eq!(batch_audits().await, 0);

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, retried) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "释放后同键同体重试应收敛：{retried}"
    );
    assert_eq!(retried["total"].as_u64(), Some(2));
    assert_eq!(retried["succeeded"].as_array().map(Vec::len), Some(2));
    assert_eq!(retried["failed"].as_array().map(Vec::len), Some(0));
    for product_id in [p1, p2] {
        let product_status: String =
            sqlx::query_scalar("SELECT status FROM products WHERE id = $1")
                .bind(product_id)
                .fetch_one(&pool)
                .await
                .expect("直查商品");
        assert_eq!(product_status, "off");
    }
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p2).await,
        1
    );
    assert_eq!(batch_audits().await, 1);

    let (status, replay) = call(
        &router,
        Method::POST,
        "/api/v1/admin/products/batch-status",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同体重放应 200：{replay}");
    assert_eq!(replay, retried);
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "catalog.product.status_changed", "product", p2).await,
        1
    );
    assert_eq!(batch_audits().await, 1);

    cleanup(&pool, &suffix).await;
}

#[tokio::test]
#[ignore]
async fn batch_confirm_5xx_retry_converges_without_duplicate_audit_true_db() {
    let url = database_url();
    let suffix = run_suffix();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;
    let (_adapter, router) = build_router(&url, 8).await;

    let (user_id, _identity_id, login) =
        add_staff(&pool, "bcrretry", &suffix, &["receipt.confirm"], false).await;
    let token = staff_login(&router, &login).await;
    let warehouse_id = seed_warehouse(&pool, &format!("B2-BCRW-{suffix}")).await;
    let (_customer_id, order_id) = seed_customer_with_order(&pool, &suffix, warehouse_id).await;
    let note_no = format!("B2-BCRNOTE-{suffix}");
    let note_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_notes (note_no, order_id, status)
         VALUES ($1, $2, 'active') RETURNING id",
    )
    .bind(&note_no)
    .bind(order_id)
    .fetch_one(&pool)
    .await
    .expect("种送货单");
    let receipt1: i64 = sqlx::query_scalar(
        "INSERT INTO paper_receipts (note_id, copy_kind, page_no, status)
         VALUES ($1, 'finance', 1, 'pending') RETURNING id",
    )
    .bind(note_id)
    .fetch_one(&pool)
    .await
    .expect("种回单1");
    let receipt2: i64 = sqlx::query_scalar(
        "INSERT INTO paper_receipts (note_id, copy_kind, page_no, status)
         VALUES ($1, 'finance', 2, 'pending') RETURNING id",
    )
    .bind(note_id)
    .fetch_one(&pool)
    .await
    .expect("种回单2");

    // 外部事务锁住第 2 条回单行，让第 2 条核对真实触发 55P03。
    let mut lock_tx = pool.begin().await.expect("开锁事务");
    sqlx::query("SELECT id FROM paper_receipts WHERE id = $1 FOR UPDATE")
        .bind(receipt2)
        .execute(&mut *lock_tx)
        .await
        .expect("锁第 2 条回单");

    let key = format!("b2-bcr-retry-{suffix}");
    let body = json!({
        "receipt_ids": [receipt1, receipt2],
        "archived_location": "A-01",
        "remark": "批量收敛"
    });
    let (status, failed) = call(
        &router,
        Method::POST,
        "/api/v1/paper-receipts/batch-confirm",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "第 2 条 55P03 应返回 503：{failed}"
    );
    assert_eq!(failed["code"], "DB_LOCK_TIMEOUT");

    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
        .bind(&key)
        .fetch_one(&pool)
        .await
        .expect("直查外层占位");
    assert_eq!(leaked, 0, "5xx 释放路径必须删除外层占位");
    let inner_saved: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE key LIKE $1 AND response_code = 200",
    )
    .bind(format!("{key}:%"))
    .fetch_one(&pool)
    .await
    .expect("直查内层幂等键");
    assert_eq!(inner_saved, 1, "第 1 条已提交响应应保留在内层幂等键");
    let (r1_status, r1_received_is_null): (String, bool) =
        sqlx::query_as("SELECT status, received_at IS NULL FROM paper_receipts WHERE id = $1")
            .bind(receipt1)
            .fetch_one(&pool)
            .await
            .expect("直查回单1");
    assert_eq!(r1_status, "received");
    assert!(!r1_received_is_null);
    let (r2_status, r2_received_is_null): (String, bool) =
        sqlx::query_as("SELECT status, received_at IS NULL FROM paper_receipts WHERE id = $1")
            .bind(receipt2)
            .fetch_one(&pool)
            .await
            .expect("直查回单2");
    assert_eq!(r2_status, "pending");
    assert!(r2_received_is_null);
    assert_eq!(
        audit_count(&pool, "receipt.received", "paper_receipt", receipt1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "receipt.received", "paper_receipt", receipt2).await,
        0
    );
    let batch_audits = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs
              WHERE action = 'receipt.batch_confirm' AND actor_user_id = $1",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("统计整批审计")
    };
    assert_eq!(batch_audits().await, 0);

    lock_tx.rollback().await.expect("释放外部行锁");
    let (status, retried) = call(
        &router,
        Method::POST,
        "/api/v1/paper-receipts/batch-confirm",
        Some(&token),
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "释放后同键同体重试应收敛：{retried}"
    );
    assert_eq!(retried["total"].as_u64(), Some(2));
    assert_eq!(retried["succeeded"].as_array().map(Vec::len), Some(2));
    assert_eq!(retried["failed"].as_array().map(Vec::len), Some(0));
    for receipt_id in [receipt1, receipt2] {
        let (receipt_status, received_is_null): (String, bool) =
            sqlx::query_as("SELECT status, received_at IS NULL FROM paper_receipts WHERE id = $1")
                .bind(receipt_id)
                .fetch_one(&pool)
                .await
                .expect("直查回单");
        assert_eq!(receipt_status, "received");
        assert!(!received_is_null);
    }
    assert_eq!(
        audit_count(&pool, "receipt.received", "paper_receipt", receipt1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "receipt.received", "paper_receipt", receipt2).await,
        1
    );
    assert_eq!(batch_audits().await, 1);

    let (status, replay) = call(
        &router,
        Method::POST,
        "/api/v1/paper-receipts/batch-confirm",
        Some(&token),
        Some(&key),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同体重放应 200：{replay}");
    assert_eq!(replay, retried);
    assert_eq!(
        audit_count(&pool, "receipt.received", "paper_receipt", receipt1).await,
        1
    );
    assert_eq!(
        audit_count(&pool, "receipt.received", "paper_receipt", receipt2).await,
        1
    );
    assert_eq!(batch_audits().await, 1);

    cleanup(&pool, &suffix).await;
}
