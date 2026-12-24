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
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos().to_string())
        .unwrap_or_else(|_| "0".to_owned())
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
    assert_eq!(detail["after_data"]["payment_account"], "***");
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

    let (_user_id, _identity_id, login) =
        add_staff(&pool, "pool", &suffix, &["catalog.edit"], false).await;
    let token = staff_login(&router, &login).await;

    let category_id = seed_category(&pool, &format!("B2-poolcat-{suffix}"), None).await;
    let mut product_ids = Vec::new();
    for index in 0..3 {
        product_ids.push(
            seed_product(
                &pool,
                &format!("B2-POOL-{suffix}-{index}"),
                &format!("并发商品 {index}"),
                category_id,
                "on",
            )
            .await,
        );
    }

    let mut handles = Vec::new();
    for index in 0..4 {
        let router = router.clone();
        let token = token.clone();
        let key = format!("b2-pool-{suffix}-{index}");
        let items: Vec<Value> = product_ids
            .iter()
            .map(|product_id| json!({"product_id": product_id, "status": "off"}))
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
    let results = tokio::time::timeout(Duration::from_secs(20), async {
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.await.expect("并发任务完成"));
        }
        results
    })
    .await
    .expect("并发批量请求必须在连接池不占死的情况下快速完成");
    for (status, body) in results {
        assert_eq!(status, StatusCode::OK, "并发批量请求不应池超时：{body}");
        assert_eq!(body["total"], 3);
        assert_eq!(body["failed"].as_array().map(Vec::len), Some(0));
    }

    cleanup(&pool, &suffix).await;
}
