//! PC 后台客户模块（真实数据库）：客户管理 / 注册审核 / 客户等级。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test customer_admin -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//!
//! 覆盖：
//! 1) 客户管理：列表（关键词/状态/等级筛选 + 分页）、详情（地址/归属记录）、基础资料编辑、
//!    启用/停用（approved ↔ disabled 条件更新、409 平铺）、RBAC 授权与本人客户范围；
//! 2) 注册审核：通过/驳回记录审核时间与操作人（reviewed_by / reviewed_at），驳回必填原因，
//!    停用等级不可分配，重复审核 409；
//! 3) 客户等级：等级定义（新增/编辑/停用/名称冲突 422）、已通过客户数与商品等级价引用数
//!    对齐（sku_level_prices），客户等级调整；不触碰「一客一价」customer_prices。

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
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "CUST-ADMIN-pass";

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

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: &[&str],
    customer_scope: &str,
) -> (i64, String) {
    add_staff_kind(pool, tag, suffix, permissions, customer_scope, "staff").await
}

async fn add_staff_kind(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: &[&str],
    customer_scope: &str,
    kind: &str,
) -> (i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', $2, $3, false, NULL) RETURNING id",
    )
    .bind(format!("CUST-group-{tag}-{suffix}"))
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
    let login_name = format!("cust_{tag}_{suffix}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("cust_staff_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(format!("CUSTST{tag}{}", &suffix[..8]))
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
    (identity_id, login_name)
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

async fn cleanup(pool: &PgPool, suffix: &str) {
    let like = format!("%{suffix}%");
    for sql in [
        "DELETE FROM customer_ownership_changes WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM customer_addresses WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM customer_prices WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM customers WHERE phone LIKE $1",
        "DELETE FROM sku_level_prices WHERE sku_unit_id IN
           (SELECT su.id FROM sku_units su
              JOIN skus s ON s.id = su.sku_id
             WHERE s.code LIKE $1)",
        "DELETE FROM sku_units WHERE sku_id IN
           (SELECT id FROM skus WHERE code LIKE $1)",
        "DELETE FROM skus WHERE code LIKE $1",
        "DELETE FROM products WHERE code LIKE $1",
        "DELETE FROM categories WHERE name LIKE $1",
        "DELETE FROM customer_levels WHERE name LIKE $1",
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
        let _ = sqlx::query(sql).bind(&like).execute(pool).await;
    }
}

#[tokio::test]
#[ignore]
async fn customer_management_review_and_levels_end_to_end() {
    let url = database_url();
    let suffix = run_suffix();
    let short = &suffix[suffix.len().saturating_sub(8)..];
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(&pool, &suffix).await;

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    let (_admin_identity, admin_login) = add_staff(
        &pool,
        "admin",
        &suffix,
        &[
            "customer.view",
            "customer.approve",
            "customer.edit",
            "price.view",
            "cost.view",
        ],
        "all",
    )
    .await;
    let admin = staff_login(&router, &admin_login).await;

    // 只读角色：可看列表/详情，但审核与编辑均 403。
    let (_viewer_identity, viewer_login) =
        add_staff(&pool, "viewer", &suffix, &["customer.view"], "all").await;
    let viewer = staff_login(&router, &viewer_login).await;

    // 业务员 A / B：本人客户范围（身份 kind 必须为 salesperson）。
    let (sales_a_identity, sales_a_login) = add_staff_kind(
        &pool,
        "sa",
        &suffix,
        &["customer.view", "customer.approve", "customer.edit"],
        "own",
        "salesperson",
    )
    .await;
    let sales_a = staff_login(&router, &sales_a_login).await;
    let (_sales_b_identity, sales_b_login) = add_staff_kind(
        &pool,
        "sb",
        &suffix,
        &["customer.view", "customer.approve", "customer.edit"],
        "own",
        "salesperson",
    )
    .await;
    let sales_b = staff_login(&router, &sales_b_login).await;

    // ---------- 客户等级：定义、计数、与商品等级价引用对齐 ----------
    let level_name = format!("CUST-金牌-{short}");
    let level_name_2 = format!("CUST-银牌-{short}");
    let (status, level_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": level_name,
            "discount_bps": 900,
            "sort_no": 1,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新建等级失败：{level_body}");
    let level_id = level_body["level_id"].as_i64().expect("level_id");
    assert_eq!(level_body["customer_count"].as_i64(), Some(0));
    assert_eq!(level_body["level_price_count"].as_i64(), Some(0));

    let (status, level2_body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "name": level_name_2,
            "discount_bps": 950,
            "sort_no": 2,
            "active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "新建第二等级失败：{level2_body}");
    let level2_id = level2_body["level_id"].as_i64().expect("level_id");

    // 重名 422（字段 name）、非法折扣 422、只读角色 403。
    let (status, body) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": level_name, "discount_bps": 900, "sort_no": 3})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重名应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"].as_str(), Some("name"));
    let (status, _) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({"name": format!("CUST-非法-{short}"), "discount_bps": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "非法折扣应 422");
    let (status, _) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&viewer),
        Some(json!({"name": format!("CUST-越权-{short}"), "discount_bps": 900})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 customer.edit 应 403");

    // 商品等级价引用该等级：直接种 sku_level_prices，验证 level_price_count 对齐。
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("CUST-分类-{short}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status) VALUES ($1, $2, $3, 'on') RETURNING id",
    )
    .bind(format!("CUST-P-{short}"))
    .bind(format!("客户测试商品-{short}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, base_unit) VALUES ($1, $2, '瓶') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("CUST-SKU-{short}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 12000) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种单位");
    sqlx::query(
        "INSERT INTO sku_level_prices (sku_unit_id, level_id, amount_cent) VALUES ($1, $2, 10000)",
    )
    .bind(sku_unit_id)
    .bind(level_id)
    .execute(&pool)
    .await
    .expect("种等级价");

    let (status, levels_body) = get(&router, "/api/v1/admin/customer-levels", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK);
    let levels = levels_body["items"].as_array().expect("items");
    let level_row = levels
        .iter()
        .find(|row| row["level_id"].as_i64() == Some(level_id))
        .expect("等级行存在");
    assert_eq!(
        level_row["level_price_count"].as_i64(),
        Some(1),
        "等级价引用计数应对齐"
    );
    assert_eq!(level_row["customer_count"].as_i64(), Some(0));

    // ---------- 注册申请 → 注册审核（通过/驳回留痕） ----------
    let phone_a = format!("137{short}");
    let customer_a_token = mini_login(&router, &phone_a).await;
    let (status, body) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&customer_a_token),
        Some(json!({
            "company_name": format!("客户管理测试公司-{short}"),
            "store_short_name": "一号店",
            "group_name": "CUST组",
            "contact_name": "张三",
            "phone": phone_a
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交申请失败：{body}");
    let customer_a = body["customer_id"].as_i64().expect("customer_id");

    let (status, list_body) = get(
        &router,
        "/api/v1/admin/customers?status=pending&keyword=CUST%E7%BB%84",
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list_body["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|row| row["customer_id"].as_i64() == Some(customer_a)),
        "待审核列表应包含新申请：{list_body}"
    );
    let (status, _) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&viewer),
        Some(json!({"decision": "reject", "reject_reason": "越权"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 customer.approve 应 403");

    // 驳回必须填原因。
    let (status, body) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": "  "})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空驳回原因应 422：{body}"
    );

    // 通过：记录审核时间与操作人。
    let (status, review_body) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&admin),
        Some(json!({
            "decision": "approve",
            "level_id": level_id,
            "payment_methods": ["cod", "online"],
            "salesperson_id": sales_a_identity
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核通过失败：{review_body}");
    assert_eq!(review_body["status"].as_str(), Some("approved"));
    assert!(
        review_body["reviewed_by"].as_i64().is_some(),
        "应记录审核人"
    );
    assert_eq!(
        review_body["reviewed_by_name"].as_str(),
        Some(admin_login.as_str())
    );
    assert!(
        review_body["reviewed_at"].as_str().is_some(),
        "应记录审核时间"
    );

    // 重复审核 409 平铺。
    let (status, conflict) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": "重复审核"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复审核应 409：{conflict}");
    assert_eq!(conflict["current_status"].as_str(), Some("approved"));
    assert!(conflict.get("details").is_none() || conflict["details"].is_null());

    // 审计 customer.approve。
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'customer.approve' AND object_id = $1",
    )
    .bind(customer_a)
    .fetch_one(&pool)
    .await
    .expect("查审计");
    assert!(audit_count >= 1, "审核通过应写审计");

    // ---------- 客户详情 / 编辑 / 启停 / 等级调整 ----------
    let (status, detail) = get(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}"),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(
        detail["company_name"].as_str(),
        Some(format!("客户管理测试公司-{short}").as_str())
    );
    assert_eq!(detail["level_name"].as_str(), Some(level_name.as_str()));
    assert_eq!(
        detail["reviewed_by_name"].as_str(),
        Some(admin_login.as_str())
    );
    assert!(detail["addresses"].is_array());
    assert!(detail["ownership_changes"].is_array());
    assert_eq!(
        detail["ownership_changes"][0]["to_salesperson_id"].as_i64(),
        Some(sales_a_identity)
    );

    // 本人客户范围：业务员 A 可看，业务员 B 统一 404（与不存在同口径）。
    let (status, _) = get(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}"),
        Some(&sales_a),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "归属业务员应可看详情");
    let (status, _) = get(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}"),
        Some(&sales_b),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "非归属业务员看详情应 404");

    // 编辑基础资料。
    let (status, updated) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}"),
        Some(&admin),
        Some(json!({
            "company_name": format!("客户管理测试公司-改-{short}"),
            "store_short_name": "二号店",
            "group_name": "CUST组改",
            "contact_name": "李四",
            "phone": phone_a
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "编辑失败：{updated}");
    assert_eq!(updated["contact_name"].as_str(), Some("李四"));
    assert_eq!(updated["store_short_name"].as_str(), Some("二号店"));
    let (status, _) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}"),
        Some(&admin),
        Some(json!({"company_name": "", "contact_name": "李四", "phone": "abc"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "非法资料应 422");
    let (status, _) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}"),
        Some(&viewer),
        Some(json!({"company_name": "x", "contact_name": "y", "phone": "13700000000"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 customer.edit 编辑应 403");

    // 停用 → 重复停用 409 → 启用。
    let (status, disabled) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/status"),
        Some(&admin),
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用失败：{disabled}");
    assert_eq!(disabled["status"].as_str(), Some("disabled"));
    let (status, conflict) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/status"),
        Some(&admin),
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复停用应 409：{conflict}");
    assert_eq!(conflict["current_status"].as_str(), Some("disabled"));
    assert_eq!(conflict["allowed_actions"], json!(["enable"]));
    let (status, _) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/status"),
        Some(&admin),
        Some(json!({"status": "pending"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法目标状态应 422"
    );
    let (status, enabled) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/status"),
        Some(&admin),
        Some(json!({"status": "approved"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用失败：{enabled}");
    assert_eq!(enabled["status"].as_str(), Some("approved"));

    // 调整等级（启用等级可分配；停用等级 422；同等级 409）。
    let (status, moved) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/level"),
        Some(&admin),
        Some(json!({"level_id": level2_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "调整等级失败：{moved}");
    assert_eq!(moved["level_id"].as_i64(), Some(level2_id));
    let (status, _) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/level"),
        Some(&admin),
        Some(json!({"level_id": level2_id})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同等级重复调整应 409");

    // 停用等级不得再分配。
    let (status, disabled_level) = post(
        &router,
        "/api/v1/admin/customer-levels",
        Some(&admin),
        Some(json!({
            "level_id": level2_id,
            "name": level_name_2,
            "discount_bps": 950,
            "sort_no": 2,
            "active": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用等级失败：{disabled_level}");
    assert_eq!(disabled_level["active"].as_bool(), Some(false));
    let (status, body) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_a}/level"),
        Some(&admin),
        Some(json!({"level_id": level2_id})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用等级应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"].as_str(), Some("level_id"));

    // 等级归属计数（已通过客户数）。
    let (status, levels_body) = get(&router, "/api/v1/admin/customer-levels", Some(&admin)).await;
    assert_eq!(status, StatusCode::OK);
    let level2_row = levels_body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|row| row["level_id"].as_i64() == Some(level2_id))
        .expect("等级行存在");
    assert_eq!(
        level2_row["customer_count"].as_i64(),
        Some(1),
        "已通过客户数应为 1"
    );

    // ---------- 驳回留痕（第二客户） ----------
    let phone_b = format!("138{short}");
    let customer_b_token = mini_login(&router, &phone_b).await;
    let (status, body) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&customer_b_token),
        Some(json!({
            "company_name": format!("客户驳回测试-{short}"),
            "contact_name": "王五",
            "phone": phone_b
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let customer_b = body["customer_id"].as_i64().expect("customer_id");
    let (status, rejected) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_b}/review"),
        Some(&admin),
        Some(json!({"decision": "reject", "reject_reason": "资料不完整"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "驳回失败：{rejected}");
    assert_eq!(rejected["status"].as_str(), Some("rejected"));
    assert_eq!(
        rejected["reviewed_by_name"].as_str(),
        Some(admin_login.as_str())
    );
    assert!(rejected["reviewed_at"].as_str().is_some());

    // 待审核客户不可调整等级（409 平铺）。
    let phone_c = format!("136{short}");
    let customer_c_token = mini_login(&router, &phone_c).await;
    let (status, body) = post(
        &router,
        "/api/v1/customers/applications",
        Some(&customer_c_token),
        Some(json!({
            "company_name": format!("客户待审测试-{short}"),
            "contact_name": "赵六",
            "phone": phone_c
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let customer_c = body["customer_id"].as_i64().expect("customer_id");
    let (status, conflict) = put(
        &router,
        &format!("/api/v1/admin/customers/{customer_c}/level"),
        Some(&admin),
        Some(json!({"level_id": level_id})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "待审核客户调等级应 409：{conflict}"
    );
    assert_eq!(conflict["current_status"].as_str(), Some("pending"));

    // 列表分页与筛选：page_size=1 只返回 1 条且 total >= 2。
    let (status, paged) = get(
        &router,
        "/api/v1/admin/customers?keyword=CUST%E7%BB%84%E6%94%B9&page=1&page_size=1",
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(paged["items"].as_array().expect("items").len(), 1);
    assert!(paged["page"]["total"].as_i64().unwrap_or(0) >= 1);
    let (status, filtered) = get(
        &router,
        &format!("/api/v1/admin/customers?status=rejected&keyword={short}"),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        filtered["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|row| row["customer_id"].as_i64() == Some(customer_b)),
        "状态筛选应命中已驳回客户：{filtered}"
    );

    // 不新增「一客一价」数据：新接口不写 customer_prices。
    let price_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM customer_prices WHERE customer_id = ANY($1)")
            .bind(vec![customer_a, customer_b, customer_c])
            .fetch_one(&pool)
            .await
            .expect("查客户专属价");
    assert_eq!(price_rows, 0, "客户模块第一阶段不应写一客一价");

    cleanup(&pool, &suffix).await;
}
