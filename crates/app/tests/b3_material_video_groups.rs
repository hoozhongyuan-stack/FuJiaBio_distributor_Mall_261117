//! B3/S9 视频素材与素材分组（真实数据库，迁移 0027）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_ci' \
//! B2B_TEST_MIGRATOR_DATABASE_URL='postgres://b2b_migrator:local_migrator@127.0.0.1:5432/b2b_ci' \
//! FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test b3_material_video_groups -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//!
//! 覆盖：
//! 1) 权限 403 + `access.denied`（无权限组与仅 `marketing.decorate` 的写操作均拒绝）；
//! 2) 引导账号（`admin.identity` + `admin.permission`）经真实 PUT 授予 `material.manage`；
//! 3) 分组 CRUD / 改名 / 排序 / 唯一冲突 / 删除仅解绑；
//! 4) 视频上传入组、素材列表 `kind`/`group_id` 筛选、跨组移动、移出分组、计数与 GROUP BY 一致；
//! 5) 类型/大小/文件名拒绝（视频只收 `video/*`、5 MiB 上限、路径穿越与控制字符）；
//! 6) 审计脱敏（不含密钥/完整 URL/查询串，只留受控存储路径 `storage_key`）。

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

const PASSWORD: &str = "B3-materials-pass";
const PNG_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
// 最小 MP4 魔数：4 字节盒长度 + ftyp + brand。
const MP4_BYTES: &[u8] = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2mp41";

static MATERIAL_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
         b2b_login 无 audit_logs DELETE 权限，清理会静默失败"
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

async fn call_full(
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
    let (status, _headers, bytes) = send_full(router, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[allow(clippy::too_many_arguments)]
async fn upload_material(
    router: &Router,
    token: &str,
    query_name: &str,
    kind: &str,
    group_id: Option<i64>,
    content_type: &str,
    bytes: &[u8],
    key: Option<&str>,
) -> (StatusCode, Value) {
    let mut uri = format!("/api/v1/admin/materials?name={query_name}&kind={kind}");
    if let Some(group_id) = group_id {
        uri.push_str(&format!("&group_id={group_id}"));
    }
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("content-type", content_type)
        .header("authorization", format!("Bearer {token}"));
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
        .body(Body::from(bytes.to_vec()))
        .expect("构造上传请求");
    let (status, _headers, bytes) = send_full(router, request).await;
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    role: &str,
    permissions: &[&str],
) -> (i64, i64, i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("B3-mat-group-{tag}-{role}"))
    .bind(
        permissions
            .iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>(),
    )
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("b3_mat_{tag}_{role}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b3_mat_staff_{tag}_{role}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B3MAT{tag}{role}"))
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
    (group_id, user_id, identity_id, login_name)
}

async fn staff_login(router: &Router, login_name: &str) -> String {
    let (status, body) = call_full(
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

async fn cleanup(tag: &str) {
    let url = cleanup_database_url();
    let pool = PgPool::connect(&url).await.expect("连接清理库");
    let like = format!("%{tag}%");
    let owned_files: Vec<(i64, String)> = sqlx::query_as(
        "SELECT f.id, f.storage_key FROM files f
           JOIN materials m ON m.file_id = f.id
          WHERE m.name LIKE $1",
    )
    .bind(&like)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();
    if let Ok(dir) = std::env::var("FILE_STORAGE_DIR") {
        for (_id, key) in &owned_files {
            let path = std::path::Path::new(&dir).join(key);
            let _ = std::fs::remove_file(path);
        }
    }
    for sql in [
        "DELETE FROM materials WHERE name LIKE $1",
        "DELETE FROM material_groups WHERE name LIKE $1",
    ] {
        sqlx::query(sql)
            .bind(&like)
            .execute(&pool)
            .await
            .unwrap_or_else(|err| panic!("清理夹具失败（{sql}）：{err}"));
    }
    for (file_id, _key) in &owned_files {
        sqlx::query("DELETE FROM files WHERE id = $1")
            .bind(file_id)
            .execute(&pool)
            .await
            .unwrap_or_else(|err| panic!("清理夹具文件失败：{err}"));
    }
    for sql in [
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

async fn denied_count(
    pool: &PgPool,
    actor_user_id: i64,
    permission: &str,
    endpoint_template: Option<&str>,
) -> i64 {
    match endpoint_template {
        Some(endpoint_template) => sqlx::query_scalar(
            "SELECT count(*)::bigint FROM audit_logs
              WHERE action = 'access.denied' AND actor_user_id = $1
                AND after_data->>'permission_code' = $2 AND after_data->>'endpoint_template' = $3",
        )
        .bind(actor_user_id)
        .bind(permission)
        .bind(endpoint_template)
        .fetch_one(pool)
        .await
        .expect("查越权审计"),
        None => sqlx::query_scalar(
            "SELECT count(*)::bigint FROM audit_logs
              WHERE action = 'access.denied' AND actor_user_id = $1
                AND after_data->>'permission_code' = $2",
        )
        .bind(actor_user_id)
        .bind(permission)
        .fetch_one(pool)
        .await
        .expect("查越权审计"),
    }
}

async fn group_count_api(router: &Router, token: &str, group_id: i64) -> i64 {
    let (status, list) = call_full(
        router,
        Method::GET,
        "/api/v1/admin/material-groups?page=1&page_size=50",
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "分组列表失败：{list}");
    list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["group_id"] == group_id)
        .and_then(|item| item["material_count"].as_i64())
        .expect("分组应存在且带 material_count")
}

#[tokio::test]
#[ignore]
async fn material_video_group_lifecycle_rbac_and_audit() {
    let _guard = MATERIAL_TEST_LOCK.lock().await;
    let url = database_url();
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;
    let router = build_router(&url).await;

    let (_manager_group, manager_user, _manager_identity, manager_login) =
        add_staff(&pool, tag, "manager", &["material.manage"]).await;
    let (_decor_group, decor_user, _decor_identity, decor_login) =
        add_staff(&pool, tag, "decor", &["marketing.decorate"]).await;
    let (_noperm_group, noperm_user, _noperm_identity, noperm_login) =
        add_staff(&pool, tag, "noperm", &["order.view"]).await;
    let manager_token = staff_login(&router, &manager_login).await;
    let decor_token = staff_login(&router, &decor_login).await;
    let noperm_token = staff_login(&router, &noperm_login).await;

    // ---- 1) 权限 403 + access.denied（读/写入口分别留痕） ----
    let (status, body) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/material-groups",
        Some(&noperm_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限读分组应 403：{body}");
    assert_eq!(
        denied_count(
            &pool,
            noperm_user,
            "material.manage",
            Some("/api/v1/admin/material-groups"),
        )
        .await,
        1,
        "读分组越权应写真实路由模板 /api/v1/admin/material-groups 的 access.denied"
    );
    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&noperm_token),
        Some(json!({"name": format!("S9越权分组{tag}")})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限建分组应 403：{body}");
    assert_eq!(
        denied_count(
            &pool,
            noperm_user,
            "material.manage",
            Some("/api/v1/admin/material-groups"),
        )
        .await,
        2,
        "写分组越权同样写真实路由模板 /api/v1/admin/material-groups 的 access.denied"
    );
    let (status, body) = upload_material(
        &router,
        &noperm_token,
        &format!("S9越权视频{tag}.mp4"),
        "video",
        None,
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-deny-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限上传应 403：{body}");
    assert_eq!(
        denied_count(&pool, noperm_user, "material.manage", None).await,
        3
    );

    // 仅 marketing.decorate：可读（装修引用侧）但不可写（不复用 marketing.decorate 做素材写）。
    let (status, body) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/materials",
        Some(&decor_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "装修引用侧应可读素材：{body}");
    let (status, body) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/material-groups",
        Some(&decor_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "装修引用侧应可读分组：{body}");
    let (status, body) = upload_material(
        &router,
        &decor_token,
        &format!("S9装修越权{tag}.mp4"),
        "video",
        None,
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-decor-deny-{tag}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅 marketing.decorate 不得上传素材：{body}"
    );
    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&decor_token),
        Some(json!({"name": format!("S9装修越权分组{tag}")})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅 marketing.decorate 不得建分组：{body}"
    );
    assert_eq!(
        denied_count(&pool, decor_user, "material.manage", None).await,
        2,
        "装修侧写操作越权应逐次写 access.denied"
    );

    // ---- 2) 引导账号真实 PUT 授予 material.manage（旧会话失效 + 重新登录可用） ----
    let (_boot_group, _boot_user, _boot_identity, boot_login) =
        add_staff(&pool, tag, "boot", &["admin.identity", "admin.permission"]).await;
    let boot_token = staff_login(&router, &boot_login).await;
    let (target_group_id, _target_user, _target_identity, target_login) =
        add_staff(&pool, tag, "target", &[]).await;
    let target_token_before = staff_login(&router, &target_login).await;
    let (status, body) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group_id}/permissions"),
        Some(&boot_token),
        Some(json!({"permissions": ["material.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "引导授予 material.manage 失败：{body}"
    );
    let perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target_group_id)
            .fetch_one(&pool)
            .await
            .expect("查目标组授权");
    assert_eq!(perms, vec!["material.manage".to_owned()]);
    let (status, _) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/material-groups",
        Some(&target_token_before),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "授权变更后旧会话应失效");
    let target_token = staff_login(&router, &target_login).await;
    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&target_token),
        Some(json!({"name": format!("S9引导授予组{tag}"), "sort_no": 3})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "引导授予后目标组应可建分组：{body}"
    );
    let granted_group_id = body["group_id"].as_i64().expect("group_id");
    assert_eq!(body["name"], format!("S9引导授予组{tag}"));
    // 清理引导授予组，避免影响后续排序断言。
    let (status, _) = call_full(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/material-groups/{granted_group_id}"),
        Some(&target_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // ---- 3) 分组 CRUD / 校验 / 唯一冲突 ----
    let (status, group_a) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&manager_token),
        Some(json!({"name": format!("S9分组A{tag}"), "sort_no": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建分组 A 失败：{group_a}");
    let group_a_id = group_a["group_id"].as_i64().expect("group_a id");
    assert_eq!(group_a["id"], group_a_id);
    assert_eq!(group_a["material_count"], 0);
    let (status, group_b) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&manager_token),
        Some(json!({"name": format!("S9分组B{tag}"), "sort_no": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建分组 B 失败：{group_b}");
    let group_b_id = group_b["group_id"].as_i64().expect("group_b id");

    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&manager_token),
        Some(json!({"name": format!("S9分组A{tag}")})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重名应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "name");

    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&manager_token),
        Some(json!({"name": format!("../S9穿越{tag}")})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "路径穿越应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "name");
    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&manager_token),
        Some(json!({"name": format!("S9控制\u{0000}字符{tag}")})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "控制字符应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "name");
    let (status, body) = call_full(
        &router,
        Method::POST,
        "/api/v1/admin/material-groups",
        Some(&manager_token),
        Some(json!({"name": format!("S9负排序{tag}"), "sort_no": -1})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "负排序应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "sort_no");

    let (status, list) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/material-groups?page=1&page_size=50",
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "分组列表失败：{list}");
    let items = list["items"].as_array().expect("items");
    let pos_a = items
        .iter()
        .position(|item| item["group_id"] == group_a_id)
        .expect("列表应含分组 A");
    let pos_b = items
        .iter()
        .position(|item| item["group_id"] == group_b_id)
        .expect("列表应含分组 B");
    assert!(
        pos_b < pos_a,
        "列表应按 sort_no 升序（B=1 在 A=2 前）：{list}"
    );

    // ---- 4) 视频/图片上传入组 + 类型/大小/文件名拒绝 ----
    let video_name = format!("S9视频{tag}.mp4");
    let (status, video) = upload_material(
        &router,
        &manager_token,
        &video_name,
        "video",
        Some(group_a_id),
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-video-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "视频上传失败：{video}");
    let video_id = video["material_id"].as_i64().expect("video material_id");
    assert_eq!(video["kind"], "video");
    assert_eq!(video["mime"], "video/mp4");
    assert_eq!(video["group_id"], group_a_id);
    assert_eq!(video["group_name"], format!("S9分组A{tag}"));
    assert_eq!(video["visibility"], "public");
    let (db_kind, db_group, db_mime): (String, Option<i64>, String) = sqlx::query_as(
        "SELECT m.kind, m.group_id, f.mime FROM materials m
           JOIN files f ON f.id = m.file_id WHERE m.id = $1",
    )
    .bind(video_id)
    .fetch_one(&pool)
    .await
    .expect("直查视频素材");
    assert_eq!(db_kind, "video");
    assert_eq!(db_group, Some(group_a_id));
    assert_eq!(db_mime, "video/mp4");

    // 幂等：同键同参重放 200 不新增；同键异参 409。
    let (status, replay) = upload_material(
        &router,
        &manager_token,
        &video_name,
        "video",
        Some(group_a_id),
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-video-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同参应重放 200：{replay}");
    assert_eq!(replay["material_id"], video_id);
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &video_name,
        "video",
        Some(group_b_id),
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-video-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{body}");
    assert_eq!(body["code"], "IDEMPOTENCY_KEY_REUSED");

    let image_a_name = format!("S9图片A{tag}.png");
    let (status, image_a) = upload_material(
        &router,
        &manager_token,
        &image_a_name,
        "image",
        Some(group_a_id),
        "image/png",
        PNG_BYTES,
        Some(&format!("s9-image-a-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "图片 A 上传失败：{image_a}");
    let image_a_id = image_a["material_id"].as_i64().expect("image_a id");
    let image_b_name = format!("S9图片B{tag}.png");
    let (status, image_b) = upload_material(
        &router,
        &manager_token,
        &image_b_name,
        "image",
        Some(group_b_id),
        "image/png",
        PNG_BYTES,
        Some(&format!("s9-image-b-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "图片 B 上传失败：{image_b}");
    let image_b_id = image_b["material_id"].as_i64().expect("image_b id");

    // 类型拒绝：视频只收 video/*；kind 与 MIME 必须匹配；魔数必须匹配。
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9视频假图片{tag}.mp4"),
        "video",
        None,
        "image/png",
        PNG_BYTES,
        Some(&format!("s9-bad-kind-mime-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "kind");
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9图片假视频{tag}.png"),
        "image",
        None,
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-image-video-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "Content-Type");
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9文件假视频{tag}.mp4"),
        "file",
        None,
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-file-video-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "kind");
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9视频魔数不符{tag}.mp4"),
        "video",
        None,
        "video/mp4",
        PNG_BYTES,
        Some(&format!("s9-bad-magic-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "file");
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9视频未知类型{tag}.mp4"),
        "video",
        None,
        "video/unknown",
        MP4_BYTES,
        Some(&format!("s9-unknown-video-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "Content-Type");

    // 文件名拒绝：路径穿越与控制字符。
    for (label, encoded_name) in [
        ("dotdot", format!("..%2FS9穿越{tag}.mp4")),
        ("slash", format!("S9%2F穿越{tag}.mp4")),
        ("backslash", format!("S9%5C穿越{tag}.mp4")),
        ("nul", format!("S9%00控制{tag}.mp4")),
        ("newline", format!("S9%0A控制{tag}.mp4")),
    ] {
        let (status, body) = upload_material(
            &router,
            &manager_token,
            &encoded_name,
            "video",
            None,
            "video/mp4",
            MP4_BYTES,
            Some(&format!("s9-name-{label}-{tag}")),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法文件名 {label} 应 422：{body}"
        );
        assert_eq!(body["details"][0]["field"], "name", "{label}");
    }

    // 大小拒绝：> 5 MiB 由路由层 413（恰好 5 MiB 已在 M5-02 覆盖）。
    let mut oversize = vec![0_u8; 5 * 1024 * 1024 + 1];
    oversize[..MP4_BYTES.len()].copy_from_slice(MP4_BYTES);
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9超大视频{tag}.mp4"),
        "video",
        None,
        "video/mp4",
        &oversize,
        Some(&format!("s9-oversize-{tag}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "超 5 MiB 应 413：{body}"
    );

    // 不存在的分组：创建素材 422 group_id。
    let (status, body) = upload_material(
        &router,
        &manager_token,
        &format!("S9无分组视频{tag}.mp4"),
        "video",
        Some(999_999_999),
        "video/mp4",
        MP4_BYTES,
        Some(&format!("s9-missing-group-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "group_id");

    // ---- 5) 计数一致 + 跨组移动 + 移出分组 ----
    assert_eq!(
        group_count_api(&router, &manager_token, group_a_id).await,
        2
    );
    assert_eq!(
        group_count_api(&router, &manager_token, group_b_id).await,
        1
    );
    let sql_counts: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT g.id, count(m.id)::bigint FROM material_groups g
           LEFT JOIN materials m ON m.group_id = g.id
          WHERE g.id IN ($1, $2)
          GROUP BY g.id ORDER BY g.id",
    )
    .bind(group_a_id)
    .bind(group_b_id)
    .fetch_all(&pool)
    .await
    .expect("GROUP BY 分组计数");
    for (gid, count) in sql_counts {
        assert_eq!(
            group_count_api(&router, &manager_token, gid).await,
            count,
            "API material_count 必须与 GROUP BY 一致（group {gid}）"
        );
    }

    // 跨组移动：A → B，原组计数下降。
    let (status, moved) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/materials/{video_id}"),
        Some(&manager_token),
        Some(json!({"name": video_name, "kind": "video", "group_id": group_b_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "跨组移动失败：{moved}");
    assert_eq!(moved["group_id"], group_b_id);
    assert_eq!(moved["group_name"], format!("S9分组B{tag}"));
    assert_eq!(
        group_count_api(&router, &manager_token, group_a_id).await,
        1
    );
    assert_eq!(
        group_count_api(&router, &manager_token, group_b_id).await,
        2
    );
    // 原组素材列表数量同步下降。
    let (status, list_a) = call_full(
        &router,
        Method::GET,
        &format!("/api/v1/admin/materials?group_id={group_a_id}&page=1&page_size=50"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list_a}");
    assert_eq!(list_a["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(list_a["page"]["total"], 1);

    // 移出分组（显式 null）→ 未分组；group_id=0 / ungrouped=true 可筛出。
    let (status, ungrouped) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/materials/{video_id}"),
        Some(&manager_token),
        Some(json!({"name": video_name, "kind": "video", "group_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "移出分组失败：{ungrouped}");
    assert_eq!(ungrouped["group_id"], Value::Null);
    assert_eq!(
        group_count_api(&router, &manager_token, group_b_id).await,
        1
    );
    for uri in [
        "/api/v1/admin/materials?group_id=0&page=1&page_size=50".to_owned(),
        "/api/v1/admin/materials?ungrouped=true&page=1&page_size=50".to_owned(),
    ] {
        let (status, list) =
            call_full(&router, Method::GET, &uri, Some(&manager_token), None).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {list}");
        let ids: Vec<i64> = list["items"]
            .as_array()
            .expect("items")
            .iter()
            .filter_map(|item| item["material_id"].as_i64())
            .collect();
        assert!(ids.contains(&video_id), "未分组筛选应包含视频：{list}");
        assert!(!ids.contains(&image_a_id) && !ids.contains(&image_b_id));
    }
    // 移回 A 组。
    let (status, moved_back) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/materials/{video_id}"),
        Some(&manager_token),
        Some(json!({"name": video_name, "kind": "video", "group_id": group_a_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "移回 A 组失败：{moved_back}");
    assert_eq!(moved_back["group_id"], group_a_id);

    // kind 筛选：video 只返回视频；非法 kind 422。
    let (status, video_list) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/materials?kind=video&page=1&page_size=50",
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{video_list}");
    let video_ids: Vec<i64> = video_list["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["material_id"].as_i64())
        .collect();
    assert!(video_ids.contains(&video_id));
    assert!(!video_ids.contains(&image_a_id));
    let (status, body) = call_full(
        &router,
        Method::GET,
        "/api/v1/admin/materials?kind=audio",
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "kind");

    // 更新校验：kind 与已有文件类型不兼容 422 kind；不存在分组 422 group_id。
    let (status, body) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/materials/{video_id}"),
        Some(&manager_token),
        Some(json!({"name": video_name, "kind": "image"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "kind");
    let (status, body) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/materials/{video_id}"),
        Some(&manager_token),
        Some(json!({"name": video_name, "kind": "video", "group_id": 999_999_999})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "group_id");

    // ---- 6) 分组改名 / 重名冲突 / 删除仅解绑 ----
    let renamed_a = format!("S9分组A改{tag}");
    let (status, updated_group) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/material-groups/{group_a_id}"),
        Some(&manager_token),
        Some(json!({"name": renamed_a, "sort_no": 5})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "分组改名失败：{updated_group}");
    assert_eq!(updated_group["name"], renamed_a);
    assert_eq!(updated_group["sort_no"], 5);
    let (status, body) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/material-groups/{group_a_id}"),
        Some(&manager_token),
        Some(json!({"name": format!("S9分组B{tag}")})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "分组重名应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "name");
    let (status, body) = call_full(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/material-groups/{group_a_id}"),
        Some(&manager_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空更新应 422：{body}"
    );
    let (status, body) = call_full(
        &router,
        Method::PUT,
        "/api/v1/admin/material-groups/999999999",
        Some(&manager_token),
        Some(json!({"name": format!("S9不存在{tag}")})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let materials_before_group_delete: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM materials")
            .fetch_one(&pool)
            .await
            .expect("查素材数");
    let (status, _) = call_full(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/material-groups/{group_a_id}"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "删除分组应 204");
    let materials_after_group_delete: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM materials")
            .fetch_one(&pool)
            .await
            .expect("查素材数");
    assert_eq!(
        materials_before_group_delete, materials_after_group_delete,
        "删除分组不得删除素材"
    );
    let (db_group_a, db_group_video): (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT (SELECT group_id FROM materials WHERE id = $1),
                (SELECT group_id FROM materials WHERE id = $2)",
    )
    .bind(image_a_id)
    .bind(video_id)
    .fetch_one(&pool)
    .await
    .expect("直查解绑后 group_id");
    assert_eq!(db_group_a, None, "删组后原组素材 group_id 应归 NULL");
    assert_eq!(db_group_video, None, "删组后原组视频 group_id 应归 NULL");
    let (status, detail) = call_full(
        &router,
        Method::GET,
        &format!("/api/v1/admin/materials/{video_id}"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["group_id"], Value::Null);
    let (status, body) = call_full(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/material-groups/{group_a_id}"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "重复删组应 404：{body}");

    // ---- 7) 删除素材（软删或按 S9：现有公开素材删除端点硬删素材+文件） ----
    let (status, _) = call_full(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/materials/{image_a_id}"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "删除素材应 204");
    let remaining: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM materials WHERE id = $1")
        .bind(image_a_id)
        .fetch_one(&pool)
        .await
        .expect("查已删素材");
    assert_eq!(remaining, 0);
    let (status, body) = call_full(
        &router,
        Method::DELETE,
        &format!("/api/v1/admin/materials/{image_a_id}"),
        Some(&manager_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "重复删素材应 404：{body}");

    // ---- 8) 审计：动作齐全、脱敏（无密钥/完整 URL/查询串，只留受控 storage_key） ----
    let audit_actions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT action FROM audit_logs WHERE actor_user_id = $1 ORDER BY action",
    )
    .bind(manager_user)
    .fetch_all(&pool)
    .await
    .expect("查素材审计动作");
    for action in [
        "material.created",
        "material.updated",
        "material.deleted",
        "material_group.created",
        "material_group.updated",
        "material_group.deleted",
    ] {
        assert!(
            audit_actions.iter().any(|item| item == action),
            "缺少写审计 {action}：{audit_actions:?}"
        );
    }
    let material_audits: Vec<(String, Option<Value>, Option<Value>)> = sqlx::query_as(
        "SELECT action, before_data, after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action LIKE 'material%' ORDER BY id",
    )
    .bind(manager_user)
    .fetch_all(&pool)
    .await
    .expect("查素材审计");
    let mut saw_storage_key = false;
    for (action, before, after) in &material_audits {
        let text = format!(
            "{} {}",
            before.as_ref().map(Value::to_string).unwrap_or_default(),
            after.as_ref().map(Value::to_string).unwrap_or_default()
        );
        let lower = text.to_ascii_lowercase();
        for forbidden in ["http://", "https://", "token", "secret", "password"] {
            assert!(
                !lower.contains(forbidden),
                "审计 {action} 不得包含 {forbidden}：{text}"
            );
        }
        assert!(
            !text.contains('?'),
            "审计 {action} 不得包含 URL 查询串：{text}"
        );
        if *action == "material.created" {
            let after = after.as_ref().expect("material.created after_data");
            let storage_key = after["storage_key"]
                .as_str()
                .expect("审计应记受控 storage_key");
            assert!(
                storage_key.starts_with("upload/public/")
                    && !storage_key.contains("..")
                    && !storage_key.contains('?'),
                "审计 storage_key 必须是受控路径：{storage_key}"
            );
            let audit_group = after["group_id"].as_i64();
            assert!(
                audit_group == Some(group_a_id) || audit_group == Some(group_b_id),
                "应记录入组 group_id：{after}"
            );
            saw_storage_key = true;
        } else {
            assert!(
                !text.contains("storage_key"),
                "审计 {action} 不得包含 storage_key：{text}"
            );
        }
    }
    assert!(saw_storage_key, "material.created 审计应包含受控存储路径");
    let group_delete_audit: Value = sqlx::query_scalar(
        "SELECT after_data FROM audit_logs
          WHERE actor_user_id = $1 AND action = 'material_group.deleted'
            AND object_id = $2 ORDER BY id DESC LIMIT 1",
    )
    .bind(manager_user)
    .bind(group_a_id)
    .fetch_one(&pool)
    .await
    .expect("查删组审计");
    assert!(
        group_delete_audit["unbound_material_count"]
            .as_i64()
            .unwrap_or(0)
            >= 1,
        "删组审计应记录解绑素材数：{group_delete_audit}"
    );

    // ---- 9) 非 Staff 身份挂含 material.manage 的组：读写全 403、access.denied 逐次 +1、库内无变化 ----
    let (_ns_group, ns_user, ns_identity, ns_login) =
        add_staff(&pool, tag, "nonstaff", &["material.manage"]).await;
    sqlx::query("UPDATE identities SET kind = 'salesperson' WHERE id = $1")
        .bind(ns_identity)
        .execute(&pool)
        .await
        .expect("把夹具身份改为非 Staff");
    let ns_token = staff_login(&router, &ns_login).await;
    assert_eq!(
        denied_count(&pool, ns_user, "material.manage", None).await,
        0,
        "非 Staff 越权审计基线应为 0"
    );
    let materials_before_ns: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM materials")
        .fetch_one(&pool)
        .await
        .expect("查素材数");
    let groups_before_ns: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM material_groups")
        .fetch_one(&pool)
        .await
        .expect("查分组数");
    let video_before_ns: (String, Option<i64>) =
        sqlx::query_as("SELECT name, group_id FROM materials WHERE id = $1")
            .bind(video_id)
            .fetch_one(&pool)
            .await
            .expect("查视频素材");
    let group_b_before_ns: (String, i32) =
        sqlx::query_as("SELECT name, sort_no FROM material_groups WHERE id = $1")
            .bind(group_b_id)
            .fetch_one(&pool)
            .await
            .expect("查分组 B");
    let ns_endpoints: [(&str, Method, String, Option<Value>); 9] = [
        (
            "list_materials",
            Method::GET,
            "/api/v1/admin/materials".to_owned(),
            None,
        ),
        (
            "detail_material",
            Method::GET,
            format!("/api/v1/admin/materials/{video_id}"),
            None,
        ),
        (
            "create_material",
            Method::POST,
            format!("/api/v1/admin/materials?name=S9非Staff{tag}.mp4&kind=video"),
            Some(json!({})),
        ),
        (
            "update_material",
            Method::PUT,
            format!("/api/v1/admin/materials/{video_id}"),
            Some(json!({"name": video_name, "kind": "video"})),
        ),
        (
            "delete_material",
            Method::DELETE,
            format!("/api/v1/admin/materials/{video_id}"),
            None,
        ),
        (
            "list_groups",
            Method::GET,
            "/api/v1/admin/material-groups".to_owned(),
            None,
        ),
        (
            "create_group",
            Method::POST,
            "/api/v1/admin/material-groups".to_owned(),
            Some(json!({"name": format!("S9非Staff组{tag}")})),
        ),
        (
            "update_group",
            Method::PUT,
            format!("/api/v1/admin/material-groups/{group_b_id}"),
            Some(json!({"name": format!("S9非Staff改名{tag}")})),
        ),
        (
            "delete_group",
            Method::DELETE,
            format!("/api/v1/admin/material-groups/{group_b_id}"),
            None,
        ),
    ];
    for (index, (label, method, uri, payload)) in ns_endpoints.into_iter().enumerate() {
        let (status, body) = call_full(&router, method, &uri, Some(&ns_token), payload).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "非 Staff 调用 {label} 应 403：{body}"
        );
        assert_eq!(
            denied_count(&pool, ns_user, "material.manage", None).await,
            i64::try_from(index).expect("index") + 1,
            "非 Staff 每次被拒应写一条 access.denied（{label}）"
        );
    }
    assert_eq!(
        denied_count(
            &pool,
            ns_user,
            "material.manage",
            Some("/api/v1/admin/materials"),
        )
        .await,
        2,
        "/admin/materials 列表+新建越权各写一条真实路由模板 access.denied"
    );
    assert_eq!(
        denied_count(
            &pool,
            ns_user,
            "material.manage",
            Some("/api/v1/admin/materials/{material_id}"),
        )
        .await,
        3,
        "/admin/materials/{{material_id}} 详情/改/删各写一条含参数占位的路由模板 access.denied"
    );
    assert_eq!(
        denied_count(
            &pool,
            ns_user,
            "material.manage",
            Some("/api/v1/admin/material-groups/{id}"),
        )
        .await,
        2,
        "/admin/material-groups/{{id}} 改/删各写一条含参数占位的路由模板 access.denied"
    );
    let materials_after_ns: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM materials")
        .fetch_one(&pool)
        .await
        .expect("查素材数");
    let groups_after_ns: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM material_groups")
        .fetch_one(&pool)
        .await
        .expect("查分组数");
    let video_after_ns: (String, Option<i64>) =
        sqlx::query_as("SELECT name, group_id FROM materials WHERE id = $1")
            .bind(video_id)
            .fetch_one(&pool)
            .await
            .expect("查视频素材");
    let group_b_after_ns: (String, i32) =
        sqlx::query_as("SELECT name, sort_no FROM material_groups WHERE id = $1")
            .bind(group_b_id)
            .fetch_one(&pool)
            .await
            .expect("查分组 B");
    assert_eq!(
        materials_before_ns, materials_after_ns,
        "非 Staff 403 不得增删素材"
    );
    assert_eq!(
        groups_before_ns, groups_after_ns,
        "非 Staff 403 不得增删分组"
    );
    assert_eq!(video_before_ns, video_after_ns, "非 Staff 403 不得改素材");
    assert_eq!(
        group_b_before_ns, group_b_after_ns,
        "非 Staff 403 不得改分组"
    );

    // 未登录 401 与客户会话 403（后台素材接口不对外）。
    let (status, body) =
        call_full(&router, Method::GET, "/api/v1/admin/materials", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名读素材应 401：{body}");

    cleanup(tag).await;
}
