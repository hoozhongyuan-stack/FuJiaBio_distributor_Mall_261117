//! B3/S10 协议管理（真实数据库，迁移 0026）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_ci' \
//! B2B_TEST_MIGRATOR_DATABASE_URL='postgres://b2b_migrator:local_migrator@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test b3_agreements -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//! 清理必须用迁移器/owner 连接（`b2b_login` 无 `agreement_versions` DELETE，且无 `audit_logs` DELETE）。
//!
//! 覆盖：
//! 1) 全链路：建草稿 → 小程序读不到（404）→ 发布 → 小程序读到 → 发新版本（旧版 archived 仍可追溯）
//!    → 小程序读到新版 → 下线 → 小程序 404；审计各一条且不含正文；
//! 2) HTML 正文经既有 `sanitize_detail_html` 白名单清洗（`<script>` / `onerror` / `javascript:` 向量）；
//! 3) 无 `agreement.manage` 403 且写 `access.denied`；引导账号经真实 PUT 授予新权限码后可访问；
//! 4) 同协议并发发布仅一版生效（后到 409）；状态冲突 409 顶层平铺 `current_status`。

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

const PASSWORD: &str = "B3-agreements-pass";

static AGREEMENT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

fn cleanup_database_url() -> String {
    for key in [
        "B2B_TEST_MIGRATOR_DATABASE_URL",
        "B2B_TEST_OWNER_DATABASE_URL",
    ] {
        if let Ok(url) = std::env::var(key) {
            if !url.trim().is_empty() {
                return url;
            }
        }
    }
    panic!(
        "必须设置 B2B_TEST_MIGRATOR_DATABASE_URL（迁移器/owner 连接）用于清理：\
         b2b_login 无 agreement_versions/audit_logs DELETE 权限，清理会静默失败"
    );
}

fn run_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(SEQ.fetch_add(1, Ordering::Relaxed));
    let pid = u128::from(std::process::id());
    let mixed = nanos
        .wrapping_add(pid.wrapping_mul(1_000_003))
        .wrapping_add(seq.wrapping_mul(97_409));
    format!("{:012}", mixed % 1_000_000_000_000)
}

async fn send_full(
    router: &Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("路由可用");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let (status, _headers, bytes) = send_full(router, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn call_full(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some((name, value)) = extra_header {
        builder = builder.header(name, value);
    }
    let request = match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("构造请求"),
        None => builder.body(Body::empty()).expect("构造请求"),
    };
    send_full(router, request).await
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

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, Some(token), None).await
}

async fn post(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    call(router, Method::POST, uri, Some(token), Some(body)).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    role: &str,
    permissions: &[&str],
) -> (i64, i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("B3-agr-group-{tag}-{role}"))
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("b3_agr_{tag}_{role}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b3_agr_staff_{tag}_{role}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B3AGR{tag}{role}"))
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
        Some(json!({"login_name": login_name, "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

/// 清理夹具：协议版本表全清（本二进制独占协议数据），并按 tag 清审计/账号/权限组。
async fn cleanup(tag: &str) {
    let url = cleanup_database_url();
    let pool = PgPool::connect(&url).await.expect("连接清理库");
    let like = format!("%{tag}%");
    for sql in [
        "DELETE FROM agreement_versions",
        "DELETE FROM audit_logs WHERE actor_user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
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
        sqlx::query(sql)
            .bind(&like)
            .execute(&pool)
            .await
            .unwrap_or_else(|err| panic!("清理夹具失败（{sql}）：{err}"));
    }
    pool.close().await;
}

async fn build_router(url: &str) -> Router {
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    let adapter = Arc::new(PgAdapter::connect(url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    b2b_app::build_router(state)
}

async fn audit_rows(
    pool: &PgPool,
    actor_user_id: i64,
    action: &str,
) -> Vec<(Option<Value>, Option<Value>)> {
    sqlx::query_as(
        "SELECT before_data, after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = $2
          ORDER BY id",
    )
    .bind(actor_user_id)
    .bind(action)
    .fetch_all(pool)
    .await
    .expect("查协议审计")
}

#[tokio::test]
#[ignore]
async fn agreement_lifecycle_public_read_sanitize_audit_and_rbac() {
    let _guard = AGREEMENT_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let router = build_router(&url).await;

    let (admin_user_id, _admin_identity, admin_login) =
        add_staff(&pool, tag, "admin", &["agreement.manage"]).await;
    let admin_token = staff_login(&router, &admin_login).await;

    // 0) 匿名可读：尚无生效版本时 404（不泄露草稿）。
    let (status, body) = call(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "无生效版本应 404：{body}");
    assert_eq!(body["code"], "NOT_FOUND");

    // 1) 建草稿 v1：正文含 <script> / onerror / javascript: 向量，写侧必须走既有白名单清洗。
    let body_marker_v1 = format!("正文唯一标记V1-{tag}");
    let dirty_v1 = format!(
        "<p>{body_marker_v1}</p>\
         <script>alert('xss-script')</script>\
         <img src=\"/api/v1/files/1\" onerror=\"alert('xss-onerror')\">\
         <a href=\"javascript:alert('xss-js')\">危险链接</a>\
         <a href=\"https://mall.example.com/safe\">安全链接</a>"
    );
    let (status, draft_v1) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
        json!({"title": "注册协议 v1", "content_html": dirty_v1}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建草稿失败：{draft_v1}");
    assert_eq!(draft_v1["version_no"], 1);
    assert_eq!(draft_v1["status"], "draft");
    assert_eq!(draft_v1["published_at"], Value::Null);
    let clean_v1 = draft_v1["content_html"].as_str().expect("content_html");
    assert!(
        clean_v1.contains(&body_marker_v1),
        "正文内容应保留：{clean_v1}"
    );
    assert!(!clean_v1.contains("<script"), "script 必须剥离：{clean_v1}");
    assert!(
        !clean_v1.contains("xss-script"),
        "script 内容必须剥离：{clean_v1}"
    );
    assert!(
        !clean_v1.contains("onerror"),
        "onerror 必须剥离：{clean_v1}"
    );
    assert!(
        !clean_v1.contains("javascript:"),
        "javascript: 必须剥离：{clean_v1}"
    );
    assert!(
        clean_v1.contains("https://mall.example.com/safe"),
        "安全链接应保留：{clean_v1}"
    );
    let (db_content, db_status, db_published): (
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
    ) = sqlx::query_as(
        "SELECT v.content_html, v.status, v.published_at
               FROM agreement_versions v
               JOIN agreements a ON a.id = v.agreement_id
              WHERE a.code = 'register' AND v.version_no = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("直查草稿 v1");
    assert_eq!(db_content, clean_v1, "落库正文必须是清洗后内容");
    assert_eq!(db_status, "draft");
    assert!(db_published.is_none());

    // 审计：新建一条，只记类型/版本号/标题/哈希/长度，不含正文。
    let created_audits = audit_rows(&pool, admin_user_id, "agreement.version_created").await;
    assert_eq!(created_audits.len(), 1, "新建草稿应写一条审计");
    let after = created_audits[0].1.as_ref().expect("after_data");
    assert_eq!(after["code"], "register");
    assert_eq!(after["version_no"], 1);
    assert_eq!(after["title"], "注册协议 v1");
    assert!(
        after["content_sha256"]
            .as_str()
            .is_some_and(|hash| hash.len() == 64),
        "审计应记正文哈希：{after}"
    );
    assert!(
        !after.to_string().contains(&body_marker_v1),
        "审计不得包含正文：{after}"
    );

    // 2) 草稿阶段：小程序读不到（404），后台列表/详情/版本可见草稿。
    let (status, body) = call(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "草稿不得被小程序读到：{body}"
    );
    let (status, detail) = get(&router, "/api/v1/admin/agreements/register", &admin_token).await;
    assert_eq!(status, StatusCode::OK, "后台详情失败：{detail}");
    assert_eq!(detail["current"], Value::Null, "未发布时 current 为空");
    assert_eq!(detail["versions"][0]["version_no"], 1);
    assert_eq!(detail["versions"][0]["status"], "draft");
    let (status, list) = get(&router, "/api/v1/admin/agreements", &admin_token).await;
    assert_eq!(status, StatusCode::OK, "后台列表失败：{list}");
    assert!(
        list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["code"] == "register" && item["current"].is_null()),
        "列表应包含 register 且 current 为空：{list}"
    );

    // 3) 发布 v1：同协议最多一版生效；小程序可读。
    let (status, published_v1) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/1/publish",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v1 失败：{published_v1}");
    assert_eq!(published_v1["status"], "published");
    assert!(
        published_v1["published_at"].is_string(),
        "发布应写入生效时间"
    );
    let (db_status, db_published): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as(
            "SELECT v.status, v.published_at
           FROM agreement_versions v JOIN agreements a ON a.id = v.agreement_id
          WHERE a.code = 'register' AND v.version_no = 1",
        )
        .fetch_one(&pool)
        .await
        .expect("直查发布后 v1");
    assert_eq!(db_status, "published");
    assert!(db_published.is_some());
    assert_eq!(
        audit_rows(&pool, admin_user_id, "agreement.published")
            .await
            .len(),
        1
    );

    let (status, public_v1) = call(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布后小程序应可读：{public_v1}");
    assert_eq!(public_v1["code"], "register");
    assert_eq!(public_v1["version_no"], 1);
    assert_eq!(public_v1["title"], "注册协议 v1");
    assert_eq!(public_v1["content_html"], clean_v1);
    assert!(public_v1["published_at"].is_string());
    assert!(
        public_v1.get("status").is_none(),
        "小程序响应不暴露状态/历史"
    );

    // 公开读响应头：Cache-Control: no-cache + ETag（"<sha256>"）；If-None-Match 命中返回 304。
    let (status, headers, bytes) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-cache"),
        "公开端点必须带 Cache-Control: no-cache"
    );
    let etag_v1 = headers
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .expect("公开端点必须带 ETag")
        .to_owned();
    assert!(
        etag_v1.starts_with('"')
            && etag_v1.ends_with('"')
            && etag_v1.trim_matches('"').len() == 64
            && etag_v1
                .trim_matches('"')
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()),
        "ETag 必须是 64 位小写 SHA-256 引号格式：{etag_v1}"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
        public_v1,
        "带 headers 的读取响应体应与普通读取一致"
    );
    let (status, headers304, bytes304) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        Some(("if-none-match", etag_v1.as_str())),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED, "If-None-Match 命中应 304");
    assert!(bytes304.is_empty(), "304 响应体应为空");
    assert_eq!(
        headers304
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-cache"),
        "304 仍应带 Cache-Control"
    );
    assert_eq!(
        headers304.get("etag").and_then(|value| value.to_str().ok()),
        Some(etag_v1.as_str()),
        "304 仍应带 ETag"
    );

    // 4) 发新版本 v2（草稿）：小程序仍只读到 v1，不泄露草稿。
    let body_marker_v2 = format!("正文唯一标记V2-{tag}");
    let clean_v2 = format!("<p>{body_marker_v2}</p>");
    let (status, draft_v2) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
        json!({"title": "注册协议 v2", "content_html": clean_v2}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建 v2 草稿失败：{draft_v2}");
    assert_eq!(draft_v2["version_no"], 2);
    let (status, still_v1) = call(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(still_v1["version_no"], 1, "新草稿不得顶替生效版本");
    assert!(
        !still_v1.to_string().contains(&body_marker_v2),
        "小程序响应不得泄露 v2 草稿：{still_v1}"
    );

    // 5) 发布 v2：旧版 v1 置 archived 且保留生效时间，小程序只读到 v2。
    let (status, published_v2) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/2/publish",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v2 失败：{published_v2}");
    assert_eq!(published_v2["status"], "published");
    let (v1_status, v1_published, v2_status): (
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        String,
    ) = sqlx::query_as(
        "SELECT
           (SELECT status FROM agreement_versions v JOIN agreements a ON a.id = v.agreement_id
             WHERE a.code = 'register' AND v.version_no = 1),
           (SELECT published_at FROM agreement_versions v JOIN agreements a ON a.id = v.agreement_id
             WHERE a.code = 'register' AND v.version_no = 1),
           (SELECT status FROM agreement_versions v JOIN agreements a ON a.id = v.agreement_id
             WHERE a.code = 'register' AND v.version_no = 2)",
    )
    .fetch_one(&pool)
    .await
    .expect("直查 v1/v2 状态");
    assert_eq!(v1_status, "archived", "发布新版后旧版应 archived");
    assert!(v1_published.is_some(), "旧版归档后保留生效时间");
    assert_eq!(v2_status, "published");
    let published_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agreement_versions v JOIN agreements a ON a.id = v.agreement_id
          WHERE a.code = 'register' AND v.status = 'published'",
    )
    .fetch_one(&pool)
    .await
    .expect("查生效版本数");
    assert_eq!(published_count, 1, "同一协议最多一版 published");

    let (status, public_v2) = call(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(public_v2["version_no"], 2);
    assert_eq!(public_v2["title"], "注册协议 v2");
    assert_eq!(public_v2["content_html"], clean_v2);
    assert!(
        !public_v2.to_string().contains(&body_marker_v1),
        "小程序只返回新版，不泄露旧版：{public_v2}"
    );
    // 内容变化后 ETag 变化；旧 ETag 不再 304，新 ETag 命中 304。
    let (status, headers_v2, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let etag_v2 = headers_v2
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .expect("v2 ETag")
        .to_owned();
    assert_ne!(etag_v2, etag_v1, "发布新内容后 ETag 必须变化");
    let (status, _, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        Some(("if-none-match", etag_v1.as_str())),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "旧 ETag 不应命中 304（内容已变化）");
    let (status, _, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        Some(("if-none-match", etag_v2.as_str())),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED, "新 ETag 应命中 304");

    // 旧版本仍可追溯：后台版本历史 + 版本详情均可读 archived 旧版完整正文。
    let (status, history) = get(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "版本历史失败：{history}");
    let items = history["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["version_no"], 2);
    assert_eq!(items[0]["status"], "published");
    assert_eq!(items[1]["version_no"], 1);
    assert_eq!(items[1]["status"], "archived");
    let (status, v1_detail) = get(
        &router,
        "/api/v1/admin/agreements/register/versions/1",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "旧版本详情应可追溯：{v1_detail}");
    assert_eq!(v1_detail["status"], "archived");
    assert!(
        v1_detail["content_html"]
            .as_str()
            .is_some_and(|content| content.contains(&body_marker_v1)),
        "旧版本正文仍可读：{v1_detail}"
    );
    let (status, detail) = get(&router, "/api/v1/admin/agreements/register", &admin_token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["current"]["version_no"], 2);
    assert_eq!(detail["versions"][1]["version_no"], 1);

    // 6) 下线 v2：published → archived，小程序 404；历史仍可追溯；重复下线/发布非草稿 409。
    let (status, offlined) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/2/offline",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "下线 v2 失败：{offlined}");
    assert_eq!(offlined["status"], "archived");
    assert!(offlined["published_at"].is_string(), "下线保留生效时间");
    let (status, headers_404, body_404) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
        None,
    )
    .await;
    let body: Value = serde_json::from_slice(&body_404).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::NOT_FOUND, "下线后小程序应 404：{body}");
    assert_eq!(body["code"], "NOT_FOUND");
    assert!(
        headers_404.get("etag").is_none(),
        "下线后 404 不应再返回 ETag"
    );
    assert_eq!(
        audit_rows(&pool, admin_user_id, "agreement.offlined")
            .await
            .len(),
        1
    );
    let (status, v2_detail) = get(
        &router,
        "/api/v1/admin/agreements/register/versions/2",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "下线版本仍可追溯：{v2_detail}");
    assert_eq!(v2_detail["status"], "archived");

    let audits_before_409 = (
        audit_rows(&pool, admin_user_id, "agreement.version_created")
            .await
            .len(),
        audit_rows(&pool, admin_user_id, "agreement.published")
            .await
            .len(),
        audit_rows(&pool, admin_user_id, "agreement.offlined")
            .await
            .len(),
    );
    let (status, body) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/2/offline",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复下线应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "archived");
    assert!(
        body["allowed_actions"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    let (status, body) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/1/publish",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "发布 archived 版本应 409：{body}"
    );
    assert_eq!(body["current_status"], "archived");
    assert!(
        body["allowed_actions"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "archived 版本发布冲突无动作：{body}"
    );
    // 409 拒绝不写审计（重复下线/发布 archived 两次 409 后计数不变）。
    assert_eq!(
        (
            audit_rows(&pool, admin_user_id, "agreement.version_created")
                .await
                .len(),
            audit_rows(&pool, admin_user_id, "agreement.published")
                .await
                .len(),
            audit_rows(&pool, admin_user_id, "agreement.offlined")
                .await
                .len(),
        ),
        audits_before_409,
        "409 拒绝不得写审计（新建/发布/下线计数不变）"
    );

    // 草稿不能下线：409 顶层 current_status=draft。
    let (status, draft_v3) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
        json!({"title": "注册协议 v3", "content_html": "<p>v3 草稿</p>"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建 v3 失败：{draft_v3}");
    let audits_before_draft_409 = (
        audit_rows(&pool, admin_user_id, "agreement.version_created")
            .await
            .len(),
        audit_rows(&pool, admin_user_id, "agreement.published")
            .await
            .len(),
        audit_rows(&pool, admin_user_id, "agreement.offlined")
            .await
            .len(),
    );
    let (status, body) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/3/offline",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "草稿下线应 409：{body}");
    assert_eq!(body["current_status"], "draft");
    assert_eq!(
        body["allowed_actions"],
        json!(["publish"]),
        "草稿下线冲突应给出真实可行动作 publish：{body}"
    );
    // 409 拒绝不写审计（新建/发布/下线计数与 409 前一致）。
    let audits_after_409 = (
        audit_rows(&pool, admin_user_id, "agreement.version_created")
            .await
            .len(),
        audit_rows(&pool, admin_user_id, "agreement.published")
            .await
            .len(),
        audit_rows(&pool, admin_user_id, "agreement.offlined")
            .await
            .len(),
    );
    assert_eq!(
        audits_after_409, audits_before_draft_409,
        "409 拒绝不得写审计（新建/发布/下线计数不变）"
    );

    // 7) 输入校验与未知资源：422 字段级 / 404。
    for (label, payload, field) in [
        (
            "空白标题",
            json!({"title": "   ", "content_html": "<p>x</p>"}),
            "title",
        ),
        (
            "空正文",
            json!({"title": "标题", "content_html": "   "}),
            "content_html",
        ),
        (
            "仅脚本正文",
            json!({"title": "标题", "content_html": "<script>alert(1)</script>"}),
            "content_html",
        ),
        (
            "NUL 正文",
            json!({"title": "标题", "content_html": "bad\u{0000}text"}),
            "content_html",
        ),
    ] {
        let (status, body) = post(
            &router,
            "/api/v1/admin/agreements/register/versions",
            &admin_token,
            payload,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} 应 422：{body}"
        );
        assert!(
            body["details"]
                .as_array()
                .expect("details")
                .iter()
                .any(|item| item["field"] == field),
            "{label} 422 应指向 {field}：{body}"
        );
    }
    // 清洗后膨胀超限：原文 12000 字未超 50000，但 `&` → `&amp;` 后 60000 字 → 422 字段级。
    let version_count_before_expand: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    let (status, body) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
        json!({"title": "膨胀正文", "content_html": "&".repeat(12_000)}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "清洗后膨胀超限应 422：{body}"
    );
    assert!(
        body["details"]
            .as_array()
            .expect("details")
            .iter()
            .any(|item| item["field"] == "content_html"),
        "膨胀超限 422 应指向 content_html：{body}"
    );
    let version_count_after_expand: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    assert_eq!(
        version_count_before_expand, version_count_after_expand,
        "清洗后超限不得写入版本"
    );

    let (status, body) = post(
        &router,
        "/api/v1/admin/agreements/unknown/versions",
        &admin_token,
        json!({"title": "标题", "content_html": "<p>x</p>"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知协议应 404：{body}");
    let (status, body) = get(
        &router,
        "/api/v1/admin/agreements/register/versions/999",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "未知版本应 404：{body}");

    // code 闭集：非闭集（%00 / 大小写变体 / 注入串）直接 404 不落 SQL；
    // 「从未发布」（privacy）与「不存在」（unknown）响应体除 request_id 外逐字节相同。
    let version_count_before_closed: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    for bad_code in [
        "reg%00ister",
        "%00",
        "REGISTER",
        "Privacy",
        "register%27%20OR%201%3D1--",
        "register%20",
    ] {
        let uri = format!("/api/v1/agreements/{bad_code}");
        let (status, headers, bytes) =
            call_full(&router, Method::GET, &uri, None, None, None).await;
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "非闭集 code（{bad_code}）应 404 而非 500：{body}"
        );
        assert_eq!(body["code"], "NOT_FOUND");
        assert!(headers.get("etag").is_none());
    }
    let (status, _headers, bytes_privacy) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/privacy",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "从未发布的 privacy 应 404");
    let (status, _headers, bytes_missing) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/not-exists",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在的 code 应 404");
    let normalize_body = |bytes: &[u8]| -> String {
        let value: Value = serde_json::from_slice(bytes).expect("错误信封 JSON");
        let request_id = value["request_id"].as_str().expect("request_id").to_owned();
        String::from_utf8_lossy(bytes).replace(&request_id, "<request_id>")
    };
    assert_eq!(
        normalize_body(&bytes_privacy),
        normalize_body(&bytes_missing),
        "「从未发布」与「不存在」响应体除 request_id 外必须逐字节相同"
    );
    // 后台 detail 入口同样先过闭集：%00 直接 404 不落 SQL。
    let (status, body) = get(&router, "/api/v1/admin/agreements/%00", &admin_token).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "后台 detail %00 应 404 而非 500：{body}"
    );
    let version_count_after_closed: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    assert_eq!(
        version_count_before_closed, version_count_after_closed,
        "非闭集 404 不得改动版本"
    );

    // 8) 并发发布同一草稿：仅一版生效，后到 409（行锁 + 部分唯一索引兜底）。
    let (status, _v4) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
        json!({"title": "注册协议 v4", "content_html": "<p>v4</p>"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let router_a = router.clone();
    let router_b = router.clone();
    let token_a = admin_token.clone();
    let token_b = admin_token.clone();
    let (first, second) = tokio::join!(
        post(
            &router_a,
            "/api/v1/admin/agreements/register/versions/4/publish",
            &token_a,
            json!({}),
        ),
        post(
            &router_b,
            "/api/v1/admin/agreements/register/versions/4/publish",
            &token_b,
            json!({}),
        )
    );
    let statuses = [first.0, second.0];
    assert!(
        statuses.contains(&StatusCode::OK) && statuses.contains(&StatusCode::CONFLICT),
        "并发发布同一版本应一成一败（200/409），实际 {statuses:?} / {first:?} / {second:?}"
    );
    let published_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agreement_versions v JOIN agreements a ON a.id = v.agreement_id
          WHERE a.code = 'register' AND v.status = 'published'",
    )
    .fetch_one(&pool)
    .await
    .expect("并发后查生效版本数");
    assert_eq!(published_count, 1, "并发发布后仍只能有一版 published");

    // 发布 v4（不同内容）后 ETag 再次变化；旧 ETag 不再 304。
    let (status, headers_v4, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "v4 发布后公开读应 200");
    let etag_v4 = headers_v4
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .expect("v4 ETag")
        .to_owned();
    assert_ne!(etag_v4, etag_v2, "发布 v4 后 ETag 应再次变化");
    let (status, _, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        Some(("if-none-match", etag_v2.as_str())),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "旧 v2 ETag 不应命中 304");

    // 正文完全相同、只改标题与版本号重发：新 ETag 必须与旧的不同，旧 ETag 返回 200 而非 304。
    let (status, draft_v5) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &admin_token,
        json!({"title": "注册协议 v5（同正文）", "content_html": "<p>v4</p>"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "新建 v5 失败：{draft_v5}");
    assert_eq!(draft_v5["version_no"], 5);
    let (status, published_v5) = post(
        &router,
        "/api/v1/admin/agreements/register/versions/5/publish",
        &admin_token,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v5 失败：{published_v5}");
    let (status, headers_v5, bytes_v5) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "v5 发布后公开读应 200");
    let public_v5: Value = serde_json::from_slice(&bytes_v5).unwrap_or(Value::Null);
    assert_eq!(public_v5["version_no"], 5);
    assert_eq!(public_v5["title"], "注册协议 v5（同正文）");
    assert_eq!(public_v5["content_html"], "<p>v4</p>");
    let etag_v5 = headers_v5
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .expect("v5 ETag")
        .to_owned();
    assert_ne!(
        etag_v5, etag_v4,
        "正文完全相同但标题/版本号变化时 ETag 必须不同"
    );
    let (status, _, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        Some(("if-none-match", etag_v4.as_str())),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "旧 ETag（v4）在 v5 发布后应返回 200 而不是 304"
    );
    let (status, _, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/agreements/register",
        None,
        Some(("if-none-match", etag_v5.as_str())),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED, "新 ETag（v5）应命中 304");

    // 后台读版本详情也过 sanitize_detail_html_readonly：
    // 用 owner 连接模拟库内被 SQL 写脏，后台回显不得含可执行内容。
    let dirty_html = "<p>safe</p><script>alert('dirty-script')</script>\
        <img src=\"/api/v1/files/1\" onerror=\"alert('dirty-onerror')\">\
        <a href=\"javascript:alert('dirty-js')\">dirty-link</a>";
    let owner_pool = PgPool::connect(&cleanup_database_url())
        .await
        .expect("连接 owner 库");
    sqlx::query(
        "UPDATE agreement_versions
            SET content_html = $1
          WHERE agreement_id = (SELECT id FROM agreements WHERE code = 'register')
            AND version_no = 1",
    )
    .bind(dirty_html)
    .execute(&owner_pool)
    .await
    .expect("SQL 写脏版本正文");
    let (status, dirty_detail) = get(
        &router,
        "/api/v1/admin/agreements/register/versions/1",
        &admin_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "后台读脏行版本详情应 200：{dirty_detail}"
    );
    let echoed = dirty_detail["content_html"].as_str().expect("content_html");
    assert!(echoed.contains("<p>safe</p>"));
    assert!(
        !echoed.contains("<script"),
        "后台回显不得含 script：{echoed}"
    );
    assert!(
        !echoed.contains("onerror"),
        "后台回显不得含 onerror：{echoed}"
    );
    assert!(
        !echoed.contains("javascript:"),
        "后台回显不得含 javascript:：{echoed}"
    );
    assert!(
        !echoed.contains("dirty-script") && !echoed.contains("dirty-onerror"),
        "后台回显不得含可执行内容：{echoed}"
    );
    owner_pool.close().await;

    // 非 Staff 身份 + staff_credentials + 含 agreement.manage 的组：七个后台端点全 403，
    // 每次写一条 access.denied，库内版本数不变（路由 + 工作流双层 Staff 守卫）。
    let (ns_user_id, ns_identity_id, ns_login) =
        add_staff(&pool, tag, "nonstaff", &["agreement.manage"]).await;
    sqlx::query("UPDATE identities SET kind = 'salesperson' WHERE id = $1")
        .bind(ns_identity_id)
        .execute(&pool)
        .await
        .expect("把夹具身份改为非 Staff");
    let ns_token = staff_login(&router, &ns_login).await;
    let version_count_ns_before: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    let denied_count_before: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied' AND actor_user_id = $1
            AND after_data->>'permission_code' = 'agreement.manage'",
    )
    .bind(ns_user_id)
    .fetch_one(&pool)
    .await
    .expect("查非 Staff 越权审计基线");
    assert_eq!(denied_count_before, 0, "非 Staff 越权审计基线应为 0");
    let ns_endpoints: [(&str, Method, &str, Option<Value>); 7] = [
        ("list", Method::GET, "/api/v1/admin/agreements", None),
        (
            "detail",
            Method::GET,
            "/api/v1/admin/agreements/register",
            None,
        ),
        (
            "versions",
            Method::GET,
            "/api/v1/admin/agreements/register/versions",
            None,
        ),
        (
            "version_detail",
            Method::GET,
            "/api/v1/admin/agreements/register/versions/1",
            None,
        ),
        (
            "create",
            Method::POST,
            "/api/v1/admin/agreements/register/versions",
            Some(json!({"title": "越权", "content_html": "<p>越权</p>"})),
        ),
        (
            "publish",
            Method::POST,
            "/api/v1/admin/agreements/register/versions/4/publish",
            Some(json!({})),
        ),
        (
            "offline",
            Method::POST,
            "/api/v1/admin/agreements/register/versions/4/offline",
            Some(json!({})),
        ),
    ];
    for (index, (label, method, uri, payload)) in ns_endpoints.into_iter().enumerate() {
        let (status, body) = call(&router, method, uri, Some(&ns_token), payload).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "非 Staff 调用 {label} 应 403：{body}"
        );
        let denied_count: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM audit_logs
              WHERE action = 'access.denied' AND actor_user_id = $1
                AND after_data->>'permission_code' = 'agreement.manage'",
        )
        .bind(ns_user_id)
        .fetch_one(&pool)
        .await
        .expect("查非 Staff 越权审计");
        assert_eq!(
            denied_count,
            i64::try_from(index).expect("index") + 1,
            "非 Staff 每次被拒应写一条 access.denied（{label}）"
        );
    }
    let version_count_ns_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    assert_eq!(
        version_count_ns_before, version_count_ns_after,
        "非 Staff 403 不得改动库内版本数"
    );

    // 9) 权限不足 403 + access.denied（读列表与写新建各一条，库内无新增）。
    let (no_perm_user_id, _no_perm_identity, no_perm_login) =
        add_staff(&pool, tag, "noperm", &["order.view"]).await;
    let no_perm_token = staff_login(&router, &no_perm_login).await;
    let version_count_before: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    let (status, body) = get(&router, "/api/v1/admin/agreements", &no_perm_token).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无权限读协议列表应 403：{body}"
    );
    let (status, body) = post(
        &router,
        "/api/v1/admin/agreements/register/versions",
        &no_perm_token,
        json!({"title": "越权版本", "content_html": "<p>越权</p>"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无权限新建版本应 403：{body}"
    );
    let (status, body) = get(
        &router,
        "/api/v1/admin/agreements/register/versions/4",
        &no_perm_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无权限读版本详情应 403：{body}"
    );
    let version_count_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM agreement_versions")
            .fetch_one(&pool)
            .await
            .expect("查版本数");
    assert_eq!(
        version_count_before, version_count_after,
        "403 不得写入版本"
    );
    let denied_list: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied' AND actor_user_id = $1
            AND after_data->>'permission_code' = 'agreement.manage'
            AND after_data->>'endpoint_template' = '/api/v1/admin/agreements'",
    )
    .bind(no_perm_user_id)
    .fetch_one(&pool)
    .await
    .expect("查列表越权审计");
    assert_eq!(
        denied_list, 1,
        "读列表越权应写真实路由模板 /api/v1/admin/agreements 的 access.denied"
    );
    let denied_detail: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied' AND actor_user_id = $1
            AND after_data->>'permission_code' = 'agreement.manage'
            AND after_data->>'endpoint_template' IN ('/api/v1/admin/agreements/{code}/versions', '/api/v1/admin/agreements/{code}/versions/{version_no}')",
    )
    .bind(no_perm_user_id)
    .fetch_one(&pool)
    .await
    .expect("查详情越权审计");
    assert_eq!(
        denied_detail, 2,
        "写新建/读详情越权应各写真实路由模板（含 {{code}}/{{version_no}} 占位）的 access.denied"
    );

    // 10) 引导账号（admin.identity + admin.permission）经真实 PUT 向非本组 Staff 组授予 agreement.manage。
    let (_boot_user_id, _boot_identity, boot_login) =
        add_staff(&pool, tag, "boot", &["admin.identity", "admin.permission"]).await;
    let boot_token = staff_login(&router, &boot_login).await;
    let (_target_user_id, _target_identity, target_login) =
        add_staff(&pool, tag, "target", &[]).await;
    let target_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&target_login)
            .fetch_one(&pool)
            .await
            .expect("查目标组");
    let target_token_before = staff_login(&router, &target_login).await;
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group_id}/permissions"),
        Some(&boot_token),
        Some(json!({"permissions": ["agreement.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "引导授予 agreement.manage 失败：{body}"
    );
    let perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target_group_id)
            .fetch_one(&pool)
            .await
            .expect("查目标组授权");
    assert_eq!(perms, vec!["agreement.manage".to_owned()]);
    // 授权变更 bump auth_version：旧 token 401，重新登录后可访问。
    let (status, _) = get(&router, "/api/v1/admin/agreements", &target_token_before).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "授权变更后旧会话应失效");
    let target_token = staff_login(&router, &target_login).await;
    let (status, body) = get(&router, "/api/v1/admin/agreements", &target_token).await;
    assert_eq!(status, StatusCode::OK, "引导授予后目标组应可读协议：{body}");

    // 普通持有者不得转授 agreement.manage（限制转授）。
    let (_holder_user_id, _holder_identity, holder_login) = add_staff(
        &pool,
        tag,
        "holder",
        &["admin.permission", "agreement.manage"],
    )
    .await;
    let holder_token = staff_login(&router, &holder_login).await;
    let (_target2_user, _target2_identity, target2_login) =
        add_staff(&pool, tag, "target2", &[]).await;
    let target2_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&target2_login)
            .fetch_one(&pool)
            .await
            .expect("查 target2 组");
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target2_group_id}/permissions"),
        Some(&holder_token),
        Some(json!({"permissions": ["agreement.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "普通持有者转授应 403：{body}"
    );
    let target2_perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target2_group_id)
            .fetch_one(&pool)
            .await
            .expect("查 target2 组授权");
    assert!(
        !target2_perms.iter().any(|code| code == "agreement.manage"),
        "转授被拒后不得落库：{target2_perms:?}"
    );

    // 审计总体检查：已建/发布/下线各按次数落库，且任何审计都不含正文。
    assert_eq!(
        audit_rows(&pool, admin_user_id, "agreement.version_created")
            .await
            .len(),
        5,
        "新建草稿审计应有 5 条（v1/v2/v3/v4/v5）"
    );
    assert_eq!(
        audit_rows(&pool, admin_user_id, "agreement.published")
            .await
            .len(),
        4,
        "发布审计应有 4 条（v1/v2/v4 并发成功一次/v5）"
    );
    assert_eq!(
        audit_rows(&pool, admin_user_id, "agreement.offlined")
            .await
            .len(),
        1
    );
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE actor_user_id = $1
            AND (COALESCE(before_data::text, '') LIKE $2
                 OR COALESCE(after_data::text, '') LIKE $2
                 OR COALESCE(before_data::text, '') LIKE $3
                 OR COALESCE(after_data::text, '') LIKE $3)",
    )
    .bind(admin_user_id)
    .bind(format!("%{body_marker_v1}%"))
    .bind(format!("%{body_marker_v2}%"))
    .fetch_one(&pool)
    .await
    .expect("查审计正文泄漏");
    assert_eq!(leaked, 0, "协议审计不得包含正文");

    cleanup(tag).await;
}
