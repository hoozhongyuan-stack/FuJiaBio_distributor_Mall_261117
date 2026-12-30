//! 安全收尾（M4 / M5 / L1 / L3）端到端验证，需要真实数据库。
//!
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test secure_ops -- --nocapture
//! ```
//! 未设置时整条测试跳过（CI 的纯 Rust 任务不需要数据库）。
//!
//! 覆盖：
//! - L1：默认丢弃客户端 `X-Request-Id` 并回填服务端生成的编号；声明网关可信时沿用合法入站值，非法值仍重生成；
//! - L3：`Idempotency-Key` 长度/字符集非法直接 422，合法键正常取号；
//! - M4：登录成功/失败/限频命中/退出/403 越权都落审计并带 `request_id`，成功登录回填 `last_login_at`；
//! - M5：停用不存在身份 404、停用自己 403、重复停用幂等 200、审计记录真实前后状态。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::auth::hash_password;
use b2b_core::{IdentityId, UserId};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const ADMIN_LOGIN: &str = "m4_admin";
const ADMIN_PASSWORD: &str = "M4-admin-pass";
const VIEWER_LOGIN: &str = "m4_viewer";
const VIEWER_PASSWORD: &str = "M4-viewer-pass";
const TARGET_LOGIN: &str = "m4_target";
const RATE_LOGIN: &str = "m4_rate";
const FORGED_REQUEST_ID: &str = "client-forged-id-0001";

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

/// HTTP 调用助手：支持额外请求头（`X-Request-Id`、`Idempotency-Key`）。
async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let response_headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, response_headers, value)
}

async fn login(
    router: &Router,
    login_name: &str,
    password: &str,
    request_id: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut headers = Vec::new();
    if let Some(id) = request_id {
        headers.push(("x-request-id", id));
    }
    call(
        router,
        Method::POST,
        "/api/v1/auth/staff/login",
        None,
        &headers,
        Some(json!({"login_name": login_name, "password": password})),
    )
    .await
}

async fn seed_staff(
    pool: &PgPool,
    openid: &str,
    code: &str,
    login_name: &str,
    password: &str,
    permissions: &[&str],
) -> (UserId, IdentityId) {
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO users (openid) VALUES ($1)
         ON CONFLICT (openid) DO UPDATE SET openid = EXCLUDED.openid RETURNING id",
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
        "INSERT INTO permission_groups
           (name, all_warehouses, salesperson_scope, customer_scope, permissions, can_view_cost)
         VALUES ($1, true, 'all', 'all', $2, true)
         ON CONFLICT (name) DO UPDATE
           SET permissions = EXCLUDED.permissions, all_warehouses = true
         RETURNING id",
    )
    .bind(format!("{code}-group"))
    .bind(
        permissions
            .iter()
            .map(|permission| (*permission).to_owned())
            .collect::<Vec<_>>(),
    )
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
               group_id = EXCLUDED.group_id,
               last_login_at = NULL",
    )
    .bind(identity_id)
    .bind(login_name)
    .bind(password_hash)
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种凭据");

    (UserId::new(user_id), IdentityId::new(identity_id))
}

/// 查最近一条指定动作的审计：`(result, request_id, after_data)`。
async fn last_audit(pool: &PgPool, action: &str) -> Option<(String, Option<String>, Value)> {
    let row: Option<(String, Option<String>, Value)> = sqlx::query_as(
        "SELECT result, request_id, COALESCE(after_data, '{}'::jsonb)
           FROM audit_logs WHERE action = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(action)
    .fetch_optional(pool)
    .await
    .expect("查审计");
    row
}

async fn cleanup(pool: &PgPool) {
    for sql in [
        "DELETE FROM staff_credentials WHERE login_name LIKE 'm4_%'",
        "DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE openid LIKE 'm4_%')",
        "DELETE FROM principal_auth_version WHERE identity_id IN (SELECT id FROM identities WHERE code LIKE 'M4%')",
        "DELETE FROM permission_groups WHERE name LIKE 'M4%-group'",
        "DELETE FROM users WHERE openid LIKE 'm4_%'",
        "DELETE FROM identities WHERE code LIKE 'M4%'",
        "DELETE FROM rate_limit_counters WHERE subject LIKE 'login:m4_%'",
        "DELETE FROM document_sequence WHERE prefix = 'MZ'",
        "DELETE FROM idempotency_keys WHERE scope = 'document.issue' AND key LIKE 'm4-%'",
    ] {
        let _ = sqlx::query(sql).execute(pool).await;
    }
}

#[tokio::test]
async fn security_audit_and_scope_end_to_end() {
    let Some(url) = database_url() else {
        return;
    };

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool).await;

    let (_, admin_identity) = seed_staff(
        &pool,
        "m4_admin",
        "M4SP0001",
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
        "m4_viewer",
        "M4SP0002",
        VIEWER_LOGIN,
        VIEWER_PASSWORD,
        &["order.view"],
    )
    .await;
    let (_, target_identity) = seed_staff(
        &pool,
        "m4_target",
        "M4SP0003",
        TARGET_LOGIN,
        "M4-target-pass",
        &["order.view", "admin.identity"],
    )
    .await;
    seed_staff(
        &pool,
        "m4_rate",
        "M4SP0004",
        RATE_LOGIN,
        "M4-rate-pass",
        &["order.view"],
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        b2b_core::ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    // 两个路由共用同一套门面：一个默认（不信任入站编号），一个声明网关可信。
    let strict_router = b2b_app::build_router(state.clone());
    let trusted_router = b2b_app::build_router(state.with_trusted_gateway_request_id(true));

    // ---------- L1：默认丢弃客户端编号，服务端重新生成 ----------
    let (status, headers, body) = login(
        &strict_router,
        VIEWER_LOGIN,
        "wrong-password",
        Some(FORGED_REQUEST_ID),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "失败登录应为 401：{body}");
    let echoed = headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .expect("响应必须带 request_id");
    assert_ne!(
        echoed, FORGED_REQUEST_ID,
        "默认部署不得采信客户端注入的 request_id（L1）"
    );
    assert!(
        echoed.len() >= 8 && echoed.chars().all(|ch| ch.is_ascii_alphanumeric()),
        "服务端生成的 request_id 必须是合法字符集：{echoed}"
    );

    // L1：声明网关可信时沿用合法入站值。
    let (status, headers, body) = login(
        &trusted_router,
        ADMIN_LOGIN,
        ADMIN_PASSWORD,
        Some("gw-trace-0001"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "管理员登录失败：{body}");
    assert_eq!(
        headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok()),
        Some("gw-trace-0001"),
        "网关注入的合法 request_id 必须沿用"
    );
    let admin_token = body["token"].as_str().expect("令牌").to_owned();

    // ---------- M4：登录成功审计 + last_login_at ----------
    let audit = last_audit(&pool, "auth.login")
        .await
        .expect("登录成功应落审计");
    assert_eq!(audit.0, "ok");
    assert_eq!(
        audit.1.as_deref(),
        Some("gw-trace-0001"),
        "登录审计必须带 request_id"
    );
    assert_eq!(
        audit.2["identity_id"].as_i64(),
        Some(admin_identity.get()),
        "登录审计要记录身份"
    );
    let has_last_login: bool = sqlx::query_scalar(
        "SELECT last_login_at IS NOT NULL FROM staff_credentials WHERE login_name = $1",
    )
    .bind(ADMIN_LOGIN)
    .fetch_one(&pool)
    .await
    .expect("查 last_login_at");
    assert!(has_last_login, "登录成功必须回填 last_login_at（M4）");

    // L1：即使信任网关，非法编号（含空格）也要丢掉重生成。
    let (_, headers, _) = login(
        &trusted_router,
        ADMIN_LOGIN,
        ADMIN_PASSWORD,
        Some("bad id with space"),
    )
    .await;
    assert_ne!(
        headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok()),
        Some("bad id with space"),
        "含空格的 request_id 必须被丢弃"
    );

    // ---------- M4：登录失败审计 ----------

    // 再制造一次失败，确认 result='failed' 且带 request_id。
    let _ = login(&strict_router, VIEWER_LOGIN, "wrong-password", None).await;
    let failed = last_audit(&pool, "auth.login")
        .await
        .expect("失败登录要审计");
    assert_eq!(failed.0, "failed");
    assert!(
        failed.1.is_some(),
        "失败登录审计也要带服务端生成的 request_id（M4）"
    );

    // ---------- M4：限频命中审计 ----------
    // 固定窗口按 60s 对齐，多试几次保证同一窗口内累计到阈值（不会跨窗漏判）。
    let mut saw_429 = false;
    for _ in 0..25 {
        let (status, _, body) = login(&trusted_router, RATE_LOGIN, "wrong", None).await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            assert_eq!(body["code"], "RATE_LIMITED");
            saw_429 = true;
            break;
        }
    }
    assert!(saw_429, "连续失败必须触发 429");
    let limited = last_audit(&pool, "auth.login.rate_limited")
        .await
        .expect("限频命中要审计");
    assert_eq!(limited.0, "failed");
    assert!(limited.1.is_some(), "限频审计必须带 request_id（M4）");

    // ---------- L3：幂等键长度/字符集 ----------
    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        Some(&admin_token),
        &[("idempotency-key", "short")],
        Some(json!({"prefix": "MZ", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "过短幂等键必须 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "Idempotency-Key");

    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        Some(&admin_token),
        &[("idempotency-key", "bad key with space")],
        Some(json!({"prefix": "MZ", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法字符幂等键必须 422：{body}"
    );

    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        "/api/v1/platform/document-numbers",
        Some(&admin_token),
        &[("idempotency-key", "m4-idem-0001")],
        Some(json!({"prefix": "MZ", "business_date": "2026-12-17"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "合法幂等键应正常取号：{body}");

    // ---------- M4：403 越权拒绝审计 ----------
    let (status, _, viewer_body) = login(
        &trusted_router,
        VIEWER_LOGIN,
        VIEWER_PASSWORD,
        Some("gw-trace-viewer-01"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客服登录失败：{viewer_body}");
    let viewer_token = viewer_body["token"].as_str().expect("令牌").to_owned();

    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", target_identity.get()),
        Some(&viewer_token),
        &[("x-request-id", "gw-trace-viewer-02")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺少授权项必须 403：{body}");
    assert_eq!(body["code"], "FORBIDDEN");
    let denied = last_audit(&pool, "access.denied")
        .await
        .expect("403 越权必须落审计");
    assert_eq!(denied.0, "failed");
    assert_eq!(denied.1.as_deref(), Some("gw-trace-viewer-02"));
    assert_eq!(denied.2["permission_code"], "admin.identity");
    assert_eq!(
        denied.2["endpoint_template"],
        "/api/v1/admin/identities/{identity_id}/disable"
    );
    assert_eq!(denied.2["required_identity_kind"], "staff");
    assert!(denied.2.get("entry").is_none());

    // ---------- M5：停用身份的 404 / 自我保护 / 幂等 / 真实前后状态 ----------
    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        "/api/v1/admin/identities/999999999/disable",
        Some(&admin_token),
        &[],
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "不存在的身份必须 404（与幂等 200 区分）：{body}"
    );
    assert_eq!(body["code"], "NOT_FOUND");

    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", admin_identity.get()),
        Some(&admin_token),
        &[("x-request-id", "gw-trace-self-disable")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "禁止停用自己：{body}");
    let self_denied = last_audit(&pool, "identity.disable.denied")
        .await
        .expect("自我停用拒绝必须留痕");
    assert_eq!(self_denied.0, "failed");
    assert_eq!(
        self_denied.2["reason"], "不允许停用自己",
        "审计要写清拒绝原因"
    );

    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", target_identity.get()),
        Some(&admin_token),
        &[("x-request-id", "gw-trace-disable-target")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用目标失败：{body}");
    assert_eq!(body["changed"], true);
    let disabled = last_audit(&pool, "identity.disable")
        .await
        .expect("停用成功要审计");
    assert_eq!(disabled.0, "ok");
    assert_eq!(disabled.1.as_deref(), Some("gw-trace-disable-target"));
    assert_eq!(
        disabled.2["status"], "disabled",
        "审计 after_data 必须是真实新状态"
    );
    let before: Option<Value> = sqlx::query_scalar(
        "SELECT before_data FROM audit_logs WHERE action = 'identity.disable' ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&pool)
    .await
    .expect("查 before_data");
    assert_eq!(
        before.expect("before_data")["status"],
        "active",
        "审计 before_data 必须是停用前的真实状态"
    );

    // 重复停用：幂等成功（changed=false），且不新增审计。
    let audit_count_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'identity.disable'")
            .fetch_one(&pool)
            .await
            .expect("查审计数");
    let (status, _, body) = call(
        &trusted_router,
        Method::POST,
        &format!("/api/v1/admin/identities/{}/disable", target_identity.get()),
        Some(&admin_token),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复停用应幂等成功：{body}");
    assert_eq!(body["changed"], false);
    let audit_count_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'identity.disable'")
            .fetch_one(&pool)
            .await
            .expect("查审计数");
    assert_eq!(
        audit_count_before, audit_count_after,
        "幂等停用不得产生第二条审计"
    );

    // ---------- M4：退出登录审计 ----------
    let (status, _, body) = call(
        &trusted_router,
        Method::DELETE,
        "/api/v1/auth/session",
        Some(&admin_token),
        &[("x-request-id", "gw-trace-logout")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "退出登录失败：{body}");
    let logout = last_audit(&pool, "auth.logout")
        .await
        .expect("退出登录要审计");
    assert_eq!(logout.0, "ok");
    assert_eq!(logout.1.as_deref(), Some("gw-trace-logout"));
    assert_eq!(logout.2["revoked"], true);

    println!(
        "[M4/M5/L1/L3] request_id 默认重生成、审计五类齐备、停用 404/403/幂等/真实前后状态均符合预期"
    );

    cleanup(&pool).await;
}
