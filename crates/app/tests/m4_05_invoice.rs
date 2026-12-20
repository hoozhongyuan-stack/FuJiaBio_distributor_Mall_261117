//! M4-05 发票与附件（真实数据库，U139 / U147–U154 / U185–U186）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_05_invoice -- --nocapture
//! ```
//! 未设置时整条测试跳过。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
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

async fn fixture(tag: &str) -> Option<Fixture> {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            return None;
        }
    };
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

    Some(Fixture {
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
    })
}

#[tokio::test]
async fn u147_u148_u149_u185_u186_quota_application_review_issue_and_auth() {
    let tag = format!("m405a{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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

    let file_id = fx.seed_file("inv1", Some(fx.finance_user_id)).await;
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
    let file2 = fx.seed_file("inv2", Some(fx.finance_user_id)).await;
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
async fn u150_u151_red_flush_keeps_original_and_caps() {
    let tag = format!("m405b{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("rf", "online", 9000, true).await;
    let file_id = fx.seed_file("orig", Some(fx.finance_user_id)).await;
    let invoice_no = format!("INV{tag}A");
    fx.create_and_issue_invoice(&order.order_no, title_id, 3000, &invoice_no, file_id, "rf")
        .await;
    let red_file = fx.seed_file("red", Some(fx.finance_user_id)).await;
    let red_uri = format!("/api/v1/invoices/{invoice_no}/red-flush");
    let (status, partial) = post(
        &fx.router,
        &red_uri,
        &fx.finance,
        &format!("rf1-{tag}"),
        json!({
            "red_invoice_no": format!("HX{tag}1"),
            "amount_cent": 1000,
            "reason": "部分退货",
            "file_id": red_file,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "部分红冲失败：{partial}");
    assert_eq!(partial["status"], "partially_red_flushed");
    assert_eq!(partial["red_flushed_cent"], 1000);
    assert_eq!(partial["amount_cent"], 3000);
    assert_eq!(partial["invoice_no"], invoice_no.as_str());
    assert_eq!(partial["file_id"], file_id);
    assert_eq!(partial["red_flushes"].as_array().map(Vec::len), Some(1));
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
            "file_id": red_file,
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
            "file_id": red_file,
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
            "file_id": red_file,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(again["code"], "INVOICE_RED_FLUSH_EXCEEDED");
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
async fn u139_u153_file_auth_and_refund_marks_invoice_check_required() {
    let tag = format!("m405c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let title_id = fx
        .create_title(&fx.customer_token, "company", Some("91310000MA1FL0XX9K"))
        .await;
    let order = fx.seed_order("inv", "online", 9000, true).await;
    let invoice_file = fx.seed_file("orig", Some(fx.finance_user_id)).await;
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

    // U153：所属客户 200；其他客户 403；无权限员工 403；财务 200
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.customer_token).await,
        StatusCode::OK
    );
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.other_customer_token).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.no_perm).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get_file(&fx.router, invoice_file, &fx.finance).await,
        StatusCode::OK
    );
    // 未归属附件直链 403（U104）
    let loose_file = fx.seed_file("loose", None).await;
    assert_eq!(
        get_file(&fx.router, loose_file, &fx.finance).await,
        StatusCode::FORBIDDEN
    );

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
