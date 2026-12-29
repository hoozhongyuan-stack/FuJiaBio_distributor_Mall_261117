//! 客户模块安全返工回归（真实数据库）。
//!
//! 运行方式（需设置 B2B_TEST_DATABASE_URL，未设置时 fail-closed）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:...@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test customer_security -- --include-ignored --nocapture
//! ```

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_adapters::repositories::PgCustomers;
use b2b_core::auth::hash_password;
use b2b_core::ports::UnitOfWork;
use b2b_core::{CustomerId, CustomerLevelId, IdentityId, ShopTimeZone};
use b2b_modules::{CustomerFacade, CustomerProfileUpdate, CustomerStatus, PaymentMethodSet};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "CUST-SEC-pass";

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn run_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    // 并发用例可能在同一纳秒窗口启动；追加序号避免 `short`（后 8 位）碰撞导致 cleanup 误删他例数据。
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos().to_string())
        .unwrap_or_else(|_| "0".to_owned());
    format!("{nanos}{:03}", SEQ.fetch_add(1, Ordering::Relaxed) % 1000)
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

async fn call_with_idem(
    router: &Router,
    uri: &str,
    token: &str,
    idempotency_key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", idempotency_key)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    send(router, request).await
}

struct StaffSeed {
    identity_id: i64,
    user_id: i64,
}

async fn seed_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: &[&str],
    customer_scope: &str,
    kind: &str,
) -> (StaffSeed, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', $2, $3, false, NULL) RETURNING id",
    )
    .bind(format!("CSEC-group-{tag}-{suffix}"))
    .bind(customer_scope)
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("csec_{tag}_{suffix}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("csec_staff_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(format!("CSEC{tag}{suffix}"))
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
    (
        StaffSeed {
            identity_id,
            user_id,
        },
        login_name,
    )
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

async fn mini_login(router: &Router, phone: &str) -> String {
    let (status, body) = post(
        router,
        "/api/v1/auth/mini/login",
        None,
        Some(json!({"phone": phone})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "小程序登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn apply_customer(router: &Router, token: &str, suffix: &str, phone: &str) -> i64 {
    let (status, body) = post(
        router,
        "/api/v1/customers/applications",
        Some(token),
        Some(json!({
            "company_name": format!("返工客户-{suffix}"),
            "store_short_name": "返工店",
            "group_name": "返工组",
            "contact_name": "张三",
            "phone": phone
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交申请失败：{body}");
    body["customer_id"].as_i64().expect("customer_id")
}

async fn approved_customer(
    router: &Router,
    admin: &str,
    suffix: &str,
    phone: &str,
    level_id: i64,
    salesperson_id: i64,
) -> i64 {
    let token = mini_login(router, phone).await;
    let customer_id = apply_customer(router, &token, suffix, phone).await;
    let (status, body) = post(
        router,
        &format!("/api/v1/admin/customers/{customer_id}/review"),
        Some(admin),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"],
            "salesperson_id": salesperson_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{body}");
    customer_id
}

async fn cleanup(pool: &PgPool, like: &str) {
    let pattern = format!("%{like}%");
    for sql in [
        "DELETE FROM customer_ownership_changes WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM customer_addresses WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM customer_prices WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM audit_logs WHERE actor_identity LIKE $1",
        "DELETE FROM salesperson_invite_hits WHERE invite_id IN
           (SELECT id FROM salesperson_invites
             WHERE salesperson_identity_id IN
               (SELECT id FROM identities WHERE code LIKE $1))",
        "DELETE FROM salesperson_invites WHERE salesperson_identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1)",
        "DELETE FROM salespeople WHERE identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1)",
        "DELETE FROM customers WHERE phone LIKE $1",
        "DELETE FROM files WHERE storage_key LIKE $1",
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN
           (SELECT su.id FROM sku_units su
              JOIN skus s ON s.id = su.sku_id
             WHERE s.code LIKE $1)",
        "DELETE FROM stock_balances WHERE sku_id IN
           (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM sku_units WHERE sku_id IN
           (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM skus WHERE code LIKE $1",
        "DELETE FROM products WHERE code LIKE $1",
        "DELETE FROM categories WHERE name LIKE $1",
        "DELETE FROM customer_levels WHERE name LIKE $1",
        "DELETE FROM warehouses WHERE code LIKE $1",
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
    ] {
        let _ = sqlx::query(sql).bind(&pattern).execute(pool).await;
    }
}

async fn test_state(url: &str) -> (Router, PgPool) {
    let pool = PgPool::connect(url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    (b2b_app::build_router(state), pool)
}

#[tokio::test]
#[ignore]
async fn customer_scope_review_audit_and_input_limits() {
    let url = database_url();
    let suffix = run_suffix();
    let short = &suffix[suffix.len() - 8..];
    let (router, pool) = test_state(&url).await;
    cleanup(&pool, short).await;

    let all_perms = [
        "customer.view",
        "customer.approve",
        "customer.edit",
        "price.view",
        "price.edit",
    ];
    let (admin_seed, admin_login) =
        seed_staff(&pool, "admin", short, &all_perms, "all", "staff").await;
    let admin = staff_login(&router, &admin_login).await;
    let (sales_a_seed, sales_a_login) =
        seed_staff(&pool, "sa", short, &all_perms, "own", "salesperson").await;
    let sales_a = staff_login(&router, &sales_a_login).await;
    let (sales_b_seed, sales_b_login) =
        seed_staff(&pool, "sb", short, &all_perms, "own", "salesperson").await;
    let sales_b = staff_login(&router, &sales_b_login).await;
    let (disabled_sales_seed, _disabled_sales_login) =
        seed_staff(&pool, "sd", short, &all_perms, "own", "salesperson").await;
    sqlx::query("UPDATE identities SET status = 'disabled' WHERE id = $1")
        .bind(disabled_sales_seed.identity_id)
        .execute(&pool)
        .await
        .expect("停用业务员");

    // 与审核人同 user_id 的业务员身份（自审阻断）。
    let (self_review_staff, self_review_login) =
        seed_staff(&pool, "self", short, &all_perms, "all", "staff").await;
    let self_sales_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'salesperson', $2) RETURNING id",
    )
    .bind(self_review_staff.user_id)
    .bind(format!("CSECSELF{}", &short[short.len() - 4..]))
    .fetch_one(&pool)
    .await
    .expect("种同用户业务员身份");
    let self_reviewer = staff_login(&router, &self_review_login).await;

    // 等级（启用 / 停用）。
    let level_name = format!("CSEC等级-{short}");
    let (status, level_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": level_name, "discount_bps": 900, "sort_no": 1, "active": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级失败：{level_body}");
    let level_id = level_body["level_id"].as_i64().expect("level_id");

    let (status, disabled_level_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": format!("CSEC停用等级-{short}"),
            "discount_bps": 800,
            "sort_no": 2,
            "active": false
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "建停用等级失败：{disabled_level_body}"
    );
    let disabled_level_id = disabled_level_body["level_id"]
        .as_i64()
        .expect("disabled level_id");

    // 等级 upsert 审计（discount_bps 前后值、启停），以及等级名/排序上限。
    let audit_create_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'customer.level_upserted' AND object_id = $1 AND before_data IS NULL",
    )
    .bind(level_id)
    .fetch_one(&pool)
    .await
    .expect("查等级审计");
    assert_eq!(
        audit_create_before, 1,
        "新建等级应写审计（before_data 为空）"
    );
    let (status, updated_level) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "level_id": level_id,
            "name": level_name,
            "discount_bps": 850,
            "sort_no": 1,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "更新等级失败：{updated_level}");
    let level_audit_after: String = sqlx::query_scalar(
        "SELECT (after_data->>'discount_bps') FROM audit_logs
          WHERE action = 'customer.level_upserted' AND object_id = $1 AND before_data IS NOT NULL
          ORDER BY id DESC LIMIT 1",
    )
    .bind(level_id)
    .fetch_one(&pool)
    .await
    .expect("查等级更新审计");
    assert_eq!(level_audit_after, "850");
    let level_discounts: (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT (before_data->>'discount_bps')::bigint, (after_data->>'discount_bps')::bigint
           FROM audit_logs
          WHERE action = 'customer.level_upserted' AND object_id = $1 AND before_data IS NOT NULL
          ORDER BY id DESC LIMIT 1",
    )
    .bind(level_id)
    .fetch_one(&pool)
    .await
    .expect("查等级审计前后值");
    assert_eq!(level_discounts, (Some(900), Some(850)));

    let (status, too_long_level) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": "级".repeat(41), "discount_bps": 900, "sort_no": 1})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "等级名超长应 422 而非 500：{too_long_level}"
    );
    let (status, bad_sort) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": format!("CSEC排序-{short}"), "discount_bps": 900, "sort_no": 100000})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "sort_no 超范围应 422：{bad_sort}"
    );

    // 客户主档：由销售 A 归属 + 启用等级 L1。
    let phone_main = format!("1{}{short}", 1);
    let token_main = mini_login(&router, &phone_main).await;
    let customer_main = apply_customer(&router, &token_main, short, &phone_main).await;
    let (status, review_ok) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_main}/review"),
        Some(&admin),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod", "online"],
            "salesperson_id": sales_a_seed.identity_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{review_ok}");
    let approve_sales: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'salesperson_id' FROM audit_logs
          WHERE action = 'customer.approve' AND object_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(customer_main)
    .fetch_one(&pool)
    .await
    .expect("查审核审计");
    assert_eq!(
        approve_sales.as_deref(),
        Some(sales_a_seed.identity_id.to_string().as_str()),
        "customer.approve 审计必须写入本次 salesperson_id"
    );

    // 种商品/规格单位，供价格相关跨范围接口使用。
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("CSEC分类-{short}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status) VALUES ($1, $2, $3, 'on') RETURNING id",
    )
    .bind(format!("CSEC-P-{short}"))
    .bind(format!("返工商品-{short}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, base_unit) VALUES ($1, $2, '瓶') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("CSEC-SKU-{short}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '瓶', 1, 500) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种单位");

    // ---------- 跨范围接口统一 404（与不存在同口径），并写 access.denied（带 object_id） ----------
    let denied_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied' AND object_type = 'customers' AND object_id = $1",
    )
    .bind(customer_main)
    .fetch_one(&pool)
    .await
    .expect("查越权审计");
    let cross_scope_calls: Vec<(Method, String, Option<Value>)> = vec![
        (
            Method::GET,
            format!("/api/v1/admin/customers/{customer_main}"),
            None,
        ),
        (
            Method::PUT,
            format!("/api/v1/admin/customers/{customer_main}"),
            Some(json!({
                "company_name": "跨范围",
                "store_short_name": "店",
                "group_name": "组",
                "contact_name": "李四",
                "phone": phone_main
            })),
        ),
        (
            Method::POST,
            format!("/api/v1/admin/customers/{customer_main}/status"),
            Some(json!({"status": "disabled"})),
        ),
        (
            Method::PUT,
            format!("/api/v1/admin/customers/{customer_main}/level"),
            Some(json!({"level_id": level_id})),
        ),
        (
            Method::POST,
            format!("/api/v1/admin/customers/{customer_main}/transfer"),
            Some(json!({"to_salesperson_id": sales_b_seed.identity_id, "reason": "越权"})),
        ),
        (
            Method::POST,
            format!("/api/v1/admin/customers/{customer_main}/review"),
            Some(json!({"decision": "reject", "reject_reason": "越权"})),
        ),
        (
            Method::GET,
            format!("/api/v1/admin/customers/{customer_main}/ownership-changes"),
            None,
        ),
        (
            Method::GET,
            format!("/api/v1/admin/customers/{customer_main}/payment-methods"),
            None,
        ),
        (
            Method::PUT,
            "/api/v1/admin/customers/payment-methods".to_owned(),
            Some(json!({"customer_ids": [customer_main], "payment_methods": ["cod"]})),
        ),
        (
            Method::GET,
            format!("/api/v1/admin/customers/{customer_main}/prices"),
            None,
        ),
        (
            Method::PUT,
            format!("/api/v1/admin/customers/{customer_main}/prices"),
            Some(json!({"sku_unit_id": sku_unit_id, "amount_cent": 100})),
        ),
        (
            Method::DELETE,
            format!("/api/v1/admin/customers/{customer_main}/prices/{sku_unit_id}"),
            None,
        ),
        (
            Method::POST,
            format!("/api/v1/admin/customers/{customer_main}/prices/bulk-preview"),
            Some(json!({"mode": "discount", "value": 900})),
        ),
        (
            Method::POST,
            format!("/api/v1/admin/customers/{customer_main}/prices/bulk-apply"),
            Some(json!({"mode": "discount", "value": 900})),
        ),
    ];
    for (method, uri, body) in &cross_scope_calls {
        let (status, response) =
            call(&router, method.clone(), uri, Some(&sales_b), body.clone()).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "跨范围接口必须 404（与不存在统一）：{method} {uri} -> {response}"
        );
    }
    let denied_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied' AND object_type = 'customers' AND object_id = $1",
    )
    .bind(customer_main)
    .fetch_one(&pool)
    .await
    .expect("查越权审计");
    assert!(
        denied_after - denied_before >= cross_scope_calls.len() as i64,
        "每个跨范围拒绝都应写 access.denied 且带 object_id（before={denied_before}, after={denied_after}）"
    );

    // 本人范围：目标业务员越界也拒绝（原归属校验 + 新归属校验）。
    let (status, _) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_main}/transfer"),
        Some(&sales_a),
        Some(json!({"to_salesperson_id": sales_b_seed.identity_id, "reason": "越界目标"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "own 范围不得把客户转给他人");

    // 业务员校验（all 范围）：不存在 / 类型不符 / 停用 → 422；启用业务员正常。
    for (label, target) in [
        ("不存在", 9_999_999_999_i64),
        ("类型不符", admin_seed.identity_id),
        ("已停用", disabled_sales_seed.identity_id),
    ] {
        let (status, body) = post(
            &router,
            &format!("/api/v1/admin/customers/{customer_main}/transfer"),
            Some(&admin),
            Some(json!({"to_salesperson_id": target, "reason": label})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "to_salesperson_id {label} 应 422：{body}"
        );
        assert_eq!(
            body["details"][0]["field"].as_str(),
            Some("to_salesperson_id"),
            "{label} 应返回字段错误：{body}"
        );
    }

    // 批量支付方式：单次超过 200 个客户直接 422，不进入写事务。
    let too_many_ids: Vec<i64> = (0..201).map(|index| customer_main + index).collect();
    let (status, too_many_body) = put(
        &router,
        "/api/v1/admin/customers/payment-methods",
        Some(&admin),
        Some(json!({"customer_ids": too_many_ids, "payment_methods": ["cod"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "批量支付方式超过 200 个客户应 422：{too_many_body}"
    );
    assert_eq!(
        too_many_body["details"][0]["field"].as_str(),
        Some("customer_ids"),
        "超限错误应定位 customer_ids：{too_many_body}"
    );

    // 批量支付方式：写审计（操作人、客户列表、前后值）。
    let (status, batch_body) = put(
        &router,
        "/api/v1/admin/customers/payment-methods",
        Some(&admin),
        Some(json!({"customer_ids": [customer_main], "payment_methods": ["cod"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "批量改支付方式失败：{batch_body}");
    let (actor_user_id, before_methods, after_methods, actor_identity): (
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT actor_user_id,
                (before_data->'customers'->0->'payment_methods')::text,
                (after_data->'payment_methods')::text,
                actor_identity
           FROM audit_logs
          WHERE action = 'customer.payment_methods_changed' AND object_type = 'customers'
          ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("查批量支付方式审计");
    assert_eq!(actor_user_id, Some(admin_seed.user_id));
    assert_eq!(before_methods.as_deref(), Some("[\"cod\", \"online\"]"));
    assert_eq!(after_methods.as_deref(), Some("[\"cod\"]"));
    assert!(
        actor_identity
            .as_deref()
            .is_some_and(|identity| !identity.is_empty()),
        "批量支付方式审计必须记录操作人身份"
    );

    // ---------- 审核：salesperson/level 校验、自审阻断、own/all 归属规则 ----------
    // 未分配 pending：admin(all) 缺省保持未分配。
    let phone_alloc = format!("1{}{short}", 2);
    let token_alloc = mini_login(&router, &phone_alloc).await;
    let pending_alloc = apply_customer(&router, &token_alloc, short, &phone_alloc).await;
    for (label, salesperson, level) in [
        ("不存在业务员", Some(9_999_999_999_i64), Some(level_id)),
        (
            "业务员类型不符",
            Some(admin_seed.identity_id),
            Some(level_id),
        ),
        (
            "业务员已停用",
            Some(disabled_sales_seed.identity_id),
            Some(level_id),
        ),
        (
            "等级不存在",
            Some(sales_a_seed.identity_id),
            Some(9_999_999_i64),
        ),
        (
            "等级已停用",
            Some(sales_a_seed.identity_id),
            Some(disabled_level_id),
        ),
    ] {
        let mut body = json!({
            "decision": "approve",
            "level_id": level,
            "payment_methods": ["cod"]
        });
        if let Some(salesperson) = salesperson {
            body["salesperson_id"] = json!(salesperson);
        }
        let (status, response) = post(
            &router,
            &format!("/api/v1/admin/customers/{pending_alloc}/review"),
            Some(&admin),
            Some(body),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} 应 422：{response}"
        );
    }
    let (status, approved_unassigned) = post(
        &router,
        &format!("/api/v1/admin/customers/{pending_alloc}/review"),
        Some(&admin),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "all 范围缺省审核失败：{approved_unassigned}"
    );
    let owner_after_all: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(pending_alloc)
            .fetch_one(&pool)
            .await
            .expect("查归属");
    assert_eq!(owner_after_all, None, "all 范围缺省应保持未分配");

    // own 范围：审核人缺省归属自己，且不得指派他人。
    let phone_own = format!("1{}{short}", 3);
    let token_own = mini_login(&router, &phone_own).await;
    let pending_own = apply_customer(&router, &token_own, short, &phone_own).await;
    let (status, _) = post(
        &router,
        &format!("/api/v1/admin/customers/{pending_own}/review"),
        Some(&sales_a),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"],
            "salesperson_id": sales_b_seed.identity_id
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "own 审核人不得把客户指派给他人"
    );
    let denied_assign: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied' AND object_type = 'customers' AND object_id = $1",
    )
    .bind(pending_own)
    .fetch_one(&pool)
    .await
    .expect("查指派越权审计");
    assert!(denied_assign >= 1, "own 审核人越权指派应写 access.denied");
    let (status, own_approved) = post(
        &router,
        &format!("/api/v1/admin/customers/{pending_own}/review"),
        Some(&sales_a),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"]
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "own 审核人缺省审核失败：{own_approved}"
    );
    let owner_after_own: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(pending_own)
            .fetch_one(&pool)
            .await
            .expect("查归属");
    assert_eq!(
        owner_after_own,
        Some(sales_a_seed.identity_id),
        "own 审核人缺省归属自己"
    );

    // 沟通阻断自审：审核人 user_id 与客户归属 user_id 相同时拒绝。
    let phone_self = format!("1{}{short}", 4);
    let token_self = mini_login(&router, &phone_self).await;
    let pending_self = apply_customer(&router, &token_self, short, &phone_self).await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(self_sales_id)
        .bind(pending_self)
        .execute(&pool)
        .await
        .expect("预置同用户归属");
    let (status, self_body) = post(
        &router,
        &format!("/api/v1/admin/customers/{pending_self}/review"),
        Some(&self_reviewer),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"],
            "salesperson_id": sales_a_seed.identity_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "自审必须 403：{self_body}");

    // 驳回审计写 reject_reason；驳回后重提清空 reviewed_by/reviewed_at。
    let phone_reject = format!("1{}{short}", 5);
    let token_reject = mini_login(&router, &phone_reject).await;
    let pending_reject = apply_customer(&router, &token_reject, short, &phone_reject).await;
    let (status, long_reject) = post(
        &router,
        &format!("/api/v1/admin/customers/{pending_reject}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": "因".repeat(201)})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "驳回原因超长应 422：{long_reject}"
    );
    let reject_reason = format!("资料不完整-{short}");
    let (status, rejected) = post(
        &router,
        &format!("/api/v1/admin/customers/{pending_reject}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": reject_reason})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "驳回失败：{rejected}");
    let audit_reason: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'reject_reason' FROM audit_logs
          WHERE action = 'customer.reject' AND object_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(pending_reject)
    .fetch_one(&pool)
    .await
    .expect("查驳回审计");
    assert_eq!(audit_reason.as_deref(), Some(reject_reason.as_str()));
    let (status, resubmitted) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_reject),
        Some(json!({
            "company_name": format!("重提客户-{short}"),
            "store_short_name": "重提店",
            "group_name": "重提组",
            "contact_name": "王五",
            "phone": phone_reject
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重提失败：{resubmitted}");
    let (reviewed_by, reviewed_at, reject_reason_db): (
        Option<i64>,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT reviewed_by, reviewed_at, reject_reason FROM customers WHERE id = $1",
    )
    .bind(pending_reject)
    .fetch_one(&pool)
    .await
    .expect("查重提后审核字段");
    assert_eq!(reviewed_by, None, "驳回后重提应清空 reviewed_by");
    assert_eq!(reviewed_at, None, "驳回后重提应清空 reviewed_at");
    assert_eq!(reject_reason_db, None, "驳回后重提应清空 reject_reason");

    // 输入长度上限：资料超长 422。
    let (status, long_profile) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_main}"),
        Some(&admin),
        Some(json!({
            "company_name": "公".repeat(101),
            "store_short_name": "店",
            "group_name": "组",
            "contact_name": "张".repeat(41),
            "phone": "1".repeat(21)
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "资料超长应 422：{long_profile}"
    );

    // 列表分页：超大 page 饱和计算不溢出。
    let (status, paged) = get(
        &router,
        "/api/v1/admin/customers?page=9223372036854775807&page_size=100",
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "超大 page 不得 500：{paged}");

    cleanup(&pool, short).await;
}

#[tokio::test]
#[ignore]
async fn disabled_customer_quote_order_and_level_change_regression() {
    let url = database_url();
    let suffix = run_suffix();
    let short = &suffix[suffix.len() - 8..];
    let (router, pool) = test_state(&url).await;
    cleanup(&pool, short).await;

    let all_perms = [
        "customer.view",
        "customer.approve",
        "customer.edit",
        "price.view",
        "price.edit",
    ];
    let (_admin_seed, admin_login) =
        seed_staff(&pool, "qadmin", short, &all_perms, "all", "staff").await;
    let admin = staff_login(&router, &admin_login).await;
    let (sales_seed, sales_login) =
        seed_staff(&pool, "qsa", short, &all_perms, "own", "salesperson").await;
    let _sales = staff_login(&router, &sales_login).await;

    let level1_name = format!("CSEC报价等级1-{short}");
    let (status, level1_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": level1_name, "discount_bps": 1000, "sort_no": 1, "active": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级1失败：{level1_body}");
    let level1 = level1_body["level_id"].as_i64().expect("level1");
    let (status, level2_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": format!("CSEC报价等级2-{short}"),
            "discount_bps": 800,
            "sort_no": 2,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级2失败：{level2_body}");
    let level2 = level2_body["level_id"].as_i64().expect("level2");

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, '返工仓', false) RETURNING id",
    )
    .bind(format!("CSEC-WH-{short}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("CSEC分类Q-{short}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status) VALUES ($1, $2, $3, 'on') RETURNING id",
    )
    .bind(format!("CSEC-PQ-{short}"))
    .bind(format!("返工报价商品-{short}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, base_unit) VALUES ($1, $2, '瓶') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("CSEC-SKUQ-{short}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '瓶', 1, 500) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种单位");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, cost_value)
         VALUES ($1, $2, 200, 200.0)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");
    for (level, amount) in [(level1, 500_i64), (level2, 400_i64)] {
        sqlx::query(
            "INSERT INTO sku_level_prices (sku_unit_id, level_id, amount_cent) VALUES ($1, $2, $3)",
        )
        .bind(sku_unit_id)
        .bind(level)
        .bind(amount)
        .execute(&pool)
        .await
        .expect("种等级价");
    }

    let phone = format!("1{}{short}", 6);
    let token = mini_login(&router, &phone).await;
    let customer_id = apply_customer(&router, &token, short, &phone).await;
    let (status, approved) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_id}/review"),
        Some(&admin),
        Some(json!({
            "decision": "approve",
            "level_id": level1,
            "payment_methods": ["cod", "online"],
            "salesperson_id": sales_seed.identity_id
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{approved}");
    let (status, address) = post(
        &router,
        "/api/v1/customers/me/addresses",
        Some(&token),
        Some(json!({
            "receiver": "张三",
            "phone": phone,
            "province": "上海市",
            "city": "上海市",
            "district": "浦东新区",
            "detail": "返工路 1 号",
            "is_default": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建地址失败：{address}");
    let address_id = address["address_id"].as_i64().expect("address_id");

    let quote_body = json!({
        "warehouse_id": warehouse_id,
        "address_id": address_id,
        "items": [{"sku_unit_id": sku_unit_id, "qty": 6}],
        "expected_slot": "am"
    });

    // 1) 正常报价 + 下单，记录历史订单金额。
    let (status, q1) = post(
        &router,
        "/api/v1/quotes",
        Some(&token),
        Some(quote_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "首张报价失败：{q1}");
    let q1_id = q1["quote_id"].as_i64().expect("quote_id");
    let q1_version = q1["quote_version"]
        .as_str()
        .expect("quote_version")
        .to_owned();
    let (status, order1) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        &format!("csec-order1-{short}"),
        json!({"quote_id": q1_id, "payment_method": "cod", "quote_version": q1_version}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "首单失败：{order1}");
    let (order_no1, goods1, payable1): (String, i64, i64) = sqlx::query_as(
        "SELECT order_no, goods_amount_cent, payable_cent FROM orders WHERE quote_id = $1",
    )
    .bind(q1_id)
    .fetch_one(&pool)
    .await
    .expect("查历史订单金额");

    // 2) 再生成一张报价留作改等级后校验 QUOTE_CHANGED。
    let (status, q2) = post(
        &router,
        "/api/v1/quotes",
        Some(&token),
        Some(quote_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二张报价失败：{q2}");
    let q2_id = q2["quote_id"].as_i64().expect("q2 quote_id");
    let q2_version = q2["quote_version"]
        .as_str()
        .expect("q2 quote_version")
        .to_owned();

    // 3) 停用后报价/下单 403。
    let (status, disabled) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_id}/status"),
        Some(&admin),
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用失败：{disabled}");
    let (status, disabled_quote) = post(
        &router,
        "/api/v1/quotes",
        Some(&token),
        Some(quote_body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用后报价应 403：{disabled_quote}"
    );
    let (status, disabled_order) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        &format!("csec-disabled-{short}"),
        json!({"quote_id": q2_id, "payment_method": "cod", "quote_version": q2_version}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用后下单应 403：{disabled_order}"
    );

    // 4) 启用后恢复报价/下单。
    let (status, enabled) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_id}/status"),
        Some(&admin),
        Some(json!({"status": "approved"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用失败：{enabled}");
    let (status, q3) = post(
        &router,
        "/api/v1/quotes",
        Some(&token),
        Some(quote_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用后报价应恢复：{q3}");
    let q3_id = q3["quote_id"].as_i64().expect("q3 quote_id");
    let q3_version = q3["quote_version"]
        .as_str()
        .expect("q3 quote_version")
        .to_owned();
    let (status, order2) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        &format!("csec-order2-{short}"),
        json!({"quote_id": q3_id, "payment_method": "cod", "quote_version": q3_version}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "启用后下单应恢复：{order2}");

    // 5) 改等级后旧报价 QUOTE_CHANGED，历史订单金额不变。
    let (status, moved) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_id}/level"),
        Some(&admin),
        Some(json!({"level_id": level2})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改等级失败：{moved}");
    let (status, changed) = call_with_idem(
        &router,
        "/api/v1/orders",
        &token,
        &format!("csec-changed-{short}"),
        json!({"quote_id": q2_id, "payment_method": "cod", "quote_version": q2_version}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "改等级后旧报价应 409：{changed}"
    );
    assert_eq!(changed["code"].as_str(), Some("QUOTE_CHANGED"));
    let changed_orders: i64 = sqlx::query_scalar("SELECT count(*) FROM orders WHERE quote_id = $1")
        .bind(q2_id)
        .fetch_one(&pool)
        .await
        .expect("查旧报价订单");
    assert_eq!(changed_orders, 0, "QUOTE_CHANGED 不得生成订单");
    let (order_no_check, goods_check, payable_check): (String, i64, i64) = sqlx::query_as(
        "SELECT order_no, goods_amount_cent, payable_cent FROM orders WHERE quote_id = $1",
    )
    .bind(q1_id)
    .fetch_one(&pool)
    .await
    .expect("复查历史订单金额");
    assert_eq!(order_no_check, order_no1);
    assert_eq!(goods_check, goods1, "改等级不得改动历史订单商品金额");
    assert_eq!(payable_check, payable1, "改等级不得改动历史订单应付金额");

    cleanup(&pool, short).await;
}

#[tokio::test]
#[ignore]
async fn sales_record_scope_handover_months_limit_and_write_owner_recheck() {
    let url = database_url();
    let suffix = run_suffix();
    let short = &suffix[suffix.len() - 8..];
    let (router, pool) = test_state(&url).await;
    cleanup(&pool, short).await;

    let all_perms = [
        "customer.view",
        "customer.approve",
        "customer.edit",
        "sales.edit",
    ];
    let (_admin_seed, admin_login) =
        seed_staff(&pool, "sadmin", short, &all_perms, "all", "staff").await;
    let admin = staff_login(&router, &admin_login).await;
    let (sales_a_seed, sales_a_login) =
        seed_staff(&pool, "ssa", short, &all_perms, "all", "salesperson").await;
    let sales_a = staff_login(&router, &sales_a_login).await;
    let (sales_b_seed, sales_b_login) =
        seed_staff(&pool, "ssb", short, &all_perms, "all", "salesperson").await;
    let _sales_b = staff_login(&router, &sales_b_login).await;

    // sales_a：salesperson_scope=self + customer_scope=all（不能因此看到他人数据）。
    for identity_id in [sales_a_seed.identity_id, sales_b_seed.identity_id] {
        sqlx::query(
            "UPDATE permission_groups
                SET salesperson_scope = 'self', months_limit = NULL
              WHERE id = (SELECT group_id FROM staff_credentials WHERE identity_id = $1)",
        )
        .bind(identity_id)
        .execute(&pool)
        .await
        .expect("调整业务员范围");
    }

    let (status, level_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": format!("CSEC拜访等级-{short}"),
            "discount_bps": 900,
            "sort_no": 1,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级失败：{level_body}");
    let level_id = level_body["level_id"].as_i64().expect("level_id");

    let (status, level2_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": format!("CSEC拜访等级2-{short}"),
            "discount_bps": 800,
            "sort_no": 2,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级2失败：{level2_body}");
    let level2_id = level2_body["level_id"].as_i64().expect("level2_id");

    let phone_a = format!("1{}{short}", 7);
    let customer_a = approved_customer(
        &router,
        &admin,
        short,
        &phone_a,
        level_id,
        sales_a_seed.identity_id,
    )
    .await;
    let phone_b = format!("1{}{short}", 8);
    let customer_b = approved_customer(
        &router,
        &admin,
        short,
        &phone_b,
        level_id,
        sales_b_seed.identity_id,
    )
    .await;

    let visit_seed = [
        (customer_a, sales_a_seed.identity_id, 2_i32),
        (customer_a, sales_a_seed.identity_id, 0_i32),
        (customer_b, sales_b_seed.identity_id, 0_i32),
    ];
    for (index, (customer_id, salesperson_id, months_ago)) in visit_seed.into_iter().enumerate() {
        // 0030：photo_file_id 唯一绑定，每条拜访使用独立文件。
        let file_id: i64 = sqlx::query_scalar(
            "INSERT INTO files (storage_key, visibility, owner_type, mime, size_bytes, sha256)
             VALUES ($1, 'private', 'visit_proof', 'image/jpeg', 1024, $2)
             RETURNING id",
        )
        .bind(format!("csec-visit-{short}-{index}"))
        .bind(format!("csec-sha256-{short}-{index}"))
        .fetch_one(&pool)
        .await
        .expect("种现场照片文件");
        sqlx::query(
            "INSERT INTO customer_visit_checkins
               (customer_id, salesperson_id, latitude, longitude, address_text,
                photo_file_id, source, checked_in_at)
             VALUES ($1, $2, 31.230000, 121.470000, $3, $4, 'camera',
                     now() - ($5::int * interval '1 month'))",
        )
        .bind(customer_id)
        .bind(salesperson_id)
        .bind(format!("返工拜访-{months_ago}"))
        .bind(file_id)
        .bind(months_ago)
        .execute(&pool)
        .await
        .expect("种拜访记录");
        sqlx::query(
            "INSERT INTO customer_follow_ups (customer_id, salesperson_id, content, created_at)
             VALUES ($1, $2, $3, now() - ($4::int * interval '1 month'))",
        )
        .bind(customer_id)
        .bind(salesperson_id)
        .bind(format!("返工跟进-{months_ago}"))
        .bind(months_ago)
        .execute(&pool)
        .await
        .expect("种跟进记录");
    }

    // 1) salesperson_scope=self + customer_scope=all：只拿到自己业务员记录，拉不到他人数据。
    let (status, visits_body) =
        get(&router, "/api/v1/sales/visits?limit=200", Some(&sales_a)).await;
    assert_eq!(status, StatusCode::OK, "拜访列表失败：{visits_body}");
    let visits = visits_body["items"].as_array().expect("items");
    assert_eq!(
        visits.len(),
        2,
        "应只返回 sales_a 名下客户的 2 条记录：{visits_body}"
    );
    assert!(
        visits
            .iter()
            .all(|item| item["customer_id"].as_i64() == Some(customer_a)),
        "self 范围不得返回他人客户记录：{visits_body}"
    );
    let (status, follow_ups_body) = get(
        &router,
        "/api/v1/sales/follow-ups?limit=200",
        Some(&sales_a),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跟进列表失败：{follow_ups_body}");
    let follow_ups = follow_ups_body["items"].as_array().expect("items");
    assert_eq!(
        follow_ups.len(),
        2,
        "应只返回 sales_a 名下客户的 2 条跟进：{follow_ups_body}"
    );
    assert!(
        follow_ups
            .iter()
            .all(|item| item["customer_id"].as_i64() == Some(customer_a)),
        "self 范围不得返回他人客户跟进：{follow_ups_body}"
    );

    // 2) months_limit=1：超出时间窗口的旧记录读不到。
    sqlx::query(
        "UPDATE permission_groups SET months_limit = 1
          WHERE id = (SELECT group_id FROM staff_credentials WHERE identity_id = $1)",
    )
    .bind(sales_a_seed.identity_id)
    .execute(&pool)
    .await
    .expect("设置近 1 月");
    let (status, visits_recent) =
        get(&router, "/api/v1/sales/visits?limit=200", Some(&sales_a)).await;
    assert_eq!(status, StatusCode::OK, "拜访列表失败：{visits_recent}");
    assert_eq!(
        visits_recent["items"].as_array().map(Vec::len),
        Some(1),
        "超出 months_limit 的旧拜访记录不得返回：{visits_recent}"
    );
    let (status, follow_ups_recent) = get(
        &router,
        "/api/v1/sales/follow-ups?limit=200",
        Some(&sales_a),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跟进列表失败：{follow_ups_recent}");
    assert_eq!(
        follow_ups_recent["items"].as_array().map(Vec::len),
        Some(1),
        "超出 months_limit 的旧跟进记录不得返回：{follow_ups_recent}"
    );
    sqlx::query(
        "UPDATE permission_groups SET months_limit = NULL
          WHERE id = (SELECT group_id FROM staff_credentials WHERE identity_id = $1)",
    )
    .bind(sales_a_seed.identity_id)
    .execute(&pool)
    .await
    .expect("恢复不限月份");

    // 3) 写事务内归属复核：scope_owner 不是当前归属时五类写都拒绝（TOCTOU 窗口关闭）。
    let adapter = PgAdapter::connect(&url, 4).await.expect("连接适配器");
    let facade = CustomerFacade::new(Arc::new(PgCustomers));
    let mut tx = adapter.unit_of_work().begin().await.expect("开启事务");
    let err = facade
        .assign_level(
            &mut *tx,
            CustomerId::new(customer_a),
            CustomerLevelId::new(level2_id),
            Some(IdentityId::new(sales_b_seed.identity_id)),
        )
        .await
        .expect_err("归属已不符时调等级必须拒绝");
    assert_eq!(err.http_status(), 404, "调等级归属复核失败应 404：{err}");
    let err = facade
        .transfer(
            &mut *tx,
            CustomerId::new(customer_a),
            IdentityId::new(sales_b_seed.identity_id),
            "越权交接",
            None,
            Some(IdentityId::new(sales_b_seed.identity_id)),
        )
        .await
        .expect_err("归属已不符时交接必须拒绝");
    assert_eq!(err.http_status(), 404, "交接归属复核失败应 404：{err}");
    let err = facade
        .replace_payment_methods(
            &mut *tx,
            &[CustomerId::new(customer_a)],
            PaymentMethodSet::new(true, false),
            Some(IdentityId::new(sales_b_seed.identity_id)),
        )
        .await
        .expect_err("归属已不符时改支付方式必须拒绝");
    assert_eq!(err.http_status(), 404, "支付方式归属复核失败应 404：{err}");
    let profile_update = CustomerProfileUpdate {
        company_name: "归属复核".to_owned(),
        store_short_name: String::new(),
        group_name: String::new(),
        contact_name: "李四".to_owned(),
        phone: "13700000000".to_owned(),
    };
    let err = facade
        .update_profile(
            &mut *tx,
            CustomerId::new(customer_a),
            &profile_update,
            Some(IdentityId::new(sales_b_seed.identity_id)),
        )
        .await
        .expect_err("归属已不符时编辑资料必须拒绝");
    assert_eq!(err.http_status(), 404, "编辑资料归属复核失败应 404：{err}");
    let err = facade
        .set_status(
            &mut *tx,
            CustomerId::new(customer_a),
            CustomerStatus::Disabled,
            Some(IdentityId::new(sales_b_seed.identity_id)),
        )
        .await
        .expect_err("归属已不符时启停必须拒绝");
    assert_eq!(err.http_status(), 404, "启停归属复核失败应 404：{err}");
    // 归属仍属本人时同一 SQL 条件可通过。
    facade
        .assign_level(
            &mut *tx,
            CustomerId::new(customer_a),
            CustomerLevelId::new(level2_id),
            Some(IdentityId::new(sales_a_seed.identity_id)),
        )
        .await
        .expect("归属匹配时调等级应成功");
    facade
        .update_profile(
            &mut *tx,
            CustomerId::new(customer_a),
            &profile_update,
            Some(IdentityId::new(sales_a_seed.identity_id)),
        )
        .await
        .expect("归属匹配时编辑资料应成功");
    facade
        .set_status(
            &mut *tx,
            CustomerId::new(customer_a),
            CustomerStatus::Disabled,
            Some(IdentityId::new(sales_a_seed.identity_id)),
        )
        .await
        .expect("归属匹配时启停应成功");
    tx.rollback().await.expect("回滚");

    // 4) 客户交接后：原业务员读不到旧客户记录。
    let (status, transferred) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/transfer"),
        Some(&admin),
        Some(json!({
            "to_salesperson_id": sales_b_seed.identity_id,
            "reason": "返工交接"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户交接失败：{transferred}");
    let (status, visits_after) =
        get(&router, "/api/v1/sales/visits?limit=200", Some(&sales_a)).await;
    assert_eq!(status, StatusCode::OK, "交接后拜访列表失败：{visits_after}");
    assert_eq!(
        visits_after["items"].as_array().map(Vec::len),
        Some(0),
        "交接后原业务员不得读到旧客户拜访记录：{visits_after}"
    );
    let (status, follow_ups_after) = get(
        &router,
        "/api/v1/sales/follow-ups?limit=200",
        Some(&sales_a),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "交接后跟进列表失败：{follow_ups_after}"
    );
    assert_eq!(
        follow_ups_after["items"].as_array().map(Vec::len),
        Some(0),
        "交接后原业务员不得读到旧客户跟进记录：{follow_ups_after}"
    );

    // all 范围仍能看到全部 3 条。
    let (status, visits_all) = get(&router, "/api/v1/sales/visits?limit=200", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK, "all 范围拜访列表失败：{visits_all}");
    assert_eq!(
        visits_all["items"].as_array().map(Vec::len),
        Some(3),
        "all 范围应看到全部记录：{visits_all}"
    );

    cleanup(&pool, short).await;
}
async fn latest_application_audit(pool: &PgPool, customer_id: i64) -> Value {
    let value: Option<Value> = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE action = 'customer.application.submit' AND object_id = $1
          ORDER BY id DESC LIMIT 1",
    )
    .bind(customer_id)
    .fetch_one(pool)
    .await
    .expect("查申请审计");
    value.unwrap_or(Value::Null)
}

/// 邀请归因注册闭环（安全/设计评审批次）：
/// - 有效 token 落归属/命中/归属变更，审计记录 invite_id/from/to/result 且不写明文 token；
/// - 业务员停用/非业务员、邀请过期/停用、无效 token 均忽略且不阻断注册；
/// - 仅新建与驳回重提写归属；pending/approved/disabled 不写；
/// - 驳回后换邀请重提可按新邀请改归属；驳回 after_data 为实际更新后快照；
/// - 审核通过未指派保留邀请归属。
#[tokio::test]
#[ignore]
async fn invite_registration_attribution_state_gates_and_audit() {
    let url = database_url();
    let suffix = run_suffix();
    let short = &suffix[suffix.len() - 8..];
    let (router, pool) = test_state(&url).await;
    cleanup(&pool, short).await;

    let all_perms = [
        "customer.view",
        "customer.approve",
        "customer.edit",
        "price.view",
        "price.edit",
        "sales.edit",
    ];
    let (sales_a_seed, sales_a_login) =
        seed_staff(&pool, "inv", short, &all_perms, "own", "salesperson").await;
    let sales_a = staff_login(&router, &sales_a_login).await;
    let (status, invite_a_body) = post(
        &router,
        "/api/v1/sales/invites",
        Some(&sales_a),
        Some(json!({"share_target": "home"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建邀请 A 失败：{invite_a_body}");
    let invite_a_id = invite_a_body["invite_id"].as_i64().expect("invite_id");
    let invite_a_token = invite_a_body["token"].as_str().expect("token").to_owned();

    let (sales_b_seed, sales_b_login) =
        seed_staff(&pool, "invb", short, &all_perms, "own", "salesperson").await;
    let sales_b = staff_login(&router, &sales_b_login).await;
    let (status, invite_b_body) = post(
        &router,
        "/api/v1/sales/invites",
        Some(&sales_b),
        Some(json!({"share_target": "home"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建邀请 B 失败：{invite_b_body}");
    let invite_b_id = invite_b_body["invite_id"].as_i64().expect("invite_id");
    let invite_b_token = invite_b_body["token"].as_str().expect("token").to_owned();

    let (admin_seed, admin_login) =
        seed_staff(&pool, "inva", short, &all_perms, "all", "staff").await;
    let admin = staff_login(&router, &admin_login).await;
    let level_name = format!("邀请等级-{short}");
    let (status, level_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": level_name,
            "discount_bps": 1000,
            "sort_no": 1,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "建等级失败：{level_body}");
    let level_id = level_body["level_id"].as_i64().expect("level_id");

    // 0) resolve 返回业务员档案姓名；匿名可解析，只记录来源不改归属。
    let salesperson_name = format!("业务员甲-{short}");
    sqlx::query("INSERT INTO salespeople (identity_id, name, phone) VALUES ($1, $2, $3)")
        .bind(sales_a_seed.identity_id)
        .bind(&salesperson_name)
        .bind(format!("138{}", &short[..8]))
        .execute(&pool)
        .await
        .expect("种业务员档案");
    let (status, resolved) = post(
        &router,
        &format!("/api/v1/invites/{invite_a_token}/resolve"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "匿名 resolve 失败：{resolved}");
    assert_eq!(
        resolved["salesperson_name"].as_str(),
        Some(salesperson_name.as_str()),
        "resolve 应返回业务员档案姓名：{resolved}"
    );
    assert_eq!(resolved["ownership_changed"].as_bool(), Some(false));
    // D10：有效邀请（业务员存在、kind=salesperson 且启用）resolve 返回 attributable=true、原因码 null。
    assert_eq!(
        resolved["attributable"].as_bool(),
        Some(true),
        "D10 有效邀请 attributable 应为 true：{resolved}"
    );
    // B-SEC-1：null 断言锁「字段存在且为 JSON null」（.as_str()==None 在字段缺失时也成立，锁不住契约）。
    assert_eq!(
        resolved.get("attribution_blocked_reason"),
        Some(&Value::Null),
        "D10 有效邀请原因码应为显式 JSON null：{resolved}"
    );

    // 1) 新建 + 有效 token：落归属 A、命中、归属变更、审计字段正确且不含明文 token。
    let phone_1 = format!("1{}{short}", 7);
    let token_1 = mini_login(&router, &phone_1).await;
    let (status, app_1) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_1),
        Some(json!({
            "company_name": format!("邀请归因客户-{short}"),
            "store_short_name": "邀请店",
            "contact_name": "李四",
            "phone": phone_1,
            "invite_token": invite_a_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "带邀请注册失败：{app_1}");
    // D10：有效邀请真正写归属时注册响应 attribution_applied=true。
    assert_eq!(
        app_1["attribution_applied"].as_bool(),
        Some(true),
        "D10 有效邀请注册应 attribution_applied=true：{app_1}"
    );
    let customer_1 = app_1["customer_id"].as_i64().expect("customer_id");
    let owner_1: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_1)
            .fetch_one(&pool)
            .await
            .expect("查归属");
    assert_eq!(
        owner_1,
        Some(sales_a_seed.identity_id),
        "有效 token 应落归属 A"
    );
    let hits_1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1 AND customer_id = $2",
    )
    .bind(invite_a_id)
    .bind(customer_1)
    .fetch_one(&pool)
    .await
    .expect("查邀请命中");
    assert_eq!(hits_1, 1, "新建申请应记录邀请命中");
    let changes_1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM customer_ownership_changes
          WHERE customer_id = $1
            AND from_salesperson_id IS NULL
            AND to_salesperson_id = $2
            AND reason = '注册申请邀请归因'",
    )
    .bind(customer_1)
    .bind(sales_a_seed.identity_id)
    .fetch_one(&pool)
    .await
    .expect("查归属变更");
    assert_eq!(changes_1, 1, "邀请归因应留归属变更记录");
    let audit_1 = latest_application_audit(&pool, customer_1).await;
    let attr_1 = &audit_1["invite_attribution"];
    assert_eq!(attr_1["invite_id"].as_i64(), Some(invite_a_id));
    assert_eq!(attr_1["from_salesperson_id"].as_i64(), None);
    assert_eq!(
        attr_1["to_salesperson_id"].as_i64(),
        Some(sales_a_seed.identity_id)
    );
    assert_eq!(attr_1["result"].as_str(), Some("attributed"));
    assert!(
        !audit_1.to_string().contains(&invite_a_token),
        "审计不得出现明文邀请 token：{audit_1}"
    );
    assert!(
        !audit_1.to_string().contains("invite_token"),
        "审计不得写明文 token 字段：{audit_1}"
    );

    // 2) 审核通过未指派业务员：保留邀请归属 A；审核审计 after_data 与库一致。
    let (status, review_1) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_1}/review"),
        Some(&admin),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{review_1}");
    let owner_1_after: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_1)
            .fetch_one(&pool)
            .await
            .expect("查审核后归属");
    assert_eq!(
        owner_1_after,
        Some(sales_a_seed.identity_id),
        "审核未指派业务员应保留邀请归因归属"
    );
    let approve_audit_salesperson: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'salesperson_id' FROM audit_logs
          WHERE action = 'customer.approve' AND object_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(customer_1)
    .fetch_one(&pool)
    .await
    .expect("查审核审计");
    assert_eq!(
        approve_audit_salesperson,
        Some(sales_a_seed.identity_id.to_string()),
        "审核审计 salesperson_id 应与实际库一致"
    );

    // 3) approved 重提携带新邀请：不写归属、不记命中、审计 state_not_eligible。
    let (status, app_1_again) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_1),
        Some(json!({
            "company_name": format!("邀请归因客户-{short}"),
            "contact_name": "李四",
            "phone": phone_1,
            "invite_token": invite_b_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "approved 重提应成功：{app_1_again}");
    assert_eq!(app_1_again["status"].as_str(), Some("approved"));
    let owner_1_again: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_1)
            .fetch_one(&pool)
            .await
            .expect("查 approved 重提后归属");
    assert_eq!(
        owner_1_again,
        Some(sales_a_seed.identity_id),
        "approved 不得改写归属"
    );
    let hits_b_1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1 AND customer_id = $2",
    )
    .bind(invite_b_id)
    .bind(customer_1)
    .fetch_one(&pool)
    .await
    .expect("查 approved 邀请命中");
    assert_eq!(hits_b_1, 0, "approved 重提不得记录邀请命中");
    let audit_1_again = latest_application_audit(&pool, customer_1).await;
    let attr_1_again = &audit_1_again["invite_attribution"];
    assert_eq!(attr_1_again["result"].as_str(), Some("state_not_eligible"));
    assert_eq!(attr_1_again["invite_id"].as_i64(), None);
    assert_eq!(
        attr_1_again["from_salesperson_id"].as_i64(),
        Some(sales_a_seed.identity_id)
    );
    assert_eq!(
        attr_1_again["to_salesperson_id"].as_i64(),
        Some(sales_a_seed.identity_id)
    );

    // 4) pending 重提携带邀请：不写归属、不记命中。
    let phone_2 = format!("1{}{short}", 8);
    let token_2 = mini_login(&router, &phone_2).await;
    let (status, app_2) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_2),
        Some(json!({
            "company_name": format!("待审核客户-{short}"),
            "contact_name": "王五",
            "phone": phone_2
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "无邀请申请失败：{app_2}");
    // B-SEC-1：no_token（不带邀请）普通注册响应 attribution_applied=false，不写归属。
    assert_eq!(
        app_2["attribution_applied"].as_bool(),
        Some(false),
        "B-SEC-1 no_token（不带邀请）应 attribution_applied=false：{app_2}"
    );
    let customer_2 = app_2["customer_id"].as_i64().expect("customer_id");
    let audit_2_none = latest_application_audit(&pool, customer_2).await;
    assert_eq!(
        audit_2_none["invite_attribution"]["result"].as_str(),
        Some("no_token")
    );
    let (status, app_2_pending) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_2),
        Some(json!({
            "company_name": format!("待审核客户-{short}"),
            "contact_name": "王五",
            "phone": phone_2,
            "invite_token": invite_a_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "pending 重提失败：{app_2_pending}");
    let owner_2: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_2)
            .fetch_one(&pool)
            .await
            .expect("查 pending 归属");
    assert_eq!(owner_2, None, "pending 重提不得写归属");
    let hits_2: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1 AND customer_id = $2",
    )
    .bind(invite_a_id)
    .bind(customer_2)
    .fetch_one(&pool)
    .await
    .expect("查 pending 命中");
    assert_eq!(hits_2, 0, "pending 重提不得记录邀请命中");
    assert_eq!(
        latest_application_audit(&pool, customer_2).await["invite_attribution"]["result"].as_str(),
        Some("state_not_eligible")
    );

    // 5) 驳回后换邀请重提：归属从 A 改到 B；驳回 after_data 为实际更新后快照（仍归属 A）。
    let phone_3 = format!("1{}{short}", 9);
    let token_3 = mini_login(&router, &phone_3).await;
    let (status, app_3) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_3),
        Some(json!({
            "company_name": format!("驳回重提客户-{short}"),
            "contact_name": "赵六",
            "phone": phone_3,
            "invite_token": invite_a_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建待驳回客户失败：{app_3}");
    let customer_3 = app_3["customer_id"].as_i64().expect("customer_id");
    let (status, rejected) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_3}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": "资料不完整"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "驳回失败：{rejected}");
    let reject_audit: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE action = 'customer.reject' AND object_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(customer_3)
    .fetch_one(&pool)
    .await
    .expect("查驳回审计");
    assert_eq!(reject_audit["status"].as_str(), Some("rejected"));
    assert_eq!(
        reject_audit["salesperson_id"].as_i64(),
        Some(sales_a_seed.identity_id),
        "驳回 after_data 必须反映库中实际归属（不得写 null）：{reject_audit}"
    );
    assert_eq!(reject_audit["reject_reason"].as_str(), Some("资料不完整"));
    let (status, reapplied_3) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_3),
        Some(json!({
            "company_name": format!("驳回重提客户-{short}"),
            "contact_name": "赵六",
            "phone": phone_3,
            "invite_token": invite_b_token,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "驳回后换邀请重提失败：{reapplied_3}"
    );
    // B-SEC-1：reassigned 表示归属已改派给新业务员 B，attribution_applied 必须为 true
    //（库内 customers.salesperson_id 已实际改写，前端不得再提示「归属未生效」）。
    assert_eq!(
        reapplied_3["attribution_applied"].as_bool(),
        Some(true),
        "B-SEC-1 驳回重提改派(reassigned)应 attribution_applied=true：{reapplied_3}"
    );
    let owner_3: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_3)
            .fetch_one(&pool)
            .await
            .expect("查驳回重提后归属");
    assert_eq!(
        owner_3,
        Some(sales_b_seed.identity_id),
        "驳回重提应按新邀请归因到 B（不得锁死旧业务员 A）"
    );
    let changes_3: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM customer_ownership_changes
          WHERE customer_id = $1
            AND from_salesperson_id = $2
            AND to_salesperson_id = $3
            AND reason = '注册申请邀请归因'",
    )
    .bind(customer_3)
    .bind(sales_a_seed.identity_id)
    .bind(sales_b_seed.identity_id)
    .fetch_one(&pool)
    .await
    .expect("查驳回重提归属变更");
    assert_eq!(changes_3, 1, "驳回换邀请应留 A→B 归属变更");
    let audit_3 = latest_application_audit(&pool, customer_3).await;
    let attr_3 = &audit_3["invite_attribution"];
    assert_eq!(attr_3["invite_id"].as_i64(), Some(invite_b_id));
    assert_eq!(
        attr_3["from_salesperson_id"].as_i64(),
        Some(sales_a_seed.identity_id)
    );
    assert_eq!(
        attr_3["to_salesperson_id"].as_i64(),
        Some(sales_b_seed.identity_id)
    );
    assert_eq!(attr_3["result"].as_str(), Some("reassigned"));
    assert!(!audit_3.to_string().contains(&invite_b_token));

    // 5b) 客户已归属 B 时再次驳回并带 B 的邀请重提：kept_existing（原归属即该业务员），
    // attribution_applied 仍为 true；不新增归属变更（归属未变），仍记来源命中。
    // 归属变更条数与重提前比较，而非写死绝对值。
    let changes_before_kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM customer_ownership_changes
          WHERE customer_id = $1 AND reason = '注册申请邀请归因'",
    )
    .bind(customer_3)
    .fetch_one(&pool)
    .await
    .expect("查 kept_existing 前归属变更条数");
    let (status_reject, _) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_3}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": "需复核"})),
    )
    .await;
    assert_eq!(status_reject, StatusCode::OK, "二次驳回失败");
    let (status, kept_3) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_3),
        Some(json!({
            "company_name": format!("驳回重提客户-{short}"),
            "contact_name": "赵六",
            "phone": phone_3,
            "invite_token": invite_b_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "kept_existing 重提失败：{kept_3}");
    assert_eq!(
        kept_3["attribution_applied"].as_bool(),
        Some(true),
        "B-SEC-1 kept_existing（原归属即该业务员）应 attribution_applied=true：{kept_3}"
    );
    let owner_kept: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_3)
            .fetch_one(&pool)
            .await
            .expect("查 kept_existing 归属");
    assert_eq!(
        owner_kept,
        Some(sales_b_seed.identity_id),
        "kept_existing 归属应保持 B 不变"
    );
    let changes_kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM customer_ownership_changes
          WHERE customer_id = $1 AND reason = '注册申请邀请归因'",
    )
    .bind(customer_3)
    .fetch_one(&pool)
    .await
    .expect("查 kept_existing 归属变更条数");
    assert_eq!(
        changes_kept, changes_before_kept,
        "kept_existing 不新增归属变更（归属未变）"
    );
    let hits_kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1 AND customer_id = $2",
    )
    .bind(invite_b_id)
    .bind(customer_3)
    .fetch_one(&pool)
    .await
    .expect("查 kept_existing 命中");
    assert_eq!(
        hits_kept, 2,
        "kept_existing 仍记来源命中（上一次改派 + 本次保持）"
    );
    let audit_kept = latest_application_audit(&pool, customer_3).await;
    assert_eq!(
        audit_kept["invite_attribution"]["result"].as_str(),
        Some("kept_existing")
    );

    // 6) 业务员停用：有效邀请行仍解析到该业务员，但归因忽略、不记命中、不阻断注册。
    let (sales_d_seed, sales_d_login) =
        seed_staff(&pool, "invd", short, &all_perms, "own", "salesperson").await;
    let sales_d = staff_login(&router, &sales_d_login).await;
    let (status, invite_d_body) = post(
        &router,
        "/api/v1/sales/invites",
        Some(&sales_d),
        Some(json!({"share_target": "home"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建邀请 D 失败：{invite_d_body}");
    let invite_d_id = invite_d_body["invite_id"].as_i64().expect("invite_id");
    let invite_d_token = invite_d_body["token"].as_str().expect("token").to_owned();
    // D10：停用业务员后邀请仍 200 可解析，但 attributable=false 并附原因码（不含敏感信息）。
    // 注意：resolve 端点本身记录一次匿名来源命中（U02 语义）；下方 hits 断言以「注册归因不额外记命中」为准。
    sqlx::query("UPDATE identities SET status = 'disabled' WHERE id = $1")
        .bind(sales_d_seed.identity_id)
        .execute(&pool)
        .await
        .expect("停用业务员 D");
    let (status, resolved_d) = post(
        &router,
        &format!("/api/v1/invites/{invite_d_token}/resolve"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "D10 停用业务员邀请仍应 200 可解析：{resolved_d}"
    );
    assert_eq!(
        resolved_d["attributable"].as_bool(),
        Some(false),
        "D10 停用业务员 attributable 应为 false：{resolved_d}"
    );
    assert_eq!(
        resolved_d["attribution_blocked_reason"].as_str(),
        Some("inactive_salesperson"),
        "D10 停用业务员原因码应为 inactive_salesperson：{resolved_d}"
    );
    let phone_4 = format!("1{}{short}", 0);
    let token_4 = mini_login(&router, &phone_4).await;
    let (status, app_4) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_4),
        Some(json!({
            "company_name": format!("停用业务员客户-{short}"),
            "contact_name": "钱七",
            "phone": phone_4,
            "invite_token": invite_d_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "业务员停用不应阻断注册：{app_4}");
    // D10：停用业务员时注册仍完成，但 attribution_applied=false、不写归属。
    assert_eq!(
        app_4["attribution_applied"].as_bool(),
        Some(false),
        "D10 停用业务员注册应 attribution_applied=false：{app_4}"
    );
    let customer_4 = app_4["customer_id"].as_i64().expect("customer_id");
    let owner_4: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_4)
            .fetch_one(&pool)
            .await
            .expect("查停用业务员归属");
    assert_eq!(owner_4, None, "业务员停用不得落归属");
    let hits_4: i64 =
        sqlx::query_scalar("SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1")
            .bind(invite_d_id)
            .fetch_one(&pool)
            .await
            .expect("查停用业务员命中");
    // D10：停用业务员时，注册归因本身不得写归属/写命中；唯一命中来自上面那次匿名 resolve（U02 来源记录）。
    assert_eq!(
        hits_4, 1,
        "业务员停用：注册归因不得额外记命中（仅匿名 resolve 的来源命中）"
    );
    let audit_4 = latest_application_audit(&pool, customer_4).await;
    let attr_4 = &audit_4["invite_attribution"];
    assert_eq!(attr_4["invite_id"].as_i64(), Some(invite_d_id));
    assert_eq!(attr_4["result"].as_str(), Some("inactive_salesperson"));
    assert_eq!(attr_4["to_salesperson_id"].as_i64(), None);

    // 7) 非业务员身份的邀请行：同样按 inactive_salesperson 忽略。
    let kind_token = format!("kind-token-{short}");
    let kind_invite_id: i64 = sqlx::query_scalar(
        "INSERT INTO salesperson_invites (token, salesperson_identity_id, expires_at)
         VALUES ($1, $2, now() + interval '1 day') RETURNING id",
    )
    .bind(&kind_token)
    .bind(admin_seed.identity_id)
    .fetch_one(&pool)
    .await
    .expect("种非业务员邀请");
    // B-SEC-1：非业务员（kind=staff）邀请 resolve 仍 200，但 attributable=false 且原因码 inactive_salesperson。
    let (status, resolved_kind) = post(
        &router,
        &format!("/api/v1/invites/{kind_token}/resolve"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "非业务员邀请仍应 200 可解析：{resolved_kind}"
    );
    assert_eq!(
        resolved_kind["attributable"].as_bool(),
        Some(false),
        "B-SEC-1 非业务员邀请 attributable 应为 false：{resolved_kind}"
    );
    assert_eq!(
        resolved_kind["attribution_blocked_reason"].as_str(),
        Some("inactive_salesperson"),
        "B-SEC-1 非业务员邀请原因码应为 inactive_salesperson：{resolved_kind}"
    );
    let phone_5 = format!("1{}{short}", 1);
    let token_5 = mini_login(&router, &phone_5).await;
    let (status, app_5) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_5),
        Some(json!({
            "company_name": format!("非业务员邀请客户-{short}"),
            "contact_name": "孙八",
            "phone": phone_5,
            "invite_token": kind_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "非业务员邀请不应阻断注册：{app_5}");
    assert_eq!(
        app_5["attribution_applied"].as_bool(),
        Some(false),
        "B-SEC-1 非业务员邀请注册应 attribution_applied=false：{app_5}"
    );
    let customer_5 = app_5["customer_id"].as_i64().expect("customer_id");
    let owner_5: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_5)
            .fetch_one(&pool)
            .await
            .expect("查非业务员归属");
    assert_eq!(owner_5, None);
    let hits_5: i64 =
        sqlx::query_scalar("SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1")
            .bind(kind_invite_id)
            .fetch_one(&pool)
            .await
            .expect("查非业务员命中");
    // B-SEC-1：非业务员邀请唯一命中来自上面那次匿名 resolve（U02），注册归因不额外写命中。
    assert_eq!(
        hits_5, 1,
        "非业务员邀请：注册归因不得额外记命中（仅匿名 resolve 来源命中）"
    );
    let audit_5 = latest_application_audit(&pool, customer_5).await;
    assert_eq!(
        audit_5["invite_attribution"]["result"].as_str(),
        Some("inactive_salesperson")
    );
    assert_eq!(
        audit_5["invite_attribution"]["invite_id"].as_i64(),
        Some(kind_invite_id)
    );

    // 8) 邀请过期 / 邀请行停用：忽略 token、不写归属、不记命中。
    let (status, invite_exp_body) = post(
        &router,
        "/api/v1/sales/invites",
        Some(&sales_b),
        Some(json!({"share_target": "home"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "创建过期邀请失败：{invite_exp_body}"
    );
    let invite_exp_id = invite_exp_body["invite_id"].as_i64().expect("invite_id");
    let invite_exp_token = invite_exp_body["token"].as_str().expect("token").to_owned();
    sqlx::query(
        "UPDATE salesperson_invites SET expires_at = now() - interval '1 day' WHERE id = $1",
    )
    .bind(invite_exp_id)
    .execute(&pool)
    .await
    .expect("置邀请过期");
    let phone_6 = format!("1{}{short}", 2);
    let token_6 = mini_login(&router, &phone_6).await;
    let (status, app_6) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_6),
        Some(json!({
            "company_name": format!("过期邀请客户-{short}"),
            "contact_name": "周九",
            "phone": phone_6,
            "invite_token": invite_exp_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "过期邀请不应阻断注册：{app_6}");
    assert_eq!(
        app_6["attribution_applied"].as_bool(),
        Some(false),
        "B-SEC-1 过期邀请（invalid_token）应 attribution_applied=false：{app_6}"
    );
    let customer_6 = app_6["customer_id"].as_i64().expect("customer_id");
    let owner_6: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_6)
            .fetch_one(&pool)
            .await
            .expect("查过期邀请归属");
    assert_eq!(owner_6, None);
    let audit_6 = latest_application_audit(&pool, customer_6).await;
    assert_eq!(
        audit_6["invite_attribution"]["result"].as_str(),
        Some("invalid_token")
    );
    assert_eq!(audit_6["invite_attribution"]["invite_id"].as_i64(), None);

    let (status, invite_dis_body) = post(
        &router,
        "/api/v1/sales/invites",
        Some(&sales_b),
        Some(json!({"share_target": "home"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "创建停用邀请失败：{invite_dis_body}"
    );
    let invite_dis_id = invite_dis_body["invite_id"].as_i64().expect("invite_id");
    let invite_dis_token = invite_dis_body["token"].as_str().expect("token").to_owned();
    sqlx::query("UPDATE salesperson_invites SET status = 'disabled' WHERE id = $1")
        .bind(invite_dis_id)
        .execute(&pool)
        .await
        .expect("停用邀请行");
    let phone_7 = format!("1{}{short}", 3);
    let token_7 = mini_login(&router, &phone_7).await;
    let (status, app_7) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_7),
        Some(json!({
            "company_name": format!("停用邀请客户-{short}"),
            "contact_name": "吴十",
            "phone": phone_7,
            "invite_token": invite_dis_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用邀请不应阻断注册：{app_7}");
    assert_eq!(
        app_7["attribution_applied"].as_bool(),
        Some(false),
        "B-SEC-1 停用邀请行（invalid_token）应 attribution_applied=false：{app_7}"
    );
    let customer_7 = app_7["customer_id"].as_i64().expect("customer_id");
    let owner_7: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_7)
            .fetch_one(&pool)
            .await
            .expect("查停用邀请归属");
    assert_eq!(owner_7, None);
    assert_eq!(
        latest_application_audit(&pool, customer_7).await["invite_attribution"]["result"].as_str(),
        Some("invalid_token")
    );

    // 9) disabled 客户重提：不写归属、不记命中。
    let phone_8 = format!("1{}{short}", 4);
    let token_8 = mini_login(&router, &phone_8).await;
    let (status, app_8) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_8),
        Some(json!({
            "company_name": format!("停用客户-{short}"),
            "contact_name": "郑一",
            "phone": phone_8,
            "invite_token": invite_a_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "创建停用客户失败：{app_8}");
    let customer_8 = app_8["customer_id"].as_i64().expect("customer_id");
    sqlx::query("UPDATE customers SET status = 'disabled' WHERE id = $1")
        .bind(customer_8)
        .execute(&pool)
        .await
        .expect("置客户停用");
    let (status, app_8_again) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_8),
        Some(json!({
            "company_name": format!("停用客户-{short}"),
            "contact_name": "郑一",
            "phone": phone_8,
            "invite_token": invite_b_token,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "disabled 重提失败：{app_8_again}");
    assert_eq!(
        app_8_again["attribution_applied"].as_bool(),
        Some(false),
        "B-SEC-1 disabled 重提（state_not_eligible）应 attribution_applied=false：{app_8_again}"
    );
    let owner_8: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_8)
            .fetch_one(&pool)
            .await
            .expect("查 disabled 归属");
    assert_eq!(
        owner_8,
        Some(sales_a_seed.identity_id),
        "disabled 重提不得改写归属"
    );
    let hits_b_8: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM salesperson_invite_hits WHERE invite_id = $1 AND customer_id = $2",
    )
    .bind(invite_b_id)
    .bind(customer_8)
    .fetch_one(&pool)
    .await
    .expect("查 disabled 命中");
    assert_eq!(hits_b_8, 0, "disabled 重提不得记录邀请命中");
    assert_eq!(
        latest_application_audit(&pool, customer_8).await["invite_attribution"]["result"].as_str(),
        Some("state_not_eligible")
    );

    // 10) token 超长 422 字段定位。
    let phone_9 = format!("1{}{short}", 5);
    let token_9 = mini_login(&router, &phone_9).await;
    let (status, too_long) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_9),
        Some(json!({
            "company_name": format!("超长 token 客户-{short}"),
            "contact_name": "冯二",
            "phone": phone_9,
            "invite_token": "x".repeat(129)
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超长邀请 token 应 422：{too_long}"
    );
    assert!(
        too_long["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "invite_token")),
        "422 应字段定位 invite_token：{too_long}"
    );

    // 11) D10 不存在邀请：resolve 404（不返回 attributable）；注册带无效 token 仍完成、attribution_applied=false。
    let missing_token = format!("missing-token-{short}");
    let (status, missing_body) = post(
        &router,
        &format!("/api/v1/invites/{missing_token}/resolve"),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "D10 不存在邀请 resolve 应 404：{missing_body}"
    );
    assert_eq!(
        missing_body["code"].as_str(),
        Some("NOT_FOUND"),
        "D10 不存在邀请应返回 NOT_FOUND 错误码：{missing_body}"
    );
    let phone_missing = format!("1{}{short}", 6);
    let token_missing = mini_login(&router, &phone_missing).await;
    let (status, app_missing) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&token_missing),
        Some(json!({
            "company_name": format!("无效邀请客户-{short}"),
            "contact_name": "钱十一",
            "phone": phone_missing,
            "invite_token": missing_token,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "D10 无效邀请不应阻断注册：{app_missing}"
    );
    assert_eq!(
        app_missing["attribution_applied"].as_bool(),
        Some(false),
        "D10 无效邀请注册应 attribution_applied=false：{app_missing}"
    );
    let customer_missing = app_missing["customer_id"].as_i64().expect("customer_id");
    let owner_missing: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_missing)
            .fetch_one(&pool)
            .await
            .expect("查无效邀请归属");
    assert_eq!(owner_missing, None, "D10 无效邀请不得落归属");

    cleanup(&pool, short).await;
}
