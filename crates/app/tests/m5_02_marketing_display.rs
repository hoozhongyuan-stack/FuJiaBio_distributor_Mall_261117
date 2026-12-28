//! M5-02 营销素材与小程序公开展示（真实数据库，U200–U201 + M5-01 遗留收口）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test m5_02_marketing_display -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M5-02-pass";
const PNG_BYTES: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
];
const PDF_BYTES: &[u8] = b"%PDF-1.4\n% M5-02 test\n";

struct Fixture {
    pool: PgPool,
    router: Router,
    product_on: i64,
    decorator: String,
    viewer: String,
    customer: String,
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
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

async fn send_bytes(router: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>, String) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes()
        .to_vec();
    (status, bytes, content_type)
}

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = key {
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

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, Some(token), None, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, Some(token), key, body).await
}

async fn put(router: &Router, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
    call(router, Method::PUT, uri, Some(token), None, body).await
}

async fn delete(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::DELETE, uri, Some(token), None, None).await
}

#[allow(clippy::too_many_arguments)]
async fn upload_material(
    router: &Router,
    token: Option<&str>,
    name: &str,
    kind: &str,
    content_type: &str,
    bytes: &[u8],
    key: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/admin/materials?name={name}&kind={kind}"))
        .header("content-type", content_type);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
        .body(Body::from(bytes.to_vec()))
        .expect("构造上传请求");
    send(router, request).await
}

async fn download_file(
    router: &Router,
    token: Option<&str>,
    file_id: i64,
) -> (StatusCode, Vec<u8>, String) {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"));
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::empty()).expect("构造下载请求");
    send_bytes(router, request).await
}

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("M5-02-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_02_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_02_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST02{suffix}{tag}"))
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
    login_name
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/staff/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"login_name": login_name, "password": PASSWORD}).to_string(),
        ))
        .expect("构造登录请求");
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn seed_customer(pool: &PgPool, tag: &str) -> (i64, String) {
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5-02等级{tag}"))
    .fetch_one(pool)
    .await
    .expect("种等级");
    let token = format!("m5-02-customer-{tag}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_02_customer_{tag}"))
            .bind(format!("1370{tag}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5KH02{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status, group_name,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '联系人', $4, 'approved', $5, true, true, now())
         RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("M5-02客户{tag}"))
    .bind(format!("1370{tag}"))
    .bind(format!("M5-02分组{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO sessions
           (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种客户会话");
    (customer_id, token)
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_02_marketing_display 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    let _category_visible: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M5-02分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_on: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5-02 在架商品', $2, 'on') RETURNING id",
    )
    .bind(format!("M502P{tag}"))
    .bind(_category_visible)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let now = Utc::now();
    let _coupon_active: i64 = sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'no_threshold', 500, 0, 10, 10, 0, 1, $2, $3, 'active') RETURNING id",
    )
    .bind(format!("M5-02券{tag}"))
    .bind(now - chrono::Duration::hours(1))
    .bind(now + chrono::Duration::days(10))
    .fetch_one(&pool)
    .await
    .expect("种券");

    let decorator_login = add_staff(
        &pool,
        tag,
        "decorate",
        vec![
            "marketing.decorate".to_owned(),
            "material.manage".to_owned(),
        ],
    )
    .await;
    let viewer_login = add_staff(&pool, tag, "viewer", vec!["marketing.view".to_owned()]).await;
    let (_customer_id, customer) = seed_customer(&pool, tag).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let decorator = staff_login(&router, &decorator_login).await;
    let viewer = staff_login(&router, &viewer_login).await;

    Fixture {
        pool,
        router,
        product_on,
        decorator,
        viewer,
        customer,
    }
}

fn notice_component() -> Value {
    json!({"component_type": "notice", "sort_no": 1, "title": "公告", "config": {}, "ref_ids": []})
}

impl Fixture {
    async fn upload_png(&self, name: &str, key: &str) -> Value {
        let (status, body) = upload_material(
            &self.router,
            Some(&self.decorator),
            name,
            "image",
            "image/png",
            PNG_BYTES,
            Some(key),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "上传素材失败：{body}");
        body
    }

    async fn publish(&self, page_id: i64, key: &str) -> Value {
        let (status, body) = post(
            &self.router,
            &format!("/api/v1/admin/pages/{page_id}/publish"),
            &self.decorator,
            Some(key),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "发布页面失败：{body}");
        body
    }
}

/// U200：公共素材上传（类型/魔数/大小/配额/幂等/权限/审计）→ CRUD → M5-01 绑定 → 发布 → 小程序可见（端到端）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u200_material_upload_crud_public_file_and_e2e_bind_publish_visible() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;

    // 权限：无 marketing.decorate 403（R12 全店，customer_target 仅角色门禁）。
    let (status, _) = upload_material(
        &fx.router,
        Some(&fx.viewer),
        "deny",
        "image",
        "image/png",
        PNG_BYTES,
        Some(&format!("deny-{tag}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "viewer 无 marketing.decorate 应 403"
    );
    let (status, _) = get(&fx.router, "/api/v1/admin/materials", &fx.viewer).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 参数/类型/魔数/大小校验。
    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "missing-key",
        "image",
        "image/png",
        PNG_BYTES,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "Idempotency-Key");

    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "",
        "image",
        "image/png",
        PNG_BYTES,
        Some(&format!("empty-name-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "name");

    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "bad-kind",
        "video",
        "image/png",
        PNG_BYTES,
        Some(&format!("bad-kind-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "kind");

    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "bad-mime",
        "image",
        "text/plain",
        PNG_BYTES,
        Some(&format!("bad-mime-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "Content-Type");

    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "pdf-as-image",
        "image",
        "application/pdf",
        PDF_BYTES,
        Some(&format!("pdf-as-image-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "Content-Type");

    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "magic-mismatch",
        "image",
        "image/png",
        PDF_BYTES,
        Some(&format!("magic-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "file");

    let (status, body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "empty-file",
        "image",
        "image/png",
        b"",
        Some(&format!("empty-file-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "file");

    // 5 MiB 整边界：恰好 5 MiB（PNG 魔数 + 填充）可入。
    let mut exact_5mib = vec![0_u8; 5 * 1024 * 1024];
    exact_5mib[..PNG_BYTES.len()].copy_from_slice(PNG_BYTES);
    let (status, exact_body) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "exact-5mib",
        "image",
        "image/png",
        &exact_5mib,
        Some(&format!("exact-5mib-{tag}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "5 MiB 整边界应可入：{exact_body}"
    );
    assert_eq!(exact_body["size_bytes"], 5 * 1024 * 1024);
    assert_eq!(exact_body["visibility"], "public");

    // >5 MiB：路由层 DefaultBodyLimit 直接 413。
    let oversized = vec![0x89_u8; 5 * 1024 * 1024 + 1];
    let (status, _) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "too-big",
        "image",
        "image/png",
        &oversized,
        Some(&format!("too-big-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, ">5 MiB 应 413");

    // 上传成功：visibility=public、归属上传人、审计 material.created。
    let upload_key = format!("mat-1-{tag}");
    let material = fx.upload_png("banner-home", &upload_key).await;
    let material_id = material["material_id"].as_i64().expect("material_id");
    let file_id = material["file_id"].as_i64().expect("file_id");
    assert_eq!(material["name"], "banner-home");
    assert_eq!(material["kind"], "image");
    assert_eq!(material["visibility"], "public");
    assert_eq!(material["mime"], "image/png");
    assert_eq!(material["size_bytes"], PNG_BYTES.len() as i64);
    assert!(
        material["sha256"]
            .as_str()
            .is_some_and(|value| value.len() == 64)
    );
    assert!(material["created_by"].as_i64().is_some());

    let stored: (String, Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT visibility, owner_type, owner_id FROM files WHERE id = $1")
            .bind(file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查文件行");
    assert_eq!(stored, ("public".to_owned(), None, None));

    // 幂等重放（同键同参 200 不新增）；同键异参 409；失败路径不落键。
    let (status, replayed) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "banner-home",
        "image",
        "image/png",
        PNG_BYTES,
        Some(&upload_key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同参应重放 200：{replayed}");
    assert_eq!(replayed["material_id"], material_id);
    let material_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM materials WHERE file_id = $1")
            .bind(file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("查素材行数");
    assert_eq!(material_count, 1);
    let (status, conflict) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "banner-home-2",
        "image",
        "image/png",
        PNG_BYTES,
        Some(&upload_key),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    let material_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'material.created' AND object_type = 'material' AND object_id = $1",
    )
    .bind(material_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读素材审计");
    assert_eq!(material_audit, 1);
    let audit_visibility: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'visibility' FROM audit_logs
          WHERE action = 'material.created' AND object_id = $1 LIMIT 1",
    )
    .bind(material_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读审计可见性");
    assert_eq!(audit_visibility.as_deref(), Some("public"));

    // 列表/详情/改名；PDF 仅 file 类型；image 类型不接受的 PDF 不能改为 image。
    let (status, list) = get(
        &fx.router,
        "/api/v1/admin/materials?kind=image&page=1&page_size=50",
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["material_id"] == material_id)
    );
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/materials/{material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["file_id"], file_id);

    let (status, updated) = put(
        &fx.router,
        &format!("/api/v1/admin/materials/{material_id}"),
        &fx.decorator,
        Some(json!({"name": "banner-home-renamed", "kind": "image"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "banner-home-renamed");
    let updated_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'material.updated' AND object_id = $1",
    )
    .bind(material_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读更新审计");
    assert_eq!(updated_audit, 1);

    let (status, pdf_material) = upload_material(
        &fx.router,
        Some(&fx.decorator),
        "spec-file",
        "file",
        "application/pdf",
        PDF_BYTES,
        Some(&format!("mat-pdf-{tag}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "PDF file 素材上传失败：{pdf_material}"
    );
    let pdf_material_id = pdf_material["material_id"]
        .as_i64()
        .expect("pdf material id");
    assert_eq!(pdf_material["mime"], "application/pdf");
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/materials/{pdf_material_id}"),
        &fx.decorator,
        Some(json!({"name": "spec-file", "kind": "image"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "kind");

    // 公开文件下载：客户/员工已认证可读；匿名 401。
    let (status, bytes, content_type) =
        download_file(&fx.router, Some(&fx.customer), file_id).await;
    assert_eq!(status, StatusCode::OK, "客户读取公开素材失败");
    assert_eq!(bytes, PNG_BYTES);
    assert_eq!(content_type, "image/png");
    let (status, _, _) = download_file(&fx.router, None, file_id).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名下载应 401");

    // 未引用素材删除：204 + 文件记录/磁盘清理 + 审计。
    let removable = fx.upload_png("removable", &format!("mat-rm-{tag}")).await;
    let removable_id = removable["material_id"].as_i64().expect("id");
    let removable_file = removable["file_id"].as_i64().expect("file id");
    let storage_key: String = sqlx::query_scalar("SELECT storage_key FROM files WHERE id = $1")
        .bind(removable_file)
        .fetch_one(&fx.pool)
        .await
        .expect("查存储键");
    let (status, _) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{removable_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/admin/materials/{removable_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = download_file(&fx.router, Some(&fx.customer), removable_file).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let deleted_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE id = $1")
        .bind(removable_file)
        .fetch_one(&fx.pool)
        .await
        .expect("查文件是否删除");
    assert_eq!(deleted_rows, 0);
    if let Ok(dir) = std::env::var("FILE_STORAGE_DIR") {
        assert!(
            !std::path::Path::new(&dir).join(&storage_key).exists(),
            "删除素材后磁盘文件应清理"
        );
    }
    let delete_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'material.deleted' AND object_id = $1",
    )
    .bind(removable_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读删除审计");
    assert_eq!(delete_audit, 1);

    // 端到端：公共素材上传 → M5-01 Banner/微页面绑定 → 发布 → 小程序（客户会话）可见。
    let slug = format!("e2e-material-{tag}");
    let banner_title = format!("公开素材Banner{tag}");
    let (status, banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": banner_title,
            "image_file_id": file_id,
            "link_type": "page",
            "link_ref": slug,
            "sort_no": 1,
            "status": "enabled",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "Banner 绑定公开素材失败：{banner}"
    );
    let banner_id = banner["id"].as_i64().expect("banner id");

    let (status, page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": slug,
            "title": "素材端到端页",
            "components": [
                {
                    "component_type": "image",
                    "sort_no": 1,
                    "title": "主图",
                    "config": {"file_id": file_id, "alt": "主图"},
                    "ref_ids": [file_id],
                }
            ],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "微页面绑定公开素材失败：{page}"
    );
    let page_id = page["page_id"].as_i64().expect("page id");
    fx.publish(page_id, &format!("e2e-pub-{tag}")).await;

    // 被引用素材删除 422 material_id。
    let (status, body) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "被引用素材删除应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "material_id");
    assert!(
        body["details"][0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("引用")
    );

    // 小程序端可见：/home-layout 与 /pages/{slug} 返回公开素材 file_id，客户可下载。
    let (status, layout) = get(&fx.router, "/api/v1/home-layout", &fx.customer).await;
    assert_eq!(status, StatusCode::OK, "客户读首页失败：{layout}");
    let banners = layout["banners"].as_array().expect("banners");
    let seen_banner = banners
        .iter()
        .find(|item| item["id"] == banner_id)
        .expect("首页应包含已绑定公开素材的 Banner");
    assert_eq!(seen_banner["image_file_id"], file_id);
    assert!(
        layout["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["slug"] == slug && item["title"] == "素材端到端页")
    );

    let (status, published) = get(&fx.router, &format!("/api/v1/pages/{slug}"), &fx.customer).await;
    assert_eq!(status, StatusCode::OK, "客户读微页面失败：{published}");
    let image = &published["components"][0];
    assert_eq!(image["component_type"], "image");
    assert_eq!(image["config"]["file_id"], file_id);
    assert_eq!(image["ref_ids"], json!([file_id]));

    let (status, bytes, _) = download_file(&fx.router, Some(&fx.customer), file_id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, PNG_BYTES);
}

/// U201：小程序读取已发布（/home-layout + /pages/{slug}）：时间窗/停用过滤、草稿不泄漏、
/// 组件 sanitize 契约、越权 401/403、下线/回滚与读取侧非公开文件过滤。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u201_home_layout_and_public_page_sanitize_and_draft_isolation() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    let material = fx.upload_png("showcase", &format!("u201-mat-{tag}")).await;
    let file_id = material["file_id"].as_i64().expect("file_id");
    let slug = format!("u201-page-{tag}");
    let draft_slug = format!("u201-draft-{tag}");

    // 运营位：启用（有效窗）、停用、未开始、已过期各一。
    let (status, active_banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("生效Banner{tag}"),
            "image_file_id": file_id,
            "link_type": "url",
            "link_ref": "https://example.com/a",
            "sort_no": 1,
            "status": "enabled",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{active_banner}");
    let active_banner_id = active_banner["id"].as_i64().expect("banner id");
    let (status, disabled_banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({"title": format!("停用Banner{tag}"), "sort_no": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{disabled_banner}");
    let disabled_banner_id = disabled_banner["id"].as_i64().expect("id");
    let future = (Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    let (status, future_banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("未开始Banner{tag}"),
            "sort_no": 3,
            "status": "enabled",
            "start_at": future,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{future_banner}");
    let future_banner_id = future_banner["id"].as_i64().expect("id");
    let (status, expired_banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("过期Banner{tag}"),
            "sort_no": 4,
            "status": "enabled",
            "end_at": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{expired_banner}");
    let expired_banner_id = expired_banner["id"].as_i64().expect("id");
    // 模拟时间经过：已过期（status 仍 enabled，但 end_at 已过）。
    sqlx::query("UPDATE banners SET end_at = now() - interval '1 minute' WHERE id = $1")
        .bind(expired_banner_id)
        .execute(&fx.pool)
        .await
        .expect("置过期");

    let (status, nav) = post(
        &fx.router,
        "/api/v1/admin/nav-items",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("导航{tag}"),
            "link_type": "page",
            "link_ref": slug,
            "sort_no": 1,
            "status": "enabled",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{nav}");
    let nav_id = nav["id"].as_i64().expect("nav id");
    let (status, popup) = post(
        &fx.router,
        "/api/v1/admin/popup-ads",
        &fx.decorator,
        None,
        Some(json!({"title": format!("弹窗{tag}"), "sort_no": 1, "status": "enabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{popup}");
    let popup_id = popup["id"].as_i64().expect("popup id");

    // 已发布页面（含待清洗组件）+ 纯草稿页面。
    let (status, page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": slug,
            "title": "<b>公开渲染页</b>",
            "components": [
                {
                    "component_type": "notice",
                    "sort_no": 1,
                    "title": "公告",
                    "config": {"text": "<script>alert(1)</script>早安", "unknown": "drop"},
                    "ref_ids": [],
                },
                {
                    "component_type": "image",
                    "sort_no": 2,
                    "title": "<i>主图</i>",
                    "config": {"file_id": file_id, "alt": "<b>图</b>"},
                    "ref_ids": [file_id],
                },
                {
                    "component_type": "product_grid",
                    "sort_no": 3,
                    "title": "商品",
                    "config": {"columns": 2, "evil": "drop"},
                    "ref_ids": [fx.product_on],
                },
                {
                    "component_type": "rich_text",
                    "sort_no": 4,
                    "title": "富文本",
                    "config": {"text": "<b>加粗</b>\n第二行", "raw": "drop"},
                    "ref_ids": [],
                },
            ],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建页失败：{page}");
    let page_id = page["page_id"].as_i64().expect("page id");
    fx.publish(page_id, &format!("u201-pub-{tag}")).await;

    let (status, draft_page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": draft_slug,
            "title": "草稿私有页",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{draft_page}");
    let draft_page_id = draft_page["page_id"].as_i64().expect("draft id");

    // 未登录 401；员工无客户档案 403；客户可读（公共内容 R12 全店只读）。
    let (status, _) = call(
        &fx.router,
        Method::GET,
        "/api/v1/home-layout",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(&fx.router, "/api/v1/home-layout", &fx.decorator).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非客户会话读首页应 403");
    let (status, _) = call(
        &fx.router,
        Method::GET,
        &format!("/api/v1/pages/{slug}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, layout) = get(&fx.router, "/api/v1/home-layout", &fx.customer).await;
    assert_eq!(status, StatusCode::OK, "{layout}");
    let banners = layout["banners"].as_array().expect("banners");
    assert!(banners.iter().any(|item| item["id"] == active_banner_id));
    assert!(
        !banners.iter().any(|item| item["id"] == disabled_banner_id),
        "停用项不返回"
    );
    assert!(
        !banners.iter().any(|item| item["id"] == future_banner_id),
        "未到生效时间不返回"
    );
    assert!(
        !banners.iter().any(|item| item["id"] == expired_banner_id),
        "已过期不返回"
    );
    let active = banners
        .iter()
        .find(|item| item["id"] == active_banner_id)
        .unwrap();
    assert_eq!(active["image_file_id"], file_id);
    assert!(
        layout["nav_items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == nav_id)
    );
    assert!(
        layout["popup_ads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == popup_id)
    );
    let pages = layout["pages"].as_array().expect("pages");
    let published_summary = pages
        .iter()
        .find(|item| item["slug"] == slug)
        .expect("首页摘要应含已发布页");
    assert_eq!(
        published_summary["title"], "公开渲染页",
        "页面标题按纯文本清洗"
    );
    assert!(
        !pages.iter().any(|item| item["slug"] == draft_slug),
        "草稿不进首页摘要"
    );

    // 草稿页读取 404（不泄露存在性）。
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/pages/{draft_slug}"),
        &fx.customer,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 已发布页：sanitize 契约（白名单 + 纯文本去标签 + 公开文件保留）。
    let (status, published) = get(&fx.router, &format!("/api/v1/pages/{slug}"), &fx.customer).await;
    assert_eq!(status, StatusCode::OK, "{published}");
    assert_eq!(published["slug"], slug);
    assert_eq!(published["title"], "公开渲染页", "页面标题按纯文本清洗");
    assert_eq!(published["version_no"], 1);
    let components = published["components"].as_array().expect("components");
    assert_eq!(components.len(), 4);
    assert_eq!(components[0]["config"], json!({"text": "alert(1)早安"}));
    assert_eq!(components[1]["title"], "主图");
    assert_eq!(
        components[1]["config"],
        json!({"file_id": file_id, "alt": "图"})
    );
    assert_eq!(components[1]["ref_ids"], json!([file_id]));
    assert_eq!(components[2]["config"], json!({"columns": 2}));
    assert_eq!(components[3]["config"], json!({"text": "加粗\n第二行"}));

    // 保存草稿 v2（未发布）：小程序仍只读 v1 内容。
    let (status, saved) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "草稿新内容",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, still_v1) = get(&fx.router, &format!("/api/v1/pages/{slug}"), &fx.customer).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(still_v1["version_no"], 1);
    assert_eq!(still_v1["components"][0]["component_type"], "notice");

    // 非公开文件读取过滤（M5-01 遗留收口）：文件转 private 后，首页/页面/后台详情/下载均不暴露。
    sqlx::query("UPDATE files SET visibility = 'private' WHERE id = $1")
        .bind(file_id)
        .execute(&fx.pool)
        .await
        .expect("转私有");
    let (status, filtered_layout) = get(&fx.router, "/api/v1/home-layout", &fx.customer).await;
    assert_eq!(status, StatusCode::OK);
    let filtered_banner = filtered_layout["banners"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == active_banner_id)
        .expect("banner 仍在");
    assert!(
        filtered_banner["image_file_id"].is_null(),
        "非公开图片运营位应过滤"
    );
    let (status, filtered_page) =
        get(&fx.router, &format!("/api/v1/pages/{slug}"), &fx.customer).await;
    assert_eq!(status, StatusCode::OK);
    let filtered_components = filtered_page["components"].as_array().unwrap();
    assert_eq!(
        filtered_components[1]["config"],
        json!({"alt": "图"}),
        "组件 config 内非公开文件应移除（保留安全的 alt）"
    );
    assert_eq!(
        filtered_components[1]["ref_ids"],
        json!([]),
        "image ref_ids 非公开文件应过滤"
    );
    let (status, admin_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let draft_component = &admin_detail["versions"][0]["components"];
    assert!(draft_component.is_array());
    let published_version = admin_detail["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|version| version["status"] == "published")
        .unwrap();
    let admin_image = &published_version["components"][1];
    assert_eq!(
        admin_image["config"],
        json!({"alt": "<b>图</b>"}),
        "后台读取同样过滤非公开文件（后台不清洗文本，仅过滤文件引用）"
    );
    assert_eq!(admin_image["ref_ids"], json!([]));
    let (status, _, _) = download_file(&fx.router, Some(&fx.customer), file_id).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "转私有后客户下载应 403");

    // 恢复公开后下线：小程序 404 且首页摘要移除；再回滚到历史版本恢复发布。
    sqlx::query("UPDATE files SET visibility = 'public' WHERE id = $1")
        .bind(file_id)
        .execute(&fx.pool)
        .await
        .expect("恢复公开");
    let (status, offlined) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/offline"),
        &fx.decorator,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{offlined}");
    let (status, _) = get(&fx.router, &format!("/api/v1/pages/{slug}"), &fx.customer).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "下线页应对小程序 404");
    let (status, layout_after) = get(&fx.router, "/api/v1/home-layout", &fx.customer).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !layout_after["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["slug"] == slug)
    );

    let (status, rolled) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&format!("u201-rb-{tag}")),
        Some(json!({"version_id": published_version["version_id"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回滚失败：{rolled}");
    assert_eq!(
        rolled["superseded_draft_version_ids"],
        json!([saved["versions"][0]["version_id"]])
    );
    let (status, restored) = get(&fx.router, &format!("/api/v1/pages/{slug}"), &fx.customer).await;
    assert_eq!(status, StatusCode::OK, "回滚发布后小程序应再次可见");
    assert_eq!(restored["components"][1]["config"]["file_id"], file_id);

    // 清理草稿页引用（仅测试隔离用，不影响断言）。
    let _ = draft_page_id;
}

/// M5-01 遗留收口：64 KiB 精确边界（应用/适配器/库层同口径）、回滚响应含被归档草稿版本。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn m5_01_leftovers_rollback_response_and_config_boundary() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;

    // 64 KiB 精确边界：pg_column_size(jsonb_build_object('text', repeat('a', N))) = N + 20。
    let exact_config = json!({"text": "a".repeat(65_516)});
    let boundary_size: i32 = sqlx::query_scalar("SELECT pg_column_size($1::jsonb)::int")
        .bind(&exact_config)
        .fetch_one(&fx.pool)
        .await
        .expect("计算 64 KiB 边界");
    assert_eq!(
        boundary_size, 65_536,
        "pg_column_size 边界应精确为 65536 字节"
    );
    let (status, accepted) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("boundary-ok-{tag}"),
            "title": "边界可入",
            "components": [{
                "component_type": "rich_text",
                "sort_no": 1,
                "title": "边界",
                "config": exact_config,
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "pg_column_size=65536 边界应可入：{accepted}"
    );
    let page_id = accepted["page_id"].as_i64().expect("page id");

    let over_config = json!({"text": "a".repeat(65_517)});
    let (status, rejected) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("boundary-over-{tag}"),
            "title": "边界超限",
            "components": [{
                "component_type": "rich_text",
                "sort_no": 1,
                "title": "超限",
                "config": over_config,
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "pg_column_size=65537 应 422（非 500）：{rejected}"
    );
    assert_eq!(rejected["details"][0]["field"], "components[0].config");

    // 回滚响应显式返回被归档草稿版本 id（UI 提示同源）。
    let published_v1 = fx.publish(page_id, &format!("lo-pub1-{tag}")).await;
    let v1_id = published_v1["published_version_id"].as_i64().expect("v1");
    // v2 发布 → v1 归档；再存 v3 遗留草稿后回滚到 v1（目标 archived）。
    let (status, saved_v2) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "第二版",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved_v2}");
    fx.publish(page_id, &format!("lo-pub2-{tag}")).await;
    let (status, saved_v3) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "遗留草稿",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved_v3}");
    let v3_id = fx.latest_draft_id(&saved_v3, "draft");
    let (status, rolled) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&format!("lo-rb-{tag}")),
        Some(json!({"version_id": v1_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rolled}");
    assert_eq!(rolled["superseded_draft_version_ids"], json!([v3_id]));
    let superseded_audit: Option<Value> = sqlx::query_scalar(
        "SELECT after_data->'superseded_draft_version_ids' FROM audit_logs
          WHERE action = 'decoration.draft_superseded' AND object_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(page_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读草稿归档审计");
    assert_eq!(superseded_audit, Some(json!([v3_id])));
}

impl Fixture {
    fn latest_draft_id(&self, page: &Value, status: &str) -> i64 {
        page["versions"]
            .as_array()
            .expect("versions")
            .iter()
            .find(|version| version["status"] == status)
            .and_then(|version| version["version_id"].as_i64())
            .unwrap_or_else(|| panic!("找不到状态 {status} 的版本：{page}"))
    }
}

/// M5-02 复评：删除 vs 绑定并发（P2-1）+ 嵌套 config 扫描（引用校验/删除扫描/读过滤）+ 三类字段与全版本引用覆盖。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn p2_1_concurrent_bind_vs_delete_and_reference_coverage() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;

    // 私有文件：嵌套 config 引用必须 422（字段定位到嵌套路径）。
    let private_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ($1, 'private', 'image/png', 10, repeat('a', 64)) RETURNING id",
    )
    .bind(format!("m5-02/private/{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种私有文件");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("nested-priv-{tag}"),
            "title": "嵌套私有",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "嵌套",
                "config": {"card": {"file_id": private_file}, "ref_ids": [private_file]},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let fields: Vec<String> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .map(|detail| detail["field"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(
        fields
            .iter()
            .any(|field| field == "components[0].config.card.file_id"),
        "应定位嵌套 config.file_id：{fields:?}"
    );
    assert!(
        fields
            .iter()
            .any(|field| field == "components[0].config.ref_ids[0]"),
        "应定位嵌套 config.ref_ids 元素：{fields:?}"
    );

    // 1) 组件引用覆盖 draft/published/archived + 嵌套 config 删除扫描。
    let nested_material = fx.upload_png("nested-ref", &format!("nested-{tag}")).await;
    let nested_file = nested_material["file_id"].as_i64().expect("nested file");
    let slug = format!("nested-page-{tag}");
    let (status, page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": slug,
            "title": "归档引用页",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "嵌套",
                "config": {"card": {"file_id": nested_file}},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{page}");
    let page_id = page["page_id"].as_i64().expect("page id");
    let nested_material_id = nested_material["material_id"]
        .as_i64()
        .expect("material id");
    let (status, body) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{nested_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "draft 嵌套引用应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "material_id");
    fx.publish(page_id, &format!("nested-pub1-{tag}")).await;
    let (status, _) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{nested_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "published 引用应 422"
    );
    let (status, saved_v2) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({"title": "第二版", "components": [notice_component()]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved_v2}");
    fx.publish(page_id, &format!("nested-pub2-{tag}")).await;
    let (status, body) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{nested_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "archived 版本引用应 422：{body}"
    );

    // 2) Banner / 导航 / 弹窗 image_file_id 引用分别拦截删除。
    let banner_material = fx.upload_png("banner-ref", &format!("ban-{tag}")).await;
    let banner_material_id = banner_material["material_id"].as_i64().expect("ban mat");
    let banner_file = banner_material["file_id"].as_i64().expect("ban file");
    let (status, banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({"title": format!("引用Banner{tag}"), "image_file_id": banner_file})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{banner}");
    let (status, _) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{banner_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "Banner 引用应拦截删除"
    );

    let nav_material = fx.upload_png("nav-ref", &format!("nav-{tag}")).await;
    let nav_material_id = nav_material["material_id"].as_i64().expect("nav mat");
    let nav_file = nav_material["file_id"].as_i64().expect("nav file");
    let (status, nav) = post(
        &fx.router,
        "/api/v1/admin/nav-items",
        &fx.decorator,
        None,
        Some(json!({"title": format!("引用导航{tag}"), "image_file_id": nav_file})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{nav}");
    let (status, _) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{nav_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "导航引用应拦截删除"
    );

    let popup_material = fx.upload_png("popup-ref", &format!("popup-{tag}")).await;
    let popup_material_id = popup_material["material_id"].as_i64().expect("popup mat");
    let popup_file = popup_material["file_id"].as_i64().expect("popup file");
    let (status, popup) = post(
        &fx.router,
        "/api/v1/admin/popup-ads",
        &fx.decorator,
        None,
        Some(json!({"title": format!("引用弹窗{tag}"), "image_file_id": popup_file})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{popup}");
    let (status, _) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{popup_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "弹窗引用应拦截删除"
    );

    // 3) 嵌套 config 非公开文件读取过滤：公开绑定 → 转私有后后台详情递归移除。
    let read_material = fx.upload_png("nested-read", &format!("nread-{tag}")).await;
    let read_file = read_material["file_id"].as_i64().expect("read file");
    let (status, nested_page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("nested-read-{tag}"),
            "title": "嵌套读取",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "嵌套",
                "config": {"card": {"file_id": read_file, "ref_ids": [read_file]}, "note": "keep"},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{nested_page}");
    let nested_page_id = nested_page["page_id"].as_i64().expect("nested page id");
    sqlx::query("UPDATE files SET visibility = 'private' WHERE id = $1")
        .bind(read_file)
        .execute(&fx.pool)
        .await
        .expect("转私有");
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{nested_page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let config = &detail["versions"][0]["components"][0]["config"];
    assert_eq!(
        config,
        &json!({"card": {"ref_ids": []}, "note": "keep"}),
        "嵌套非公开文件应递归过滤，保留无关键"
    );

    // 3b) config.image_file_id 专项：删除拦截（与 file_id 分开）+ 嵌套私有路径定位。
    let image_key_material = fx
        .upload_png("image-key-ref", &format!("imgkey-{tag}"))
        .await;
    let image_key_file = image_key_material["file_id"].as_i64().expect("imgkey file");
    let image_key_material_id = image_key_material["material_id"]
        .as_i64()
        .expect("imgkey material");
    let (status, imgkey_page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("imgkey-page-{tag}"),
            "title": "image_file_id 引用",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "image_file_id",
                "config": {"image_file_id": image_key_file},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{imgkey_page}");
    let (status, body) = delete(
        &fx.router,
        &format!("/api/v1/admin/materials/{image_key_material_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "config.image_file_id 引用应拦截删除：{body}"
    );
    assert_eq!(body["details"][0]["field"], "material_id");

    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("nested-priv-img-{tag}"),
            "title": "嵌套私有 image_file_id",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "嵌套",
                "config": {"card": {"image_file_id": private_file}},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"][0]["field"],
        "components[0].config.card.image_file_id"
    );

    // 4) 并发「保存草稿绑定 vs 删除素材」：可控延迟分别命中两分支——
    //    保存胜出（文件仍在、删除 422）与删除胜出（保存 422、无悬挂 JSON 引用）。
    //    4a) 保存胜出：测试事务先占住 materials 行，删除请求阻塞在 materials 锁；
    //        保存草稿不触碰 materials，可先完成；释放后删除统计到引用返回 422。
    // 4a) 保存胜出
    let (router, token, material_id, file_id, page_id) =
        prepare_race_page(&fx, &tag, "save-wins").await;
    let save_uri = format!("/api/v1/admin/pages/{page_id}");
    let delete_uri = format!("/api/v1/admin/materials/{material_id}");
    let save_body = json!({
        "title": "保存胜出",
        "components": [{
            "component_type": "image",
            "sort_no": 1,
            "title": "并发",
            "config": {"card": {"file_id": file_id}},
            "ref_ids": [file_id],
        }],
    });
    let mut material_blocker = fx.pool.begin().await.expect("占位 materials 锁");
    sqlx::query_scalar::<_, i64>("SELECT id FROM materials WHERE id = $1 FOR UPDATE")
        .bind(material_id)
        .fetch_one(&mut *material_blocker)
        .await
        .expect("锁 materials");
    let delete_router = router.clone();
    let delete_token = token.clone();
    let delete_handle =
        tokio::spawn(async move { delete(&delete_router, &delete_uri, &delete_token).await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (save_status, save_payload) =
        put(&router, &save_uri, &token, Some(save_body.clone())).await;
    assert_eq!(
        save_status,
        StatusCode::OK,
        "保存胜出分支：保存草稿应先完成：{save_payload}"
    );
    material_blocker.commit().await.expect("释放 materials 锁");
    let (delete_status, delete_payload) = delete_handle.await.expect("等待删除响应");
    assert_eq!(
        delete_status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "保存胜出后删除应 422：{delete_payload}"
    );
    assert_eq!(delete_payload["details"][0]["field"], "material_id");
    let file_exists: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE id = $1")
        .bind(file_id)
        .fetch_one(&fx.pool)
        .await
        .expect("查文件");
    assert_eq!(file_exists, 1, "保存胜出时文件必须仍在");

    // 4b) 删除胜出：测试事务先占住 pages 行，保存草稿阻塞在 pages 锁；
    //        删除素材不触碰 pages，可先提交；释放后保存校验公开文件失败 422，不落悬挂 JSON。
    let (router, token, material_id, file_id, page_id) =
        prepare_race_page(&fx, &tag, "delete-wins").await;
    let save_uri = format!("/api/v1/admin/pages/{page_id}");
    let delete_uri = format!("/api/v1/admin/materials/{material_id}");
    let save_body = json!({
        "title": "删除胜出",
        "components": [{
            "component_type": "image",
            "sort_no": 1,
            "title": "并发",
            "config": {"card": {"file_id": file_id}},
            "ref_ids": [file_id],
        }],
    });
    let mut page_blocker = fx.pool.begin().await.expect("占位 pages 锁");
    sqlx::query_scalar::<_, i64>("SELECT id FROM pages WHERE id = $1 FOR UPDATE")
        .bind(page_id)
        .fetch_one(&mut *page_blocker)
        .await
        .expect("锁 pages");
    let save_router = router.clone();
    let save_token = token.clone();
    let save_handle =
        tokio::spawn(
            async move { put(&save_router, &save_uri, &save_token, Some(save_body)).await },
        );
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (delete_status, delete_payload) = delete(&router, &delete_uri, &token).await;
    assert_eq!(
        delete_status,
        StatusCode::NO_CONTENT,
        "删除胜出分支：删除素材应先完成：{delete_payload}"
    );
    page_blocker.commit().await.expect("释放 pages 锁");
    let (save_status, save_payload) = save_handle.await.expect("等待保存响应");
    assert_eq!(
        save_status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "删除胜出后保存草稿应 422：{save_payload}"
    );
    let file_exists: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE id = $1")
        .bind(file_id)
        .fetch_one(&fx.pool)
        .await
        .expect("查文件");
    assert_eq!(file_exists, 0, "删除胜出时文件记录应已删除");
    let dangling: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM page_components pc
           JOIN page_versions v ON v.id = pc.version_id
          WHERE v.page_id = $1 AND (
            EXISTS (SELECT 1 FROM jsonb_path_query(pc.config, '$.**.file_id') val
                     WHERE CASE WHEN jsonb_typeof(val) = 'number'
                                THEN (val #>> '{}')::numeric = $2 ELSE false END)
            OR ($2 = ANY(pc.ref_ids)))",
    )
    .bind(page_id)
    .bind(file_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查悬挂引用");
    assert_eq!(dangling, 0, "删除胜出不得留下悬挂 JSON 引用");
}

async fn prepare_race_page(
    fx: &Fixture,
    tag: &str,
    suffix: &str,
) -> (Router, String, i64, i64, i64) {
    let material = fx
        .upload_png(&format!("race-{suffix}"), &format!("race-{suffix}-{tag}"))
        .await;
    let material_id = material["material_id"].as_i64().expect("race mat");
    let file_id = material["file_id"].as_i64().expect("race file");
    let slug = format!("race-{suffix}-{tag}");
    let (status, page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": slug,
            "title": "并发页",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{page}");
    let page_id = page["page_id"].as_i64().expect("page id");
    (
        fx.router.clone(),
        fx.decorator.clone(),
        material_id,
        file_id,
        page_id,
    )
}
