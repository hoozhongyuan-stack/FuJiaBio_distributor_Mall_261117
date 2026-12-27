//! 拜访打卡照片下载鉴权（V2 走查 P1 A）。
//!
//! 运行方式（CI 的 sqlx job 显式注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//! FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test visit_photo_auth -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` / `FILE_STORAGE_DIR` 时显式失败。
//!
//! 口径：上传走真实 `POST /files`（`files.created_by` 归属上传人、owner 为空），
//! 打卡走 `POST /sales/visits` 写入 `customer_visit_checkins.photo_file_id`；
//! 下载 `GET /files/{id}`：上传者本人 200、其他业务员 403、匿名 401；
//! 具备 `sales.edit` 且范围命中的员工 200，缺权限员工 403。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "VisitP1-pass";

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL（无库时测试不得静默通过）"),
    }
}

fn storage_dir() -> String {
    match std::env::var("FILE_STORAGE_DIR") {
        Ok(dir) if !dir.trim().is_empty() => dir,
        _ => panic!("必须设置 FILE_STORAGE_DIR（本用例断言真实上传/下载字节）"),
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

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = router.clone().oneshot(request).await.expect("路由响应");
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

async fn get_json(router: &Router, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(Method::GET).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::empty()).expect("构造请求");
    let (status, _, bytes) = send(router, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn post_json(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, bytes) = send(router, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn upload(
    router: &Router,
    token: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/files")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", content_type)
        .body(Body::from(bytes))
        .expect("构造上传请求");
    let (status, _, body) = send(router, request).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn download(router: &Router, file_id: i64, token: Option<&str>) -> (StatusCode, Vec<u8>) {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"));
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::empty()).expect("构造下载请求");
    let (status, _, bytes) = send(router, request).await;
    (status, bytes)
}

struct Fixture {
    pool: PgPool,
    router: Router,
    tag: String,
    customer_id: i64,
    sales_a_token: String,
    sales_b_token: String,
    staff_sales_token: String,
    staff_no_sales_token: String,
}

async fn seed_group(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: &[&str],
    salesperson_scope: &str,
    customer_scope: &str,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            months_limit, permissions, can_view_cost)
         VALUES ($1, true, '{}', $2, $3, NULL, $4, false)
         RETURNING id",
    )
    .bind(format!("VisitP1-{tag}-{suffix}"))
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组")
}

async fn seed_principal(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    kind: &str,
    phone: &str,
    group_id: i64,
) -> (i64, i64, String) {
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("visitp1_{tag}_{suffix}"))
            .bind(phone)
            .fetch_one(pool)
            .await
            .expect("种用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user_id)
    .bind(kind)
    .bind(format!("VP1{tag}{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(identity_id)
    .bind(format!("visitp1_{tag}_{suffix}"))
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(pool)
    .await
    .expect("种凭据");
    let token = format!("visitp1-{tag}-{suffix}-token");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种会话");
    (user_id, identity_id, token)
}

async fn seed_customer(pool: &PgPool, tag: &str, salesperson_identity_id: i64) -> i64 {
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("visitp1_{tag}_customer"))
            .bind(format!("135{}", &tag[tag.len().saturating_sub(8)..]))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("VP1KH{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, company_name, phone, status, approved_at, salesperson_id)
         VALUES ($1, $2, $3, 'approved', now(), $4) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("VisitP1客户{tag}"))
    .bind(format!("135{}", &tag[tag.len().saturating_sub(8)..]))
    .bind(salesperson_identity_id)
    .fetch_one(pool)
    .await
    .expect("种客户")
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let statements = [
        format!(
            "DELETE FROM customer_visit_checkins WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name = 'VisitP1客户{tag}')"
        ),
        format!(
            "DELETE FROM files WHERE created_by IN
               (SELECT id FROM users WHERE openid LIKE 'visitp1_{tag}_%')"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE 'visitp1_{tag}_%')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE 'VP1%{tag}%')"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'visitp1_{tag}_%'"),
        format!("DELETE FROM customers WHERE company_name = 'VisitP1客户{tag}'"),
        format!("DELETE FROM identities WHERE code LIKE 'VP1%{tag}%'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'VisitP1-{tag}-%'"),
        // users 被只追加 audit_logs.actor_user_id 外键引用，应用角色无法删除；保留用户行不影响后续运行。
    ];
    for statement in statements {
        sqlx::query(&statement)
            .execute(pool)
            .await
            .unwrap_or_else(|error| panic!("清理失败：{statement}：{error}"));
    }
}

async fn fixture(tag: &str) -> Fixture {
    let url = database_url();
    let _ = storage_dir();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    // 业务员组：真实上传与打卡所需权限；salesperson_scope=all 仍不得跨业务员下载他人照片。
    let sales_group = seed_group(
        &pool,
        tag,
        "sales",
        &["sales.edit", "file.upload"],
        "all",
        "own",
    )
    .await;
    let phone_a = format!("138{}", &tag[tag.len().saturating_sub(8)..]);
    let phone_b = format!("139{}", &tag[tag.len().saturating_sub(8)..]);
    let (_, sales_a_identity, sales_a_token) =
        seed_principal(&pool, tag, "salesa", "salesperson", &phone_a, sales_group).await;
    let (_, _, sales_b_token) =
        seed_principal(&pool, tag, "salesb", "salesperson", &phone_b, sales_group).await;

    // 员工组：一个有 sales.edit，一个无 sales.edit（验证「必要权限员工」）。
    let staff_sales_group =
        seed_group(&pool, tag, "staff-sales", &["sales.edit"], "all", "all").await;
    let staff_no_sales_group =
        seed_group(&pool, tag, "staff-nosales", &["order.view"], "all", "all").await;
    let (_, _, staff_sales_token) = seed_principal(
        &pool,
        tag,
        "staffsales",
        "staff",
        &format!("137{}", &tag[tag.len().saturating_sub(8)..]),
        staff_sales_group,
    )
    .await;
    let (_, _, staff_no_sales_token) = seed_principal(
        &pool,
        tag,
        "staffnosales",
        "staff",
        &format!("136{}", &tag[tag.len().saturating_sub(8)..]),
        staff_no_sales_group,
    )
    .await;

    let customer_id = seed_customer(&pool, tag, sales_a_identity).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    Fixture {
        pool,
        router,
        tag: tag.to_owned(),
        customer_id,
        sales_a_token,
        sales_b_token,
        staff_sales_token,
        staff_no_sales_token,
    }
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn visit_photo_download_auth_matrix() {
    let tag = format!("vp{}", run_suffix());
    let fx = fixture(&tag).await;
    std::fs::create_dir_all(storage_dir()).expect("建存储目录");

    // 真实上传：private + created_by=上传业务员 + owner 为空。
    let bytes = vec![
        0xFF_u8, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F',
    ];
    let (status, uploaded) =
        upload(&fx.router, &fx.sales_a_token, "image/jpeg", bytes.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "上传打卡照片失败：{uploaded}");
    let file_id = uploaded["id"].as_i64().expect("file id");
    assert_eq!(uploaded["visibility"], "private");
    let (created_by, owner_type, owner_id): (Option<i64>, Option<String>, Option<i64>) =
        sqlx::query_as("SELECT created_by, owner_type, owner_id FROM files WHERE id = $1")
            .bind(file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert!(created_by.is_some(), "真实上传必须记录 created_by");
    assert!(
        owner_type.is_none() && owner_id.is_none(),
        "真实上传 owner_type/owner_id 为空：{owner_type:?}/{owner_id:?}"
    );

    // 打卡写入 customer_visit_checkins.photo_file_id。
    let (status, visit) = post_json(
        &fx.router,
        "/api/v1/sales/visits",
        &fx.sales_a_token,
        json!({
            "customer_id": fx.customer_id,
            "latitude": 31.2304,
            "longitude": 121.4737,
            "address_text": "门店门口",
            "photo_file_id": file_id,
            "source": "camera",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "现场拍照打卡失败：{visit}");
    assert_eq!(visit["photo_file_id"], file_id);

    // 本人 200，真实字节一致。
    let (status, body) = download(&fx.router, file_id, Some(&fx.sales_a_token)).await;
    assert_eq!(status, StatusCode::OK, "上传者本人下载应 200");
    assert_eq!(body, bytes, "下载字节应与上传一致");

    // 其他业务员 403（即使其权限组含 sales.edit / file.upload 且 salesperson_scope=all）。
    let (status, _) = download(&fx.router, file_id, Some(&fx.sales_b_token)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "其他业务员下载应 403");

    // 匿名 401。
    let (status, _) = download(&fx.router, file_id, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名下载应 401");

    // 必要权限员工（sales.edit + 范围命中）200；无 sales.edit 员工 403。
    let (status, staff_body) = download(&fx.router, file_id, Some(&fx.staff_sales_token)).await;
    assert_eq!(status, StatusCode::OK, "有 sales.edit 员工下载应 200");
    assert_eq!(staff_body, bytes);
    let (status, _) = download(&fx.router, file_id, Some(&fx.staff_no_sales_token)).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 sales.edit 员工下载应 403"
    );

    // 列表接口仍可读该打卡记录（确认不是打卡数据缺失）。
    let (status, visits) = get_json(
        &fx.router,
        &format!("/api/v1/sales/visits?customer_id={}", fx.customer_id),
        Some(&fx.sales_a_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拜访历史查询失败：{visits}");
    assert!(
        visits["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["photo_file_id"] == file_id),
        "拜访历史应返回 photo_file_id：{visits}"
    );

    cleanup(&fx.pool, &fx.tag).await;
}
