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
    customer_b_id: i64,
    sales_a_user_id: i64,
    sales_b_user_id: i64,
    limited_identity: i64,
    limited_user_id: i64,
    sales_a_token: String,
    sales_b_token: String,
    limited_token: String,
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
    months_limit: Option<i32>,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            months_limit, permissions, can_view_cost)
         VALUES ($1, true, '{}', $2, $3, $4, $5, false)
         RETURNING id",
    )
    .bind(format!("VisitP1-{tag}-{suffix}"))
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(months_limit)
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

async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    phone_prefix: &str,
    salesperson_identity_id: i64,
) -> i64 {
    let phone = format!("{phone_prefix}{}", &tag[tag.len().saturating_sub(8)..]);
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("visitp1_{tag}_customer_{suffix}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("VP1KH{tag}{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, company_name, phone, status, approved_at, salesperson_id)
         VALUES ($1, $2, $3, 'approved', now(), $4) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("VisitP1客户{tag}{suffix}"))
    .bind(&phone)
    .bind(salesperson_identity_id)
    .fetch_one(pool)
    .await
    .expect("种客户")
}

async fn cleanup(pool: &PgPool, tag: &str) {
    let order_filter = format!("order_no LIKE 'XS2026{tag}%'");
    let statements = [
        format!(
            "DELETE FROM customer_visit_checkins WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name LIKE 'VisitP1客户{tag}%')"
        ),
        format!(
            "DELETE FROM sign_records WHERE task_id IN
               (SELECT id FROM delivery_tasks WHERE order_id IN
                  (SELECT id FROM orders WHERE {order_filter}))"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM refunds WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM invoices WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!(
            "DELETE FROM invoice_applications WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM supplier_payments WHERE payment_no LIKE 'VP1SP{tag}%'"),
        format!("DELETE FROM purchase_returns WHERE return_no LIKE 'VP1PR{tag}%'"),
        format!("DELETE FROM purchase_receipts WHERE receipt_no LIKE 'VP1RC{tag}%'"),
        format!("DELETE FROM purchase_orders WHERE po_no LIKE 'VP1PO{tag}%'"),
        format!("DELETE FROM suppliers WHERE code LIKE 'VP1SUP{tag}%'"),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE {order_filter})"
        ),
        format!("DELETE FROM orders WHERE {order_filter}"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name LIKE 'VisitP1客户{tag}%')"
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
        format!(
            "DELETE FROM couriers WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE 'VP1%{tag}%')"
        ),
        format!("DELETE FROM customers WHERE company_name LIKE 'VisitP1客户{tag}%'"),
        format!("DELETE FROM identities WHERE code LIKE 'VP1%{tag}%'"),
        format!("DELETE FROM permission_groups WHERE name LIKE 'VisitP1-{tag}-%'"),
        format!("DELETE FROM warehouses WHERE code LIKE 'VP1WH{tag}%'"),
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
        None,
    )
    .await;
    let phone_a = format!("138{}", &tag[tag.len().saturating_sub(8)..]);
    let phone_b = format!("139{}", &tag[tag.len().saturating_sub(8)..]);
    let (sales_a_user_id, sales_a_identity, sales_a_token) =
        seed_principal(&pool, tag, "salesa", "salesperson", &phone_a, sales_group).await;
    let (sales_b_user_id, _, sales_b_token) =
        seed_principal(&pool, tag, "salesb", "salesperson", &phone_b, sales_group).await;

    // 受限业务员（months_limit=1）：用于验证旧照片重绑绕过时间窗被拒。
    let limited_group = seed_group(
        &pool,
        tag,
        "sales-limited",
        &["sales.edit", "file.upload"],
        "self",
        "own",
        Some(1),
    )
    .await;
    let (limited_user_id, limited_identity, limited_token) = seed_principal(
        &pool,
        tag,
        "saleslimited",
        "salesperson",
        &format!("133{}", &tag[tag.len().saturating_sub(8)..]),
        limited_group,
    )
    .await;

    // 员工组：一个有 sales.edit，一个无 sales.edit（验证「必要权限员工」）。
    let staff_sales_group = seed_group(
        &pool,
        tag,
        "staff-sales",
        &["sales.edit"],
        "all",
        "all",
        None,
    )
    .await;
    let staff_no_sales_group = seed_group(
        &pool,
        tag,
        "staff-nosales",
        &["order.view"],
        "all",
        "all",
        None,
    )
    .await;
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

    let customer_id = seed_customer(&pool, tag, "a", "135", sales_a_identity).await;
    let customer_b_id = seed_customer(&pool, tag, "b", "132", limited_identity).await;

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
        customer_b_id,
        sales_a_user_id,
        sales_b_user_id,
        limited_identity,
        limited_user_id,
        sales_a_token,
        sales_b_token,
        limited_token,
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

async fn seed_file(
    pool: &PgPool,
    tag: &str,
    name: &str,
    visibility: &str,
    created_by: i64,
    owner_type: Option<&str>,
    owner_id: Option<i64>,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO files
           (storage_key, visibility, owner_type, owner_id, mime, size_bytes, sha256, created_by)
         VALUES ($1, $2, $3, $4, 'image/jpeg', 1024, $5, $6)
         RETURNING id",
    )
    .bind(format!("visitp1-{tag}-{name}"))
    .bind(visibility)
    .bind(owner_type)
    .bind(owner_id)
    .bind(format!("sha-{tag}-{name}"))
    .bind(created_by)
    .fetch_one(pool)
    .await
    .expect("种文件")
}

async fn visit_count_for_file(pool: &PgPool, file_id: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*)::bigint FROM customer_visit_checkins WHERE photo_file_id = $1",
    )
    .bind(file_id)
    .fetch_one(pool)
    .await
    .expect("统计拜访绑定")
}

async fn post_visit(
    router: &Router,
    token: &str,
    customer_id: i64,
    file_id: i64,
) -> (StatusCode, Value) {
    post_json(
        router,
        "/api/v1/sales/visits",
        token,
        json!({
            "customer_id": customer_id,
            "latitude": 31.2304,
            "longitude": 121.4737,
            "address_text": "门店门口",
            "photo_file_id": file_id,
            "source": "camera",
        }),
    )
    .await
}

struct ReferenceFixture {
    warehouse_id: i64,
    order_id: i64,
    courier_id: i64,
    task_id: i64,
    supplier_id: i64,
    receipt_id: i64,
}

async fn seed_reference_fixtures(fx: &Fixture) -> ReferenceFixture {
    let tag = &fx.tag;
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'VisitP1仓', false) RETURNING id",
    )
    .bind(format!("VP1WH{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种仓库");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 1000, 1000, now() + interval '1 day')
         RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', $5, 'online', 'delivering', 1000, 1000,
                 '丁老板', '13900000000', '测试地址')
         RETURNING id",
    )
    .bind(format!("XS2026{tag}REF"))
    .bind(quote_id)
    .bind(fx.customer_id)
    .bind(fx.sales_a_user_id)
    .bind(warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单");
    let courier_phone = format!("131{}", &tag[tag.len().saturating_sub(8)..]);
    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("visitp1_{tag}_courier"))
            .bind(&courier_phone)
            .fetch_one(&fx.pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("VP1CO{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone, status)
         VALUES ($1, 'VisitP1配送员', $2, 'active') RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(&courier_phone)
    .fetch_one(&fx.pool)
    .await
    .expect("种配送员");
    let task_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id)
         VALUES ($1, $2, $3, 'delivering', $4) RETURNING id",
    )
    .bind(format!("PS2026{tag}REF"))
    .bind(order_id)
    .bind(warehouse_id)
    .bind(courier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种配送任务");
    let supplier_id: i64 = sqlx::query_scalar(
        "INSERT INTO suppliers (code, name) VALUES ($1, 'VisitP1供应商') RETURNING id",
    )
    .bind(format!("VP1SUP{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种供应商");
    let po_id: i64 = sqlx::query_scalar(
        "INSERT INTO purchase_orders (po_no, supplier_id, warehouse_id, business_date)
         VALUES ($1, $2, $3, DATE '2026-12-27') RETURNING id",
    )
    .bind(format!("VP1PO{tag}"))
    .bind(supplier_id)
    .bind(warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种采购单");
    let receipt_id: i64 = sqlx::query_scalar(
        "INSERT INTO purchase_receipts (receipt_no, po_id, supplier_id, warehouse_id, business_date)
         VALUES ($1, $2, $3, $4, DATE '2026-12-27') RETURNING id",
    )
    .bind(format!("VP1RC{tag}"))
    .bind(po_id)
    .bind(supplier_id)
    .bind(warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种采购入库单");
    ReferenceFixture {
        warehouse_id,
        order_id,
        courier_id,
        task_id,
        supplier_id,
        receipt_id,
    }
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn visit_photo_add_visit_rejects_invalid_foreign_bound_and_referenced() {
    let tag = format!("vpg{}", run_suffix());
    let fx = fixture(&tag).await;

    // 1) 他人上传：即使文件私有且未被引用，非上传者本人 403 且不写库。
    let foreign_file = seed_file(
        &fx.pool,
        &fx.tag,
        "foreign",
        "private",
        fx.sales_b_user_id,
        None,
        None,
    )
    .await;
    let (status, body) =
        post_visit(&fx.router, &fx.sales_a_token, fx.customer_id, foreign_file).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "他人上传应 403：{body}");
    assert_eq!(visit_count_for_file(&fx.pool, foreign_file).await, 0);

    // 2) 非私有照片 422。
    let public_file = seed_file(
        &fx.pool,
        &fx.tag,
        "public",
        "public",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    let (status, body) =
        post_visit(&fx.router, &fx.sales_a_token, fx.customer_id, public_file).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "公开照片应 422：{body}"
    );
    assert_eq!(visit_count_for_file(&fx.pool, public_file).await, 0);

    // 3) owner_type/owner_id 非空 422。
    let owned_file = seed_file(
        &fx.pool,
        &fx.tag,
        "owned",
        "private",
        fx.sales_a_user_id,
        Some("invoice"),
        Some(1),
    )
    .await;
    let (status, body) =
        post_visit(&fx.router, &fx.sales_a_token, fx.customer_id, owned_file).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已归属文件应 422：{body}"
    );
    assert_eq!(visit_count_for_file(&fx.pool, owned_file).await, 0);

    // 4) 已绑定：第二次打卡被拒 422，且不新增拜访行。
    let bound_file = seed_file(
        &fx.pool,
        &fx.tag,
        "bound",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    let (status, body) =
        post_visit(&fx.router, &fx.sales_a_token, fx.customer_id, bound_file).await;
    assert_eq!(status, StatusCode::OK, "首次绑定应成功：{body}");
    let (status, body) =
        post_visit(&fx.router, &fx.sales_a_token, fx.customer_id, bound_file).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重复绑定应 422：{body}"
    );
    assert_eq!(visit_count_for_file(&fx.pool, bound_file).await, 1);

    // 5) 发票 / 签收 / 退款 / 采购退货 / 供应商付款主体引用：全部 422 且不写库。
    let refs = seed_reference_fixtures(&fx).await;
    let invoice_file = seed_file(
        &fx.pool,
        &fx.tag,
        "invoice",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    let application_id: i64 = sqlx::query_scalar(
        "INSERT INTO invoice_applications
           (application_no, customer_id, order_id, title_type, title_name, amount_requested_cent)
         VALUES ($1, $2, $3, 'personal', '测试抬头', 100) RETURNING id",
    )
    .bind(format!("VP1IA{tag}"))
    .bind(fx.customer_id)
    .bind(refs.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种发票申请");
    sqlx::query(
        "INSERT INTO invoices
           (invoice_no, application_id, customer_id, order_id, invoice_type,
            amount_cent, issued_date, file_id)
         VALUES ($1, $2, $3, $4, 'normal', 100, DATE '2026-12-27', $5)",
    )
    .bind(format!("VP1INV{tag}"))
    .bind(application_id)
    .bind(fx.customer_id)
    .bind(refs.order_id)
    .bind(invoice_file)
    .execute(&fx.pool)
    .await
    .expect("种发票");

    let sign_file = seed_file(
        &fx.pool,
        &fx.tag,
        "sign",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO sign_records (task_id, signer_name, courier_id, proof_file_id)
         VALUES ($1, '签收人', $2, $3)",
    )
    .bind(refs.task_id)
    .bind(refs.courier_id)
    .bind(sign_file)
    .execute(&fx.pool)
    .await
    .expect("种签收记录");

    let refund_file = seed_file(
        &fx.pool,
        &fx.tag,
        "refund",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO refunds
           (refund_no, order_id, amount_cent, channel, status, out_refund_no, voucher_file_id)
         VALUES ($1, $2, 100, 'offline', 'pending', $3, $4)",
    )
    .bind(format!("VP1RF{tag}"))
    .bind(refs.order_id)
    .bind(format!("VP1ORF{tag}"))
    .bind(refund_file)
    .execute(&fx.pool)
    .await
    .expect("种退款单");

    let purchase_file = seed_file(
        &fx.pool,
        &fx.tag,
        "purchase",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO purchase_returns
           (return_no, receipt_id, supplier_id, warehouse_id, business_date, reason, evidence_file_id)
         VALUES ($1, $2, $3, $4, DATE '2026-12-27', '测试退货', $5)",
    )
    .bind(format!("VP1PR{tag}"))
    .bind(refs.receipt_id)
    .bind(refs.supplier_id)
    .bind(refs.warehouse_id)
    .bind(purchase_file)
    .execute(&fx.pool)
    .await
    .expect("种采购退货单");

    let payment_file = seed_file(
        &fx.pool,
        &fx.tag,
        "supplier-payment",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO supplier_payments
           (payment_no, supplier_id, kind, amount_cent, business_date, method, voucher_file_id)
         VALUES ($1, $2, 'payment', 100, DATE '2026-12-27', 'bank', $3)",
    )
    .bind(format!("VP1SP{tag}"))
    .bind(refs.supplier_id)
    .bind(payment_file)
    .execute(&fx.pool)
    .await
    .expect("种供应商付款");

    for (label, file_id) in [
        ("发票引用", invoice_file),
        ("签收引用", sign_file),
        ("退款引用", refund_file),
        ("采购退货引用", purchase_file),
        ("供应商付款引用", payment_file),
    ] {
        let (status, body) =
            post_visit(&fx.router, &fx.sales_a_token, fx.customer_id, file_id).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} 应 422：{body}"
        );
        assert_eq!(
            visit_count_for_file(&fx.pool, file_id).await,
            0,
            "{label} 被拒后不得写拜访"
        );
    }

    cleanup(&fx.pool, &fx.tag).await;
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn visit_photo_concurrent_double_bind_rejected() {
    let tag = format!("vpc{}", run_suffix());
    let fx = fixture(&tag).await;
    let file_id = seed_file(
        &fx.pool,
        &fx.tag,
        "concurrent",
        "private",
        fx.sales_a_user_id,
        None,
        None,
    )
    .await;

    let router_a = fx.router.clone();
    let router_b = fx.router.clone();
    let token_a = fx.sales_a_token.clone();
    let token_b = fx.sales_a_token.clone();
    let customer_id = fx.customer_id;
    let task_a =
        tokio::spawn(async move { post_visit(&router_a, &token_a, customer_id, file_id).await });
    let task_b =
        tokio::spawn(async move { post_visit(&router_b, &token_b, customer_id, file_id).await });
    let (status_a, body_a) = task_a.await.expect("任务 A");
    let (status_b, body_b) = task_b.await.expect("任务 B");
    let ok_count = [status_a, status_b]
        .iter()
        .filter(|status| **status == StatusCode::OK)
        .count();
    assert_eq!(
        ok_count, 1,
        "并发双绑只能成功 1 次：A={status_a} {body_a} / B={status_b} {body_b}"
    );
    let loser = if status_a == StatusCode::OK {
        status_b
    } else {
        status_a
    };
    assert!(
        loser == StatusCode::UNPROCESSABLE_ENTITY || loser == StatusCode::CONFLICT,
        "并发双绑失败方应为 422/409，实际 {loser}"
    );
    assert_eq!(visit_count_for_file(&fx.pool, file_id).await, 1);

    cleanup(&fx.pool, &fx.tag).await;
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn visit_photo_old_outside_months_limit_cannot_rebind() {
    let tag = format!("vpm{}", run_suffix());
    let fx = fixture(&tag).await;
    let old_file = seed_file(
        &fx.pool,
        &fx.tag,
        "old",
        "private",
        fx.limited_user_id,
        None,
        None,
    )
    .await;
    // 旧拜访在 months_limit=1 的时间窗外（2 个月前）。
    sqlx::query(
        "INSERT INTO customer_visit_checkins
           (customer_id, salesperson_id, latitude, longitude, address_text,
            photo_file_id, source, checked_in_at)
         VALUES ($1, $2, 31.230000, 121.470000, '旧拜访', $3, 'camera',
                 now() - interval '2 months')",
    )
    .bind(fx.customer_b_id)
    .bind(fx.limited_identity)
    .bind(old_file)
    .execute(&fx.pool)
    .await
    .expect("种超窗旧拜访");

    // 旧拜访不在 months_limit 列表内（时间窗生效）。
    let (status, visits) = get_json(
        &fx.router,
        &format!(
            "/api/v1/sales/visits?customer_id={}&limit=200",
            fx.customer_b_id
        ),
        Some(&fx.limited_token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "拜访列表失败：{visits}");
    assert!(
        visits["items"].as_array().expect("items").is_empty(),
        "months_limit=1 不应返回 2 个月前的旧拜访：{visits}"
    );

    // 试图把旧照片重新挂到新打卡：被引用校验拒绝 422，不新增拜访。
    let (status, body) =
        post_visit(&fx.router, &fx.limited_token, fx.customer_b_id, old_file).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超窗旧照片重绑应 422：{body}"
    );
    assert_eq!(visit_count_for_file(&fx.pool, old_file).await, 1);

    cleanup(&fx.pool, &fx.tag).await;
}
