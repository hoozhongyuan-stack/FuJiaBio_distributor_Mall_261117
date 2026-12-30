//! B3/S3 业务员档案（真实数据库，迁移 0024）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_ci' \
//! B2B_TEST_MIGRATOR_DATABASE_URL='postgres://b2b_migrator:local_migrator@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test b3_salesmen_profile -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//! 清理必须用迁移器/owner 连接（`B2B_TEST_MIGRATOR_DATABASE_URL`，或回退
//! `B2B_TEST_OWNER_DATABASE_URL`）：`b2b_login` 继承的 `b2b_app` 已被收回 `salespeople` 的
//! DELETE（0024），用它删会静默失败并留下夹具。
//!
//! 覆盖：
//! 1) 全链路：创建 → 列表（分页/状态筛选/数据范围收窄）→ 详情 → 修改 → 停用（同步身份停用 +
//!    auth_version bump）→ 重复停用幂等；重复建档 409；停用后新指派被拒 422 且既有客户归属保留；
//! 2) 越权：无 `salesman.manage` 403 且写 `access.denied`；受限范围读他人档案 403 且写 `access.denied`；
//! 3) 校验：空姓名/非法状态 422 字段级、未知 id 404、显式绑定非业务员身份 422。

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

const PASSWORD: &str = "B3-salesmen-pass";

/// 同二进制内测试共享数据库与按 tag 清理夹具；串行执行避免 tag 尾号碰撞导致互删。
static SALESMAN_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
    }
}

/// 清理连接：迁移器/owner（b2b_login 无 `salespeople` DELETE，且无 `audit_logs` DELETE）。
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
         b2b_login 无 salespeople DELETE 权限，清理会静默失败"
    );
}

/// 生成 12 位数字唯一 tag：纳秒 + 进程号 + 进程内原子序号混合，
/// 即使多个 test 二进制并行也不会因「末 8 位纳秒」周期（0.1s）碰撞而互删夹具。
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

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, Some(token), None).await
}

async fn post(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    call(router, Method::POST, uri, Some(token), Some(body)).await
}

async fn put(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    call(router, Method::PUT, uri, Some(token), Some(body)).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    _suffix: &str,
    role: &str,
    permissions: &[&str],
    salesperson_scope: &str,
    customer_scope: &str,
) -> (i64, i64, String) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', $2, $3, $4, false, NULL) RETURNING id",
    )
    .bind(format!("B3-salesman-group-{tag}-{role}"))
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
    .expect("种权限组");
    let login_name = format!("b3_sm_{tag}_{role}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("b3_salesman_staff_{tag}_{role}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("B3SM{tag}{role}"))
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

async fn cleanup(suffix: &str) {
    let url = cleanup_database_url();
    let pool = PgPool::connect(&url)
        .await
        .expect("连接迁移器/owner 清理库");
    let like = format!("%{suffix}%");
    for sql in [
        "DELETE FROM audit_logs WHERE actor_user_id IN
           (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1)",
        "DELETE FROM customer_ownership_changes WHERE customer_id IN
           (SELECT id FROM customers WHERE phone LIKE $1)",
        "DELETE FROM customers WHERE phone LIKE $1",
        "DELETE FROM salespeople WHERE identity_id IN
           (SELECT id FROM identities WHERE code LIKE $1 OR user_id IN
              (SELECT id FROM users WHERE openid LIKE $1 OR phone LIKE $1))",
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

#[tokio::test]
#[ignore]
async fn salesman_profile_full_chain_rbac_and_scope() {
    let url = database_url();
    let _guard = SALESMAN_TEST_LOCK.lock().await;
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    let (admin_user_id, _admin_identity, admin_login) = add_staff(
        &pool,
        tag,
        &suffix,
        "admin",
        &["salesman.manage", "customer.edit", "admin.identity"],
        "all",
        "all",
    )
    .await;
    let admin_token = staff_login(&router, &admin_login).await;

    let (no_perm_user_id, _no_perm_identity, no_perm_login) =
        add_staff(&pool, tag, &suffix, "noperm", &["order.view"], "all", "all").await;
    let no_perm_token = staff_login(&router, &no_perm_login).await;

    let (self_user_id, _self_identity, self_login) = add_staff(
        &pool,
        tag,
        &suffix,
        "self",
        &["salesman.manage"],
        "self",
        "all",
    )
    .await;
    let self_token = staff_login(&router, &self_login).await;

    // 1) 越权：无 salesman.manage 读写均 403，并写 access.denied。
    let (status, body) = get(&router, "/api/v1/admin/salesmen", &no_perm_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限列表应 403：{body}");
    assert_eq!(body["code"], "FORBIDDEN");
    let (status, body) = post(
        &router,
        "/api/v1/admin/salesmen",
        &no_perm_token,
        json!({"name": "越权", "phone": format!("139{tag}9")}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限新建应 403：{body}");
    let denied_list: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND after_data->>'permission_code' = 'salesman.manage'
            AND after_data->>'endpoint_template' = '/api/v1/admin/salesmen'",
    )
    .bind(no_perm_user_id)
    .fetch_one(&pool)
    .await
    .expect("查列表越权审计");
    assert_eq!(
        denied_list, 2,
        "GET 与 POST /admin/salesmen 越权应各写真实路由模板 /api/v1/admin/salesmen 的 access.denied"
    );
    let denied_write: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND after_data->>'permission_code' = 'salesman.manage'
            AND after_data->>'required_identity_kind' = 'staff'
            AND NOT (after_data ? 'entry')",
    )
    .bind(no_perm_user_id)
    .fetch_one(&pool)
    .await
    .expect("查写越权审计");
    assert_eq!(
        denied_write, 2,
        "N3 access.denied 写侧不带 entry 字段、带 staff required_identity_kind"
    );

    // 2) 创建（按手机号复用/新建 salesperson 身份）。
    let name = format!("业务员{tag}");
    let phone = format!("139{tag}1");
    let (status, created) = post(
        &router,
        "/api/v1/admin/salesmen",
        &admin_token,
        json!({
            "name": name,
            "phone": phone,
            "region_text": "华南",
            "remark": "首建",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建业务员失败：{created}");
    let salesperson_id = created["salesperson_id"].as_i64().expect("salesperson_id");
    let identity_id = created["identity_id"].as_i64().expect("identity_id");
    assert_eq!(created["name"], name);
    assert_eq!(created["phone"], phone);
    assert_eq!(created["region_text"], "华南");
    assert_eq!(created["remark"], "首建");
    assert_eq!(created["status"], "active");
    assert_eq!(created["identity_status"], "active");

    let db_row: (String, String, String, String, String) = sqlx::query_as(
        "SELECT s.name, s.status, i.kind, i.status, u.phone
           FROM salespeople s
           JOIN identities i ON i.id = s.identity_id
           JOIN users u ON u.id = i.user_id
          WHERE s.id = $1",
    )
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("直查档案");
    assert_eq!(
        db_row,
        (
            name.clone(),
            "active".to_owned(),
            "salesperson".to_owned(),
            "active".to_owned(),
            phone.clone(),
        )
    );

    // 第二个档案（用于分页/对比）。
    let second_name = format!("业务员B{tag}");
    let second_phone = format!("139{tag}2");
    let (status, second) = post(
        &router,
        "/api/v1/admin/salesmen",
        &admin_token,
        json!({"name": second_name, "phone": second_phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建第二个业务员失败：{second}"
    );
    let second_id = second["salesperson_id"].as_i64().expect("second id");
    let second_identity_id = second["identity_id"].as_i64().expect("second identity id");

    // 3) 重复建档 409（显式 identity_id 与同手机号自动身份两条路径）。
    let (status, body) = post(
        &router,
        "/api/v1/admin/salesmen",
        &admin_token,
        json!({"name": "重复A", "phone": phone, "identity_id": identity_id}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "重复 identity_id 应 409：{body}"
    );
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "active");
    let (status, body) = post(
        &router,
        "/api/v1/admin/salesmen",
        &admin_token,
        json!({"name": "重复手机号", "phone": phone}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同手机号重复建档应 409：{body}"
    );
    let dup_count: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM salespeople WHERE identity_id = $1")
            .bind(identity_id)
            .fetch_one(&pool)
            .await
            .expect("查重复档案");
    assert_eq!(dup_count, 1, "重复请求不得产生第二份档案");

    // 4) 列表：分页 + 状态筛选 + 范围收窄。
    let (status, list) = get(
        &router,
        "/api/v1/admin/salesmen?page=1&page_size=100",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "列表失败：{list}");
    let items = list["items"].as_array().expect("items");
    assert!(
        items
            .iter()
            .any(|item| item["salesperson_id"] == salesperson_id),
        "列表应包含新建档案：{list}"
    );
    assert!(items.iter().any(|item| item["salesperson_id"] == second_id));
    assert_eq!(list["meta"]["page"], 1);
    assert_eq!(list["meta"]["page_size"], 100);
    assert!(list["meta"]["total"].as_i64().unwrap_or(0) >= 2);

    let (status, page1) = get(
        &router,
        "/api/v1/admin/salesmen?page=1&page_size=1",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, page2) = get(
        &router,
        "/api/v1/admin/salesmen?page=2&page_size=1",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page1_items = page1["items"].as_array().expect("page1 items");
    let page2_items = page2["items"].as_array().expect("page2 items");
    assert_eq!(page1_items.len(), 1, "page_size=1 应只回 1 条");
    assert_eq!(page2_items.len(), 1, "第二页应只回 1 条");
    assert_ne!(
        page1_items[0]["salesperson_id"], page2_items[0]["salesperson_id"],
        "相邻页不得重复同一条"
    );
    assert_eq!(page1["meta"]["page_size"], 1);
    assert_eq!(page2["meta"]["page"], 2);

    let (status, disabled_list) = get(
        &router,
        "/api/v1/admin/salesmen?status=disabled&page_size=100",
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let disabled_items = disabled_list["items"].as_array().expect("disabled items");
    assert!(
        disabled_items
            .iter()
            .all(|item| item["status"] == "disabled"),
        "status=disabled 筛选口径错误：{disabled_list}"
    );

    // 数据范围 self：列表收窄为空（fail-closed），读他人档案 403 并写 access.denied。
    let (status, scoped_list) = get(&router, "/api/v1/admin/salesmen", &self_token).await;
    assert_eq!(status, StatusCode::OK, "受限范围列表应 200：{scoped_list}");
    assert_eq!(
        scoped_list["items"].as_array().map(Vec::len),
        Some(0),
        "salesperson_scope=self 的员工不应看到他人档案：{scoped_list}"
    );
    assert_eq!(scoped_list["meta"]["total"], 0);
    let (status, body) = get(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}"),
        &self_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "越范围读详情应 403：{body}");
    let scoped_denied: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_user_id = $1
            AND object_type = 'salesperson'
            AND object_id = $2",
    )
    .bind(self_user_id)
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("查范围拒绝审计");
    assert_eq!(scoped_denied, 1, "范围拒绝应写一条 access.denied");

    // 5) 详情。
    let (status, detail) = get(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}"),
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["salesperson_id"], salesperson_id);
    assert_eq!(detail["name"], name);
    assert_eq!(detail["region_text"], "华南");
    let (status, _) = get(&router, "/api/v1/admin/salesmen/999999999", &admin_token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 6) 修改资料 + 审计前后快照。
    let updated_name = format!("业务员改{tag}");
    let (status, updated) = put(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}"),
        &admin_token,
        json!({
            "name": updated_name,
            "phone": phone,
            "region_text": "华东",
            "remark": "已修改",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "修改失败：{updated}");
    assert_eq!(updated["name"], updated_name);
    assert_eq!(updated["region_text"], "华东");
    assert_eq!(updated["remark"], "已修改");
    let db_updated: (String, String, String) =
        sqlx::query_as("SELECT name, region_text, remark FROM salespeople WHERE id = $1")
            .bind(salesperson_id)
            .fetch_one(&pool)
            .await
            .expect("直查修改结果");
    assert_eq!(
        db_updated,
        (updated_name.clone(), "华东".to_owned(), "已修改".to_owned())
    );
    let updated_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'salesman.updated'
            AND object_type = 'salesperson'
            AND object_id = $1
            AND actor_user_id = $2
            AND before_data->>'name' = $3
            AND after_data->>'name' = $4",
    )
    .bind(salesperson_id)
    .bind(admin_user_id)
    .bind(&name)
    .bind(&updated_name)
    .fetch_one(&pool)
    .await
    .expect("查修改审计");
    assert_eq!(updated_audit, 1, "修改应写一条前后快照审计");

    // 7) 预置归属该业务员的既有客户（停用后归属必须保留）。
    let customer_phone = format!("138{tag}");
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("b3_customer_{tag}"))
            .bind(&customer_phone)
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("B3KH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, salesperson_id, company_name, contact_name, phone, status)
         VALUES ($1, $2, $3, '客户', $4, 'approved') RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(identity_id)
    .bind(format!("B3客户{tag}"))
    .bind(&customer_phone)
    .fetch_one(&pool)
    .await
    .expect("种归属客户");

    // 8) 停用：档案 + 身份同步停用，auth_version bump，既有客户归属保留。
    let (status, disabled) = put(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}/status"),
        &admin_token,
        json!({"status": "disabled"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "停用失败：{disabled}");
    assert_eq!(disabled["status"], "disabled");
    assert_eq!(disabled["identity_status"], "disabled");
    let (sales_status, identity_status): (String, String) = sqlx::query_as(
        "SELECT s.status, i.status
           FROM salespeople s JOIN identities i ON i.id = s.identity_id
          WHERE s.id = $1",
    )
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("直查停用状态");
    assert_eq!(sales_status, "disabled");
    assert_eq!(identity_status, "disabled");
    let auth_version: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(identity_id)
    .fetch_optional(&pool)
    .await
    .expect("查 auth_version")
    .expect("停用应 bump auth_version");
    assert!(
        auth_version >= 2,
        "停用后旧会话应失效（auth_version={auth_version}）"
    );

    let owner_after: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_id)
            .fetch_one(&pool)
            .await
            .expect("查客户归属");
    assert_eq!(owner_after, Some(identity_id), "停用不得清既有客户归属");
    let ownership_changes: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM customer_ownership_changes WHERE customer_id = $1",
    )
    .bind(customer_id)
    .fetch_one(&pool)
    .await
    .expect("查归属变更");
    assert_eq!(ownership_changes, 0, "档案停用不写客户归属变更");

    let status_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'salesman.status_changed'
            AND object_type = 'salesperson'
            AND object_id = $1
            AND actor_user_id = $2
            AND before_data->>'status' = 'active'
            AND after_data->>'status' = 'disabled'",
    )
    .bind(salesperson_id)
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("查启停审计");
    assert_eq!(status_audit, 1, "停用应写一条状态变更审计");

    // 停用后不得再被指派新客户（既有校验 422），归属与变更记录不变。
    let (status, body) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_id}/transfer"),
        &admin_token,
        json!({"to_salesperson_id": identity_id, "reason": "停用后重指派"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "停用后指派应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert!(
        body["details"].as_array().is_some_and(|details| details
            .iter()
            .any(|item| item["field"] == "to_salesperson_id")),
        "422 应字段级定位 to_salesperson_id：{body}"
    );
    let owner_after_reject: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_id)
            .fetch_one(&pool)
            .await
            .expect("查拒绝后客户归属");
    assert_eq!(owner_after_reject, Some(identity_id));

    // 9) 重复停用幂等：不重复写审计、不再次 bump auth_version。
    let (status, again) = put(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}/status"),
        &admin_token,
        json!({"status": "disabled"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重复停用应 200：{again}");
    assert_eq!(again["status"], "disabled");
    let status_audit_again: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'salesman.status_changed'
            AND object_type = 'salesperson'
            AND object_id = $1",
    )
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("查重复停用审计");
    assert_eq!(status_audit_again, 1, "重复设置同一状态不得写第二条审计");
    let auth_version_again: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(identity_id)
    .fetch_one(&pool)
    .await
    .expect("查重复停用 auth_version");
    assert_eq!(
        auth_version_again, auth_version,
        "重复设置同一状态不得再次 bump"
    );

    // 10) 启用后可正常指派（对照：改派给另一启用业务员）。
    let (status, enabled) = put(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}/status"),
        &admin_token,
        json!({"status": "active"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用失败：{enabled}");
    assert_eq!(enabled["status"], "active");
    assert_eq!(enabled["identity_status"], "active");
    let (status, body) = post(
        &router,
        &format!("/api/v1/admin/customers/{customer_id}/transfer"),
        &admin_token,
        json!({"to_salesperson_id": second_identity_id, "reason": "启用后重新指派"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "启用后指派应成功：{body}");
    let owner_after_assign: Option<i64> =
        sqlx::query_scalar("SELECT salesperson_id FROM customers WHERE id = $1")
            .bind(customer_id)
            .fetch_one(&pool)
            .await
            .expect("查指派后客户归属");
    assert_eq!(owner_after_assign, Some(second_identity_id));
    let ownership_after_assign: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM customer_ownership_changes WHERE customer_id = $1",
    )
    .bind(customer_id)
    .fetch_one(&pool)
    .await
    .expect("查指派后归属变更");
    assert_eq!(ownership_after_assign, 1, "正常改派应写一条归属变更");

    // 11) 交叉停用半同步：身份被独立停用后，档案 PUT active 必须对齐身份并写审计，不能假成功。
    let (status, body) = call(
        &router,
        Method::POST,
        &format!("/api/v1/admin/identities/{identity_id}/disable"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "独立停用身份失败：{body}");
    let (status, detail) = get(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}"),
        &admin_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["status"], "active", "档案状态应仍为 active");
    assert_eq!(
        detail["identity_status"], "disabled",
        "绑定身份已被独立停用：{detail}"
    );
    let auth_before_align: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(identity_id)
    .fetch_one(&pool)
    .await
    .expect("查对齐前 auth_version");
    let (status, aligned) = put(
        &router,
        &format!("/api/v1/admin/salesmen/{salesperson_id}/status"),
        &admin_token,
        json!({"status": "active"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "对齐身份状态失败：{aligned}");
    assert_eq!(aligned["status"], "active");
    assert_eq!(
        aligned["identity_status"], "active",
        "同状态短路必须同时核对 identity_status 并对齐：{aligned}"
    );
    let aligned_identity_status: String =
        sqlx::query_scalar("SELECT status FROM identities WHERE id = $1")
            .bind(identity_id)
            .fetch_one(&pool)
            .await
            .expect("查对齐后身份状态");
    assert_eq!(aligned_identity_status, "active");
    let auth_after_align: i64 = sqlx::query_scalar(
        "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
    )
    .bind(identity_id)
    .fetch_one(&pool)
    .await
    .expect("查对齐后 auth_version");
    assert!(
        auth_after_align > auth_before_align,
        "对齐身份状态应 bump auth_version（{auth_before_align} → {auth_after_align}）"
    );
    let align_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'salesman.status_changed'
            AND object_type = 'salesperson'
            AND object_id = $1
            AND before_data->>'status' = 'active'
            AND before_data->>'identity_status' = 'disabled'
            AND after_data->>'status' = 'active'
            AND after_data->>'identity_status' = 'active'",
    )
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("查对齐审计");
    assert_eq!(align_audit, 1, "身份状态对齐必须写一条状态变更审计");

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn salesman_profile_validation_and_error_mapping() {
    let url = database_url();
    let _guard = SALESMAN_TEST_LOCK.lock().await;
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    let (_user_id, staff_identity_id, login) = add_staff(
        &pool,
        tag,
        &suffix,
        "val",
        &["salesman.manage"],
        "all",
        "all",
    )
    .await;
    let token = staff_login(&router, &login).await;

    // 空姓名 / 超长备注 422 字段级。
    let (status, body) = post(
        &router,
        "/api/v1/admin/salesmen",
        &token,
        json!({"name": "   ", "phone": format!("139{tag}3"), "remark": "备".repeat(501)}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED");
    let fields = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .filter_map(|item| item["field"].as_str())
        .collect::<Vec<_>>();
    assert!(fields.contains(&"name"), "应定位 name：{body}");
    assert!(fields.contains(&"remark"), "应定位 remark：{body}");

    // 列表非法状态筛选 422。
    let (status, body) = get(&router, "/api/v1/admin/salesmen?status=online", &token).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "status");

    // 显式绑定非业务员身份 422。
    let (status, body) = post(
        &router,
        "/api/v1/admin/salesmen",
        &token,
        json!({
            "name": "绑定员工",
            "phone": format!("139{tag}4"),
            "identity_id": staff_identity_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "identity_id");

    // 未知 id 的详情 / 修改 / 启停均 404。
    let (status, _) = get(&router, "/api/v1/admin/salesmen/999999998", &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = put(
        &router,
        "/api/v1/admin/salesmen/999999998",
        &token,
        json!({"name": "不存在", "phone": format!("139{tag}5")}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = put(
        &router,
        "/api/v1/admin/salesmen/999999998/status",
        &token,
        json!({"status": "disabled"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn salesman_profile_phone_is_display_only_for_account_reuse() {
    let url = database_url();
    let _guard = SALESMAN_TEST_LOCK.lock().await;
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    let (_user_id, _identity_id, login) = add_staff(
        &pool,
        tag,
        &suffix,
        "phone",
        &["salesman.manage"],
        "all",
        "all",
    )
    .await;
    let token = staff_login(&router, &login).await;

    let phone_old = format!("139{tag}6");
    let phone_new = format!("139{tag}7");
    let (status, created) = post(
        &router,
        "/api/v1/admin/salesmen",
        &token,
        json!({"name": format!("手机号A{tag}"), "phone": phone_old}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "创建 A 失败：{created}");
    let a_id = created["salesperson_id"].as_i64().expect("A id");
    let a_identity = created["identity_id"].as_i64().expect("A identity");

    // 修改档案手机号：只改 salespeople.phone，不改变账号 users.phone。
    let (status, updated) = put(
        &router,
        &format!("/api/v1/admin/salesmen/{a_id}"),
        &token,
        json!({"name": format!("手机号A{tag}"), "phone": phone_new}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "改档案手机号失败：{updated}");
    assert_eq!(updated["phone"], phone_new);
    let (account_phone, display_phone): (String, String) = sqlx::query_as(
        "SELECT u.phone, s.phone
           FROM salespeople s
           JOIN identities i ON i.id = s.identity_id
           JOIN users u ON u.id = i.user_id
          WHERE s.id = $1",
    )
    .bind(a_id)
    .fetch_one(&pool)
    .await
    .expect("直查账号/档案手机号");
    assert_eq!(account_phone, phone_old, "改档案手机号不得改账号手机号");
    assert_eq!(display_phone, phone_new);

    // 按新号建档：账号以 users.phone 为准 → 新号无账号，新建身份与档案（不 409）。
    let (status, second) = post(
        &router,
        "/api/v1/admin/salesmen",
        &token,
        json!({"name": format!("手机号B{tag}"), "phone": phone_new}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "按档案新号建档应新建而非 409：{second}"
    );
    let b_identity = second["identity_id"].as_i64().expect("B identity");
    assert_ne!(b_identity, a_identity, "新号应新建账号/身份");
    let same_display_phone: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM salespeople WHERE phone = $1")
            .bind(&phone_new)
            .fetch_one(&pool)
            .await
            .expect("查同展示手机号档案数");
    assert_eq!(same_display_phone, 2, "档案手机号可重复（仅展示）");

    // 按旧号建档：users.phone 命中 A 的账号 → 复用同一 salesperson 身份 → 重复建档 409。
    let (status, body) = post(
        &router,
        "/api/v1/admin/salesmen",
        &token,
        json!({"name": format!("手机号C{tag}"), "phone": phone_old}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "旧号命中已有账号应 409：{body}"
    );
    let a_archives: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM salespeople WHERE identity_id = $1")
            .bind(a_identity)
            .fetch_one(&pool)
            .await
            .expect("查 A 档案数");
    assert_eq!(a_archives, 1);

    cleanup(tag).await;
}

#[tokio::test]
#[ignore]
async fn salesman_manage_bootstrap_grant_e2e() {
    let url = database_url();
    let _guard = SALESMAN_TEST_LOCK.lock().await;
    let suffix = run_suffix();
    let tag = suffix.as_str();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    cleanup(tag).await;

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);

    // 引导账号：同时持有 admin.identity + admin.permission，自身不持有 salesman.manage。
    let (_bootstrap_user, _bootstrap_identity, bootstrap_login) = add_staff(
        &pool,
        tag,
        &suffix,
        "boot",
        &["admin.identity", "admin.permission"],
        "all",
        "all",
    )
    .await;
    let bootstrap_token = staff_login(&router, &bootstrap_login).await;

    // 目标组：初始没有任何授权项（不预种 salesman.manage）。
    let (_target_user, _target_identity, target_login) =
        add_staff(&pool, tag, &suffix, "target", &[], "all", "all").await;
    let target_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&target_login)
            .fetch_one(&pool)
            .await
            .expect("取目标组 id");
    let target_perms_before: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(target_group_id)
            .fetch_one(&pool)
            .await
            .expect("查目标组初始授权");
    assert!(
        !target_perms_before
            .iter()
            .any(|code| code == "salesman.manage"),
        "目标组初始不得预种 salesman.manage"
    );

    // 授予前：目标组账号 GET /admin/salesmen 403，且写 entry=list 的 access.denied。
    let target_token = staff_login(&router, &target_login).await;
    let (status, body) = get(&router, "/api/v1/admin/salesmen", &target_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "授予前应 403：{body}");

    // 走真实授予接口：引导账号 PUT 权限组授权项 → 200。
    let (status, body) = call(
        &router,
        Method::PUT,
        &format!("/api/v1/admin/permission-groups/{target_group_id}/permissions"),
        Some(&bootstrap_token),
        Some(json!({"permissions": ["salesman.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "引导账号经真实接口授予 salesman.manage 失败：{body}"
    );
    assert!(
        body["permissions"]
            .as_array()
            .is_some_and(|perms| perms.iter().any(|code| code == "salesman.manage")),
        "授予响应应包含 salesman.manage：{body}"
    );
    // 授权变更 bump auth_version：旧会话失效，重新登录后用同一组账号访问列表 → 200。
    let (status, _) = get(&router, "/api/v1/admin/salesmen", &target_token).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "授权变更后旧会话应失效（401）"
    );
    let target_token = staff_login(&router, &target_login).await;
    let (status, body) = get(&router, "/api/v1/admin/salesmen", &target_token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "授予 salesman.manage 后 GET /admin/salesmen 应 200：{body}"
    );
    assert!(body["items"].is_array(), "列表应返回 items 数组：{body}");

    // 含非 Staff 身份（salesperson）的目标组禁止授予 salesman.manage。
    let (_ns_user, ns_identity, ns_login) =
        add_staff(&pool, tag, &suffix, "ns", &[], "all", "all").await;
    let ns_group_id: i64 =
        sqlx::query_scalar("SELECT group_id FROM staff_credentials WHERE login_name = $1")
            .bind(&ns_login)
            .fetch_one(&pool)
            .await
            .expect("取非 Staff 组 id");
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
        Some(json!({"permissions": ["salesman.manage"]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "含非 Staff 身份的组不得授予 salesman.manage：{body}"
    );
    let ns_perms: Vec<String> =
        sqlx::query_scalar("SELECT permissions FROM permission_groups WHERE id = $1")
            .bind(ns_group_id)
            .fetch_one(&pool)
            .await
            .expect("查非 Staff 组授权");
    assert!(
        !ns_perms.iter().any(|code| code == "salesman.manage"),
        "被拒绝的非 Staff 组不得落库 salesman.manage"
    );
    let denied_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE action = 'permission.change'
            AND object_type = 'permission_group'
            AND object_id = $1
            AND result = 'failed'
            AND after_data->>'change' IN ('grant_delegation_denied', 'revoke_delegation_denied')",
    )
    .bind(ns_group_id)
    .fetch_one(&pool)
    .await
    .expect("查拒绝审计");
    assert_eq!(
        denied_audit, 1,
        "非 Staff 组拒绝应写 permission.change failed *_delegation_denied"
    );

    cleanup(tag).await;
}
