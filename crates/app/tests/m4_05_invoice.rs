//! M4-05 发票与附件（真实数据库，U139 / U147–U154 / U185–U186）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//! FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test m4_05_invoice -- --include-ignored --nocapture
//! ```
//! 必须设置 `B2B_TEST_DATABASE_URL` 与 `FILE_STORAGE_DIR`；未设置直接 panic（fail-closed）。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash, sha256_hex};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M4-05-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    customer_token: String,
    other_customer_token: String,
    finance: String,
    finance_user_id: i64,
    restricted: String,
    no_perm: String,
    sku_id: i64,
    box_unit_id: i64,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

impl Fixture {
    async fn seed_order(
        &self,
        suffix: &str,
        payment_method: &str,
        paid_cent: i64,
        with_payment: bool,
    ) -> SeededOrder {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 9000, 9000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3,
                     (SELECT user_id FROM identities WHERE id =
                        (SELECT identity_id FROM customers WHERE id = $3)),
                     'self', $4, $5, 'completed', 9000, 9000, $6,
                     '丁老板', '13900005555', '上海市浦东新区 M4 路 5 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .bind(payment_method)
        .bind(paid_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M4 发票测试品', '500ml×12', '箱', 12, 10, 120,
                     900, 'base', 9000, 9000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        if with_payment {
            sqlx::query(
                "INSERT INTO payments
                   (payment_no, order_id, channel, amount_cent, status, out_trade_no,
                    transaction_id, paid_at)
                 VALUES ($1, $2, 'wechat', $3, 'succeeded', $4, $5, now())",
            )
            .bind(format!("ZF2026{suffix}"))
            .bind(order_id)
            .bind(paid_cent)
            .bind(format!("B2BZF2026{suffix}"))
            .bind(format!("WXTX{suffix}"))
            .execute(&self.pool)
            .await
            .expect("种成功支付单");
        }
        SeededOrder {
            order_no,
            order_id,
            order_item_id,
        }
    }

    async fn seed_file(&self, suffix: &str, created_by: Option<i64>) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
             VALUES ($1, 'private', 'application/pdf', 256, $2, $3) RETURNING id",
        )
        .bind(format!("invoice/{}/{suffix}.pdf", self.tag))
        .bind("d".repeat(64))
        .bind(created_by)
        .fetch_one(&self.pool)
        .await
        .expect("种发票附件")
    }

    async fn create_title(&self, token: &str, title_type: &str, tax_no: Option<&str>) -> i64 {
        let (status, body) = post_no_idem(
            &self.router,
            "/api/v1/customers/me/invoice-titles",
            token,
            json!({
                "title_type": title_type,
                "title_name": format!("M4发票抬头{}", self.tag),
                "tax_no": tax_no,
                "contact_phone": "13900005555",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "建抬头失败：{body}");
        body["id"].as_i64().expect("title id")
    }

    async fn create_and_issue_invoice(
        &self,
        order_no: &str,
        title_id: i64,
        amount_cent: i64,
        invoice_no: &str,
        file_id: i64,
        suffix: &str,
    ) {
        let (status, created) = post(
            &self.router,
            &format!("/api/v1/orders/{order_no}/invoice-applications"),
            &self.customer_token,
            &format!("apply-{suffix}-{}", self.tag),
            json!({"title_id": title_id, "amount_cent": amount_cent}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "申请开票失败：{created}");
        let app_no = created["application_no"]
            .as_str()
            .expect("申请号")
            .to_owned();
        let (status, reviewed) = post(
            &self.router,
            &format!("/api/v1/admin/invoice-applications/{app_no}/review"),
            &self.finance,
            &format!("review-{suffix}-{}", self.tag),
            json!({"decision": "accept"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "受理失败：{reviewed}");
        let (status, issued) = post(
            &self.router,
            &format!("/api/v1/invoice-applications/{app_no}/issue"),
            &self.finance,
            &format!("issue-{suffix}-{}", self.tag),
            json!({
                "invoice_no": invoice_no,
                "invoice_type": "normal",
                "amount_cent": amount_cent,
                "issued_date": "2026-12-20",
                "file_id": file_id,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "登记发票失败：{issued}");
    }

    async fn apply_and_accept(
        &self,
        order_no: &str,
        title_id: i64,
        amount_cent: i64,
        suffix: &str,
    ) -> String {
        let (status, created) = post(
            &self.router,
            &format!("/api/v1/orders/{order_no}/invoice-applications"),
            &self.customer_token,
            &format!("apply-{suffix}-{}", self.tag),
            json!({"title_id": title_id, "amount_cent": amount_cent}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "申请开票失败：{created}");
        let app_no = created["application_no"]
            .as_str()
            .expect("申请号")
            .to_owned();
        let (status, reviewed) = post(
            &self.router,
            &format!("/api/v1/admin/invoice-applications/{app_no}/review"),
            &self.finance,
            &format!("review-{suffix}-{}", self.tag),
            json!({"decision": "accept"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "受理失败：{reviewed}");
        app_no
    }

    /// 走真实上传端点造一张 PDF 附件，返回（file_id, 字节）。
    async fn upload_pdf(&self, token: &str, suffix: &str) -> (i64, Vec<u8>) {
        let bytes = format!("%PDF-1.7 M4-05 {suffix} {}\n", self.tag).into_bytes();
        let (status, body) =
            upload(&self.router, Some(token), "application/pdf", bytes.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "上传附件失败：{body}");
        (body["id"].as_i64().expect("附件 id"), bytes)
    }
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

async fn send_status_only(router: &Router, request: Request<Body>) -> StatusCode {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    response.status()
}

async fn post_no_idem(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    send(router, request).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("idempotency-key", key)
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    send(router, request).await
}

async fn put(router: &Router, uri: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::PUT)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    send(router, request).await
}

async fn delete(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::DELETE)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    send(router, request).await
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    send(router, request).await
}

async fn get_file(router: &Router, file_id: i64, token: &str) -> StatusCode {
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"))
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    send_status_only(router, request).await
}

/// 上传附件（`POST /api/v1/files`，原始字节 + Content-Type）。
async fn upload(
    router: &Router,
    token: Option<&str>,
    content_type: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/files")
        .header("content-type", content_type);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::from(bytes)).expect("构造请求");
    send(router, request).await
}

/// 下载附件并取回响应头与字节（U153 断言真实内容，避免空真）。
async fn download(router: &Router, file_id: i64, token: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"))
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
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

async fn seed_customer(pool: &PgPool, tag: &str, suffix: &str) -> (i64, String) {
    let token = format!("m4-05-{tag}-{suffix}-customer");
    // 手机号取 tag 末尾 7 位时间戳 + 后缀位，避免重复执行时被截断前缀撞唯一键。
    let phone_tail = tag.get(tag.len().saturating_sub(7)..).unwrap_or(tag);
    let suffix_digit = if suffix == "a" { '1' } else { '2' };
    let phone = format!("137{phone_tail}{suffix_digit}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m4_05_customer_{tag}_{suffix}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4KH05{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("M4发票客户{tag}{suffix}"))
    .bind(&phone)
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

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, 'all', 'all', $4, false, NULL)
         RETURNING id",
    )
    .bind(format!("M4-05-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_05_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_05_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST05{suffix}{tag}"))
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

async fn add_staff_scoped(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    all_warehouses: bool,
    salesperson_scope: &str,
    customer_scope: &str,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, '{}', $3, $4, $5, false, NULL)
         RETURNING id",
    )
    .bind(format!("M4-05-scope-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种范围权限组");
    let login_name = format!("m4_05_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_05_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4FS5{suffix}{tag}"))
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
    (login_name, identity_id)
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m4_05_invoice 必须设置 B2B_TEST_DATABASE_URL（fail-closed，不得静默跳过）"),
    };
    assert!(
        std::env::var_os("FILE_STORAGE_DIR").is_some(),
        "必须设置 FILE_STORAGE_DIR：附件上传/下载断言真实字节，不允许空真"
    );
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 发票一仓', false) RETURNING id",
    )
    .bind(format!("M4W5{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 发票二仓', false) RETURNING id",
    )
    .bind(format!("M4W5{tag}B"))
    .fetch_one(&pool)
    .await
    .expect("种二仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4发票分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 发票测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4P5{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M4S5{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 900) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");
    let (customer_id, customer_token) = seed_customer(&pool, tag, "a").await;
    let (_, other_customer_token) = seed_customer(&pool, tag, "b").await;

    let (finance_login, finance_user_id) = add_staff(
        &pool,
        tag,
        "fin",
        vec![
            "invoice.manage".to_owned(),
            "refund.execute".to_owned(),
            "order.view".to_owned(),
            // P2-R2：员工上传附件需独立授权项 `file.upload`。
            "file.upload".to_owned(),
            // B1 安全用例：导出产物创建人下载需 `export.execute`。
            "export.execute".to_owned(),
        ],
        true,
        Vec::new(),
    )
    .await;
    let (restricted_login, _) = add_staff(
        &pool,
        tag,
        "restrict",
        vec!["invoice.manage".to_owned()],
        false,
        vec![other_warehouse_id],
    )
    .await;
    let (no_perm_login, _) = add_staff(
        &pool,
        tag,
        "none",
        vec!["order.view".to_owned()],
        true,
        Vec::new(),
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let finance = staff_login(&router, &finance_login).await;
    let restricted = staff_login(&router, &restricted_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_token,
        other_customer_token,
        finance,
        finance_user_id,
        restricted,
        no_perm,
        sku_id,
        box_unit_id,
    }
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u147_u148_u149_u185_u186_quota_application_review_issue_and_auth() {
    let tag = format!("m405a{}", run_suffix());
    let fx = fixture(&tag).await;
    // U154：抬头校验（企业缺税号 / 个人带税号 422；合法抬头 CRUD）
    let (status, body) = post_no_idem(
        &fx.router,
        "/api/v1/customers/me/invoice-titles",
        &fx.customer_token,
        json!({"title_type": "company", "title_name": "缺税号公司"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "INVOICE_TITLE_INVALID");
    let (status, body) = post_no_idem(
        &fx.router,
        "/api/v1/customers/me/invoice-titles",
        &fx.customer_token,
        json!({"title_type": "personal", "title_name": "个人", "tax_no": "91310000MA1FL0XX9K"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "INVOICE_TITLE_INVALID");

    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let personal_id = fx.create_title(&fx.customer_token, "personal", None).await;
    let (status, updated) = put(
        &fx.router,
        &format!("/api/v1/customers/me/invoice-titles/{personal_id}"),
        &fx.customer_token,
        json!({"title_type": "personal", "title_name": "新个人抬头", "contact_phone": "13800000000"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "修改抬头失败：{updated}");
    assert_eq!(updated["title_name"], "新个人抬头");
    let (status, _) = delete(
        &fx.router,
        &format!("/api/v1/customers/me/invoice-titles/{personal_id}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // 他人抬头 404
    let (status, _) = put(
        &fx.router,
        &format!("/api/v1/customers/me/invoice-titles/{title_id}"),
        &fx.other_customer_token,
        json!({"title_type": "company", "title_name": "篡改", "tax_no": "91310000MA1FL0XX9K"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // U148：COD 未收款订单不得开票（额度 0）
    let unpaid = fx.seed_order("unpaid", "cod", 0, false).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/invoice-applications", unpaid.order_no),
        &fx.customer_token,
        &format!("apply-unpaid-{tag}"),
        json!({"title_id": title_id, "amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "INVOICE_QUOTA_EXCEEDED");
    let unpaid_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invoice_applications WHERE order_id = $1")
            .bind(unpaid.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读申请数");
    assert_eq!(unpaid_count, 0);

    // U147：已收款 9000 的订单申请 4000 → 受理 → 登记（附件必填 + 幂等）
    let order = fx.seed_order("paid", "online", 9000, true).await;
    let apply_uri = format!("/api/v1/orders/{}/invoice-applications", order.order_no);
    let apply_key = format!("apply-{tag}");
    let apply_body = json!({"title_id": title_id, "amount_cent": 4000});
    let (status, created) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &apply_key,
        apply_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请开票失败：{created}");
    assert_eq!(created["status"], "submitted");
    assert_eq!(created["available_cent"], 5000);
    let app_no = created["application_no"]
        .as_str()
        .expect("申请号")
        .to_owned();
    // 幂等重放同参 200，异参 409
    let (status, replay) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &apply_key,
        apply_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replay}");
    assert_eq!(replay["application_no"], app_no.as_str());
    let (status, conflict) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &apply_key,
        json!({"title_id": title_id, "amount_cent": 4001}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");
    // 超额申请 6000（可用 5000）422
    let (status, over) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &format!("apply-over-{tag}"),
        json!({"title_id": title_id, "amount_cent": 6000}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(over["code"], "INVOICE_QUOTA_EXCEEDED");

    // 受理：退回缺原因 422；受理成功 200
    let review_uri = format!("/api/v1/admin/invoice-applications/{app_no}/review");
    let (status, _) = post(
        &fx.router,
        &review_uri,
        &fx.finance,
        &format!("review-bad-{tag}"),
        json!({"decision": "reject"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, accepted) = post(
        &fx.router,
        &review_uri,
        &fx.finance,
        &format!("review-ok-{tag}"),
        json!({"decision": "accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受理失败：{accepted}");
    assert_eq!(accepted["status"], "accepted");

    // U152：登记缺附件 422，申请仍 accepted 可重试
    let issue_uri = format!("/api/v1/invoice-applications/{app_no}/issue");
    let (status, no_file) = post(
        &fx.router,
        &issue_uri,
        &fx.finance,
        &format!("issue-nofile-{tag}"),
        json!({
            "invoice_no": format!("INV{tag}"),
            "invoice_type": "normal",
            "amount_cent": 4000,
            "issued_date": "2026-12-20",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(no_file["code"], "INVOICE_ATTACHMENT_REQUIRED");
    let app_status: String =
        sqlx::query_scalar("SELECT status FROM invoice_applications WHERE application_no = $1")
            .bind(&app_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读申请状态");
    assert_eq!(app_status, "accepted");

    let (file_id, _) = fx.upload_pdf(&fx.finance, "inv1").await;
    let invoice_no = format!("INV{tag}");
    let (status, issued) = post(
        &fx.router,
        &issue_uri,
        &fx.finance,
        &format!("issue-ok-{tag}"),
        json!({
            "invoice_no": invoice_no,
            "invoice_type": "normal",
            "amount_cent": 4000,
            "issued_date": "2026-12-20",
            "file_id": file_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "登记发票失败：{issued}");
    assert_eq!(issued["status"], "issued");
    assert_eq!(issued["amount_cent"], 4000);
    assert_eq!(issued["invoice_no"], invoice_no.as_str());
    // 重复登记 409 INVOICE_ALREADY_ISSUED
    let (status, again) = post(
        &fx.router,
        &issue_uri,
        &fx.finance,
        &format!("issue-again-{tag}"),
        json!({
            "invoice_no": format!("INV{tag}B"),
            "invoice_type": "normal",
            "amount_cent": 100,
            "issued_date": "2026-12-20",
            "file_id": file_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(again["code"], "INVOICE_ALREADY_ISSUED");

    // 详情/范围/权限（U186）
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/invoice-applications/{app_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "申请详情失败：{detail}");
    assert_eq!(detail["available_cent"], 5000);
    let (status, inv) = get(
        &fx.router,
        &format!("/api/v1/invoices/{invoice_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发票详情失败：{inv}");
    assert_eq!(inv["file_id"], file_id);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/invoices/{invoice_no}"),
        &fx.other_customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(&fx.router, "/api/v1/admin/invoices", &fx.no_perm).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/invoice-applications/{app_no}"),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, list) = get(
        &fx.router,
        &format!("/api/v1/admin/invoices?order_no={}", order.order_no),
        &fx.finance,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台发票列表失败：{list}");
    assert_eq!(list["page"]["total"], 1);
    assert_eq!(list["items"][0]["invoice_no"], invoice_no.as_str());

    // U149：退款 500 后额度递减；申请/登记超额 422
    sqlx::query(
        "INSERT INTO refunds (refund_no, order_id, amount_cent, channel, status, out_refund_no, finished_at)
         VALUES ($1, $2, 500, 'wechat', 'succeeded', $3, now())",
    )
    .bind(format!("TK{tag}R1"))
    .bind(order.order_id)
    .bind(format!("B2BTK{tag}R1"))
    .execute(&fx.pool)
    .await
    .expect("种成功退款");
    let (status, over_refunded) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &format!("apply-after-refund-{tag}"),
        json!({"title_id": title_id, "amount_cent": 4600}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(over_refunded["code"], "INVOICE_QUOTA_EXCEEDED");
    let (status, second) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &format!("apply-second-{tag}"),
        json!({"title_id": title_id, "amount_cent": 3000}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "第二笔申请失败：{second}");
    let second_no = second["application_no"]
        .as_str()
        .expect("申请号")
        .to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/invoice-applications/{second_no}/review"),
        &fx.finance,
        &format!("review-second-{tag}"),
        json!({"decision": "accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    sqlx::query(
        "INSERT INTO refunds (refund_no, order_id, amount_cent, channel, status, out_refund_no, finished_at)
         VALUES ($1, $2, 2000, 'wechat', 'succeeded', $3, now())",
    )
    .bind(format!("TK{tag}R2"))
    .bind(order.order_id)
    .bind(format!("B2BTK{tag}R2"))
    .execute(&fx.pool)
    .await
    .expect("种第二笔成功退款");
    let (file2, _) = fx.upload_pdf(&fx.finance, "inv2").await;
    let (status, issue_over) = post(
        &fx.router,
        &format!("/api/v1/invoice-applications/{second_no}/issue"),
        &fx.finance,
        &format!("issue-over-{tag}"),
        json!({
            "invoice_no": format!("INV{tag}C"),
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-20",
            "file_id": file2,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(issue_over["code"], "INVOICE_QUOTA_EXCEEDED");
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u150_u151_red_flush_keeps_original_and_caps() {
    let tag = format!("m405b{}", run_suffix());
    let fx = fixture(&tag).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("rf", "online", 9000, true).await;
    let (file_id, _) = fx.upload_pdf(&fx.finance, "orig").await;
    let invoice_no = format!("INV{tag}A");
    fx.create_and_issue_invoice(&order.order_no, title_id, 3000, &invoice_no, file_id, "rf")
        .await;
    // 每张红字票各用独立附件：附件一经绑定不得复用（B1）。
    let (red_file_1, _) = fx.upload_pdf(&fx.finance, "red1").await;
    let (red_file_over, _) = fx.upload_pdf(&fx.finance, "redover").await;
    let (red_file_2, _) = fx.upload_pdf(&fx.finance, "red2").await;
    let (red_file_3, _) = fx.upload_pdf(&fx.finance, "red3").await;
    let (red_file_dup, _) = fx.upload_pdf(&fx.finance, "reddup").await;
    let red_uri = format!("/api/v1/invoices/{invoice_no}/red-flush");
    let rf1_key = format!("rf1-{tag}");
    let rf1_body = json!({
        "red_invoice_no": format!("HX{tag}1"),
        "amount_cent": 1000,
        "reason": "部分退货",
        "file_id": red_file_1,
    });
    let (status, partial) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &rf1_key,
        rf1_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "部分红冲失败：{partial}");
    assert_eq!(partial["status"], "partially_red_flushed");
    assert_eq!(partial["red_flushed_cent"], 1000);
    assert_eq!(partial["amount_cent"], 3000);
    assert_eq!(partial["invoice_no"], invoice_no.as_str());
    assert_eq!(partial["file_id"], file_id);
    assert_eq!(partial["red_flushes"].as_array().map(Vec::len), Some(1));
    // 幂等重放：同键同参 200，不新增红字票
    let (status, replay) = post(&fx.router, &red_uri, &fx.finance, &rf1_key, rf1_body).await;
    assert_eq!(status, StatusCode::OK, "红冲幂等重放应 200：{replay}");
    assert_eq!(replay["red_flushed_cent"], 1000);
    // 红冲重复：同红字票号换新键 422，不落第二张红字票
    let (status, duplicated) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &format!("rf-dup-{tag}"),
        json!({
            "red_invoice_no": format!("HX{tag}1"),
            "amount_cent": 100,
            "reason": "重复红字票号",
            "file_id": red_file_dup,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重复红字票号应 422：{duplicated}"
    );
    // U151：超余额红冲 422，不落红字票
    let (status, exceeded) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &format!("rf-over-{tag}"),
        json!({
            "red_invoice_no": format!("HX{tag}X"),
            "amount_cent": 2500,
            "reason": "超额",
            "file_id": red_file_over,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(exceeded["code"], "INVOICE_RED_FLUSH_EXCEEDED");
    let red_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM invoice_red_flushes WHERE invoice_id =
           (SELECT id FROM invoices WHERE invoice_no = $1)",
    )
    .bind(&invoice_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读红冲数");
    assert_eq!(red_count, 1);
    // 补足剩余 2000 → fully_red_flushed；原票金额/附件不变
    let (status, full) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &format!("rf2-{tag}"),
        json!({
            "red_invoice_no": format!("HX{tag}2"),
            "amount_cent": 2000,
            "reason": "全部红冲",
            "file_id": red_file_2,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "补齐红冲失败：{full}");
    assert_eq!(full["status"], "fully_red_flushed");
    assert_eq!(full["red_flushed_cent"], 3000);
    assert_eq!(full["amount_cent"], 3000);
    assert_eq!(full["file_id"], file_id);
    assert_eq!(full["red_flushes"].as_array().map(Vec::len), Some(2));
    // 已全额红冲再登记 422
    let (status, again) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &format!("rf3-{tag}"),
        json!({
            "red_invoice_no": format!("HX{tag}3"),
            "amount_cent": 1,
            "reason": "再冲",
            "file_id": red_file_3,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(again["code"], "INVOICE_RED_FLUSH_EXCEEDED");
    // B1：红字票不得复用原票附件（已绑定其它发票）
    let (status, reused) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &format!("rf-reuse-{tag}"),
        json!({
            "red_invoice_no": format!("HX{tag}R"),
            "amount_cent": 1,
            "reason": "复用原票附件",
            "file_id": file_id,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "复用已绑定附件应 422：{reused}"
    );
    assert_eq!(reused["code"], "INVOICE_ATTACHMENT_REQUIRED");
    let original: (i64, String, i64) = sqlx::query_as(
        "SELECT amount_cent, invoice_no, file_id FROM invoices WHERE invoice_no = $1",
    )
    .bind(&invoice_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读原票");
    assert_eq!(original, (3000, invoice_no, file_id));
    // 净开票额归零：额度恢复为 9000
    let quota: i64 =
        sqlx::query_scalar("SELECT available_cent FROM v_order_invoice_quota WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读额度");
    assert_eq!(quota, 9000);
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u139_u153_file_auth_and_refund_marks_invoice_check_required() {
    let tag = format!("m405c{}", run_suffix());
    let fx = fixture(&tag).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("inv", "online", 9000, true).await;
    let (invoice_file, invoice_bytes) = fx.upload_pdf(&fx.finance, "orig").await;
    let invoice_no = format!("INV{tag}Z");
    fx.create_and_issue_invoice(
        &order.order_no,
        title_id,
        3000,
        &invoice_no,
        invoice_file,
        "inv",
    )
    .await;

    // U153：所属客户 200 且拿到真实字节；其他客户与不存在统一 404；无权限员工 403；财务 200
    let (status, headers, bytes) = download(&fx.router, invoice_file, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "所属客户必须能下载发票附件");
    assert_eq!(
        bytes, invoice_bytes,
        "下载内容必须与上传字节一致（P2-3 拒绝空真）"
    );
    assert_eq!(
        headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/pdf")
    );
    assert_eq!(
        headers
            .get("content-disposition")
            .and_then(|value| value.to_str().ok()),
        Some(format!("attachment; filename=\"file-{invoice_file}\"").as_str())
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|value| value.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.other_customer_token).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.no_perm).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.finance).await,
        StatusCode::OK
    );
    // 未归属附件直链 403（U104：未识别主体 fail-closed）
    let loose_file = fx.seed_file("loose", None).await;
    assert_eq!(
        get_file(&fx.router, loose_file, &fx.finance).await,
        StatusCode::FORBIDDEN
    );
    // P2-2：public 附件同样走主体鉴权，不得匿名或无条件放行
    let invoice_id: i64 = sqlx::query_scalar("SELECT id FROM invoices WHERE invoice_no = $1")
        .bind(&invoice_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读发票 id");
    let public_file: i64 = sqlx::query_scalar(
        "INSERT INTO files
           (storage_key, visibility, mime, size_bytes, sha256, created_by, owner_type, owner_id)
         VALUES ($1, 'public', 'application/pdf', 16, $2, $3, 'invoice', $4) RETURNING id",
    )
    .bind(format!("invoice/{tag}/public.pdf"))
    .bind("f".repeat(64))
    .bind(fx.finance_user_id)
    .bind(invoice_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种 public 附件");
    assert_eq!(
        get_file(&fx.router, public_file, &fx.other_customer_token).await,
        StatusCode::NOT_FOUND,
        "public 附件不得绕过主体鉴权（与不存在统一 404）"
    );
    assert_eq!(
        get_file(&fx.router, public_file, &fx.no_perm).await,
        StatusCode::FORBIDDEN,
        "public 附件不得绕过授权项"
    );
    // P2-3：库里有记录但磁盘缺失 → 404，不得空字节 200
    let missing_file: i64 = sqlx::query_scalar(
        "INSERT INTO files
           (storage_key, visibility, mime, size_bytes, sha256, created_by, owner_type, owner_id)
         VALUES ($1, 'private', 'application/pdf', 16, $2, $3, 'invoice', $4) RETURNING id",
    )
    .bind(format!("invoice/{tag}/missing.pdf"))
    .bind("a".repeat(64))
    .bind(fx.finance_user_id)
    .bind(invoice_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种磁盘缺失附件");
    let (status, _, body) = download(&fx.router, missing_file, &fx.customer_token).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "磁盘缺失必须 404：{body:?}");
    assert!(body.is_empty() || !body.starts_with(b"%PDF-"));

    // 已开票订单发生退货退款：售后归档后 invoice_check_required=true，原票保留
    let after_sale_no = format!("AS2026{tag}u139");
    let after_sale_id: i64 = sqlx::query_scalar(
        "INSERT INTO after_sales
           (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason,
            reviewed_by, reviewed_at)
         VALUES ($1, $2, $3, 'refund_only', 'refund_pending', 'customer', '退货退款',
                 $4, now())
         RETURNING id",
    )
    .bind(&after_sale_no)
    .bind(order.order_id)
    .bind(fx.customer_id)
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种售后单");
    sqlx::query(
        "INSERT INTO after_sale_items (after_sale_id, order_item_id, qty, refund_cent)
         VALUES ($1, $2, 1, 1000)",
    )
    .bind(after_sale_id)
    .bind(order.order_item_id)
    .execute(&fx.pool)
    .await
    .expect("种售后明细");
    let voucher_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 128, $2, $3) RETURNING id",
    )
    .bind(format!("refund/{}/{tag}.pdf", fx.tag))
    .bind("e".repeat(64))
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种线下退款凭证");
    let (status, refund_created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-u139-{tag}"),
        json!({
            "channel": "offline",
            "amount_cent": 1000,
            "refund_person": "财务D",
            "payee": "客户甲",
            "voucher_file_id": voucher_file,
            "offline_paid_date": "2026-12-20",
            "remark": "U139 联动退款",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起线下退款失败：{refund_created}");
    let refund_no = refund_created["refund_no"]
        .as_str()
        .expect("退款号")
        .to_owned();
    let (status, confirmed) = post(
        &fx.router,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.finance,
        &format!("refund-confirm-u139-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认退款失败：{confirmed}");
    let row: (String, bool) = sqlx::query_as(
        "SELECT status, invoice_check_required FROM after_sales WHERE after_sale_no = $1",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读售后台账");
    assert_eq!(row, ("closed".to_owned(), true));
    let invoice_row: (i64, i64, i64) = sqlx::query_as(
        "SELECT amount_cent, red_flushed_cent, file_id FROM invoices WHERE invoice_no = $1",
    )
    .bind(&invoice_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读原票");
    assert_eq!(invoice_row, (3000, 0, invoice_file));
}

/// U149：并发申请/登记只成功一次；跨客户、跨仓越权分支；B1 附件复用负例。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u149_concurrent_apply_issue_and_scope_branches() {
    let tag = format!("m405d{}", run_suffix());
    let fx = fixture(&tag).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("conc", "online", 9000, true).await;
    let apply_uri = format!("/api/v1/orders/{}/invoice-applications", order.order_no);

    // 并发申请：额度 9000，两笔各 9000 → 恰好一笔 201、一笔 422
    let mut tasks = Vec::new();
    for index in 0..2 {
        let router = fx.router.clone();
        let token = fx.customer_token.clone();
        let uri = apply_uri.clone();
        let body = json!({"title_id": title_id, "amount_cent": 9000});
        let key = format!("apply-conc-{tag}-{index}");
        tasks.push(tokio::spawn(async move {
            post(&router, &uri, &token, &key, body).await
        }));
    }
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.expect("并发任务"));
    }
    let mut codes: Vec<u16> = results.iter().map(|(status, _)| status.as_u16()).collect();
    codes.sort_unstable();
    assert_eq!(
        codes,
        vec![201, 422],
        "并发申请必须恰好一次成功：{results:?}"
    );
    let app_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invoice_applications WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读申请数");
    assert_eq!(app_count, 1, "并发申请只允许落一条");
    let app_no: String =
        sqlx::query_scalar("SELECT application_no FROM invoice_applications WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读申请号");

    // 跨客户：他人订单申请 403
    let (status, other) = post(
        &fx.router,
        &apply_uri,
        &fx.other_customer_token,
        &format!("apply-other-{tag}"),
        json!({"title_id": title_id, "amount_cent": 100}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨客户申请必须 403：{other}");

    // 跨仓：只有二仓范围的财务受理 403；正式财务 200
    let review_uri = format!("/api/v1/admin/invoice-applications/{app_no}/review");
    let (status, restricted) = post(
        &fx.router,
        &review_uri,
        &fx.restricted,
        &format!("review-restricted-{tag}"),
        json!({"decision": "accept"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "跨仓受理必须 403：{restricted}"
    );
    let (status, accepted) = post(
        &fx.router,
        &review_uri,
        &fx.finance,
        &format!("review-conc-{tag}"),
        json!({"decision": "accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受理失败：{accepted}");

    // 并发登记：同一申请两笔并发（不同发票号、不同附件）→ 恰好一笔 201、一笔 409
    let (file_a, _bytes_a) = fx.upload_pdf(&fx.finance, "concA").await;
    let (file_b, _bytes_b) = fx.upload_pdf(&fx.finance, "concB").await;
    let issue_uri = format!("/api/v1/invoice-applications/{app_no}/issue");
    let mut tasks = Vec::new();
    for (index, file) in [file_a, file_b].into_iter().enumerate() {
        let router = fx.router.clone();
        let token = fx.finance.clone();
        let uri = issue_uri.clone();
        let invoice_no = format!("INV{tag}C{index}");
        let key = format!("issue-conc-{tag}-{index}");
        let body = json!({
            "invoice_no": invoice_no,
            "invoice_type": "normal",
            "amount_cent": 9000,
            "issued_date": "2026-12-20",
            "file_id": file,
        });
        tasks.push(tokio::spawn(async move {
            post(&router, &uri, &token, &key, body).await
        }));
    }
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.expect("并发任务"));
    }
    let mut codes: Vec<u16> = results.iter().map(|(status, _)| status.as_u16()).collect();
    codes.sort_unstable();
    assert_eq!(
        codes,
        vec![201, 409],
        "并发登记必须恰好一次成功：{results:?}"
    );
    let invoice_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invoices WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读发票数");
    assert_eq!(invoice_count, 1, "并发登记只允许落一张发票");
    let owned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM files
          WHERE owner_type = 'invoice' AND owner_id IS NOT NULL AND id = ANY($1)",
    )
    .bind(vec![file_a, file_b])
    .fetch_one(&fx.pool)
    .await
    .expect("读附件归属");
    assert_eq!(owned, 1, "并发登记只允许一张发票认领附件");
    let (invoice_no, invoice_id, winner_file): (String, i64, i64) =
        sqlx::query_as("SELECT invoice_no, id, file_id FROM invoices WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读胜出发票");

    // B1：第二张票认领同一 file_id 必须被拒，且不得改写归属
    let order2 = fx.seed_order("b1", "online", 9000, true).await;
    let (status, created2) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/invoice-applications", order2.order_no),
        &fx.customer_token,
        &format!("apply-b1-{tag}"),
        json!({"title_id": title_id, "amount_cent": 1000}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "第二单申请失败：{created2}");
    let app2_no = created2["application_no"]
        .as_str()
        .expect("申请号")
        .to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/invoice-applications/{app2_no}/review"),
        &fx.finance,
        &format!("review-b1-{tag}"),
        json!({"decision": "accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, reuse) = post(
        &fx.router,
        &format!("/api/v1/invoice-applications/{app2_no}/issue"),
        &fx.finance,
        &format!("issue-b1-{tag}"),
        json!({
            "invoice_no": format!("INV{tag}B1"),
            "invoice_type": "normal",
            "amount_cent": 1000,
            "issued_date": "2026-12-20",
            "file_id": winner_file,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "第二张票不得认领同一附件：{reuse}"
    );
    assert_eq!(reuse["code"], "INVOICE_ATTACHMENT_REQUIRED");
    let owner_after: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(winner_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读附件归属");
    assert_eq!(
        owner_after,
        (Some("invoice".to_owned()), Some(invoice_id)),
        "附件归属不得被第二张票改写"
    );
    let second_invoice: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invoices WHERE invoice_no = $1")
            .bind(format!("INV{tag}B1"))
            .fetch_one(&fx.pool)
            .await
            .expect("读第二张票");
    assert_eq!(second_invoice, 0, "被拒登记不得落发票");

    // 两票各自下载鉴权正确：胜出发票附件仍归原客户，且第二张票用自己附件
    let (status, _, bytes) = download(&fx.router, winner_file, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "胜出发票附件必须仍可下载");
    assert!(!bytes.is_empty(), "下载字节不得为空");
    let (file_c, bytes_c) = fx.upload_pdf(&fx.finance, "concC").await;
    let (status, issued2) = post(
        &fx.router,
        &format!("/api/v1/invoice-applications/{app2_no}/issue"),
        &fx.finance,
        &format!("issue-b1-ok-{tag}"),
        json!({
            "invoice_no": format!("INV{tag}B1"),
            "invoice_type": "normal",
            "amount_cent": 1000,
            "issued_date": "2026-12-20",
            "file_id": file_c,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "第二张票登记失败：{issued2}");
    assert_ne!(file_c, winner_file, "两票不得共用同一附件");
    let (status, _, downloaded) = download(&fx.router, file_c, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(downloaded, bytes_c, "两票各自下载自己的 PDF");
    assert_eq!(
        get_file(&fx.router, file_c, &fx.other_customer_token).await,
        StatusCode::NOT_FOUND
    );

    // 跨仓：受限财务看详情 403、列表 fail-closed 空页
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/invoices/{invoice_no}"),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓发票详情必须 403");
    let (status, list) = get(
        &fx.router,
        &format!("/api/v1/admin/invoices?order_no={}", order.order_no),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["page"]["total"], 0, "跨仓列表必须 fail-closed 空页");
}

/// P2-6：附件上传端点（类型/大小/魔数限制、created_by 归属、默认 private、落盘）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn p2_6_upload_endpoint_limits_and_ownership() {
    let tag = format!("m405e{}", run_suffix());
    let fx = fixture(&tag).await;

    // 未登录 401
    let (status, body) = upload(
        &fx.router,
        None,
        "application/pdf",
        b"%PDF-1.7 anon".to_vec(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "未登录上传必须 401：{body}"
    );

    // 合法 PDF：201 + 落库事实 + 磁盘落盘
    let bytes = b"%PDF-1.7 M4-05 upload".to_vec();
    let (status, created) = upload(
        &fx.router,
        Some(fx.finance.as_str()),
        "application/pdf",
        bytes.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "上传失败：{created}");
    let file_id = created["id"].as_i64().expect("附件 id");
    assert_eq!(created["visibility"], "private");
    assert_eq!(created["mime"], "application/pdf");
    assert_eq!(created["size_bytes"], bytes.len() as i64);
    assert_eq!(created["sha256"], sha256_hex(&bytes));
    assert_eq!(created["created_by"], fx.finance_user_id);
    let row: (
        String,
        String,
        i64,
        String,
        Option<i64>,
        Option<String>,
        Option<i64>,
    ) = sqlx::query_as(
        "SELECT visibility, mime, size_bytes, sha256, created_by, owner_type, owner_id
           FROM files WHERE id = $1",
    )
    .bind(file_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读附件行");
    assert_eq!(row.0, "private");
    assert_eq!(row.1, "application/pdf");
    assert_eq!(row.2, bytes.len() as i64);
    assert_eq!(row.3, sha256_hex(&bytes));
    assert_eq!(row.4, Some(fx.finance_user_id));
    assert_eq!(row.5, None, "上传后不得自动归属任何单据");
    assert_eq!(row.6, None);
    let storage_key: String = sqlx::query_scalar("SELECT storage_key FROM files WHERE id = $1")
        .bind(file_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读存储键");
    let dir = std::env::var("FILE_STORAGE_DIR").expect("FILE_STORAGE_DIR");
    let on_disk =
        std::fs::read(std::path::Path::new(&dir).join(&storage_key)).expect("附件必须落盘");
    assert_eq!(on_disk, bytes, "磁盘内容必须与上传字节一致");

    // 客户也能上传，归属本人
    let (status, customer_upload) = upload(
        &fx.router,
        Some(fx.customer_token.as_str()),
        "image/png",
        vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "客户上传失败：{customer_upload}"
    );
    assert_eq!(customer_upload["visibility"], "private");

    // 白名单外类型 422
    let (status, body) = upload(
        &fx.router,
        Some(fx.finance.as_str()),
        "text/plain",
        b"hello".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED");
    // 声明 PDF 但魔数不符 422
    let (status, body) = upload(
        &fx.router,
        Some(fx.finance.as_str()),
        "application/pdf",
        b"not-a-pdf".to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    // 空文件 422
    let (status, body) = upload(
        &fx.router,
        Some(fx.finance.as_str()),
        "application/pdf",
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    // 超过 5 MiB 422
    let mut big = b"%PDF-1.7 ".to_vec();
    big.resize(5 * 1024 * 1024 + 1, b'0');
    let (status, body) = upload(
        &fx.router,
        Some(fx.finance.as_str()),
        "application/pdf",
        big,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超限必须 422：{body}"
    );

    // 未绑定单据的附件下载 fail-closed 403
    assert_eq!(
        get_file(&fx.router, file_id, &fx.finance).await,
        StatusCode::FORBIDDEN
    );
}

/// 第五轮安全返工：`GET /invoice-applications/{no}` 与 `GET /invoices/{no}` 的
/// `self`、`assigned`、`all` 三种 `salesperson_scope` 在归属 + 快照匹配时正向通过；
/// 跨归属/快照不符 403；空仓库范围 fail-closed 403。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn finance_scope_self_assigned_all_invoice_endpoints() {
    let tag = format!("m405fs{}", run_suffix());
    let fx = fixture(&tag).await;
    let (empty_login, _) = add_staff_scoped(
        &fx.pool,
        &tag,
        "empty",
        vec!["invoice.manage".to_owned()],
        false,
        "all",
        "all",
    )
    .await;
    let empty_token = staff_login(&fx.router, &empty_login).await;
    let (other_login, other_identity) = add_staff_scoped(
        &fx.pool,
        &tag,
        "other",
        vec!["invoice.manage".to_owned()],
        true,
        "self",
        "all",
    )
    .await;
    let other_token = staff_login(&fx.router, &other_login).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1K123456"))
        .await;

    for (index, scope) in ["self", "assigned", "all"].iter().enumerate() {
        let (login, identity_id) = add_staff_scoped(
            &fx.pool,
            &tag,
            &format!("{scope}{index}"),
            vec!["invoice.manage".to_owned()],
            true,
            scope,
            "all",
        )
        .await;
        let token = staff_login(&fx.router, &login).await;
        sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
            .bind(identity_id)
            .bind(fx.customer_id)
            .execute(&fx.pool)
            .await
            .expect("客户归属范围员工");
        let order = fx
            .seed_order(&format!("fs{scope}"), "online", 9000, true)
            .await;
        sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
            .bind(identity_id)
            .bind(order.order_id)
            .execute(&fx.pool)
            .await
            .expect("订单快照归属范围员工");
        let (file_id, _) = fx.upload_pdf(&fx.finance, &format!("fs{scope}")).await;
        let invoice_no = format!("INV{tag}{scope}");
        fx.create_and_issue_invoice(
            &order.order_no,
            title_id,
            1000,
            &invoice_no,
            file_id,
            &format!("fs{scope}"),
        )
        .await;
        let app_no: String = sqlx::query_scalar(
            "SELECT application_no FROM invoice_applications WHERE order_id = $1",
        )
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读申请号");
        let app_uri = format!("/api/v1/invoice-applications/{app_no}");
        let inv_uri = format!("/api/v1/invoices/{invoice_no}");

        // 正向：申请详情 200 + 发票详情 200。
        let (status, app_body) = get(&fx.router, &app_uri, &token).await;
        assert_eq!(status, StatusCode::OK, "{scope} 申请详情失败：{app_body}");
        let (status, inv_body) = get(&fx.router, &inv_uri, &token).await;
        assert_eq!(status, StatusCode::OK, "{scope} 发票详情失败：{inv_body}");

        // 空仓库范围 fail-closed 403。
        let (status, _) = get(&fx.router, &app_uri, &empty_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围申请详情应 403");
        let (status, _) = get(&fx.router, &inv_uri, &empty_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围发票详情应 403");

        // 跨归属 403。
        let (status, _) = get(&fx.router, &app_uri, &other_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属申请应 403");
        let (status, _) = get(&fx.router, &inv_uri, &other_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属发票应 403");

        // 快照不符：self/assigned 403；all 仍可见。
        sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
            .bind(other_identity)
            .bind(order.order_id)
            .execute(&fx.pool)
            .await
            .expect("订单快照改为他人");
        let expected = if *scope == "all" {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        let (status, body) = get(&fx.router, &app_uri, &token).await;
        assert_eq!(status, expected, "{scope} 快照不符申请状态不符：{body}");
        let (status, body) = get(&fx.router, &inv_uri, &token).await;
        assert_eq!(status, expected, "{scope} 快照不符发票状态不符：{body}");
    }
}

/// V2-B-08：发票号/发票文件字段闭集 + 下载鉴权 + 不存在与无权限不泄露存在性。
///
/// 覆盖：
/// - 未开票（无文件）申请摘要 `invoice_no/invoice_status/issued_date/invoice_file_id` 全为 null；
/// - 登记开票（有文件）后申请详情/我的申请列表/订单详情摘要回填闭集字段，且不返回 `file_url`；
/// - 发票附件落库为 `visibility='private'`、归属 `owner_type='invoice'`；
/// - 下载：匿名 401；本人客户/范围内员工 200 且响应头齐备；非本人客户/越范围员工/缺权限员工
///   与“不存在的 file_id”响应状态与响应体（除 request_id）完全一致，不泄露存在性；
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn v2_b_08_invoice_fields_download_auth_and_no_existence_leak() {
    let tag = format!("m405v{}", run_suffix());
    let fx = fixture(&tag).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("v2b08", "online", 9000, true).await;
    let apply_uri = format!("/api/v1/orders/{}/invoice-applications", order.order_no);
    let (status, created) = post(
        &fx.router,
        &apply_uri,
        &fx.customer_token,
        &format!("apply-v2b08-{tag}"),
        json!({"title_id": title_id, "amount_cent": 3000}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "申请开票失败：{created}");
    let app_no = created["application_no"]
        .as_str()
        .expect("申请号")
        .to_owned();
    // 无文件（未开票）：四个发票字段显式为 null。
    for field in [
        "invoice_no",
        "invoice_status",
        "issued_date",
        "invoice_file_id",
    ] {
        assert!(
            created.get(field).is_some(),
            "InvoiceApplication 缺少字段 {field}：{created}"
        );
        assert!(
            created[field].is_null(),
            "未开票时 {field} 必须为 null：{created}"
        );
    }
    let app_uri = format!("/api/v1/invoice-applications/{app_no}");
    let (status, before) = get(&fx.router, &app_uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "申请详情失败：{before}");
    assert!(before["invoice_no"].is_null());
    assert!(before["invoice_status"].is_null());
    assert!(before["issued_date"].is_null());
    assert!(before["invoice_file_id"].is_null());
    assert!(
        before.get("file_url").is_none(),
        "不得返回 file_url：{before}"
    );

    let (status, accepted) = post(
        &fx.router,
        &format!("/api/v1/admin/invoice-applications/{app_no}/review"),
        &fx.finance,
        &format!("review-v2b08-{tag}"),
        json!({"decision": "accept"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "受理失败：{accepted}");
    assert!(accepted["invoice_no"].is_null());

    let (file_id, file_bytes) = fx.upload_pdf(&fx.finance, "v2b08").await;
    let invoice_no = format!("INVB08{tag}");
    let (status, issued) = post(
        &fx.router,
        &format!("/api/v1/invoice-applications/{app_no}/issue"),
        &fx.finance,
        &format!("issue-v2b08-{tag}"),
        json!({
            "invoice_no": invoice_no,
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-21",
            "file_id": file_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "登记发票失败：{issued}");
    assert_eq!(issued["invoice_no"], invoice_no.as_str());
    assert_eq!(issued["file_id"], file_id);
    assert_eq!(issued["issued_date"], "2026-12-21");
    assert!(
        issued.get("file_url").is_none(),
        "发票详情不得返回 file_url：{issued}"
    );

    // 申请详情与我的申请列表回填发票字段闭集。
    let (status, detail) = get(&fx.router, &app_uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "申请详情失败：{detail}");
    assert_eq!(detail["invoice_no"], invoice_no.as_str());
    assert_eq!(detail["invoice_status"], "issued");
    assert_eq!(detail["issued_date"], "2026-12-21");
    assert_eq!(detail["invoice_file_id"], file_id);
    assert!(detail.get("file_url").is_none());
    let (status, list) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/invoice-applications?order_no={}",
            order.order_no
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的发票申请列表失败：{list}");
    let row = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["application_no"] == app_no.as_str())
        .expect("列表应包含已申请记录");
    assert_eq!(row["invoice_no"], invoice_no.as_str());
    assert_eq!(row["invoice_status"], "issued");
    assert_eq!(row["issued_date"], "2026-12-21");
    assert_eq!(row["invoice_file_id"], file_id);
    assert!(row.get("file_url").is_none());

    // 订单详情发票摘要同步闭集字段（含开具日期）。
    let (status, order_detail) = get(
        &fx.router,
        &format!("/api/v1/orders/{}", order.order_no),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "订单详情失败：{order_detail}");
    assert_eq!(order_detail["invoice"]["invoice_no"], invoice_no.as_str());
    assert_eq!(order_detail["invoice"]["invoice_status"], "issued");
    assert_eq!(order_detail["invoice"]["issued_date"], "2026-12-21");
    assert_eq!(order_detail["invoice"]["invoice_file_id"], file_id);
    assert!(
        order_detail["invoice"].get("file_url").is_none(),
        "订单发票摘要不得返回 file_url：{order_detail}"
    );

    // 私有存储与主体归属事实。
    let invoice_id: i64 = sqlx::query_scalar("SELECT id FROM invoices WHERE invoice_no = $1")
        .bind(&invoice_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读发票 id");
    let (visibility, owner_type, owner_id): (String, Option<String>, Option<i64>) =
        sqlx::query_as("SELECT visibility, owner_type, owner_id FROM files WHERE id = $1")
            .bind(file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读发票附件行");
    assert_eq!(visibility, "private", "发票附件必须私有存储");
    assert_eq!(owner_type.as_deref(), Some("invoice"));
    assert_eq!(owner_id, Some(invoice_id));

    // 本人客户下载：200 + 真实字节 + 安全响应头。
    let (status, headers, bytes) = download(&fx.router, file_id, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "所属客户必须能下载发票附件");
    assert_eq!(bytes, file_bytes, "下载字节必须与上传一致");
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    assert_eq!(
        headers
            .get("content-disposition")
            .and_then(|v| v.to_str().ok()),
        Some(format!("attachment; filename=\"file-{file_id}\"").as_str())
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("private, no-store")
    );

    // 匿名下载 401，不返回文件内容。
    let anon_request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"))
        .body(Body::empty())
        .expect("构造匿名下载请求");
    let anon_response = fx
        .router
        .clone()
        .oneshot(anon_request)
        .await
        .expect("路由可用");
    assert_eq!(anon_response.status(), StatusCode::UNAUTHORIZED);
    let anon_body = anon_response
        .into_body()
        .collect()
        .await
        .expect("读匿名响应")
        .to_bytes();
    let anon_json: Value = serde_json::from_slice(&anon_body).expect("401 JSON");
    assert_eq!(anon_json["code"], "AUTH_REQUIRED");
    assert!(!anon_body.windows(5).any(|window| window == b"%PDF-"));

    let normalize_error = |body: &[u8]| -> Value {
        let mut value: Value = serde_json::from_slice(body).expect("错误响应必须为 JSON");
        if let Some(object) = value.as_object_mut() {
            object.remove("request_id");
        }
        value
    };
    let missing_file_id: i64 =
        sqlx::query_scalar("SELECT COALESCE(max(id), 0) + 1000000 FROM files")
            .fetch_one(&fx.pool)
            .await
            .expect("生成不存在 file id");

    // `/files/0` 与非正整数不存在：与正整数不存在的 403/404 口径一致。
    for (label, token, expected) in [
        (
            "非本人客户 /files/0",
            fx.other_customer_token.as_str(),
            StatusCode::NOT_FOUND,
        ),
        (
            "无文件权限员工 /files/0",
            fx.no_perm.as_str(),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let (zero_status, _, zero_body) = download(&fx.router, 0, token).await;
        let (missing_status, _, missing_body) = download(&fx.router, missing_file_id, token).await;
        assert_eq!(zero_status, expected, "{label} 状态不符");
        assert_eq!(missing_status, expected, "{label} 不存在文件状态不符");
        assert_eq!(
            normalize_error(&zero_body),
            normalize_error(&missing_body),
            "{label} 与正整数不存在响应体应一致（除 request_id）"
        );
    }

    // 非本人客户/越范围财务/无文件权限员工：存在与不存在响应完全一致（除 request_id）。
    for (label, token, expected) in [
        (
            "非本人客户",
            fx.other_customer_token.as_str(),
            StatusCode::NOT_FOUND,
        ),
        ("跨仓财务", fx.restricted.as_str(), StatusCode::NOT_FOUND),
        ("无文件权限员工", fx.no_perm.as_str(), StatusCode::FORBIDDEN),
    ] {
        let (exist_status, _, exist_body) = download(&fx.router, file_id, token).await;
        let (missing_status, _, missing_body) = download(&fx.router, missing_file_id, token).await;
        assert_eq!(exist_status, expected, "{label} 下载发票附件状态不符");
        assert_eq!(
            missing_status, expected,
            "{label} 不存在文件也必须同状态（不泄露存在性）"
        );
        assert_eq!(
            normalize_error(&exist_body),
            normalize_error(&missing_body),
            "{label} 存在与不存在响应体不得可区分"
        );
        assert!(
            !exist_body.windows(5).any(|window| window == b"%PDF-"),
            "{label} 不得拿到文件内容"
        );
    }
    // 范围内财务可正常下载。
    let (status, _, bytes) = download(&fx.router, file_id, &fx.finance).await;
    assert_eq!(status, StatusCode::OK, "有权限财务应可下载发票附件");
    assert_eq!(bytes, file_bytes);
}

/// V2-B-08 安全评审 B1：附件认领防劫持。
///
/// 复现并回归：
/// - 非本人（非当前操作者/非发票所属客户）上传的未绑定 PDF 不得被认领；
/// - 发票所属客户自己上传的 PDF 允许认领，且认领后本人下载权限正常；
/// - 已被其它发票占用 / `owner_type` 或 `owner_id` 任一非空 / 被 `export_jobs` 等跨表引用的文件一律拒绝，
///   原归属与引用不被改写，原上传人/导出创建人的下载权限保持不变；
/// - 认领失败不落发票、不改文件归属，申请保持 accepted 可重试。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn v2_b_08_attachment_claim_guards_against_hijack() {
    let tag = format!("m405b1{}", run_suffix());
    let fx = fixture(&tag).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order1 = fx.seed_order("claim1", "online", 9000, true).await;
    let order2 = fx.seed_order("claim2", "online", 9000, true).await;
    let app1 = fx
        .apply_and_accept(&order1.order_no, title_id, 3000, "claim1")
        .await;
    let app2 = fx
        .apply_and_accept(&order2.order_no, title_id, 3000, "claim2")
        .await;
    let issue1_uri = format!("/api/v1/invoice-applications/{app1}/issue");
    let issue2_uri = format!("/api/v1/invoice-applications/{app2}/issue");

    // 1) 上传人不是当前操作者、也不是发票所属客户：拒绝认领，文件保持未绑定。
    let other_bytes = format!("%PDF-1.7 other-uploader {tag}").into_bytes();
    let (status, uploaded) = upload(
        &fx.router,
        Some(&fx.other_customer_token),
        "application/pdf",
        other_bytes.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "客户上传失败：{uploaded}");
    let other_file = uploaded["id"].as_i64().expect("other file id");
    let before_download = get_file(&fx.router, other_file, &fx.other_customer_token).await;
    assert_eq!(
        before_download,
        StatusCode::FORBIDDEN,
        "未绑定私有文件对上传人保持 fail-closed"
    );
    let (status, rejected) = post(
        &fx.router,
        &issue1_uri,
        &fx.finance,
        &format!("issue-other-uploader-{tag}"),
        json!({
            "invoice_no": format!("INVOTH{tag}"),
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-21",
            "file_id": other_file,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "他人上传文件不得被发票认领：{rejected}"
    );
    assert_eq!(rejected["code"], "INVOICE_ATTACHMENT_REQUIRED");
    assert_eq!(
        rejected["details"][0]["field"], "file_id",
        "错误应指向 file_id：{rejected}"
    );
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(other_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert_eq!(owner, (None, None), "被拒认领不得改写文件归属");
    assert_eq!(
        get_file(&fx.router, other_file, &fx.other_customer_token).await,
        before_download,
        "原上传人下载权限不得改变"
    );

    // 2) 发票所属客户本人上传的 PDF 允许认领。
    let own_bytes = format!("%PDF-1.7 owner-uploader {tag}").into_bytes();
    let (status, uploaded) = upload(
        &fx.router,
        Some(&fx.customer_token),
        "application/pdf",
        own_bytes.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "客户上传失败：{uploaded}");
    let own_file = uploaded["id"].as_i64().expect("own file id");
    let invoice1_no = format!("INVB1{tag}A");
    let (status, issued1) = post(
        &fx.router,
        &issue1_uri,
        &fx.finance,
        &format!("issue-owner-uploader-{tag}"),
        json!({
            "invoice_no": invoice1_no,
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-21",
            "file_id": own_file,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "客户本人上传附件应可登记：{issued1}"
    );
    let invoice1_id: i64 = sqlx::query_scalar("SELECT id FROM invoices WHERE invoice_no = $1")
        .bind(&invoice1_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读发票 1 id");
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(own_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert_eq!(owner, (Some("invoice".to_owned()), Some(invoice1_id)));
    let (status, _, bytes) = download(&fx.router, own_file, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "认领后发票所属客户应可下载");
    assert_eq!(bytes, own_bytes);

    // 3) 已被第一张发票占用：第二张发票（另一申请）不得复用同一附件。
    let (status, reuse) = post(
        &fx.router,
        &issue2_uri,
        &fx.finance,
        &format!("issue-reuse-{tag}"),
        json!({
            "invoice_no": format!("INVB1{tag}B"),
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-21",
            "file_id": own_file,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已占用附件不得被第二张发票认领：{reuse}"
    );
    assert_eq!(reuse["code"], "INVOICE_ATTACHMENT_REQUIRED");
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(own_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert_eq!(
        owner,
        (Some("invoice".to_owned()), Some(invoice1_id)),
        "双占用尝试不得改写原归属"
    );
    assert_eq!(
        download(&fx.router, own_file, &fx.customer_token).await.0,
        StatusCode::OK,
        "第一张发票客户下载权限不变"
    );
    assert_eq!(
        download(&fx.router, own_file, &fx.other_customer_token)
            .await
            .0,
        StatusCode::NOT_FOUND,
        "无关客户仍不可下载"
    );
    assert_eq!(
        download(&fx.router, own_file, &fx.finance).await.0,
        StatusCode::OK,
        "原上传员工（有权限）下载权限不变"
    );

    // 4) owner_type / owner_id 任一非空即拒绝（含 after_sale_proof 等其它占用）。
    for (label, owner_type, owner_id) in [
        ("only_type", Some("invoice"), None),
        ("only_id", None, Some(999_999_i64)),
        ("after_sale", Some("after_sale_proof"), Some(1_i64)),
    ] {
        let (partial_file, _) = fx.upload_pdf(&fx.finance, label).await;
        sqlx::query("UPDATE files SET owner_type = $2, owner_id = $3 WHERE id = $1")
            .bind(partial_file)
            .bind(owner_type)
            .bind(owner_id)
            .execute(&fx.pool)
            .await
            .expect("种部分占用文件");
        let (status, rejected) = post(
            &fx.router,
            &issue2_uri,
            &fx.finance,
            &format!("issue-partial-{label}-{tag}"),
            json!({
                "invoice_no": format!("INVP{tag}{label}"),
                "invoice_type": "normal",
                "amount_cent": 3000,
                "issued_date": "2026-12-21",
                "file_id": partial_file,
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{label} 任一占用字段非空均不得认领：{rejected}"
        );
        assert_eq!(rejected["code"], "INVOICE_ATTACHMENT_REQUIRED");
        let after: (Option<String>, Option<i64>) =
            sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
                .bind(partial_file)
                .fetch_one(&fx.pool)
                .await
                .expect("读文件归属");
        assert_eq!(
            after,
            (owner_type.map(str::to_owned), owner_id),
            "{label} 被拒认领不得覆盖既有归属"
        );
    }

    // 5) 跨表引用（export_jobs.file_id）：导出 CSV 不得被发票认领，创建人下载权限不变。
    let storage_dir =
        std::env::var("FILE_STORAGE_DIR").expect("B1 用例需要 FILE_STORAGE_DIR 验证真实落盘字节");
    let csv_bytes = format!("order_no,amount_cent\nXS{tag},100\n").into_bytes();
    let csv_key = format!("export/{tag}/b1.csv");
    let csv_path = std::path::Path::new(&storage_dir).join(&csv_key);
    std::fs::create_dir_all(csv_path.parent().expect("父目录")).expect("建导出目录");
    std::fs::write(&csv_path, &csv_bytes).expect("写导出 CSV");
    let csv_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'text/csv', $2, $3, $4) RETURNING id",
    )
    .bind(&csv_key)
    .bind(csv_bytes.len() as i64)
    .bind(sha256_hex(&csv_bytes))
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种导出产物文件");
    let export_job_id: i64 = sqlx::query_scalar(
        "INSERT INTO export_jobs
           (job_no, export_type, filters, cost_visible, status, file_id, row_count, created_by, finished_at)
         VALUES ($1, 'daily_orders', '{}'::jsonb, true, 'succeeded', $2, 2, $3, now())
         RETURNING id",
    )
    .bind(format!("EXB1{tag}"))
    .bind(csv_file)
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种导出任务");
    let (status, rejected) = post(
        &fx.router,
        &issue2_uri,
        &fx.finance,
        &format!("issue-export-csv-{tag}"),
        json!({
            "invoice_no": format!("INVEXP{tag}"),
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-21",
            "file_id": csv_file,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "export_jobs 引用的成本 CSV 不得被发票认领：{rejected}"
    );
    assert_eq!(rejected["code"], "INVOICE_ATTACHMENT_REQUIRED");
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(csv_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读导出文件归属");
    assert_eq!(owner, (None, None), "导出文件不得被发票占用");
    let referenced: Option<i64> =
        sqlx::query_scalar("SELECT file_id FROM export_jobs WHERE id = $1")
            .bind(export_job_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读导出任务引用");
    assert_eq!(referenced, Some(csv_file), "export_jobs 引用不得被解除");
    let (status, _, bytes) = download(&fx.router, csv_file, &fx.finance).await;
    assert_eq!(status, StatusCode::OK, "导出创建人仍应可下载自己的 CSV");
    assert_eq!(bytes, csv_bytes, "导出 CSV 字节不变");
    assert_eq!(
        download(&fx.router, csv_file, &fx.other_customer_token)
            .await
            .0,
        StatusCode::FORBIDDEN,
        "无关客户不得下载导出产物"
    );

    // 6) 认领失败不落发票、不改申请状态；申请保持 accepted，换合规附件仍可登记。
    let invoice_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invoices WHERE order_id = $1")
            .bind(order2.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读发票数");
    assert_eq!(invoice_count, 0, "被拒认领不得落发票");
    let app2_status: String =
        sqlx::query_scalar("SELECT status FROM invoice_applications WHERE application_no = $1")
            .bind(&app2)
            .fetch_one(&fx.pool)
            .await
            .expect("读申请状态");
    assert_eq!(app2_status, "accepted");
    let (fresh_file, _) = fx.upload_pdf(&fx.finance, "fresh").await;
    let (status, issued2) = post(
        &fx.router,
        &issue2_uri,
        &fx.finance,
        &format!("issue-fresh-{tag}"),
        json!({
            "invoice_no": format!("INVB1{tag}C"),
            "invoice_type": "normal",
            "amount_cent": 3000,
            "issued_date": "2026-12-21",
            "file_id": fresh_file,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "合规附件应可正常登记：{issued2}"
    );
    assert_eq!(
        download(&fx.router, fresh_file, &fx.customer_token).await.0,
        StatusCode::OK
    );
}

/// V2-B-08 安全评审 B2：后台发票申请/发票列表必须下推 `salesperson_scope` 与订单快照。
///
/// 覆盖两种越范围组合：
/// - `customer_scope=all + salesperson_scope=self`：客户当前归属非本人时列表为空；
/// - `customer_scope=own + salesperson_scope=self`：客户当前归属本人但订单快照非本人时列表为空且详情 403；
/// - 正向（客户归属与订单快照均命中）列表恢复返回，且可看到 `invoice_file_id` / `tax_no`。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn v2_b_08_admin_invoice_lists_scope_and_order_snapshot() {
    let tag = format!("m405b2{}", run_suffix());
    let fx = fixture(&tag).await;
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("b2scope", "online", 9000, true).await;
    let (file_id, _) = fx.upload_pdf(&fx.finance, "b2scope").await;
    let invoice_no = format!("INVB2{tag}");
    fx.create_and_issue_invoice(
        &order.order_no,
        title_id,
        3000,
        &invoice_no,
        file_id,
        "b2scope",
    )
    .await;
    let app_no: String =
        sqlx::query_scalar("SELECT application_no FROM invoice_applications WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读申请号");
    let app_query = format!(
        "/api/v1/admin/invoice-applications?order_no={}",
        order.order_no
    );
    let inv_query = format!("/api/v1/admin/invoices?order_no={}", order.order_no);

    // 另一业务员身份（用于构造「非本人归属/快照」）。
    let (other_login, other_identity) = add_staff_scoped(
        &fx.pool,
        &tag,
        "b2other",
        vec!["invoice.manage".to_owned()],
        true,
        "all",
        "all",
    )
    .await;
    let _other_token = staff_login(&fx.router, &other_login).await;

    // 组合 1：customer_scope=all + salesperson_scope=self；客户当前归属非本人，即便订单快照是本人。
    let (x_login, x_identity) = add_staff_scoped(
        &fx.pool,
        &tag,
        "b2x",
        vec!["invoice.manage".to_owned()],
        true,
        "self",
        "all",
    )
    .await;
    let x_token = staff_login(&fx.router, &x_login).await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(other_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属他人");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(x_identity)
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属 X");
    let (status, apps) = get(&fx.router, &app_query, &x_token).await;
    assert_eq!(status, StatusCode::OK, "后台申请列表应正常返回：{apps}");
    assert_eq!(
        apps["page"]["total"], 0,
        "customer_scope=all + salesperson_scope=self 不得看到他人客户申请：{apps}"
    );
    assert!(apps["items"].as_array().is_some_and(Vec::is_empty));
    let (status, invoices) = get(&fx.router, &inv_query, &x_token).await;
    assert_eq!(status, StatusCode::OK, "后台发票列表应正常返回：{invoices}");
    assert_eq!(
        invoices["page"]["total"], 0,
        "customer_scope=all + salesperson_scope=self 不得看到他人客户发票：{invoices}"
    );
    assert!(invoices["items"].as_array().is_some_and(Vec::is_empty));
    let raw = serde_json::to_string(&invoices).expect("序列化");
    assert!(
        !raw.contains(&format!("\"file_id\":{file_id}")),
        "不得返回 invoice_file_id：{raw}"
    );
    assert!(
        !raw.contains("91310000MA1FL0XX9K"),
        "不得返回 tax_no：{raw}"
    );

    // 组合 2：customer_scope=own + salesperson_scope=self；客户当前归属本人但订单快照非本人。
    let (z_login, z_identity) = add_staff_scoped(
        &fx.pool,
        &tag,
        "b2z",
        vec!["invoice.manage".to_owned()],
        true,
        "self",
        "own",
    )
    .await;
    let z_token = staff_login(&fx.router, &z_login).await;
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(z_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属 Z");
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(other_identity)
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属他人");
    let (status, apps) = get(&fx.router, &app_query, &z_token).await;
    assert_eq!(status, StatusCode::OK, "后台申请列表应正常返回：{apps}");
    assert_eq!(
        apps["page"]["total"], 0,
        "own + 订单快照不一致不得看到申请：{apps}"
    );
    let (status, invoices) = get(&fx.router, &inv_query, &z_token).await;
    assert_eq!(status, StatusCode::OK, "后台发票列表应正常返回：{invoices}");
    assert_eq!(
        invoices["page"]["total"], 0,
        "own + 订单快照不一致不得看到发票：{invoices}"
    );
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/invoices/{invoice_no}"),
        &z_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "详情与列表同口径拒绝");
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/invoice-applications/{app_no}"),
        &z_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "申请详情与列表同口径拒绝");

    // 正向：订单快照回到 Z 后列表恢复且字段可见。
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(z_identity)
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属 Z");
    let (status, apps) = get(&fx.router, &app_query, &z_token).await;
    assert_eq!(status, StatusCode::OK, "后台申请列表应正常返回：{apps}");
    assert_eq!(apps["page"]["total"], 1, "命中范围应返回申请：{apps}");
    assert_eq!(apps["items"][0]["invoice_file_id"], file_id);
    assert_eq!(apps["items"][0]["tax_no"], "91310000MA1FL0XX9K");
    let (status, invoices) = get(&fx.router, &inv_query, &z_token).await;
    assert_eq!(status, StatusCode::OK, "后台发票列表应正常返回：{invoices}");
    assert_eq!(
        invoices["page"]["total"], 1,
        "命中范围应返回发票：{invoices}"
    );
    assert_eq!(invoices["items"][0]["file_id"], file_id);
}
