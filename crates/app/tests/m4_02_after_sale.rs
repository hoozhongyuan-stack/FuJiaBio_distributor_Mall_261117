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
    let (_other_customer_id, other_user_id, other_customer_token) =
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

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        customer_id,
        customer_user_id,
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
    })
}

#[tokio::test]
async fn u127_u128_u130_u143_u186_after_sale_create_review_withdraw_reject() {
    let tag = format!("m402{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
async fn u181_concurrent_review_only_one_occupies_remaining_qty() {
    let tag = format!("m402c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
