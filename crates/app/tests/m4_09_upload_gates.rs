//! M4-09 门禁 P2-R1 / P2-R2：附件上传的落盘清理与孤儿 GC、授权项 / 限频 / 配额（真库）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//! FILE_STORAGE_DIR=/tmp/b2b-files-m409 \
//!   cargo test -p b2b-app --test m4_09_upload_gates -- --nocapture
//! ```
//! 未设置 `B2B_TEST_DATABASE_URL` / `FILE_STORAGE_DIR` 时整条测试跳过。
//! 本二进制断言磁盘目录内容，用例内部用全局互斥串行化（`TEST_LOCK`），
//! 因此即使被 `cargo test --tests` 并行调度也自洽。

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash, sha256_hex};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M4-09-pass";

/// 用例间串行：本二进制断言共享的存储目录与 `files` 表计数。
static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn serial_guard() -> tokio::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().await
}

struct Fixture {
    pool: PgPool,
    router: Router,
    /// 持 `file.upload` 的员工。
    uploader: String,
    uploader_user_id: i64,
    /// 只有 `order.view` 的员工（无上传授权项）。
    no_perm: String,
    customer_token: String,
    storage_dir: String,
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

async fn upload(
    router: &Router,
    token: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/files")
        .header("content-type", content_type)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(bytes))
        .expect("构造上传请求");
    send(router, request).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL)
         RETURNING id",
    )
    .bind(format!("M4-09-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_09_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_09_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST09{suffix}{tag}"))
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
    (login_name, user_id)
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

async fn seed_customer(pool: &PgPool, tag: &str) -> String {
    let token = format!("m4-09-{tag}-customer");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_09_customer_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4KH09{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    sqlx::query(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now())",
    )
    .bind(identity_id)
    .bind(format!("M4-09 客户{tag}"))
    .bind(format!("138{tag}"))
    .execute(pool)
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
    token
}

async fn fixture(tag: &str) -> Option<Fixture> {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            return None;
        }
    };
    let storage_dir = match std::env::var("FILE_STORAGE_DIR") {
        Ok(dir) if !dir.trim().is_empty() => dir,
        _ => {
            eprintln!("跳过：未设置 FILE_STORAGE_DIR");
            return None;
        }
    };
    std::fs::create_dir_all(std::path::Path::new(&storage_dir).join("upload")).expect("建存储目录");

    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let (uploader_login, uploader_user_id) =
        add_staff(&pool, tag, "up", vec!["file.upload".to_owned()]).await;
    let (no_perm_login, _) = add_staff(&pool, tag, "none", vec!["order.view".to_owned()]).await;
    let customer_token = seed_customer(&pool, tag).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let uploader = staff_login(&router, &uploader_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;

    Some(Fixture {
        pool,
        router,
        uploader,
        uploader_user_id,
        no_perm,
        customer_token,
        storage_dir,
    })
}

fn pdf_bytes(tag: &str, index: usize) -> Vec<u8> {
    format!("%PDF-1.7 M4-09 {tag} {index}\n").into_bytes()
}

/// `upload/tmp` 下的文件名集合（临时文件是否被清理）。
fn temp_entries(storage_dir: &str) -> BTreeSet<String> {
    let dir = std::path::Path::new(storage_dir).join("upload/tmp");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .collect()
}

fn set_mtime(path: &std::path::Path, age: Duration) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("打开文件设置 mtime");
    file.set_modified(std::time::SystemTime::now() - age)
        .expect("设置 mtime");
}

/// P2-R2：员工上传必须持 `file.upload`；无授权项 403 且不落库、不落盘。
#[tokio::test]
async fn p2_r2_staff_without_file_upload_is_forbidden() {
    let _guard = serial_guard().await;
    let tag = format!("m409perm{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let bytes = pdf_bytes(&tag, 0);
    let digest = sha256_hex(&bytes);
    let before = temp_entries(&fx.storage_dir);

    let (status, body) = upload(&fx.router, &fx.no_perm, "application/pdf", bytes).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无授权项必须 403：{body}");
    assert_eq!(body["code"], "FORBIDDEN");

    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE sha256 = $1")
        .bind(&digest)
        .fetch_one(&fx.pool)
        .await
        .expect("读附件数");
    assert_eq!(rows, 0, "越权上传不得落库");
    assert_eq!(
        temp_entries(&fx.storage_dir),
        before,
        "越权上传不得留临时文件"
    );

    // 客户自助上传（售后举证）不受员工授权项限制。
    let (status, body) = upload(
        &fx.router,
        &fx.customer_token,
        "application/pdf",
        pdf_bytes(&tag, 1),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "客户自助上传应 201：{body}");
}

/// P2-R2：按身份限频——60s 内第 11 次上传返回 429。
#[tokio::test]
async fn p2_r2_upload_rate_limit_returns_429() {
    let _guard = serial_guard().await;
    let tag = format!("m409rate{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    // 固定窗口按自然分钟对齐（rate_limit_counters.window_start = floor(epoch/60)*60）：
    // 若 10 次上传恰好跨过分钟边界，第 11 次会落入新窗口返回 201（CI 偶发）。
    // 靠近边界时先等到下一分钟，保证整个断言落在同一窗口内。
    let epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let second_in_minute = epoch_secs % 60;
    if second_in_minute > 45 {
        tokio::time::sleep(Duration::from_secs(60 - second_in_minute + 1)).await;
    }
    for index in 0..10 {
        let (status, body) = upload(
            &fx.router,
            &fx.uploader,
            "application/pdf",
            pdf_bytes(&tag, index),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "第 {index} 次上传应 201：{body}"
        );
    }
    let (status, body) = upload(
        &fx.router,
        &fx.uploader,
        "application/pdf",
        pdf_bytes(&tag, 10),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "超限必须 429：{body}"
    );
    assert_eq!(body["code"], "RATE_LIMITED");
    assert!(
        body["retry_after_seconds"].as_u64().is_some(),
        "429 必须带 retry_after_seconds：{body}"
    );
}

/// P2-R1 / P2-R2：配额用尽时拒绝上传，且**不留磁盘孤儿**（临时文件已清理、不落库）。
#[tokio::test]
async fn p2_r2_quota_rejection_leaves_no_orphan_file() {
    let _guard = serial_guard().await;
    let tag = format!("m409quota{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    // 预置 200 条今日上传记录，把该上传人的 24h 配额占满。
    for index in 0..200_i64 {
        sqlx::query(
            "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by, created_at)
             VALUES ($1, 'private', 'application/pdf', 128, $2, $3, now())",
        )
        .bind(format!("m4-09-quota/{tag}/{index}.pdf"))
        .bind("c".repeat(64))
        .bind(fx.uploader_user_id)
        .execute(&fx.pool)
        .await
        .expect("种配额占用行");
    }
    let files_before: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE created_by = $1")
        .bind(fx.uploader_user_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读附件数");
    let temp_before = temp_entries(&fx.storage_dir);

    let (status, body) = upload(
        &fx.router,
        &fx.uploader,
        "application/pdf",
        pdf_bytes(&tag, 0),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "配额用尽应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");

    let files_after: i64 = sqlx::query_scalar("SELECT count(*) FROM files WHERE created_by = $1")
        .bind(fx.uploader_user_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读附件数");
    assert_eq!(files_after, files_before, "被拒上传不得落库");
    let temp_after = temp_entries(&fx.storage_dir);
    assert!(
        temp_after.is_subset(&temp_before),
        "被拒上传不得留临时文件：新增 {:?}",
        temp_after.difference(&temp_before).collect::<Vec<_>>()
    );
}

/// P2-R1：成功上传后临时文件已提升为最终 key（`upload/tmp` 无残留），磁盘内容与字节一致。
#[tokio::test]
async fn p2_r1_successful_upload_promotes_temp_file() {
    let _guard = serial_guard().await;
    let tag = format!("m409ok{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let temp_before = temp_entries(&fx.storage_dir);
    let bytes = pdf_bytes(&tag, 0);
    let (status, body) = upload(&fx.router, &fx.uploader, "application/pdf", bytes.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "上传应 201：{body}");
    let file_id = body["id"].as_i64().expect("附件 id");

    let storage_key: String = sqlx::query_scalar("SELECT storage_key FROM files WHERE id = $1")
        .bind(file_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读存储键");
    assert!(
        !storage_key.starts_with("upload/tmp/"),
        "最终存储键不得停在临时目录：{storage_key}"
    );
    let on_disk = std::fs::read(std::path::Path::new(&fx.storage_dir).join(&storage_key))
        .expect("附件必须落盘");
    assert_eq!(on_disk, bytes, "磁盘内容必须与上传字节一致");

    let temp_after = temp_entries(&fx.storage_dir);
    assert!(
        temp_after.is_subset(&temp_before),
        "成功上传后不得留临时文件：新增 {:?}",
        temp_after.difference(&temp_before).collect::<Vec<_>>()
    );
}

/// P2-R1：上传前清理历史孤儿——过期临时文件与无库行的过期落盘文件被删除，
/// 有库行的文件与未过期文件不动。
#[tokio::test]
async fn p2_r1_sweep_removes_stale_temp_and_orphan_files() {
    let _guard = serial_guard().await;
    let tag = format!("m409sweep{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let root = std::path::Path::new(&fx.storage_dir).join("upload");
    let stale_temp = root.join("tmp").join(format!("stale-{tag}.tmp"));
    std::fs::create_dir_all(root.join("tmp")).expect("建临时目录");
    std::fs::write(&stale_temp, b"stale-temp").expect("写过期临时文件");
    set_mtime(&stale_temp, Duration::from_secs(2 * 3600));

    let orphan_dir = root.join("20200101");
    std::fs::create_dir_all(&orphan_dir).expect("建孤儿目录");
    let stale_orphan = orphan_dir.join(format!("orphan-{tag}.pdf"));
    std::fs::write(&stale_orphan, b"stale-orphan").expect("写过期的孤儿文件");
    set_mtime(&stale_orphan, Duration::from_secs(48 * 3600));

    let fresh_orphan = orphan_dir.join(format!("fresh-{tag}.pdf"));
    std::fs::write(&fresh_orphan, b"fresh-orphan").expect("写未过期孤儿文件");

    // 有库行的旧文件：即使过期也不得删除。
    let kept_key = format!("upload/20200101/kept-{tag}.pdf");
    let kept_path = std::path::Path::new(&fx.storage_dir).join(&kept_key);
    std::fs::write(&kept_path, b"kept").expect("写有库行的文件");
    set_mtime(&kept_path, Duration::from_secs(72 * 3600));
    sqlx::query(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 4, $2, $3)",
    )
    .bind(&kept_key)
    .bind("d".repeat(64))
    .bind(fx.uploader_user_id)
    .execute(&fx.pool)
    .await
    .expect("种有库行的文件");

    let (status, body) = upload(
        &fx.router,
        &fx.uploader,
        "application/pdf",
        pdf_bytes(&tag, 0),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "触发清理的上传应 201：{body}");

    assert!(!stale_temp.exists(), "过期临时文件必须被清理");
    assert!(!stale_orphan.exists(), "无库行的过期落盘文件必须被清理");
    assert!(fresh_orphan.exists(), "未过期文件不得被清理");
    assert!(kept_path.exists(), "有库行的文件不得被清理");

    let _ = std::fs::remove_file(&fresh_orphan);
}
