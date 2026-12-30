//! M4-02 售后申请与审核（真实数据库）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_02_after_sale -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖：
//! - U127 客户提交退货退款（审核前不占量/不退款/不改库存；幂等重放 201/200/409）；
//! - U128 审核通过 → `awaiting_goods`（退款仅退款 → `approved`），写入审核人与状态流水；
//! - U129 超期客户 403 `AFTER_SALE_WINDOW_EXPIRED`，客服代客发起 201（记录发起人/渠道/客诉标记）；
//! - U130 仅退款审核通过直接 `approved`；
//! - U143 撤回/驳回（驳回必填理由）；
//! - U181 并发审核两单争抢同一可退量：仅一单成功、另一单 422，累计不超原购量；
//! - U186 四维/入口权限：跨客户 403、无权限 403、仅 view 不可审核、受限仓不可见；
//! - U130b 行级可退量与可退额超限 422（`AFTER_SALE_QTY_EXCEEDS`/`AFTER_SALE_AMOUNT_EXCEEDS`）；
//! - 举证文件归属回填 `files.owner_type='after_sale_proof'`。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use tower::ServiceExt;

const PASSWORD: &str = "M4-02-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    other_customer_id: i64,
    other_user_id: i64,
    other_customer_token: String,
    customer_token: String,
    sku_id: i64,
    box_unit_id: i64,
    courier_id: i64,
    /// after_sale.view + after_sale.manage，全部仓库。
    staff: String,
    /// 仅 after_sale.view。
    view_only: String,
    /// 无售后授权（仅 order.view）。
    no_perm: String,
    /// 有 after_sale.view/manage，但仅可见另一个仓库。
    restricted: String,
    /// 有 after_sale.view/manage 且全部仓库，但仅近 1 个月。
    recent_only: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

impl Fixture {
    #[allow(clippy::too_many_arguments)]
    async fn seed_order(
        &self,
        suffix: &str,
        status: &str,
        signed_at: Option<DateTime<Utc>>,
        customer_id: i64,
    ) -> SeededOrder {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 52000, 52000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(customer_id)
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
                     'self', $4, 'cod', $5, 52000, 52000, 52000,
                     '丁老板', '13900002222', '上海市浦东新区 M4 路 2 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(customer_id)
        .bind(self.warehouse_id)
        .bind(status)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M4 售后测试品', '500ml×12', '箱', 12, 10, 120,
                     5200, 'base', 52000, 52000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        if let Some(signed_at) = signed_at {
            let task_no = format!("PS2026{suffix}");
            sqlx::query(
                "INSERT INTO delivery_tasks
                   (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at)
                 VALUES ($1, $2, $3, 'completed', $4, $5, $5)",
            )
            .bind(&task_no)
            .bind(order_id)
            .bind(self.warehouse_id)
            .bind(self.courier_id)
            .bind(signed_at)
            .execute(&self.pool)
            .await
            .expect("种已完成任务");
        }
        SeededOrder {
            order_no,
            order_id,
            order_item_id,
        }
    }

    async fn seed_private_file(&self, suffix: &str, created_by: Option<i64>) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
             VALUES ($1, 'private', 'image/jpeg', 1024, $2, $3) RETURNING id",
        )
        .bind(format!("m4-02-{}{suffix}", self.tag))
        .bind(format!("sha-{}{suffix}", self.tag))
        .bind(created_by)
        .fetch_one(&self.pool)
        .await
        .expect("种私有文件")
    }

    async fn seed_after_sale_row(
        &self,
        suffix: &str,
        order_id: i64,
        customer_id: i64,
        status: &str,
    ) -> String {
        let after_sale_no = format!("AS2026{}{suffix}", self.tag);
        sqlx::query(
            "INSERT INTO after_sales
               (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason,
                reviewed_by, reviewed_at, cancelled_at)
             VALUES ($1, $2, $3, 'refund_only', $4, 'customer', '夹具售后',
                     CASE WHEN $4::text = 'approved' THEN
                            (SELECT user_id FROM identities WHERE id =
                               (SELECT identity_id FROM customers WHERE id = $3))
                          ELSE NULL END,
                     CASE WHEN $4::text = 'approved' THEN now() ELSE NULL END,
                     CASE WHEN $4::text = 'cancelled' THEN now() ELSE NULL END)",
        )
        .bind(&after_sale_no)
        .bind(order_id)
        .bind(customer_id)
        .bind(status)
        .execute(&self.pool)
        .await
        .expect("种售后行");
        after_sale_no
    }

    async fn order_line_row(&self, order_item_id: i64) -> (i64, i64) {
        sqlx::query_as("SELECT returned_qty, refunded_cent FROM order_items WHERE id = $1")
            .bind(order_item_id)
            .fetch_one(&self.pool)
            .await
            .expect("读订单行")
    }

    async fn status_log_count(&self, after_sale_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM after_sale_status_logs l
               JOIN after_sales a ON a.id = l.after_sale_id
              WHERE a.after_sale_no = $1",
        )
        .bind(after_sale_no)
        .fetch_one(&self.pool)
        .await
        .expect("读售后状态流水")
    }
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

async fn post_with_headers(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
    extra: &[(&str, String)],
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("idempotency-key", key);
    for (name, value) in extra {
        builder = builder.header(*name, value.as_str());
    }
    let request = builder
        .body(Body::from(body.to_string()))
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    post_with_headers(router, uri, token, key, body, &[]).await
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

async fn seed_customer(pool: &PgPool, tag: &str, suffix: &str) -> (i64, i64, String) {
    let token = format!("m4-02-{tag}-customer-{suffix}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m4_customer_{tag}_{suffix}"))
            .bind(format!("136{tag}{suffix}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4KH{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("M4 售后客户{suffix}{tag}"))
    .bind(format!("136{tag}{suffix}"))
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
    (customer_id, user_id, token)
}

#[allow(clippy::too_many_arguments)]
async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
    months_limit: Option<i32>,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, 'all', 'all', $4, false, $5)
         RETURNING id",
    )
    .bind(format!("M4-02-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .bind(months_limit)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_02_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_02_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST{suffix}{tag}"))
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
    let (status, _, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m4_02_after_sale 必须设置 B2B_TEST_DATABASE_URL（fail-closed，不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 售后一仓', false) RETURNING id",
    )
    .bind(format!("M4WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 售后二仓', false) RETURNING id",
    )
    .bind(format!("M4WH{tag}B"))
    .fetch_one(&pool)
    .await
    .expect("种二仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4售后分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 售后测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M4SKU{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 5200) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种箱");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 1000, 0, 3250)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");

    // 配送员（仅已完成任务的外键要求；本切片不使用配送员会话）。
    let courier_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user)
    .bind(format!("M4PS{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, '售后配送员', $2) RETURNING id",
    )
    .bind(courier_identity)
    .bind(format!("138{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员");

    let (customer_id, customer_user_id, customer_token) = seed_customer(&pool, tag, "a").await;
    let (other_customer_id, other_user_id, other_customer_token) =
        seed_customer(&pool, tag, "b").await;

    let full = add_staff(
        &pool,
        tag,
        "full",
        vec!["after_sale.view".to_owned(), "after_sale.manage".to_owned()],
        true,
        Vec::new(),
        None,
    )
    .await;
    let view_only = add_staff(
        &pool,
        tag,
        "view",
        vec!["after_sale.view".to_owned()],
        true,
        Vec::new(),
        None,
    )
    .await;
    let no_perm = add_staff(
        &pool,
        tag,
        "none",
        vec!["order.view".to_owned()],
        true,
        Vec::new(),
        None,
    )
    .await;
    let restricted = add_staff(
        &pool,
        tag,
        "restrict",
        vec!["after_sale.view".to_owned(), "after_sale.manage".to_owned()],
        false,
        vec![other_warehouse_id],
        None,
    )
    .await;
    let recent_only = add_staff(
        &pool,
        tag,
        "recent",
        vec!["after_sale.view".to_owned(), "after_sale.manage".to_owned()],
        true,
        Vec::new(),
        Some(1),
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let staff = staff_login(&router, &full).await;
    let view_only = staff_login(&router, &view_only).await;
    let no_perm = staff_login(&router, &no_perm).await;
    let restricted = staff_login(&router, &restricted).await;
    let recent_only = staff_login(&router, &recent_only).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_user_id,
        other_customer_id,
        other_user_id,
        other_customer_token,
        customer_token,
        sku_id,
        box_unit_id,
        courier_id,
        staff,
        view_only,
        no_perm,
        restricted,
        recent_only,
    }
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u127_u128_u130_u143_u186_after_sale_create_review_withdraw_reject() {
    let tag = format!("m402{}", run_suffix());
    let fx = fixture(&tag).await;
    let within = Utc::now() - chrono::Duration::days(1);
    let order = fx
        .seed_order("ok", "completed", Some(within), fx.customer_id)
        .await;
    let expired = fx
        .seed_order(
            "exp",
            "completed",
            Some(Utc::now() - chrono::Duration::days(8)),
            fx.customer_id,
        )
        .await;
    let not_signed = fx
        .seed_order("pre", "pending_print", None, fx.customer_id)
        .await;

    // U127：客户提交退货退款 2 箱 = 10400 分。
    let proof_file = fx.seed_private_file("proof", None).await;
    let body = json!({
        "kind": "return_refund",
        "reason": "破损",
        "description": "到货两箱破损",
        "proof_file_ids": [proof_file],
        "items": [{"order_item_id": order.order_item_id, "qty": 2, "refund_cent": 10400}]
    });
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("create-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交售后失败：{created}");
    assert_eq!(created["status"], "pending_review");
    assert_eq!(created["kind"], "return_refund");
    assert_eq!(created["initiated_by"], "customer");
    assert_eq!(created["initiated_channel"], "miniprogram");
    assert_eq!(created["is_complaint"], false);
    assert_eq!(created["items"][0]["qty"], 2);
    assert_eq!(created["items"][0]["refund_cent"], 10400);
    let after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();
    assert!(
        after_sale_no.starts_with("AS"),
        "单号前缀应为 AS：{after_sale_no}"
    );

    // 同键同参为 200 重放，同键不同参 409。
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("create-{tag}"),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replay}");
    assert_eq!(replay["after_sale_no"], after_sale_no);
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("create-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "换了原因",
            "items": [{"order_item_id": order.order_item_id, "qty": 2, "refund_cent": 10400}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键不同参应 409：{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // 审核前不占量、不退款、不回库；举证文件已归属。
    assert_eq!(fx.order_line_row(order.order_item_id).await, (0, 0));
    let file_owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(proof_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert_eq!(file_owner.0.as_deref(), Some("after_sale_proof"));
    assert!(file_owner.1.is_some());
    assert_eq!(fx.status_log_count(&after_sale_no).await, 1);

    // P1-1：绑定他人上传的私有文件必须 422，且原文件归属不变。
    let foreign_file = fx
        .seed_private_file("foreign", Some(fx.other_user_id))
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("foreign-file-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "引用他人文件",
            "proof_file_ids": [foreign_file],
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "绑定他人私有文件应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert!(
        body["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "proof_file_ids")),
        "details 应指出 proof_file_ids：{body}"
    );
    let foreign_owner: Option<String> =
        sqlx::query_scalar("SELECT owner_type FROM files WHERE id = $1")
            .bind(foreign_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读他人文件归属");
    assert_eq!(foreign_owner, None, "失败请求不得污染他人文件归属");

    // 客户列表 / 详情；跨客户 403。
    let (status, list) = get(
        &fx.router,
        "/api/v1/customers/me/after-sales?page=1&page_size=20",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的售后列表失败：{list}");
    assert_eq!(list["page"]["total"], 1);
    assert_eq!(list["items"][0]["after_sale_no"], after_sale_no);
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.other_customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨客户应 403：{body}");

    // U186：无权限/仅 view/受限仓。
    let (status, _) = get(&fx.router, "/api/v1/admin/after-sales", &fx.no_perm).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.no_perm,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓应 403");
    let (status, body) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.restricted,
        &format!("restricted-create-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "跨仓代客",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓代客发起应 403：{body}");
    let (status, admin_list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?status=pending_review&order_no={}",
            order.order_no
        ),
        &fx.view_only,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台列表失败：{admin_list}");
    assert_eq!(admin_list["page"]["total"], 1);

    // 仅 view 不可审核；客服审核通过 → awaiting_goods。
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/review"),
        &fx.view_only,
        &format!("review-view-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仅 view 审核应 403");
    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/review"),
        &fx.staff,
        &format!("review-ok-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核失败：{reviewed}");
    assert_eq!(reviewed["status"], "awaiting_goods");
    assert!(reviewed["reviewed_by"].is_i64());
    assert!(reviewed["reviewed_at"].is_string());
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/review"),
        &fx.staff,
        &format!("review-ok-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核幂等重放：{replay}");
    assert_eq!(replay["status"], "awaiting_goods");
    assert_eq!(fx.status_log_count(&after_sale_no).await, 2);

    // 审核通过后占用 2 箱/10400：再次申请 9 箱触发数量超限；申请 8 箱但金额超可退额触发金额超限。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("qty-over-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "超量",
            "items": [{"order_item_id": order.order_item_id, "qty": 9, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超量应 422：{body}"
    );
    assert_eq!(body["code"], "AFTER_SALE_QTY_EXCEEDS");
    assert!(body["details"].is_array());
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("amt-over-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "超额",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 41601}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超额应 422：{body}"
    );
    assert_eq!(body["code"], "AFTER_SALE_AMOUNT_EXCEEDS");

    // U130：仅退款审核通过直接 approved；撤回 / 驳回。
    let (status, created2) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("refund-only-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "仅退款",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 5200}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "仅退款提交失败：{created2}");
    let t2 = created2["after_sale_no"].as_str().expect("单号").to_owned();
    // 客户撤回待审核单 → cancelled；再次撤回 409。
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{t2}/withdraw"),
        &fx.customer_token,
        &format!("withdraw-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回应成功：{withdrawn}");
    assert_eq!(withdrawn["status"], "cancelled");
    assert!(withdrawn["cancelled_at"].is_string());
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{t2}/withdraw"),
        &fx.customer_token,
        &format!("withdraw-again-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复撤回应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "cancelled");
    assert!(body["allowed_actions"].is_array());

    // U130：仅退款审核通过 → approved（不进入待收货）。
    let (status, refund_only) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("refund-approve-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "仅退款通过",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 5200}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "仅退款提交失败：{refund_only}");
    let refund_only_no = refund_only["after_sale_no"]
        .as_str()
        .expect("单号")
        .to_owned();
    let (status, approved) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{refund_only_no}/review"),
        &fx.staff,
        &format!("refund-approve-review-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "仅退款审核失败：{approved}");
    assert_eq!(approved["status"], "approved");

    let (status, created3) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("reject-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "待驳回",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 5200}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交失败：{created3}");
    let t3 = created3["after_sale_no"].as_str().expect("单号").to_owned();
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{t3}/review"),
        &fx.staff,
        &format!("reject-no-reason-{tag}"),
        json!({"decision": "reject"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "驳回无理由应 422：{body}"
    );
    let (status, rejected) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{t3}/review"),
        &fx.staff,
        &format!("reject-ok-{tag}"),
        json!({"decision": "reject", "reject_reason": "材料不全"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "驳回失败：{rejected}");
    assert_eq!(rejected["status"], "rejected");
    assert_eq!(rejected["reject_reason"], "材料不全");

    // U129：超期客户 403；客服代客发起 201 并标记客诉代发起。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", expired.order_no),
        &fx.customer_token,
        &format!("expired-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "超期",
            "items": [{"order_item_id": expired.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "超期应 403：{body}");
    assert_eq!(body["code"], "AFTER_SALE_WINDOW_EXPIRED");
    let proxy_file = fx
        .seed_private_file("proxy-own", Some(fx.customer_user_id))
        .await;
    let (status, proxy) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", expired.order_no),
        &fx.staff,
        &format!("proxy-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "客诉补偿",
            "proof_file_ids": [proxy_file],
            "items": [{"order_item_id": expired.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "客服代客发起失败：{proxy}");
    let proxy_owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(proxy_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读代客举证归属");
    assert_eq!(proxy_owner.0.as_deref(), Some("after_sale_proof"));
    assert!(proxy_owner.1.is_some());
    assert_eq!(proxy["initiated_by"], "staff");
    assert_eq!(proxy["initiated_channel"], "admin");
    assert_eq!(proxy["is_complaint"], true);
    assert!(proxy["initiator_id"].is_i64());
    let (status, _) = get(
        &fx.router,
        &format!(
            "/api/v1/after-sales/{}",
            proxy["after_sale_no"].as_str().unwrap()
        ),
        &fx.restricted,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // P2-1：近 N 月范围外订单，客服代客发起同样 403。
    let old_order = fx
        .seed_order("old", "completed", Some(Utc::now()), fx.customer_id)
        .await;
    sqlx::query("UPDATE orders SET placed_at = now() - interval '2 months' WHERE id = $1")
        .bind(old_order.order_id)
        .execute(&fx.pool)
        .await
        .expect("改旧订单下单时间");
    let (status, body) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", old_order.order_no),
        &fx.recent_only,
        &format!("recent-proxy-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "超近 N 月",
            "items": [{"order_item_id": old_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "超近 N 月范围代客发起应 403：{body}"
    );

    // 未签收订单客户提交 → 409。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", not_signed.order_no),
        &fx.customer_token,
        &format!("pre-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "未签收",
            "items": [{"order_item_id": not_signed.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "未签收应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(body["current_status"], "pending_print");
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u181_concurrent_review_only_one_occupies_remaining_qty() {
    let tag = format!("m402c{}", run_suffix());
    let fx = fixture(&tag).await;
    let order = fx
        .seed_order("c", "completed", Some(Utc::now()), fx.customer_id)
        .await;

    // 审核前两张 6 箱的申请都允许提交（pending_review 不占量）；并发审核只能一单通过。
    let mut nos = Vec::new();
    for index in 0..2 {
        let (status, created) = post(
            &fx.router,
            &format!("/api/v1/orders/{}/after-sales", order.order_no),
            &fx.customer_token,
            &format!("c-create-{index}-{tag}"),
            json!({
                "kind": "return_refund",
                "reason": "并发",
                "items": [{"order_item_id": order.order_item_id, "qty": 6, "refund_cent": 12000}]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "提交失败：{created}");
        nos.push(created["after_sale_no"].as_str().unwrap().to_owned());
    }

    let mut set = JoinSet::new();
    for (index, after_sale_no) in nos.iter().cloned().enumerate() {
        let router = fx.router.clone();
        let token = fx.staff.clone();
        let key = format!("c-review-{index}-{tag}");
        set.spawn(async move {
            post(
                &router,
                &format!("/api/v1/after-sales/{after_sale_no}/review"),
                &token,
                &key,
                json!({"decision": "approve"}),
            )
            .await
        });
    }
    let mut ok = 0;
    let mut exceeded = 0;
    while let Some(joined) = set.join_next().await {
        let (status, body) = joined.expect("并发任务");
        if status == StatusCode::OK {
            ok += 1;
            assert_eq!(body["status"], "awaiting_goods");
        } else if status == StatusCode::UNPROCESSABLE_ENTITY {
            exceeded += 1;
            assert_eq!(
                body["code"], "AFTER_SALE_QTY_EXCEEDS",
                "失败应为数量超限：{body}"
            );
        } else {
            panic!("意外状态 {status}: {body}");
        }
    }
    assert_eq!((ok, exceeded), (1, 1), "并发审核只能成功一单");

    // 累计占用 = 6 箱 ≤ 原购 10 箱；订单行尚未退款/回库（M4-04 才执行）。
    let occupied_qty: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(i.qty), 0)::bigint
           FROM after_sale_items i JOIN after_sales a ON a.id = i.after_sale_id
          WHERE a.order_id = $1 AND a.status IN ('approved','awaiting_goods','refund_pending','refunding')",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读占用");
    assert_eq!(occupied_qty, 6);
    assert_eq!(fx.order_line_row(order.order_item_id).await, (0, 0));

    // 状态流水：成功单 2 条（submitted/awaiting_goods），失败单仅 1 条（失败整体回滚）。
    let counts: Vec<i64> = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM after_sale_status_logs l
           JOIN after_sales a ON a.id = l.after_sale_id
          WHERE a.after_sale_no = ANY($1)
          GROUP BY a.after_sale_no
          ORDER BY count(*)",
    )
    .bind(&nos)
    .fetch_all(&fx.pool)
    .await
    .expect("读状态流水");
    assert_eq!(counts, vec![1, 2]);
}

async fn get_raw(router: &Router, uri: &str, token: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes();
    (status, bytes.to_vec())
}

/// U144（M4-10）：举证文件 id 在详情/列表/后台列表可见，`GET /files/{id}` 按本人/员工权限鉴权。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u144_proof_files_visible_and_download_auth() {
    let tag = format!("m402pf{}", run_suffix());
    let fx = fixture(&tag).await;
    // 复评 P3：本用例断言真实落盘字节，缺少 FILE_STORAGE_DIR 时显式失败（不得静默 return 假通过）。
    let storage_dir = std::env::var("FILE_STORAGE_DIR")
        .expect("u144 举证下载用例需要 FILE_STORAGE_DIR（CI 在 M4-02 步骤注入）");
    let within = Utc::now() - chrono::Duration::days(1);
    let order = fx
        .seed_order("pf", "completed", Some(within), fx.customer_id)
        .await;

    // 真实落盘的私有举证文件（客户本人上传）。
    let storage_key = format!("upload/m402/{tag}.pdf");
    let bytes = format!("%PDF-1.4 m4-10 proof {tag}").into_bytes();
    let path = std::path::Path::new(&storage_dir).join(&storage_key);
    std::fs::create_dir_all(path.parent().expect("父目录")).expect("建存储目录");
    std::fs::write(&path, &bytes).expect("写举证文件");
    let proof_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', $2, $3, $4) RETURNING id",
    )
    .bind(&storage_key)
    .bind(bytes.len() as i64)
    .bind(format!("sha-{tag}"))
    .bind(fx.customer_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种私有文件");

    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("create-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "破损",
            "proof_file_ids": [proof_file],
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 5200}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交售后失败：{created}");
    assert_eq!(created["proof_file_ids"], json!([proof_file]));
    assert_eq!(
        created["allowed_actions"],
        json!(["withdraw_after_sale", "review_after_sale"]),
        "响应应带当前状态允许动作：{created}"
    );
    let after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();

    // 详情与列表都回读举证文件 id。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["proof_file_ids"], json!([proof_file]));
    let (status, mine) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/after-sales?order_no={}",
            order.order_no
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的售后失败：{mine}");
    assert_eq!(mine["items"][0]["proof_file_ids"], json!([proof_file]));
    let (status, admin) = get(
        &fx.router,
        &format!("/api/v1/admin/after-sales?order_no={}", order.order_no),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台售后列表失败：{admin}");
    assert_eq!(admin["items"][0]["proof_file_ids"], json!([proof_file]));

    let uri = format!("/api/v1/files/{proof_file}");

    // 本人客户：200，字节一致。
    let (status, body) = get_raw(&fx.router, &uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "本人下载举证应 200");
    assert_eq!(body, bytes, "下载内容应与上传一致");

    // 非本人客户：403。
    let (status, _) = get_raw(&fx.router, &uri, &fx.other_customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "其他客户下载应 403");

    // 有售后权限且范围命中的员工：200（view / manage 均可）。
    let (status, body) = get_raw(&fx.router, &uri, &fx.staff).await;
    assert_eq!(status, StatusCode::OK, "客服下载举证应 200");
    assert_eq!(body, bytes);
    let (status, _) = get_raw(&fx.router, &uri, &fx.view_only).await;
    assert_eq!(status, StatusCode::OK, "仅 after_sale.view 也应可下");

    // 无售后权限 / 仓库范围不命中 / 超出近 N 月：403。
    let (status, _) = get_raw(&fx.router, &uri, &fx.no_perm).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无售后权限员工应 403");
    let (status, _) = get_raw(&fx.router, &uri, &fx.restricted).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓员工应 403");

    // 跨售后 403：另一客户在自己售后单上的举证文件，本客户与无权限员工都不可下。
    let other_order = fx
        .seed_order("pf2", "completed", Some(within), fx.other_customer_id)
        .await;
    let other_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 16, $2, $3) RETURNING id",
    )
    .bind(format!("upload/m402/{tag}-other.pdf"))
    .bind(format!("sha-{tag}-other"))
    .bind(fx.other_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种另一售后的举证文件");
    let (status, other_created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", other_order.order_no),
        &fx.other_customer_token,
        &format!("create-other-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "另一客户售后",
            "proof_file_ids": [other_file],
            "items": [{"order_item_id": other_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "另一客户提交失败：{other_created}"
    );
    let other_uri = format!("/api/v1/files/{other_file}");
    let (status, _) = get_raw(&fx.router, &other_uri, &fx.customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨售后下载应 403");
    let (status, _) = get_raw(&fx.router, &other_uri, &fx.other_customer_token).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "另一客户文件未落盘时应 404（鉴权已过）"
    );
}

/// P1-3（M4-10）：`bind_proof_files` 为原子条件认领——并发抢同一举证文件只有一单成功。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn p1_3_concurrent_proof_claim_is_atomic() {
    let tag = format!("m402pc{}", run_suffix());
    let fx = fixture(&tag).await;
    let within = Utc::now() - chrono::Duration::days(1);
    let order_a = fx
        .seed_order("pca", "completed", Some(within), fx.customer_id)
        .await;
    let order_b = fx
        .seed_order("pcb", "completed", Some(within), fx.customer_id)
        .await;
    let proof_file = fx
        .seed_private_file("claim", Some(fx.customer_user_id))
        .await;

    let router_a = fx.router.clone();
    let router_b = fx.router.clone();
    let token_a = fx.customer_token.clone();
    let token_b = fx.customer_token.clone();
    let order_a_no = order_a.order_no.clone();
    let order_b_no = order_b.order_no.clone();
    let key_a = format!("claim-a-{tag}");
    let key_b = format!("claim-b-{tag}");
    let order_a_item = order_a.order_item_id;
    let order_b_item = order_b.order_item_id;

    let task_a = tokio::spawn(async move {
        post(
            &router_a,
            &format!("/api/v1/orders/{order_a_no}/after-sales"),
            &token_a,
            &key_a,
            json!({
                "kind": "refund_only",
                "reason": "并发认领 A",
                "proof_file_ids": [proof_file],
                "items": [{"order_item_id": order_a_item, "qty": 1, "refund_cent": 100}]
            }),
        )
        .await
    });
    let task_b = tokio::spawn(async move {
        post(
            &router_b,
            &format!("/api/v1/orders/{order_b_no}/after-sales"),
            &token_b,
            &key_b,
            json!({
                "kind": "refund_only",
                "reason": "并发认领 B",
                "proof_file_ids": [proof_file],
                "items": [{"order_item_id": order_b_item, "qty": 1, "refund_cent": 100}]
            }),
        )
        .await
    });
    let (status_a, body_a) = task_a.await.expect("任务 A");
    let (status_b, body_b) = task_b.await.expect("任务 B");
    let mut statuses = vec![status_a, status_b];
    statuses.sort();
    assert_eq!(
        statuses,
        vec![StatusCode::CREATED, StatusCode::UNPROCESSABLE_ENTITY],
        "并发认领应恰好一成一败：{body_a} / {body_b}"
    );
    let (winner_body, loser_body) = if status_a == StatusCode::CREATED {
        (body_a, body_b)
    } else {
        (body_b, body_a)
    };
    assert_eq!(loser_body["code"], "VALIDATION_FAILED");
    assert!(
        loser_body["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "proof_file_ids")),
        "败者应指出 proof_file_ids：{loser_body}"
    );
    let winner_no = winner_body["after_sale_no"].as_str().expect("胜者单号");
    let winner_id: i64 = sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
        .bind(winner_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读胜者售后 id");
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(proof_file)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert_eq!(owner.0.as_deref(), Some("after_sale_proof"));
    assert_eq!(owner.1, Some(winner_id), "文件必须归属胜者售后单");
    let loser_order_no = if status_a == StatusCode::CREATED {
        order_b.order_no.clone()
    } else {
        order_a.order_no.clone()
    };
    let loser_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM after_sales a JOIN orders o ON o.id = a.order_id WHERE o.order_no = $1",
    )
    .bind(&loser_order_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读败者售后行数");
    assert_eq!(loser_rows, 0, "败者售后单必须整体回滚");

    // 顺序抢占同一文件也必须 422，原归属不变。
    let third_order = fx
        .seed_order("pcc", "completed", Some(within), fx.customer_id)
        .await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", third_order.order_no),
        &fx.customer_token,
        &format!("claim-c-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "顺序抢占",
            "proof_file_ids": [proof_file],
            "items": [{"order_item_id": third_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已占用的举证文件应 422：{body}"
    );
    let owner_after: Option<i64> = sqlx::query_scalar("SELECT owner_id FROM files WHERE id = $1")
        .bind(proof_file)
        .fetch_one(&fx.pool)
        .await
        .expect("读文件归属");
    assert_eq!(owner_after, Some(winner_id), "原归属不得被覆盖");
}

/// P1-1（M4-10）：历史售后超过一页（>100 条）时，按订单号过滤仍返回目标订单全部售后（占用计算不被截断）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn p1_1_order_filter_survives_more_than_one_page_of_history() {
    let tag = format!("m402pg{}", run_suffix());
    let fx = fixture(&tag).await;
    let within = Utc::now() - chrono::Duration::days(1);
    let target = fx
        .seed_order("tgt", "completed", Some(within), fx.customer_id)
        .await;
    let history = fx
        .seed_order("his", "completed", Some(within), fx.customer_id)
        .await;

    // 目标订单 2 条售后（1 条处理中占用、1 条终态不占量）。
    let target_pending = fx
        .seed_after_sale_row("ptgt1", target.order_id, fx.customer_id, "approved")
        .await;
    let target_done = fx
        .seed_after_sale_row("ptgt2", target.order_id, fx.customer_id, "cancelled")
        .await;
    // 历史订单 105 条售后（超过单页上限 100）。
    sqlx::query(
        "INSERT INTO after_sales
           (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason, cancelled_at)
         SELECT 'AS2026' || $1 || '-' || g, $2, $3, 'refund_only', 'cancelled', 'customer', '历史占用', now()
           FROM generate_series(1, 105) AS g",
    )
    .bind(&tag)
    .bind(history.order_id)
    .bind(fx.customer_id)
    .execute(&fx.pool)
    .await
    .expect("种历史售后");

    // 不过滤时第一页只有 100 条且不保证含目标订单。
    let (status, first_page) = get(
        &fx.router,
        "/api/v1/customers/me/after-sales?page=1&page_size=100",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "全量列表失败：{first_page}");
    assert_eq!(first_page["page"]["total"], 107);
    assert_eq!(first_page["items"].as_array().map(Vec::len), Some(100));

    // 按订单过滤：返回目标订单的 2 条，total 同源为 2（不受第一页 100 条截断影响）。
    let (status, filtered) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/after-sales?order_no={}&page=1&page_size=100",
            target.order_no
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "按订单过滤失败：{filtered}");
    assert_eq!(filtered["page"]["total"], 2);
    let nos: Vec<&str> = filtered["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["after_sale_no"].as_str())
        .collect();
    assert_eq!(nos.len(), 2);
    assert!(nos.contains(&target_pending.as_str()));
    assert!(nos.contains(&target_done.as_str()));
    assert!(
        nos.iter().all(|no| !no.contains(&format!("{tag}-"))),
        "不得返回其他订单的售后：{nos:?}"
    );
    // 过滤 + 状态组合：只命中处理中的那 1 条（占用计算依据）。
    let (status, only_approved) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/after-sales?order_no={}&status=approved",
            target.order_no
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(only_approved["page"]["total"], 1);
    assert_eq!(
        only_approved["items"][0]["after_sale_no"],
        target_pending.as_str()
    );
}

/// 安全存量 P1：客户侧售后列表与详情不下发提成冲减额（恒为 null），员工/后台保持原值。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn customer_after_sale_hides_commission_reversal_cent() {
    let tag = format!("m402cr{}", run_suffix());
    let fx = fixture(&tag).await;
    let within = Utc::now() - chrono::Duration::days(1);
    let order = fx
        .seed_order("cr", "completed", Some(within), fx.customer_id)
        .await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("cr-create-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "破损",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交售后失败：{created}");
    let after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();
    assert!(
        created["items"][0]["commission_reversal_cent"].is_null(),
        "客户创建响应也不得下发提成冲减额：{created}"
    );
    // 写回非零提成冲减额快照（模拟退款成功后的真实值）。
    sqlx::query(
        "UPDATE after_sale_items SET commission_reversal_cent = 400
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&after_sale_no)
    .execute(&fx.pool)
    .await
    .expect("写回提成冲减");

    // 客户侧列表与详情：不下发（null）。
    let (status, mine) = get(
        &fx.router,
        "/api/v1/customers/me/after-sales?page=1&page_size=20",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户列表失败：{mine}");
    assert_eq!(mine["items"][0]["after_sale_no"], after_sale_no.as_str());
    assert!(
        mine["items"][0]["items"][0]["commission_reversal_cent"].is_null(),
        "客户列表不得下发提成冲减额：{mine}"
    );
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户详情失败：{detail}");
    assert!(
        detail["items"][0]["commission_reversal_cent"].is_null(),
        "客户详情不得下发提成冲减额：{detail}"
    );

    // 员工/后台列表与详情：保持原值。
    let (status, admin_list) = get(
        &fx.router,
        &format!("/api/v1/admin/after-sales?order_no={}", order.order_no),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台列表失败：{admin_list}");
    assert_eq!(
        admin_list["items"][0]["items"][0]["commission_reversal_cent"], 400,
        "后台列表必须保留提成冲减额：{admin_list}"
    );
    let (status, staff_detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "员工详情失败：{staff_detail}");
    assert_eq!(
        staff_detail["items"][0]["commission_reversal_cent"], 400,
        "员工详情必须保留提成冲减额：{staff_detail}"
    );
}

async fn upload_raw(router: &Router, token: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/files")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/pdf")
        .body(Body::from(bytes))
        .expect("构造上传请求");
    let (status, _, value) = send(router, request).await;
    (status, value)
}

/// 复评 B1（M4-10）：员工用自己会话上传的举证文件可用于代客发起（U129），
/// 归属售后单/客户；本人与有权限客服可下载，他人 403；无关员工认领 403/422。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u129_staff_uploaded_proof_is_claimable_and_downloadable() {
    let tag = format!("m402sp{}", run_suffix());
    let fx = fixture(&tag).await;
    assert!(
        std::env::var("FILE_STORAGE_DIR").is_ok(),
        "本用例断言真实上传/下载，需要 FILE_STORAGE_DIR"
    );
    let within = Utc::now() - chrono::Duration::days(1);

    let uploader_login = add_staff(
        &fx.pool,
        &tag,
        "upl",
        vec![
            "file.upload".to_owned(),
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
        ],
        true,
        Vec::new(),
        None,
    )
    .await;
    let uploader = staff_login(&fx.router, &uploader_login).await;
    let other_manager_login = add_staff(
        &fx.pool,
        &tag,
        "mgr2",
        vec![
            "file.upload".to_owned(),
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
        ],
        true,
        Vec::new(),
        None,
    )
    .await;
    let other_manager = staff_login(&fx.router, &other_manager_login).await;

    // 员工 A 用自己的会话上传举证文件。
    let bytes = format!("%PDF-1.4 staff proof {tag}").into_bytes();
    let (status, uploaded) = upload_raw(&fx.router, &uploader, bytes.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "员工上传举证失败：{uploaded}");
    let file_id = uploaded["id"].as_i64().expect("文件 id");

    // 代客发起（未显式传 is_complaint → 缺省客诉代发起 true）。
    let order = fx
        .seed_order("sp", "completed", Some(within), fx.customer_id)
        .await;
    let (status, created) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &uploader,
        &format!("proxy-staff-proof-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "客诉：包装破损",
            "proof_file_ids": [file_id],
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 5200}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "员工代客发起应 201：{created}");
    assert_eq!(created["initiated_by"], "staff");
    assert_eq!(created["initiated_channel"], "admin");
    assert_eq!(created["is_complaint"], true, "缺省应为客诉代发起");
    assert_eq!(created["proof_file_ids"], json!([file_id]));
    let after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();

    // 文件归属售后单，售后单单归属 acting customer。
    let owner: (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT owner_type, owner_id FROM files WHERE id = $1")
            .bind(file_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读文件归属");
    assert_eq!(owner.0.as_deref(), Some("after_sale_proof"));
    let after_sale_id: i64 =
        sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
            .bind(&after_sale_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后 id");
    assert_eq!(owner.1, Some(after_sale_id));
    let owner_customer: i64 =
        sqlx::query_scalar("SELECT customer_id FROM after_sales WHERE id = $1")
            .bind(after_sale_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后客户");
    assert_eq!(owner_customer, fx.customer_id, "客诉单归属 acting customer");

    // 详情回显 proof_file_ids。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &uploader,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["proof_file_ids"], json!([file_id]));

    // 下载：上传员工本人、有权限客服（manage/view）可下；无权限员工与客户（非本人）403。
    let uri = format!("/api/v1/files/{file_id}");
    let (status, body) = get_raw(&fx.router, &uri, &uploader).await;
    assert_eq!(status, StatusCode::OK, "上传员工下载应 200");
    assert_eq!(body, bytes, "下载内容应与上传一致");
    let (status, _) = get_raw(&fx.router, &uri, &other_manager).await;
    assert_eq!(status, StatusCode::OK, "有权限客服应可下载");
    let (status, _) = get_raw(&fx.router, &uri, &fx.view_only).await;
    assert_eq!(status, StatusCode::OK, "仅 after_sale.view 客服应可下载");
    let (status, _) = get_raw(&fx.router, &uri, &fx.no_perm).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无售后权限员工应 403");
    let (status, _) = get_raw(&fx.router, &uri, &fx.other_customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "非本人客户应 403");

    // 显式 is_complaint=false / true：客诉标记按请求落库（不是空操作）。
    let plain_order = fx
        .seed_order("sp2", "completed", Some(within), fx.customer_id)
        .await;
    let (status, plain) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", plain_order.order_no),
        &uploader,
        &format!("proxy-plain-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "协商补偿",
            "is_complaint": false,
            "items": [{"order_item_id": plain_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "代客发起失败：{plain}");
    assert_eq!(plain["is_complaint"], false, "显式 false 必须落库为 false");
    let complaint_order = fx
        .seed_order("sp3", "completed", Some(within), fx.customer_id)
        .await;
    let (status, complaint) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", complaint_order.order_no),
        &uploader,
        &format!("proxy-complaint-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "客诉",
            "is_complaint": true,
            "items": [{"order_item_id": complaint_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "代客发起失败：{complaint}");
    assert_eq!(complaint["is_complaint"], true, "显式 true 必须落库为 true");

    // 反例：员工 B 自己上传的文件，不得由无关员工（即使同权限同范围）认领 → 422；
    // 无 after_sale.manage 的员工代客发起 → 403。
    let stray_bytes = format!("%PDF-1.4 stray proof {tag}").into_bytes();
    let (status, stray) = upload_raw(&fx.router, &other_manager, stray_bytes).await;
    assert_eq!(status, StatusCode::CREATED, "无关员工上传失败：{stray}");
    let stray_id = stray["id"].as_i64().expect("文件 id");
    let claim_order = fx
        .seed_order("sp4", "completed", Some(within), fx.customer_id)
        .await;
    let (status, denied) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", claim_order.order_no),
        &uploader,
        &format!("proxy-stray-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "引用他人文件",
            "proof_file_ids": [stray_id],
            "items": [{"order_item_id": claim_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "无关员工认领他人上传的文件应 422：{denied}"
    );
    assert!(
        denied["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "proof_file_ids")),
        "details 应指出 proof_file_ids：{denied}"
    );
    let stray_owner: Option<i64> = sqlx::query_scalar("SELECT owner_id FROM files WHERE id = $1")
        .bind(stray_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读无关文件归属");
    assert_eq!(stray_owner, None, "认领失败的请求不得污染文件归属");

    let (status, forbidden) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", claim_order.order_no),
        &fx.no_perm,
        &format!("proxy-noperm-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "无权限代客发起",
            "items": [{"order_item_id": claim_order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
        &[("x-acting-customer-id", fx.customer_id.to_string())],
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 after_sale.manage 的员工代客发起应 403：{forbidden}"
    );
}

/// M4-10 复评（方案 A）：0 元售后提交直接 422（字段 `items[0].refund_cent`）且不落库、不进 `refund_pending`；
/// 1 分售后可走完 审核 → 收货 → 发起退款；客户 `is_complaint=true` → 422（字段 `is_complaint`）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn b1_zero_refund_is_422_and_one_cent_completes_review_receive_refund() {
    let tag = format!("m402z{}", run_suffix());
    let fx = fixture(&tag).await;
    let within = Utc::now() - chrono::Duration::days(1);
    let order = fx
        .seed_order("z", "completed", Some(within), fx.customer_id)
        .await;
    // COD 已代收 520 元，退款基数远大于 1 分。
    sqlx::query("UPDATE orders SET collected_cent = 52000 WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("改已代收金额");
    // 原销售出库成本快照（3.25 元/瓶），1 分售后收货才可「完好回库」而非破损转人工。
    let outbound_id: i64 = sqlx::query_scalar(
        "INSERT INTO outbounds
           (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_at)
         VALUES ($1, $2, $3, 'sale', 'confirmed', 390, now())
         RETURNING id",
    )
    .bind(format!("CK2026{tag}z"))
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种销售出库单");
    sqlx::query(
        "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
         VALUES ($1, $2, 120, 3.25, 390)",
    )
    .bind(outbound_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种销售出库明细");

    // 1) 0 元提交 → 422，details 指向 items[0].refund_cent，不落售后单与退款单。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("zero-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "0 元边界",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 0}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "0 元售后应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert!(
        body["details"].as_array().is_some_and(|items| items
            .iter()
            .any(|item| item["field"] == "items[0].refund_cent")),
        "details 应指出 items[0].refund_cent：{body}"
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM after_sales WHERE order_id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读售后行数");
    assert_eq!(rows, 0, "0 元提交不得落售后单（更不能进入 refund_pending）");
    let refund_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM refunds WHERE order_id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读退款单数");
    assert_eq!(refund_rows, 0, "0 元提交不得产生退款单");

    // 2) 客户传 is_complaint=true → 422（字段 is_complaint），同样不落库。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("complaint-{tag}"),
        json!({
            "kind": "refund_only",
            "reason": "客户冒充客诉",
            "is_complaint": true,
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 100}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "客户传 is_complaint=true 应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert!(
        body["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "is_complaint")),
        "details 应指出 is_complaint：{body}"
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM after_sales WHERE order_id = $1")
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读售后行数");
    assert_eq!(rows, 0, "is_complaint 非法提交不得落售后单");

    // 3) 1 分售后 → pending_review → 审核 → awaiting_goods → 收货 → refund_pending → 线下发起退款。
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order.order_no),
        &fx.customer_token,
        &format!("one-cent-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "1 分边界",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 1}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "1 分售后应可提交：{created}");
    assert_eq!(created["status"], "pending_review");
    assert_eq!(created["items"][0]["refund_cent"], 1);
    let after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();

    let flow_login = add_staff(
        &fx.pool,
        &tag,
        "flow",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
            "refund.execute".to_owned(),
        ],
        true,
        Vec::new(),
        None,
    )
    .await;
    let flow = staff_login(&fx.router, &flow_login).await;

    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/review"),
        &flow,
        &format!("one-cent-review-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "1 分售后审核应成功：{reviewed}");
    assert_eq!(reviewed["status"], "awaiting_goods");

    let (status, received) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/receive"),
        &flow,
        &format!("one-cent-receive-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "完好回库 1 箱",
            "items": [{
                "order_item_id": order.order_item_id,
                "received_qty": 1,
                "restock_qty": 1,
                "damage_qty": 0
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "1 分售后收货应成功：{received}");
    assert_eq!(received["status"], "refund_pending");

    let voucher = fx.seed_private_file("one-cent-voucher", None).await;
    let (status, refund) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &flow,
        &format!("one-cent-refund-{tag}"),
        json!({
            "channel": "offline",
            "refund_person": "客服",
            "payee": "丁老板",
            "voucher_file_id": voucher,
            "remark": "1 分退款"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "1 分售后退款应可发起：{refund}");
    assert_eq!(refund["amount_cent"], 1);
    assert_eq!(refund["channel"], "offline");
    assert_eq!(refund["status"], "pending");
    assert!(
        refund["refund_no"]
            .as_str()
            .is_some_and(|no| no.starts_with("TK")),
        "退款单号应以 TK 开头：{refund}"
    );

    let after_sale_status: String =
        sqlx::query_scalar("SELECT status FROM after_sales WHERE after_sale_no = $1")
            .bind(&after_sale_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后状态");
    assert_eq!(
        after_sale_status, "refunding",
        "发起退款后售后单应进入 refunding"
    );
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &flow,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        detail["refund"]["amount_cent"], 1,
        "详情退款摘要应为 1 分：{detail}"
    );
    assert_eq!(detail["refund"]["refund_no"], refund["refund_no"]);
}

#[allow(clippy::too_many_arguments)]
async fn add_staff_scoped(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    salesperson_scope: &str,
    customer_scope: &str,
) -> i64 {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', $2, $3, $4, false, NULL)
         RETURNING id",
    )
    .bind(format!("M4-02-scope-{suffix}-{tag}"))
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种范围权限组");
    let login_name = format!("m4_02_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_02_scope_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种范围员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4SC{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种范围员工身份");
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
    .expect("种范围员工凭据");
    identity_id
}

async fn count_after_sale_denied(pool: &PgPool, actor_identity: &str, permission: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'access.denied'
            AND actor_identity = $1
            AND after_data->>'permission_code' = $2",
    )
    .bind(actor_identity)
    .bind(permission)
    .fetch_one(pool)
    .await
    .expect("统计售后越权审计")
}

/// 第三轮质量返工：售后发起/详情/审核统一走共享四维范围（含 `salesperson_scope`
/// 与订单快照 `orders.salesperson_id`）；`customer_scope=all + salesperson_scope=self`
/// 跨业务员与快照不一致均拒绝，本人/`all` 正向可用。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn after_sale_scope_salesperson_and_order_snapshot() {
    let tag = format!("m402sp{}", run_suffix());
    let fx = fixture(&tag).await;
    let owner_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_owner_{tag}"))
        .fetch_one(&fx.pool)
        .await
        .expect("种归属业务员用户");
    let owner_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'salesperson', $2) RETURNING id",
    )
    .bind(owner_user)
    .bind(format!("M4OWN{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种归属业务员身份");

    // self 组：customer_scope=all + salesperson_scope=self（复现 PoC）。
    let _self_identity = add_staff_scoped(
        &fx.pool,
        &tag,
        "self",
        vec!["after_sale.view".to_owned(), "after_sale.manage".to_owned()],
        "self",
        "all",
    )
    .await;
    // 上面 helper 内部的登录缓存占位不参与断言；这里直接查询真实身份并登录。
    let self_login = format!("m4_02_self_{tag}");
    let self_token = staff_login(&fx.router, &self_login).await;
    let self_identity: i64 = sqlx::query_scalar(
        "SELECT sc.identity_id FROM staff_credentials sc WHERE sc.login_name = $1",
    )
    .bind(&self_login)
    .fetch_one(&fx.pool)
    .await
    .expect("读 self 员工身份");
    let self_actor = format!("staff:M4SCself{tag}");
    let manage_denied_before =
        count_after_sale_denied(&fx.pool, &self_actor, "after_sale.manage").await;
    let view_denied_before =
        count_after_sale_denied(&fx.pool, &self_actor, "after_sale.view").await;

    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(owner_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属他人业务员");
    let order_other = fx
        .seed_order("so", "completed", Some(Utc::now()), fx.customer_id)
        .await;
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(owner_identity)
        .bind(order_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属他人业务员");

    let create_body = |order_item_id: i64| {
        json!({
            "kind": "refund_only",
            "reason": "范围回归",
            "items": [{"order_item_id": order_item_id, "qty": 1, "refund_cent": 100}]
        })
    };
    let acting = [("x-acting-customer-id", fx.customer_id.to_string())];

    // 1) 跨业务员发起：customer_scope=all + salesperson_scope=self → 403。
    let (status, body) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order_other.order_no),
        &self_token,
        &format!("scope-create-cross-{tag}"),
        create_body(order_other.order_item_id),
        &acting,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "跨业务员代客发起应 403：{body}"
    );

    // 2) 跨业务员详情/审核：客户归属与快照均他人 → 403。
    let cross_row = fx
        .seed_after_sale_row(
            "scross",
            order_other.order_id,
            fx.customer_id,
            "pending_review",
        )
        .await;
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{cross_row}"),
        &self_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "跨业务员售后详情应 403：{body}"
    );
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{cross_row}/review"),
        &self_token,
        &format!("scope-review-cross-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "跨业务员售后审核应 403：{body}"
    );
    assert_eq!(
        count_after_sale_denied(&fx.pool, &self_actor, "after_sale.manage").await,
        manage_denied_before + 2,
        "跨业务员发起与审核 403 各写 1 条 access.denied(after_sale.manage)"
    );
    assert_eq!(
        count_after_sale_denied(&fx.pool, &self_actor, "after_sale.view").await,
        view_denied_before + 1,
        "跨业务员详情 403 写 1 条 access.denied(after_sale.view)"
    );

    // 2b) all+self 跨业务员后台列表为空；all 范围列表可见。
    let (status, scoped_list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?order_no={}",
            order_other.order_no
        ),
        &self_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "列表请求应 200：{scoped_list}");
    assert_eq!(
        scoped_list["page"]["total"], 0,
        "customer_scope=all + salesperson_scope=self 跨业务员列表应为空：{scoped_list}"
    );
    let (status, all_list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?order_no={}",
            order_other.order_no
        ),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "all 范围列表应 200：{all_list}");
    assert_eq!(
        all_list["page"]["total"], 1,
        "salesperson_scope=all 应看到跨业务员售后：{all_list}"
    );

    // 3) 客户归属 self 但订单快照仍归属他人：发起/详情/审核均须 403（读取 order_salesperson_id）。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(self_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属 self");
    let (status, body) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order_other.order_no),
        &self_token,
        &format!("scope-create-snap-{tag}"),
        create_body(order_other.order_item_id),
        &acting,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "订单快照归属他人时代客发起应 403：{body}"
    );
    let (status, body) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{cross_row}"),
        &self_token,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "订单快照归属他人时售后详情应 403：{body}"
    );
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{cross_row}/review"),
        &self_token,
        &format!("scope-review-snap-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "订单快照归属他人时售后审核应 403：{body}"
    );
    assert_eq!(
        count_after_sale_denied(&fx.pool, &self_actor, "after_sale.manage").await,
        manage_denied_before + 4,
        "快照不匹配时发起/审核 403 各写 1 条审计（累计跨业务员 2 次 + 快照 2 次）"
    );
    assert_eq!(
        count_after_sale_denied(&fx.pool, &self_actor, "after_sale.view").await,
        view_denied_before + 2,
        "快照不匹配时详情 403 写 1 条审计"
    );
    let (status, snap_list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?order_no={}",
            order_other.order_no
        ),
        &self_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{snap_list}");
    assert_eq!(
        snap_list["page"]["total"], 0,
        "客户归属 self 但订单快照他人时列表也应排除：{snap_list}"
    );

    // 3b) own+self 划转快照：客户当前归属 ownself，但订单快照仍 owner → 列表排除。
    let _ownself_identity = add_staff_scoped(
        &fx.pool,
        &tag,
        "ownself",
        vec!["after_sale.view".to_owned(), "after_sale.manage".to_owned()],
        "self",
        "own",
    )
    .await;
    let ownself_login = format!("m4_02_ownself_{tag}");
    let ownself_token = staff_login(&fx.router, &ownself_login).await;
    let ownself_identity: i64 = sqlx::query_scalar(
        "SELECT sc.identity_id FROM staff_credentials sc WHERE sc.login_name = $1",
    )
    .bind(&ownself_login)
    .fetch_one(&fx.pool)
    .await
    .expect("读 ownself 员工身份");
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(ownself_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户当前归属 ownself");
    let (status, ownself_list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?order_no={}",
            order_other.order_no
        ),
        &ownself_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ownself_list}");
    assert_eq!(
        ownself_list["page"]["total"], 0,
        "own+self 客户划转后历史快照订单售后不得出现在列表：{ownself_list}"
    );
    // 恢复客户归属 self，供后续正向用例。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(self_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("恢复客户归属 self");

    // 3c) 列表拿到 file_id 后越范围下载售后举证必须 403。
    let cross_id: i64 = sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
        .bind(&cross_row)
        .fetch_one(&fx.pool)
        .await
        .expect("读售后单 id");
    let proof_file: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256,
                            owner_type, owner_id, created_by)
         VALUES ($1, 'private', 'application/pdf', 32, $2, 'after_sale_proof', $3, $4)
         RETURNING id",
    )
    .bind(format!("upload/m402/{tag}-proof.pdf"))
    .bind(format!("sha-{tag}-proof"))
    .bind(cross_id)
    .bind(fx.customer_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种售后举证文件");
    let (status, all_with_file) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?order_no={}",
            order_other.order_no
        ),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{all_with_file}");
    let file_id = all_with_file["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["after_sale_no"] == cross_row.as_str())
        .and_then(|item| item["proof_file_ids"].as_array())
        .and_then(|ids| ids.first())
        .and_then(Value::as_i64)
        .expect("列表应返回举证 file_id");
    assert_eq!(file_id, proof_file);
    let (status, download_body) =
        get_raw(&fx.router, &format!("/api/v1/files/{file_id}"), &self_token).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "列表拿到 file_id 后代客越范围下载举证应 403：{}",
        String::from_utf8_lossy(&download_body)
    );

    // 4) 正向本人：客户归属与订单快照均为 self → 发起 201、详情 200、审核 200。
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(self_identity)
        .bind(order_other.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属 self");
    let (status, created) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order_other.order_no),
        &self_token,
        &format!("scope-create-self-{tag}"),
        create_body(order_other.order_item_id),
        &acting,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "本人范围发起应 201：{created}");
    let self_after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{self_after_sale_no}"),
        &self_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "本人范围详情应 200：{detail}");
    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{self_after_sale_no}/review"),
        &self_token,
        &format!("scope-review-self-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "本人范围审核应 200：{reviewed}");
    let (status, self_list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/after-sales?order_no={}",
            order_other.order_no
        ),
        &self_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "本人范围列表应 200：{self_list}");
    assert!(
        self_list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["after_sale_no"] == self_after_sale_no.as_str()),
        "本人范围列表应包含本人快照售后单：{self_list}"
    );

    // 5) 正向 all：salesperson_scope=all + customer_scope=all 可代客发起/详情/审核他人快照订单。
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(owner_identity)
        .bind(fx.customer_id)
        .execute(&fx.pool)
        .await
        .expect("客户归属 owner");
    let order_all = fx
        .seed_order("sa", "completed", Some(Utc::now()), fx.customer_id)
        .await;
    sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
        .bind(owner_identity)
        .bind(order_all.order_id)
        .execute(&fx.pool)
        .await
        .expect("订单快照归属 owner");
    let (status, created) = post_with_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order_all.order_no),
        &fx.staff,
        &format!("scope-create-all-{tag}"),
        create_body(order_all.order_item_id),
        &acting,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "all 范围代客发起应 201：{created}"
    );
    let all_after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{all_after_sale_no}"),
        &fx.staff,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "all 范围详情应 200：{detail}");
    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{all_after_sale_no}/review"),
        &fx.staff,
        &format!("scope-review-all-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "all 范围审核应 200：{reviewed}");
}
