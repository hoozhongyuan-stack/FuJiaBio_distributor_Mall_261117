//! M0 ②③⑤⑦④⑥ + outbox 的端到端验证（需要真实数据库）。
//!
//! 开启方式：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m0_features -- --nocapture
//! ```
//! 未设置时整条测试跳过（CI 的纯 Rust 任务不需要数据库）。
//!
//! 一个用例串起 7 项完成判定，避免多个测试并行争用 outbox 表导致误判：
//! ② 登录/停用即失效；③ 四维权限与 403；⑤ 同键同参重放、同键不同参 409；
//! ⑦ 调价与授权变更各一条审计且只可追加；④ 200 并发零重号 + 第 10000 笔扩 5 位；
//! ⑥ 登录失败限频；outbox 消费循环把事件置为 done。

use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::{PgAdapter, downcast_tx};
use b2b_adapters::repositories::{
    PgAudit, PgDocumentSequence, PgIdempotency, PgOutbox, PgRateLimits,
};
use b2b_core::auth::hash_password;
use b2b_core::ports::UnitOfWork;
use b2b_core::{IdentityId, UserId};
use b2b_modules::{AuditEntry, AuditResult, PlatformFacade};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ADMIN_LOGIN: &str = "m0_admin";
const ADMIN_PASSWORD: &str = "M0-admin-pass";
const VIEWER_LOGIN: &str = "m0_viewer";
const VIEWER_PASSWORD: &str = "M0-viewer-pass";
const TARGET_LOGIN: &str = "m0_target";
const OTHER_LOGIN: &str = "m0_other";
const OTHER_PASSWORD: &str = "M0-other-pass";
const BRUTE_LOGIN: &str = "m0_brute";

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

/// 统一的 HTTP 调用助手：只负责拼请求、读响应，不做断言。
async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    idempotency_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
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

async fn login(router: &Router, login_name: &str, password: &str) -> (StatusCode, Value) {
    let (status, _, body) = call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await;
    (status, body)
}

/// 种一个后台身份 + 权限组，返回身份 id。
async fn seed_staff(
    pool: &PgPool,
    openid: &str,
    code: &str,
    login_name: &str,
    password: &str,
    permissions: &[&str],
) -> (UserId, IdentityId, i64) {
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (openid) VALUES ($1) ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid RETURNING id",
    )
    .bind(openid)
    .fetch_one(pool)
    .await
    .expect("种用户");

    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2)
         ON CONFLICT (code) DO UPDATE SET code = EXCLUDED.code RETURNING id",
    )
    .bind(user_id)
    .bind(code)
    .fetch_one(pool)
    .await
    .expect("种身份");

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups (name, all_warehouses, salesperson_scope, customer_scope, permissions, can_view_cost)
         VALUES ($1, true, 'all', 'all', $2, true)
         ON CONFLICT (name) DO UPDATE SET permissions = EXCLUDED.permissions, all_warehouses = true
         RETURNING id",
    )
    .bind(format!("{code}-group"))
    .bind(permissions.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>())
    .fetch_one(pool)
    .await
    .expect("种权限组");

    let password_hash = hash_password(password).expect("口令摘要");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (identity_id) DO UPDATE
           SET login_name = EXCLUDED.login_name,
               password_hash = EXCLUDED.password_hash,
               group_id = EXCLUDED.group_id",
    )
    .bind(identity_id)
    .bind(login_name)
    .bind(password_hash)
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种凭据");

    (UserId::new(user_id), IdentityId::new(identity_id), group_id)
}

async fn cleanup(pool: &PgPool) {
    // 只清本用例造的数据，按外键顺序删除；审计与 outbox 保留（只追加/仅消费者写）。
    for sql in [
        "DELETE FROM staff_credentials WHERE login_name LIKE 'm0_%'",
        "DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE openid LIKE 'm0_%')",
        "DELETE FROM principal_auth_version WHERE identity_id IN (SELECT id FROM identities WHERE code LIKE 'M0%')",
        "DELETE FROM permission_groups WHERE name LIKE 'M0%-group'",
        "DELETE FROM customer_prices WHERE customer_id IN (SELECT id FROM customers WHERE company_name LIKE 'M0%')",
        "DELETE FROM customers WHERE company_name LIKE 'M0%'",
        "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code LIKE 'M0%')",
        "DELETE FROM skus WHERE code LIKE 'M0%'",
        "DELETE FROM products WHERE code LIKE 'M0%'",
        "DELETE FROM categories WHERE name LIKE 'M0%'",
        "DELETE FROM customer_levels WHERE name LIKE 'M0%'",
        "DELETE FROM users WHERE openid LIKE 'm0_%'",
        "DELETE FROM identities WHERE code LIKE 'M0%'",
        "DELETE FROM document_sequence WHERE prefix IN ('TS', 'TZ')",
        "DELETE FROM rate_limit_counters WHERE subject LIKE 'login:m0_%'",
        "DELETE FROM idempotency_keys WHERE scope = 'document.issue' AND key LIKE 'm0-%'",
    ] {
        let _ = sqlx::query(sql).execute(pool).await;
    }
}

#[tokio::test]
async fn m0_end_to_end() {
    let Some(url) = database_url() else {
        return;
    };

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool).await;

    // ---------- 种子：管理员 / 只读客服 / 被停用者 ----------
    seed_staff(
        &pool,
        "m0_admin",
        "M0SP0001",
        ADMIN_LOGIN,
        ADMIN_PASSWORD,
        &[
            "order.view",
            "order.edit",
            "admin.identity",
            "admin.permission",
            "export.execute",
            "cost.view",
        ],
    )
    .await;
    seed_staff(
        &pool,
        "m0_viewer",
        "M0SP0002",
        VIEWER_LOGIN,
        VIEWER_PASSWORD,
        &["order.view"],
    )
    .await;
    let (_, target_identity, target_group) = seed_staff(
        &pool,
        "m0_target",
        "M0SP0003",
        TARGET_LOGIN,
        "M0-target-pass",
        &["order.view"],
    )
    .await;
    seed_staff(
        &pool,
        "m0_brute",
        "M0SP0004",
        BRUTE_LOGIN,
        "M0-brute-pass",
        &["order.view"],
    )
    .await;
    // 幂等跨用户隔离（N2）需要第二个有取号权限的身份。
    seed_staff(
        &pool,
        "m0_other",
        "M0SP0005",
        OTHER_LOGIN,
        OTHER_PASSWORD,
        &["order.view", "order.edit"],
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        b2b_core::ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());

    // ---------- ② 登录 + 当前会话 ----------
    let (status, body) = login(&router, ADMIN_LOGIN, ADMIN_PASSWORD).await;
    assert_eq!(status, StatusCode::OK, "登录失败：{body}");
    let admin_token = body["token"].as_str().expect("登录必须返回令牌").to_owned();
    assert_eq!(body["identity_code"], "M0SP0001");

    let (status, _, me) = call(
        &router,
        Method::GET,
        "/api/v1/auth/me",
        Some(&admin_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "/auth/me 失败：{me}");
    assert!(
        me["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "order.view")
    );
    assert_eq!(me["data_scope"]["all_warehouses"], true);
    assert_eq!(me["can_view_cost"], true);

    // N7：会话只存 32 字节 sha256 摘要，既不是明文也不是明文的其它编码。
    let (hash_len, equals_plain, equals_sha): (i32, bool, bool) = sqlx::query_as(
        "SELECT octet_length(token_hash),
                token_hash = convert_to($1, 'UTF8'),
                token_hash = sha256(convert_to($1, 'UTF8'))
           FROM sessions
          WHERE active_identity_id = (SELECT id FROM identities WHERE code = 'M0SP0001')
          ORDER BY id DESC LIMIT 1",
    )
    .bind(&admin_token)
    .fetch_one(&pool)
    .await
    .expect("读会话摘要");
    assert_eq!(hash_len, 32, "令牌摘要必须是 32 字节 sha256");
    assert!(!equals_plain, "库里不得出现令牌明文");
    assert!(equals_sha, "token_hash 必须是令牌的 sha256");
    println!("[N7] token_hash=32B，不等于明文，且等于 sha256(token)");

    // 错误口令 → 401 INVALID_CREDENTIALS（不泄露账号是否存在）
    let (status, body) = login(&router, ADMIN_LOGIN, "wrong-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "INVALID_CREDENTIALS");

    // ---------- ③ 权限：无授权项 → 403（不是隐藏按钮） ----------
    let (status, viewer_body) = login(&router, VIEWER_LOGIN, VIEWER_PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let viewer_token = viewer_body["token"].as_str().unwrap().to_owned();

    // N3 收尾：权限组列 can_view_cost=true，但没有 cost.view 授权项 → /auth/me 必须返回 false。
    let (status, _, viewer_me) = call(
        &router,
        Method::GET,
        "/api/v1/auth/me",
        Some(&viewer_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "/auth/me 失败：{viewer_me}");
    assert_eq!(
        viewer_me["can_view_cost"], false,
        "列 true 但缺 cost.view 时 /auth/me 必须报不可见（N3）：{viewer_me}"
    );

    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", target_identity.get()),
        Some(&viewer_token),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 admin.identity 必须 403：{body}"
    );
    assert_eq!(body["code"], "FORBIDDEN");

    // ---------- ⑦ 授权变更 → 审计一条 + 旧会话失效 ----------
    // 先让被改权的身份登录，改权后它的旧会话必须失败。
    let (status, target_body) = login(&router, TARGET_LOGIN, "M0-target-pass").await;
    assert_eq!(status, StatusCode::OK);
    let stale_target_token = target_body["token"].as_str().unwrap().to_owned();

    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group}/permissions"),
        Some(&admin_token),
        None,
        Some(json!({"permissions": ["order.view", "export.execute"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "授权变更失败：{body}");
    assert_eq!(body["affected_identities"], 1);

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'permission_group.updated' AND object_id = $1",
    )
    .bind(target_group)
    .fetch_one(&pool)
    .await
    .expect("查授权审计");
    assert_eq!(audit_count, 1, "一次授权变更必须恰好一条审计");

    // 旧令牌在授权变更后下一次请求即失效（② ADR-003 D2）
    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/auth/me",
        Some(&stale_target_token),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "bump 后旧会话必须失效：{body}"
    );
    assert_eq!(body["code"], "AUTH_REQUIRED");

    // 重新登录：新令牌带新版本，读到的权限已是变更后的
    let (status, target_body) = login(&router, TARGET_LOGIN, "M0-target-pass").await;
    assert_eq!(status, StatusCode::OK, "改权后重新登录失败：{target_body}");
    let target_token = target_body["token"].as_str().unwrap().to_owned();
    let (status, _, me) = call(
        &router,
        Method::GET,
        "/api/v1/auth/me",
        Some(&target_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        me["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "export.execute"),
        "新会话应读到变更后的授权：{me}"
    );

    // ---------- H1：授权委派不得提权、不得改自己所在组 ----------
    let (_, _, admin2_group) = seed_staff(
        &pool,
        "m0_admin2",
        "M0SP0006",
        "m0_admin2",
        "M0-admin2-pass",
        &["admin.permission", "order.view"],
    )
    .await;
    let (status, admin2_body) = login(&router, "m0_admin2", "M0-admin2-pass").await;
    assert_eq!(status, StatusCode::OK, "admin2 登录失败：{admin2_body}");
    let admin2_token = admin2_body["token"].as_str().unwrap().to_owned();

    // 改自己所在组 → 403（不能给自己加/减权）。
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{admin2_group}/permissions"),
        Some(&admin2_token),
        None,
        Some(json!({"permissions": ["admin.permission", "order.view"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "修改自己所在权限组必须 403：{body}"
    );

    // 授予自己没有的 cost.view → 403（授予集合必须是操作者当前授权的子集）。
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group}/permissions"),
        Some(&admin2_token),
        None,
        Some(json!({"permissions": ["order.view", "cost.view"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "超出操作者授权范围的授予必须 403：{body}"
    );

    let denied_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'permission.change' AND object_id = $1
            AND result = 'failed' AND after_data->>'change' IN ('grant_delegation_denied', 'revoke_delegation_denied')",
    )
    .bind(target_group)
    .fetch_one(&pool)
    .await
    .expect("查提权拒绝审计");
    assert!(
        denied_audits >= 1,
        "提权尝试必须留 permission.change failed 审计，实际 {denied_audits} 条"
    );

    // 子集内的正常委派仍放行（不是一刀切禁止）。
    let (status, _, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group}/permissions"),
        Some(&admin2_token),
        None,
        Some(json!({"permissions": ["order.view"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "子集委派应放行：{body}");
    println!("[H1] 自我提权/改自己组均 403 且留审计，子集委派放行");

    // ---------- ② 停用身份 → 旧会话下一次请求即失效（U03 / §13.1） ----------
    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", target_identity.get()),
        Some(&admin_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用身份失败：{body}");
    assert_eq!(body["changed"], true);

    let (status, _, body) = call(
        &router,
        Method::GET,
        "/api/v1/auth/me",
        Some(&target_token),
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "停用身份后旧会话必须被拒：{body}"
    );
    assert_eq!(body["code"], "IDENTITY_DISABLED");

    // 重复停用：幂等，不产生第二条审计
    let (status, _, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", target_identity.get()),
        Some(&admin_token),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["changed"], false);
    let disable_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'identity.disable' AND object_id = $1",
    )
    .bind(target_identity.get())
    .fetch_one(&pool)
    .await
    .expect("查停用审计");
    assert_eq!(disable_audits, 1, "重复停用不得重复审计");

    // ---------- ⑦ 一次调价 → 一条审计（对象为 customer_prices 行） ----------
    let customer_id: i64 = sqlx::query_scalar(
        "WITH u AS (INSERT INTO users (openid) VALUES ('m0_customer') ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid RETURNING id),
              i AS (INSERT INTO identities (user_id, kind, code) SELECT id, 'customer', 'M0KH0001' FROM u
                    ON CONFLICT (code) DO UPDATE SET code = EXCLUDED.code RETURNING id),
              l AS (INSERT INTO customer_levels (name) VALUES ('M0等级') ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name RETURNING id)
         INSERT INTO customers (identity_id, level_id, company_name, phone, status)
         SELECT i.id, l.id, 'M0客户', '13900000001', 'approved' FROM i, l
         ON CONFLICT (identity_id) DO UPDATE SET company_name = EXCLUDED.company_name
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO categories (name)
         SELECT 'M0分类'
          WHERE NOT EXISTS (SELECT 1 FROM categories WHERE name = 'M0分类' AND parent_id IS NULL)",
    )
    .execute(&pool)
    .await
    .expect("种分类");
    let category_id: i64 = sqlx::query_scalar(
        "SELECT id FROM categories WHERE name = 'M0分类' AND parent_id IS NULL ORDER BY id LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("取分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ('M0P0001', 'M0商品', $1, 'on')
         ON CONFLICT (code) DO UPDATE SET name = EXCLUDED.name
         RETURNING id",
    )
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, base_unit)
         VALUES ($1, 'M0S0001', '瓶')
         ON CONFLICT (code) DO UPDATE SET base_unit = EXCLUDED.base_unit
         RETURNING id",
    )
    .bind(product_id)
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let sku_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 6000)
         ON CONFLICT (sku_id, unit_name) DO UPDATE SET base_price_cent = EXCLUDED.base_price_cent
         RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种 SKU 单位");
    sqlx::query(
        "INSERT INTO customer_prices (customer_id, sku_unit_id, amount_cent)
         VALUES ($1, $2, 5000)
         ON CONFLICT (customer_id, sku_unit_id) DO UPDATE SET amount_cent = 5000",
    )
    .bind(customer_id)
    .bind(sku_unit_id)
    .execute(&pool)
    .await
    .expect("种专属价");

    // 调价与审计同事务：走平台门面写 audit_logs，价格更新在同一事务内。
    let platform = PlatformFacade::new(
        Arc::new(PgDocumentSequence),
        Arc::new(PgAudit),
        Arc::new(PgIdempotency),
        Arc::new(PgOutbox),
        Arc::new(PgRateLimits::new(pool.clone())),
    );
    let uow = adapter.unit_of_work();
    let mut tx = uow.begin().await.expect("开启调价事务");
    {
        let tx_ref = downcast_tx(&mut *tx).expect("事务句柄");
        sqlx::query(
            "UPDATE customer_prices SET amount_cent = 4800, updated_at = now()
              WHERE customer_id = $1 AND sku_unit_id = $2",
        )
        .bind(customer_id)
        .bind(sku_unit_id)
        .execute(&mut **tx_ref)
        .await
        .expect("调价");
    }
    let mut entry = AuditEntry::ok("price.change", "customer_prices", Some(customer_id));
    entry.actor_identity = Some("staff:M0SP0001".to_owned());
    entry.before_data = Some(json!({"amount_cent": 5000}));
    entry.after_data = Some(json!({"amount_cent": 4800}));
    entry.result = AuditResult::Ok;
    platform
        .append_audit(&mut *tx, &entry)
        .await
        .expect("写调价审计");
    tx.commit().await.expect("提交调价事务");

    let price_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'price.change' AND object_id = $1",
    )
    .bind(customer_id)
    .fetch_one(&pool)
    .await
    .expect("查调价审计");
    assert_eq!(price_audits, 1);

    // 审计只可追加：运行账号 UPDATE / DELETE 必须 42501
    let audit_id: i64 =
        sqlx::query_scalar("SELECT id FROM audit_logs WHERE action = 'price.change' LIMIT 1")
            .fetch_one(&pool)
            .await
            .expect("取审计 id");
    for sql in [
        "UPDATE audit_logs SET action = 'tamper' WHERE id = $1",
        "DELETE FROM audit_logs WHERE id = $1",
    ] {
        let err = sqlx::query(sql)
            .bind(audit_id)
            .execute(&pool)
            .await
            .expect_err("审计表必须拒绝改写");
        let code = err
            .as_database_error()
            .and_then(|db| db.code())
            .unwrap_or_default()
            .to_string();
        assert_eq!(code, "42501", "审计表改写应被拒绝：{err}");
    }

    // ---------- ⑤ 幂等：同键同参重放、同键不同参 409 ----------
    let auth = Some(admin_token.as_str());
    let (status, _, first) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        auth,
        Some("m0-idem-1"),
        Some(json!({"prefix": "TS", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "首次取号失败：{first}");
    assert_eq!(first["replayed"], false);
    let first_no = first["document_no"].as_str().unwrap().to_owned();

    let (status, _, replay) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        auth,
        Some("m0-idem-1"),
        Some(json!({"prefix": "TS", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["replayed"], true, "同键同参必须重放");
    assert_eq!(replay["document_no"], first_no, "重放必须返回首次单号");

    let (status, _, conflict) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        auth,
        Some("m0-idem-1"),
        Some(json!({"prefix": "TZ", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同键不同参必须 409：{conflict}"
    );
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // N2：A 的 key 被 B 复用，B 不得拿到 A 的响应，也不得被判 409。
    let (status, other_body) = login(&router, OTHER_LOGIN, OTHER_PASSWORD).await;
    assert_eq!(status, StatusCode::OK, "第二个身份登录失败：{other_body}");
    let other_token = other_body["token"].as_str().unwrap().to_owned();
    let (status, _, a_issued) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        auth,
        Some("m0-cross-1"),
        Some(json!({"prefix": "TS", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "A 取号失败：{a_issued}");
    let a_no = a_issued["document_no"].as_str().unwrap().to_owned();

    let (status, _, b_issued) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        Some(&other_token),
        Some("m0-cross-1"),
        Some(json!({"prefix": "TS", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "B 用同一个 key 必须独立取号，而不是 409/重放：{b_issued}"
    );
    assert_eq!(b_issued["replayed"], false);
    assert_ne!(b_issued["document_no"], a_no, "B 绝不能拿到 A 的单号（N2）");
    let cross_rows: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT actor_identity_id) FROM idempotency_keys
          WHERE scope = 'document.issue' AND key = 'm0-cross-1'",
    )
    .fetch_one(&pool)
    .await
    .expect("查幂等行");
    assert_eq!(cross_rows, 2, "同一 key 必须按 actor 各占一行");

    // A 自己重放仍然命中首次结果（隔离不破坏本用户的幂等）。
    let (status, _, replay_a) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        auth,
        Some("m0-cross-1"),
        Some(json!({"prefix": "TS", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay_a["replayed"], true);
    assert_eq!(replay_a["document_no"], a_no);
    println!(
        "[N2] A/B 同 key 各得单号：A={a_no} B={}",
        b_issued["document_no"]
    );

    // ---------- ④ 200 并发零重号 ----------
    let mut tasks = Vec::with_capacity(200);
    for _ in 0..200 {
        let router = router.clone();
        let token = admin_token.clone();
        tasks.push(tokio::spawn(async move {
            let (status, _, body) = call(
                &router,
                Method::POST,
                "/api/v1/platform/document-numbers",
                Some(&token),
                None,
                Some(json!({"prefix": "TS", "business_date": "2026-12-17"})),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "并发取号失败：{body}");
            body["document_no"].as_str().expect("单号").to_owned()
        }));
    }
    let mut numbers = HashSet::new();
    for task in tasks {
        numbers.insert(task.await.expect("并发任务"));
    }
    assert_eq!(numbers.len(), 200, "200 并发必须零重号");
    println!("[④] 200 并发取号：{} 个互异单号", numbers.len());

    // 第 10000 笔自然扩 5 位
    sqlx::query(
        "INSERT INTO document_sequence (prefix, business_date, last_serial)
         VALUES ('TZ', DATE '2026-12-17', 9999)
         ON CONFLICT (prefix, business_date) DO UPDATE SET last_serial = 9999",
    )
    .execute(&pool)
    .await
    .expect("预置流水 9999");
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        auth,
        None,
        Some(json!({"prefix": "TZ", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["document_no"], "TZ2026121710000",
        "第 10000 笔必须扩为 5 位"
    );
    println!("[④] 第 10000 笔：{}", body["document_no"]);

    // ---------- ⑥ 登录失败限频（§14.2） ----------
    // 限频是 60s 固定窗口：循环若跨过窗口边界，计数会从 1 重新开始。
    // 因此持续尝试直到出现 429（同一窗口内最多 10 次失败，30 次必然命中），
    // 再确认锁定态只升不降且带 Retry-After。
    let mut limited_headers = HeaderMap::new();
    let mut limited_body = Value::Null;
    let mut limited = false;
    for _ in 0..30 {
        let (status, headers, body) = call(
            &router,
            Method::POST,
            "/api/v1/auth/staff/login",
            None,
            None,
            Some(json!({"login_name": BRUTE_LOGIN, "password": "wrong"})),
        )
        .await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            limited_headers = headers;
            limited_body = body;
            break;
        }
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "未触发限频时必须是凭据错误：{body}"
        );
    }
    assert!(limited, "连续失败必须在同一窗口内触发 429：{limited_body}");
    assert_eq!(limited_body["code"], "RATE_LIMITED");
    assert!(
        limited_headers.get("retry-after").is_some(),
        "429 必须带 Retry-After（ADR-002 D6）"
    );
    println!(
        "[⑥] 连续失败限频生效：status=429, retry-after={:?}",
        limited_headers.get("retry-after")
    );

    // H2：锁定期内即使口令正确也不能登录（先判锁、再验口令）。
    let (status, body) = login(&router, BRUTE_LOGIN, "M0-brute-pass").await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "锁定期内正确口令也必须 429：{body}"
    );

    // H2：成功登录不计数——连续 15 次正确登录都必须 200。
    for attempt in 1..=15 {
        let (status, body) = login(&router, OTHER_LOGIN, OTHER_PASSWORD).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "第 {attempt} 次正确登录被限频（说明成功也计数了）：{body}"
        );
    }

    // H2：失败计数在成功登录后清零，不会长期拖累正常用户。
    for _ in 0..5 {
        let _ = login(&router, OTHER_LOGIN, "wrong-password").await;
    }
    let (status, body) = login(&router, OTHER_LOGIN, OTHER_PASSWORD).await;
    assert_eq!(status, StatusCode::OK, "清零后正确登录必须成功：{body}");
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM rate_limit_counters WHERE subject = $1 AND action = 'auth.login'",
    )
    .bind(format!("login:{}", OTHER_LOGIN.to_lowercase()))
    .fetch_one(&pool)
    .await
    .expect("查失败计数");
    assert_eq!(remaining, 0, "成功登录必须清零失败计数");

    // H2：登录名/口令长度上限（超长直接 422，不进哈希）。
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": "a".repeat(65), "password": "x"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超长登录名：{body}"
    );
    let (status, _, body) = call(
        &router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": OTHER_LOGIN, "password": "p".repeat(129)})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "超长口令：{body}");
    println!("[H2] 失败计数/成功清零/锁定先判/长度上限均符合预期");

    // ---------- outbox：消费循环把事件置 done，且事务内无外部 IO ----------
    let worker = state.outbox_worker(Arc::new(b2b_app::worker::dispatcher(&state)));
    let mut processed = 0usize;
    for _ in 0..40 {
        let count = worker.run_once().await.expect("outbox 消费");
        if count == 0 {
            break;
        }
        processed += count;
    }
    assert!(processed >= 1, "至少要消费到一条事件");
    // 只统计本用例产生的聚合：其他测试二进制并发运行时会写自己的 outbox 事件。
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events
          WHERE status IN ('pending','processing')
            AND ((aggregate_type = 'permission_group' AND aggregate_id = $1)
              OR (aggregate_type = 'identity' AND aggregate_id = $2))",
    )
    .bind(target_group)
    .bind(target_identity.get())
    .fetch_one(&pool)
    .await
    .expect("查 outbox");
    assert_eq!(pending, 0, "消费循环跑完后不应有滞留事件");
    println!("[outbox] 已消费 {processed} 条事件，滞留 0 条");

    cleanup(&pool).await;
}
