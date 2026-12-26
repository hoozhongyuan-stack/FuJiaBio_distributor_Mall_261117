//! M4-04 退款执行（真实数据库，U132/U133/U134/U136/U140–U142/U145）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_04_refund_execution -- --include-ignored --nocapture
//! ```
//! 必须设置 `B2B_TEST_DATABASE_URL`；未设置直接 panic（fail-closed，不得静默跳过）。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::payment::{LocalGateway, LocalGatewayConfig};
use b2b_adapters::pg::PgAdapter;
use b2b_core::auth::{hash_password, session_token_hash};
use b2b_core::ports::{BoxFuture, PaymentGateway};
use b2b_core::{
    AppError, ChannelNotification, ChannelNotificationHeaders, ChannelQueryResult,
    ChannelRefundNotification, ChannelRefundResult, ChannelRefundState, PrepayParams,
    PrepayRequest, RefundRequest, ShopTimeZone,
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tower::ServiceExt;

const PASSWORD: &str = "M4-04-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    state: b2b_app::AppState,
    router: Router,
    gateway: LocalGateway,
    warehouse_id: i64,
    customer_id: i64,
    customer_token: String,
    sku_id: i64,
    box_unit_id: i64,
    courier_id: i64,
    /// refund.execute，全部仓库。
    finance: String,
    finance_user_id: i64,
    /// refund.execute，仅可见另一个仓库。
    restricted: String,
    /// 仅 order.view。
    no_perm: String,
    /// print.execute + outbound.confirm + order.view（U138 打印/出库负例用）。
    ops: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

struct SeededRefundInput<'a> {
    kind: &'a str,
    status: &'a str,
    mismatch: bool,
    received_qty: i64,
    restock_qty: i64,
    damage_qty: i64,
    qty: i64,
    refund_cent: i64,
}

impl Fixture {
    #[allow(clippy::too_many_arguments)]
    async fn seed_order(
        &self,
        suffix: &str,
        payment_method: &str,
        goods_amount_cent: i64,
        discount_cent: i64,
        paid_cent: i64,
        collected_cent: i64,
        with_coupon: bool,
    ) -> (SeededOrder, Option<i64>) {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let payable_cent = goods_amount_cent - discount_cent;
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, $3, $4, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .bind(goods_amount_cent)
        .bind(payable_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, discount_cent, payable_cent,
                paid_cent, collected_cent, receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3,
                     (SELECT user_id FROM identities WHERE id =
                        (SELECT identity_id FROM customers WHERE id = $3)),
                     'self', $4, $5, 'completed', $6, $7, $8, $9, $10,
                     '丁老板', '13900004444', '上海市浦东新区 M4 路 4 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .bind(payment_method)
        .bind(goods_amount_cent)
        .bind(discount_cent)
        .bind(payable_cent)
        .bind(paid_cent)
        .bind(collected_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, discount_share_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M4 退款测试品', '500ml×12', '箱', 12, 10, 120,
                     5200, 'base', $4, $5, $6, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .bind(goods_amount_cent)
        .bind(discount_cent)
        .bind(payable_cent)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");

        if payment_method == "online" {
            sqlx::query(
                "INSERT INTO payments
                   (payment_no, order_id, channel, amount_cent, status, out_trade_no,
                    transaction_id, paid_at)
                 VALUES ($1, $2, 'wechat', $3, 'succeeded', $4, $5, now())",
            )
            .bind(format!("ZF2026{suffix}"))
            .bind(order_id)
            .bind(payable_cent)
            .bind(format!("B2BZF2026{suffix}"))
            .bind(format!("WXTX{suffix}"))
            .execute(&self.pool)
            .await
            .expect("种成功支付单");
        }

        let coupon_instance = if with_coupon {
            let coupon_id: i64 = sqlx::query_scalar(
                "INSERT INTO coupons
                   (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
                    per_user_limit, valid_from, valid_to, status)
                 VALUES ($1, 'no_threshold', $2, 0, 10, 9, 1, 1,
                         now() - interval '1 day', now() + interval '10 days', 'active')
                 RETURNING id",
            )
            .bind(format!("M4退款券{suffix}"))
            .bind(discount_cent)
            .fetch_one(&self.pool)
            .await
            .expect("种券");
            let instance_id: i64 = sqlx::query_scalar(
                "INSERT INTO coupon_instances
                   (coupon_id, customer_id, status, source, claimed_at, expires_at,
                    used_order_id, used_at)
                 VALUES ($1, $2, 'used', 'self', now() - interval '1 day',
                         now() + interval '10 days', $3, now())
                 RETURNING id",
            )
            .bind(coupon_id)
            .bind(self.customer_id)
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("种券实例");
            sqlx::query(
                "INSERT INTO order_coupons
                   (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
                 VALUES ($1, $2, $3, $4, $4, 1)",
            )
            .bind(order_id)
            .bind(instance_id)
            .bind(coupon_id)
            .bind(discount_cent)
            .execute(&self.pool)
            .await
            .expect("种订单券");
            Some(instance_id)
        } else {
            None
        };

        (
            SeededOrder {
                order_no,
                order_id,
                order_item_id,
            },
            coupon_instance,
        )
    }

    async fn seed_after_sale(
        &self,
        order: &SeededOrder,
        suffix: &str,
        input: SeededRefundInput<'_>,
    ) -> String {
        let after_sale_no = format!("AS2026{}{suffix}", self.tag);
        let after_sale_id: i64 = sqlx::query_scalar(
            "INSERT INTO after_sales
               (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason,
                reviewed_by, reviewed_at, warehouse_id, received_by, received_at,
                received_mismatch)
             VALUES ($1, $2, $3, $4, $5, 'customer', '退货退款', $6, now(), $7, $6, now(), $8)
             RETURNING id",
        )
        .bind(&after_sale_no)
        .bind(order.order_id)
        .bind(self.customer_id)
        .bind(input.kind)
        .bind(input.status)
        .bind(self.finance_user_id)
        .bind(self.warehouse_id)
        .bind(input.mismatch)
        .fetch_one(&self.pool)
        .await
        .expect("种售后单");
        sqlx::query(
            "INSERT INTO after_sale_items
               (after_sale_id, order_item_id, qty, refund_cent, received_qty, restock_qty,
                damage_qty, restock_unit_cost, restock_value)
             VALUES ($1, $2, $3, $4, $5, $6, $7,
                     CASE WHEN $6 > 0 THEN 0::numeric ELSE NULL END, 0)",
        )
        .bind(after_sale_id)
        .bind(order.order_item_id)
        .bind(input.qty)
        .bind(input.refund_cent)
        .bind(input.received_qty)
        .bind(input.restock_qty)
        .bind(input.damage_qty)
        .execute(&self.pool)
        .await
        .expect("种售后明细");
        after_sale_no
    }

    async fn seed_voucher_file(&self, created_by: Option<i64>) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
             VALUES ($1, 'private', 'application/pdf', 128, $2, $3)
             RETURNING id",
        )
        .bind(format!(
            "m4-04/{}/{}",
            self.tag,
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ))
        .bind("b".repeat(64))
        .bind(created_by)
        .fetch_one(&self.pool)
        .await
        .expect("种凭证文件")
    }

    async fn refund_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM refunds WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读退款单数")
    }

    async fn after_sale_count(&self, order_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM after_sales WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读售后单数")
    }

    async fn after_sale_status(&self, after_sale_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM after_sales WHERE after_sale_no = $1")
            .bind(after_sale_no)
            .fetch_one(&self.pool)
            .await
            .expect("读售后状态")
    }

    async fn order_finance(&self, order_id: i64) -> (String, i64, i64) {
        sqlx::query_as("SELECT status, refunded_cent, paid_cent FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&self.pool)
            .await
            .expect("读订单退款额")
    }

    async fn line_finance(&self, order_item_id: i64) -> (i64, i64) {
        sqlx::query_as("SELECT returned_qty, refunded_cent FROM order_items WHERE id = $1")
            .bind(order_item_id)
            .fetch_one(&self.pool)
            .await
            .expect("读订单行退款退货")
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

async fn post_with_idem(
    router: &Router,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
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
    post_with_idem(router, uri, token, Some(key), body).await
}

async fn post_with_idem_headers(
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

async fn seed_customer(pool: &PgPool, tag: &str) -> (i64, String) {
    let token = format!("m4-04-{tag}-customer");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m4_04_customer_{tag}"))
            .bind(format!("136{tag}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4KH04{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("M4退款客户{tag}"))
    .bind(format!("136{tag}"))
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
    .bind(format!("M4-04-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_04_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_04_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST04{suffix}{tag}"))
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

#[allow(clippy::too_many_arguments)]
async fn add_staff_scoped(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    all_warehouses: bool,
    warehouse_ids: Vec<i64>,
    salesperson_scope: &str,
    customer_scope: &str,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, $4, $5, $6, false, NULL)
         RETURNING id",
    )
    .bind(format!("M4-04-scope-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(salesperson_scope)
    .bind(customer_scope)
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种范围权限组");
    let login_name = format!("m4_04_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_04_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4FS{suffix}{tag}"))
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

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!(
            "m4_04_refund_execution 必须设置 B2B_TEST_DATABASE_URL（fail-closed，不得静默跳过）"
        ),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 退款一仓', false) RETURNING id",
    )
    .bind(format!("M4W4{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 退款二仓', false) RETURNING id",
    )
    .bind(format!("M4W4{tag}B"))
    .fetch_one(&pool)
    .await
    .expect("种二仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4退款分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 退款测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4P4{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M4S4{tag}"))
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
    let (customer_id, customer_token) = seed_customer(&pool, tag).await;
    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_04_fixcourier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("M4FX04{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, 'M4退款配送员', $2) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(format!("139{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员档案");

    let (finance_login, finance_user_id) = add_staff(
        &pool,
        tag,
        "fin",
        vec!["refund.execute".to_owned(), "order.view".to_owned()],
        true,
        Vec::new(),
    )
    .await;
    let (restricted_login, _) = add_staff(
        &pool,
        tag,
        "restrict",
        vec!["refund.execute".to_owned()],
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
    let (ops_login, _) = add_staff(
        &pool,
        tag,
        "ops",
        vec![
            "print.execute".to_owned(),
            "outbound.confirm".to_owned(),
            "order.view".to_owned(),
        ],
        true,
        Vec::new(),
    )
    .await;

    let gateway = LocalGateway::new(LocalGatewayConfig::development_default());
    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    )
    .with_payment_gateway(Arc::new(LocalGateway::new(
        LocalGatewayConfig::development_default(),
    )));
    let router = b2b_app::build_router(state.clone());
    let finance = staff_login(&router, &finance_login).await;
    let restricted = staff_login(&router, &restricted_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;
    let ops = staff_login(&router, &ops_login).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        state,
        router,
        gateway,
        warehouse_id,
        customer_id,
        customer_token,
        sku_id,
        box_unit_id,
        courier_id,
        finance,
        finance_user_id,
        restricted,
        no_perm,
        ops,
    }
}

/// 验收补片（U135/U137/U185）的 fail-closed 夹具：缺 `B2B_TEST_DATABASE_URL` 显式失败。
async fn fixture_required(tag: &str) -> Fixture {
    fixture(tag).await
}

/// 构造一条本地网关可验签的退款回调。
fn signed_refund_callback(
    gateway: &LocalGateway,
    key: &str,
    out_refund_no: &str,
    amount_cent: i64,
    refund_status: &str,
) -> (Vec<(&'static str, String)>, Vec<u8>) {
    let inner = json!({
        "out_refund_no": out_refund_no,
        "refund_id": format!("LOCALRF-{key}"),
        "amount_cent": amount_cent,
        "mchid": "LOCALMCHID",
        "appid": "LOCALAPPID",
        "refund_status": refund_status,
        "success_time": Utc::now().to_rfc3339(),
    });
    let body = json!({
        "id": key,
        "event_type": "REFUND.SUCCESS",
        "resource": {
            "algorithm": "LOCAL_HEX_JSON",
            "ciphertext": hex_encode(inner.to_string().as_bytes()),
            "nonce": "nonce",
            "associated_data": ""
        }
    })
    .to_string()
    .into_bytes();
    let timestamp = Utc::now().timestamp().to_string();
    let nonce = "m4-refund-nonce".to_owned();
    let signature = gateway.sign_for_test(&timestamp, &nonce, &body);
    (
        vec![
            ("wechatpay-serial", "LOCAL".to_owned()),
            ("wechatpay-signature", signature),
            ("wechatpay-timestamp", timestamp),
            ("wechatpay-nonce", nonce),
        ],
        body,
    )
}

fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

async fn post_refund_callback(
    router: &Router,
    headers: &[(&'static str, String)],
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/callbacks/wechatpay/refund")
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, value.clone());
    }
    let request = builder.body(Body::from(body)).expect("构造回调请求");
    send(router, request).await
}

/// 测试网关：按队列返回退款结果，查单固定返回配置结果；验签委托本地网关。
#[derive(Debug)]
struct ScriptedGateway {
    inner: LocalGateway,
    refund_queue: Mutex<Vec<ChannelRefundResult>>,
    query_result: Mutex<ChannelRefundResult>,
}

impl ScriptedGateway {
    fn new(
        inner: LocalGateway,
        refunds: Vec<ChannelRefundResult>,
        query: ChannelRefundResult,
    ) -> Self {
        Self {
            inner,
            refund_queue: Mutex::new(refunds),
            query_result: Mutex::new(query),
        }
    }
}

impl PaymentGateway for ScriptedGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "scripted"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn merchant(&self) -> (&str, &str) {
        ("LOCALMCHID", "LOCALAPPID")
    }

    fn prepay<'a>(
        &'a self,
        request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        self.inner.prepay(request)
    }

    fn query<'a>(
        &'a self,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        self.inner.query(out_trade_no)
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        self.inner.verify_and_decrypt(headers, raw_body)
    }

    fn refund<'a>(
        &'a self,
        request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            if let Some(result) = self.refund_queue.lock().expect("锁").pop() {
                return Ok(result);
            }
            self.inner.refund(request).await
        })
    }

    fn query_refund<'a>(
        &'a self,
        _out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move { Ok(self.query_result.lock().expect("锁").clone()) })
    }

    fn verify_refund_notification<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        self.inner.verify_refund_notification(headers, raw_body)
    }
}

/// 阻塞型网关：进入 `refund` 时放行 `entered`，等待 `release` 后委托本地网关。
/// 用于稳定复现「首次事务已提交、第二次事务回填响应之前」的跨事务幂等窗口（P2-1）。
#[derive(Debug)]
struct BlockingGateway {
    inner: LocalGateway,
    entered: Arc<Semaphore>,
    release: Arc<Semaphore>,
}

impl BlockingGateway {
    fn new(inner: LocalGateway) -> Self {
        Self {
            inner,
            entered: Arc::new(Semaphore::new(0)),
            release: Arc::new(Semaphore::new(0)),
        }
    }
}

impl PaymentGateway for BlockingGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "blocking"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn merchant(&self) -> (&str, &str) {
        ("LOCALMCHID", "LOCALAPPID")
    }

    fn prepay<'a>(
        &'a self,
        request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        self.inner.prepay(request)
    }

    fn query<'a>(
        &'a self,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        self.inner.query(out_trade_no)
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        self.inner.verify_and_decrypt(headers, raw_body)
    }

    fn refund<'a>(
        &'a self,
        request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            self.entered.add_permits(1);
            let _permit = self
                .release
                .acquire()
                .await
                .map_err(|_| AppError::Internal("阻塞网关信号关闭".to_owned()))?;
            self.inner.refund(request).await
        })
    }

    fn query_refund<'a>(
        &'a self,
        out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        self.inner.query_refund(out_refund_no)
    }

    fn verify_refund_notification<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        self.inner.verify_refund_notification(headers, raw_body)
    }
}

const RETURN_PENDING: SeededRefundInput<'_> = SeededRefundInput {
    kind: "return_refund",
    status: "refund_pending",
    mismatch: false,
    received_qty: 2,
    restock_qty: 2,
    damage_qty: 0,
    qty: 2,
    refund_cent: 9600,
};

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u132_u136_u145_online_refund_success_coupon_rollback_and_idempotency() {
    let tag = format!("m404a{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, coupon_instance) = fx
        .seed_order("a", "online", 52_000, 4_000, 48_000, 0, true)
        .await;
    let coupon_instance = coupon_instance.expect("券实例");
    let after_sale_no = fx.seed_after_sale(&order, "a", RETURN_PENDING).await;
    let uri = format!("/api/v1/after-sales/{after_sale_no}/refund");
    let body = json!({"remark": "U132 在线退款"});

    // 授权：客户、无权限、跨仓均 403；缺幂等键 422。
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.customer_token,
        &format!("refund-cust-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不得发起退款");
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.no_perm,
        &format!("refund-none-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无 refund.execute 应 403");
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.restricted,
        &format!("refund-cross-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓退款应 403");
    let (status, missing_key) =
        post_with_idem(&fx.router, &uri, &fx.finance, None, body.clone()).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺幂等键应 422：{missing_key}"
    );

    // U132：发起在线退款 → processing；幂等重放 / 异参 409 / 并发状态 409。
    let create_key = format!("refund-create-{tag}");
    let (status, created) = post(&fx.router, &uri, &fx.finance, &create_key, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "发起退款失败：{created}");
    assert_eq!(created["status"], "processing");
    assert_eq!(created["channel"], "wechat");
    assert_eq!(created["amount_cent"], 9600);
    assert_eq!(created["attempt_no"], 1);
    let refund_no = created["refund_no"].as_str().expect("退款单号").to_owned();
    let out_refund_no = created["out_refund_no"]
        .as_str()
        .expect("渠道退款单号")
        .to_owned();
    assert!(refund_no.starts_with("TK"), "退款单号前缀：{refund_no}");
    assert!(out_refund_no.starts_with("B2B"));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "refunding");

    let (status, replay) = post(&fx.router, &uri, &fx.finance, &create_key, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "同键同参应重放 200：{replay}");
    assert_eq!(replay["refund_no"], refund_no);
    assert_eq!(fx.refund_count(order.order_id).await, 1);
    let (status, conflict) = post(
        &fx.router,
        &uri,
        &fx.finance,
        &create_key,
        json!({"remark": "换了备注"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");
    let (status, again) = post(
        &fx.router,
        &uri,
        &fx.finance,
        &format!("refund-again-{tag}"),
        body,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同售后重复发起应 409：{again}"
    );
    assert_eq!(again["code"], "STATE_CONFLICT");
    assert_eq!(again["current_status"], "refunding");

    // 渠道回调成功：退款 succeeded、售后 closed、订单/行/券/流水同事务更新。
    let callback_key = format!("refund-cb-{tag}");
    let (headers, raw) =
        signed_refund_callback(&fx.gateway, &callback_key, &out_refund_no, 9600, "SUCCESS");
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "退款回调应 200：{cb}");
    assert_eq!(cb["code"], "SUCCESS");
    assert_eq!(cb["notification_key"], callback_key);

    let refund_row: (String, String, Option<String>, bool) = sqlx::query_as(
        "SELECT status, out_refund_no, refund_id, finished_at IS NOT NULL
           FROM refunds WHERE refund_no = $1",
    )
    .bind(&refund_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读退款单");
    assert_eq!(refund_row.0, "succeeded");
    assert_eq!(refund_row.1, out_refund_no);
    let expected_channel_refund = format!("LOCALRF-{callback_key}");
    assert_eq!(
        refund_row.2.as_deref(),
        Some(expected_channel_refund.as_str())
    );
    assert!(refund_row.3);
    let updated_at_changed: bool =
        sqlx::query_scalar("SELECT updated_at >= created_at FROM refunds WHERE refund_no = $1")
            .bind(&refund_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读 updated_at");
    assert!(updated_at_changed, "退款单必须显式写 updated_at");

    assert_eq!(
        fx.order_finance(order.order_id).await,
        ("completed".to_owned(), 9600, 48000)
    );
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");
    let closed_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM after_sales WHERE after_sale_no = $1")
            .bind(&after_sale_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读 closed_at");
    assert!(closed_at.is_some(), "售后关闭必须写 closed_at");
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT l.event FROM after_sale_status_logs l
           JOIN after_sales a ON a.id = l.after_sale_id
          WHERE a.after_sale_no = $1 ORDER BY l.id",
    )
    .bind(&after_sale_no)
    .fetch_all(&fx.pool)
    .await
    .expect("读状态流水");
    assert_eq!(events.last().map(String::as_str), Some("closed"));
    assert!(events.iter().any(|event| event == "refund_succeeded"));

    // U136：券回退（4000 * 9600 / 48000 = 800），恢复 available 并清核销归属。
    let coupon_row: (String, Option<i64>, Option<chrono::DateTime<Utc>>) =
        sqlx::query_as("SELECT status, used_order_id, used_at FROM coupon_instances WHERE id = $1")
            .bind(coupon_instance)
            .fetch_one(&fx.pool)
            .await
            .expect("读券实例");
    assert_eq!(coupon_row.0, "available");
    assert!(coupon_row.1.is_none());
    assert!(coupon_row.2.is_none());
    let restored: (i64, Option<String>, bool) = sqlx::query_as(
        "SELECT restored_cent, restored_status, restored_at IS NOT NULL
           FROM order_coupons WHERE order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读订单券回退");
    assert_eq!(restored, (800, Some("available".to_owned()), true));

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'refund.succeeded' AND object_id = (SELECT id FROM refunds WHERE refund_no = $1)",
    )
    .bind(&refund_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读审计");
    assert_eq!(audit_count, 1);

    // 重复回调（同 notification_key）只落一行、不二次入账。
    let (headers, raw) =
        signed_refund_callback(&fx.gateway, &callback_key, &out_refund_no, 9600, "SUCCESS");
    let (status, cb2) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "重复回调仍 200：{cb2}");
    let notif_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM refund_notifications WHERE notification_key = $1")
            .bind(&callback_key)
            .fetch_one(&fx.pool)
            .await
            .expect("读退款通知");
    assert_eq!(notif_count, 1);
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT restored_cent FROM order_coupons WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读券回退"),
        800
    );

    // 详情（客户本人/财务可见通知；无权限/跨仓 403）与后台列表。
    let detail_uri = format!("/api/v1/refunds/{refund_no}");
    let (status, customer_detail) = get(&fx.router, &detail_uri, &fx.customer_token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "客户本人应可查退款详情：{customer_detail}"
    );
    assert_eq!(customer_detail["status"], "succeeded");
    assert_eq!(
        customer_detail["notifications"].as_array().map(Vec::len),
        Some(1)
    );
    let (status, finance_detail) = get(&fx.router, &detail_uri, &fx.finance).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "财务应可查退款详情：{finance_detail}"
    );
    let (status, _) = get(&fx.router, &detail_uri, &fx.no_perm).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(&fx.router, &detail_uri, &fx.restricted).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, admin_list) = get(&fx.router, "/api/v1/admin/refunds", &fx.finance).await;
    assert_eq!(status, StatusCode::OK, "后台退款列表失败：{admin_list}");
    assert!(
        admin_list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["refund_no"].as_str() == Some(refund_no.as_str()))
    );
    let (status, _) = get(&fx.router, "/api/v1/admin/refunds", &fx.customer_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u133_mismatch_and_zero_or_partial_received_refund_rejected() {
    let tag = format!("m404m{}", run_suffix());
    let fx = fixture(&tag).await;

    let cases = [
        ("a", true, 2, 1, 1, 2),
        ("b", false, 0, 0, 0, 2),
        ("c", false, 1, 1, 0, 2),
    ];
    for (suffix, mismatch, received, restock, damage, qty) in cases {
        let (order, _) = fx
            .seed_order(suffix, "online", 48_000, 0, 48_000, 0, false)
            .await;
        let after_sale_no = fx
            .seed_after_sale(
                &order,
                suffix,
                SeededRefundInput {
                    kind: "return_refund",
                    status: "refund_pending",
                    mismatch,
                    received_qty: received,
                    restock_qty: restock,
                    damage_qty: damage,
                    qty,
                    refund_cent: 9600,
                },
            )
            .await;
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/after-sales/{after_sale_no}/refund"),
            &fx.finance,
            &format!("refund-mismatch-{suffix}-{tag}"),
            json!({"remark": "不允许自动退款"}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "mismatch/零实收/部分实收必须拒绝自动退款（{suffix}）：{body}"
        );
        assert_eq!(body["code"], "STATE_CONFLICT");
        assert_eq!(body["current_status"], "refund_pending");
        assert_eq!(body["allowed_actions"], json!([]));
        assert_eq!(
            fx.refund_count(order.order_id).await,
            0,
            "硬门禁拒绝时不得产生退款单（{suffix}）"
        );
        assert_eq!(fx.after_sale_status(&after_sale_no).await, "refund_pending");
    }
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u134_offline_refund_requires_fields_and_confirm_in_funds_tx() {
    let tag = format!("m404o{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx.seed_order("o", "cod", 48_000, 0, 0, 48_000, false).await;
    let after_sale_no = fx
        .seed_after_sale(
            &order,
            "o",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 2,
                refund_cent: 9600,
            },
        )
        .await;
    let voucher = fx.seed_voucher_file(Some(fx.finance_user_id)).await;
    let uri = format!("/api/v1/after-sales/{after_sale_no}/refund");

    // 线下必填：退款人 / 收款方 / 凭证。
    let (status, missing) = post(
        &fx.router,
        &uri,
        &fx.finance,
        &format!("refund-offline-bad-{tag}"),
        json!({"channel": "offline"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺线下必填应 422：{missing}"
    );
    assert_eq!(missing["code"], "VALIDATION_FAILED");
    assert!(missing["details"].is_array());

    // 非本人上传的凭证 403。
    let other_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_04_voucher_owner_{tag}"))
        .fetch_one(&fx.pool)
        .await
        .expect("种他人用户");
    let other_voucher = fx.seed_voucher_file(Some(other_user)).await;
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.finance,
        &format!("refund-offline-owner-{tag}"),
        json!({
            "channel": "offline",
            "refund_person": "财务甲",
            "payee": "丁老板",
            "voucher_file_id": other_voucher,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "他人凭证应 403");

    // 正常登记线下退款（COD 默认 offline）。
    let (status, created) = post(
        &fx.router,
        &uri,
        &fx.finance,
        &format!("refund-offline-{tag}"),
        json!({
            "channel": "offline",
            "refund_person": "财务甲",
            "payee": "丁老板",
            "voucher_file_id": voucher,
            "offline_paid_date": "2026-12-20",
            "remark": "线下已退",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "线下登记失败：{created}");
    assert_eq!(created["status"], "pending");
    assert_eq!(created["channel"], "offline");
    assert_eq!(created["refund_person"], "财务甲");
    assert_eq!(created["payee"], "丁老板");
    assert_eq!(created["voucher_file_id"], voucher);
    let refund_no = created["refund_no"].as_str().expect("退款单号").to_owned();
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "refunding");

    // 确认退款（资金事务）：succeeded + 订单/行退款额更新；refund_only 不加退回量。
    let confirm_uri = format!("/api/v1/refunds/{refund_no}/confirm");
    let confirm_key = format!("confirm-{tag}");
    let (status, confirmed) = post(
        &fx.router,
        &confirm_uri,
        &fx.finance,
        &confirm_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "线下确认失败：{confirmed}");
    assert_eq!(confirmed["status"], "succeeded");
    assert_eq!(confirmed["confirmed_by"], fx.finance_user_id);
    assert!(confirmed["confirmed_at"].is_string());
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (0, 9600));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");

    // 幂等重放 + 换键重复确认 409。
    let (status, replay) = post(
        &fx.router,
        &confirm_uri,
        &fx.finance,
        &confirm_key,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认重放应 200：{replay}");
    assert_eq!(replay["refund_no"], refund_no);
    let (status, repeated) = post(
        &fx.router,
        &confirm_uri,
        &fx.finance,
        &format!("confirm-again-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认应 409：{repeated}");
    assert_eq!(repeated["code"], "STATE_CONFLICT");
    assert_eq!(repeated["current_status"], "succeeded");
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u140_unknown_query_success_converges_once() {
    let tag = format!("m404q{}", run_suffix());
    let fx = fixture(&tag).await;
    let expected_query_refund_id = format!("WXRF-QUERY-{tag}");
    let scripted = Arc::new(ScriptedGateway::new(
        LocalGateway::new(LocalGatewayConfig::development_default()),
        vec![ChannelRefundResult {
            state: ChannelRefundState::Unknown,
            channel_refund_id: None,
            fail_reason: Some("渠道超时".to_owned()),
        }],
        ChannelRefundResult {
            state: ChannelRefundState::Success,
            channel_refund_id: Some(expected_query_refund_id.clone()),
            fail_reason: None,
        },
    ));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&scripted) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, _) = fx
        .seed_order("q", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "q", RETURN_PENDING).await;

    let (status, created) = post(
        &router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &finance,
        &format!("refund-unknown-{tag}"),
        json!({"remark": "渠道超时"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起退款应 200：{created}");
    assert_eq!(created["status"], "unknown");
    let refund_no = created["refund_no"].as_str().expect("退款单号").to_owned();

    // unknown 期间禁止重复发起（409），只能查询收敛。
    let (status, conflict) = post(
        &router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &finance,
        &format!("refund-unknown-again-{tag}"),
        json!({"remark": "重复"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "unknown 期间禁止重复发起：{conflict}"
    );
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(fx.refund_count(order.order_id).await, 1);

    let query_uri = format!("/api/v1/refunds/{refund_no}/query");
    let query_key = format!("query-{tag}");
    let (status, queried) = post(&router, &query_uri, &finance, &query_key, json!({})).await;
    assert_eq!(status, StatusCode::OK, "查单成功应 200：{queried}");
    assert_eq!(queried["status"], "succeeded");
    assert_eq!(queried["refund_id"], expected_query_refund_id.as_str());
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");

    // 重复查询/换键查询不会二次入账。
    let (status, replay) = post(&router, &query_uri, &finance, &query_key, json!({})).await;
    assert_eq!(status, StatusCode::OK, "查询重放应 200：{replay}");
    let (status, again) = post(
        &router,
        &query_uri,
        &finance,
        &format!("query-again-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "成功后再查询应 200：{again}");
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u141_failed_refund_retry_creates_new_attempt_and_succeeds_once() {
    let tag = format!("m404r{}", run_suffix());
    let fx = fixture(&tag).await;
    let gateway = LocalGateway::new(LocalGatewayConfig::development_default());
    let scripted = Arc::new(ScriptedGateway::new(
        gateway.clone(),
        vec![
            // pop 顺序：先取最后一个 → 第一次失败，第二次受理中。
            ChannelRefundResult {
                state: ChannelRefundState::Processing,
                channel_refund_id: Some(format!("RF-ATTEMPT-2-{tag}")),
                fail_reason: None,
            },
            ChannelRefundResult {
                state: ChannelRefundState::Failed,
                channel_refund_id: None,
                fail_reason: Some("CLOSED".to_owned()),
            },
        ],
        ChannelRefundResult {
            state: ChannelRefundState::Processing,
            channel_refund_id: None,
            fail_reason: None,
        },
    ));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&scripted) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, coupon_instance) = fx
        .seed_order("r", "online", 48_000, 0, 48_000, 0, false)
        .await;
    assert!(coupon_instance.is_none());
    let after_sale_no = fx.seed_after_sale(&order, "r", RETURN_PENDING).await;

    let (status, failed) = post(
        &router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &finance,
        &format!("refund-fail-{tag}"),
        json!({"remark": "渠道失败"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "首次退款应 200 failed：{failed}");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["fail_reason"], "CLOSED");
    let old_no = failed["refund_no"].as_str().expect("旧单号").to_owned();
    let old_id = sqlx::query_scalar::<_, i64>("SELECT id FROM refunds WHERE refund_no = $1")
        .bind(&old_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读旧退款单 id");

    // 失败单重试：生成 attempt_no=2 新单，旧单保留 failed。
    let (status, retried) = post(
        &router,
        &format!("/api/v1/refunds/{old_no}/retry"),
        &finance,
        &format!("retry-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "重试应 201：{retried}");
    assert_eq!(retried["status"], "processing");
    assert_eq!(retried["attempt_no"], 2);
    assert_eq!(retried["previous_refund_id"], old_id);
    let new_no = retried["refund_no"].as_str().expect("新单号").to_owned();
    let new_out = retried["out_refund_no"]
        .as_str()
        .expect("新渠道单号")
        .to_owned();
    assert_ne!(new_no, old_no);
    assert_ne!(new_out, format!("B2B{old_no}"));
    let old_status: (String, Option<String>) =
        sqlx::query_as("SELECT status, fail_reason FROM refunds WHERE refund_no = $1")
            .bind(&old_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读旧单");
    assert_eq!(old_status.0, "failed");
    assert_eq!(old_status.1.as_deref(), Some("CLOSED"));
    let new_id = sqlx::query_scalar::<_, i64>("SELECT id FROM refunds WHERE refund_no = $1")
        .bind(&new_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读新退款单 id");
    assert_ne!(new_id, old_id);

    // 重试幂等重放：同键返回已有新退款单 200，不再生成 attempt=3。
    let (status, retry_replay) = post(
        &router,
        &format!("/api/v1/refunds/{old_no}/retry"),
        &finance,
        &format!("retry-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重试重放应 200：{retry_replay}");
    assert_eq!(retry_replay["refund_no"], new_no.as_str());
    assert_eq!(fx.refund_count(order.order_id).await, 2);

    let (headers, raw) = signed_refund_callback(
        &gateway,
        &format!("cb-retry-{tag}"),
        &new_out,
        9600,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "新单回调成功：{cb}");
    let statuses: Vec<(String, String)> =
        sqlx::query_as("SELECT refund_no, status FROM refunds WHERE order_id = $1 ORDER BY id")
            .bind(order.order_id)
            .fetch_all(&fx.pool)
            .await
            .expect("读退款链");
    assert_eq!(
        statuses,
        vec![
            (old_no, "failed".to_owned()),
            (new_no, "succeeded".to_owned())
        ]
    );
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u142_duplicate_concurrent_callbacks_only_credit_once() {
    let tag = format!("m404c{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, coupon_instance) = fx
        .seed_order("c", "online", 52_000, 4_000, 48_000, 0, true)
        .await;
    let _ = coupon_instance;
    let after_sale_no = fx.seed_after_sale(&order, "c", RETURN_PENDING).await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-conc-{tag}"),
        json!({"remark": "并发回调"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起退款失败：{created}");
    let out_refund_no = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();

    let key = format!("cb-dup-{tag}");
    let (headers, raw) = signed_refund_callback(&fx.gateway, &key, &out_refund_no, 9600, "SUCCESS");
    let mut set = JoinSet::new();
    for _ in 0..12 {
        let router = fx.router.clone();
        let headers = headers.clone();
        let raw = raw.clone();
        set.spawn(async move { post_refund_callback(&router, &headers, raw).await });
    }
    let mut ok = 0;
    while let Some(joined) = set.join_next().await {
        let (status, body) = joined.expect("并发回调任务");
        assert_eq!(status, StatusCode::OK, "重复回调应 200：{body}");
        ok += 1;
    }
    assert_eq!(ok, 12);
    let notif_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM refund_notifications WHERE notification_key = $1")
            .bind(&key)
            .fetch_one(&fx.pool)
            .await
            .expect("读通知行数");
    assert_eq!(notif_count, 1, "同一通知只落一行");
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT restored_cent FROM order_coupons WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读券回退"),
        800
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM audit_logs WHERE action = 'refund.succeeded' AND object_id = (SELECT id FROM refunds WHERE order_id = $1)"
        )
        .bind(order.order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读审计数"),
        1
    );
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn concurrent_refund_initiation_only_one_succeeds() {
    let tag = format!("m404s{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("s", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "s", RETURN_PENDING).await;
    let uri = format!("/api/v1/after-sales/{after_sale_no}/refund");
    let body = json!({"remark": "并发发起"});
    let mut set = JoinSet::new();
    for index in 0..5 {
        let router = fx.router.clone();
        let token = fx.finance.clone();
        let key = format!("refund-conc-init-{index}-{tag}");
        let uri = uri.clone();
        let body = body.clone();
        set.spawn(async move { post(&router, &uri, &token, &key, body).await });
    }
    let mut ok = 0;
    let mut conflict = 0;
    while let Some(joined) = set.join_next().await {
        let (status, body) = joined.expect("并发任务");
        if status == StatusCode::OK {
            ok += 1;
            assert_eq!(body["status"], "processing");
        } else if status == StatusCode::CONFLICT {
            conflict += 1;
            assert_eq!(body["code"], "STATE_CONFLICT");
        } else {
            panic!("意外状态 {status}: {body}");
        }
    }
    assert_eq!((ok, conflict), (1, 4), "并发发起只能成功一次");
    assert_eq!(fx.refund_count(order.order_id).await, 1);
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "refunding");
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn b1_coupon_restore_never_steals_coupon_used_by_another_order() {
    let tag = format!("m404b1{}", run_suffix());
    let fx = fixture(&tag).await;
    // 订单 A：券 4000 分、实付 48000；先退 2 箱 9600 → 回退 800 并恢复 available。
    let (order_a, coupon_instance) = fx
        .seed_order("a", "online", 52_000, 4_000, 48_000, 0, true)
        .await;
    let coupon_instance = coupon_instance.expect("券实例");
    let as_a1 = fx.seed_after_sale(&order_a, "a1", RETURN_PENDING).await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{as_a1}/refund"),
        &fx.finance,
        &format!("refund-b1-a1-{tag}"),
        json!({"remark": "A 单第一笔部分退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "A 单第一笔退款发起失败：{created}");
    let out1 = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("cb-b1-a1-{tag}"),
        &out1,
        9600,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "A 单第一笔回调失败：{cb}");
    let first_coupon: (String, Option<i64>, i64) = sqlx::query_as(
        "SELECT ci.status, ci.used_order_id, oc.restored_cent
           FROM coupon_instances ci
           JOIN order_coupons oc ON oc.coupon_instance_id = ci.id
          WHERE ci.id = $1 AND oc.order_id = $2",
    )
    .bind(coupon_instance)
    .bind(order_a.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读第一笔回退");
    assert_eq!(first_coupon, ("available".to_owned(), None, 800));

    // 订单 B 把同一张券用掉（核销归属 B，保持 used）。
    let (order_b, _) = fx
        .seed_order("b", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query(
        "UPDATE coupon_instances
            SET status = 'used', used_order_id = $2, used_at = now()
          WHERE id = $1",
    )
    .bind(coupon_instance)
    .bind(order_b.order_id)
    .execute(&fx.pool)
    .await
    .expect("模拟 B 单核销该券");

    // 订单 A 第二笔部分退款（1 箱 4800）：账务累计 restored_cent=1200，
    // 但券实例已归 B，不得清 B 归属；必须落 coupon.restore_skipped 审计。
    let as_a2 = fx
        .seed_after_sale(
            &order_a,
            "a2",
            SeededRefundInput {
                kind: "return_refund",
                status: "refund_pending",
                mismatch: false,
                received_qty: 1,
                restock_qty: 1,
                damage_qty: 0,
                qty: 1,
                refund_cent: 4800,
            },
        )
        .await;
    let (status, created2) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{as_a2}/refund"),
        &fx.finance,
        &format!("refund-b1-a2-{tag}"),
        json!({"remark": "A 单第二笔部分退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "A 单第二笔退款发起失败：{created2}");
    let out2 = created2["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("cb-b1-a2-{tag}"),
        &out2,
        4800,
        "SUCCESS",
    );
    let (status, cb2) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "A 单第二笔回调失败：{cb2}");

    // B 的核销保持：coupon_instances 仍是 used + used_order_id=B，used_at 不清。
    let coupon_after: (String, Option<i64>, bool) = sqlx::query_as(
        "SELECT status, used_order_id, used_at IS NOT NULL FROM coupon_instances WHERE id = $1",
    )
    .bind(coupon_instance)
    .fetch_one(&fx.pool)
    .await
    .expect("读券归属");
    assert_eq!(
        coupon_after,
        ("used".to_owned(), Some(order_b.order_id), true),
        "第二笔部分退款不得清 B 单的核销归属"
    );
    let order_coupon_after: (i64, Option<chrono::DateTime<Utc>>) =
        sqlx::query_as("SELECT restored_cent, restored_at FROM order_coupons WHERE order_id = $1")
            .bind(order_a.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读 A 单券回退账务");
    assert_eq!(order_coupon_after.0, 1200);
    assert!(order_coupon_after.1.is_some());
    let skipped_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'coupon.restore_skipped' AND object_id = $1",
    )
    .bind(coupon_instance)
    .fetch_one(&fx.pool)
    .await
    .expect("读跳过审计");
    assert_eq!(
        skipped_count, 1,
        "跳过恢复必须落 coupon.restore_skipped 审计"
    );
    let skipped_cent: Option<i64> = sqlx::query_scalar(
        "SELECT (after_data->>'skipped_cent')::bigint FROM audit_logs
          WHERE action = 'coupon.restore_skipped' AND object_id = $1
          ORDER BY id DESC LIMIT 1",
    )
    .bind(coupon_instance)
    .fetch_one(&fx.pool)
    .await
    .expect("读跳过审计金额");
    assert_eq!(skipped_cent, Some(400));
    // 订单/行累计仍按 A 单真金白银退款推进。
    assert_eq!(fx.order_finance(order_a.order_id).await.1, 14_400);
    assert_eq!(fx.line_finance(order_a.order_item_id).await, (3, 14_400));
    assert_eq!(
        fx.order_finance(order_b.order_id).await,
        ("completed".to_owned(), 0, 48_000)
    );
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u138_full_refund_pending_print_closes_order_blocks_print_outbound_and_cleans_assets() {
    let tag = format!("m404u138{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, coupon_instance) = fx
        .seed_order("u", "online", 52_000, 4_000, 48_000, 0, true)
        .await;
    let coupon_instance = coupon_instance.expect("券实例");
    let after_sale_no = fx
        .seed_after_sale(
            &order,
            "u",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 10,
                refund_cent: 48_000,
            },
        )
        .await;
    sqlx::query("UPDATE orders SET status = 'pending_print' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单待打印");
    // 预留 + 送货单/版本/打印任务 + 配送任务（U138 四项资产基线）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 120, 7800)",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, 120, 'active')",
    )
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种预留");
    let note_no = format!("SH2026{tag}u");
    let note_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_notes (note_no, order_id, status)
         VALUES ($1, $2, 'active') RETURNING id",
    )
    .bind(&note_no)
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种送货单");
    let version_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_note_versions (note_id, version_no, status, snapshot, page_total)
         VALUES ($1, 1, 'active', '{}'::jsonb, 1) RETURNING id",
    )
    .bind(note_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种版本");
    let job_id: i64 = sqlx::query_scalar(
        "INSERT INTO print_jobs (note_version_id, status, pages, attempt_no, is_reprint)
         VALUES ($1, 'pending', 1, 1, false) RETURNING id",
    )
    .bind(version_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种打印任务");
    let task_no = format!("PS2026{tag}u");
    sqlx::query(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign')",
    )
    .bind(&task_no)
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .execute(&fx.pool)
    .await
    .expect("种配送任务");

    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-u138-{tag}"),
        json!({"remark": "U138 未出库全额退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "U138 发起退款失败：{created}");
    let out_refund_no = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("cb-u138-{tag}"),
        &out_refund_no,
        48_000,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "U138 回调失败：{cb}");

    // 1) 订单终态：closed + closed_reason=refunded_before_outbound，订单行只记退款不记退货。
    let order_row: (String, Option<String>, i64) =
        sqlx::query_as("SELECT status, closed_reason, refunded_cent FROM orders WHERE id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单终态");
    assert_eq!(
        order_row,
        (
            "closed".to_owned(),
            Some("refunded_before_outbound".to_owned()),
            48_000
        )
    );
    assert_eq!(fx.line_finance(order.order_item_id).await, (0, 48_000));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");

    // 2) 预留释放：reserved=0，reservation released。
    let balance: (i64, i64) = sqlx::query_as(
        "SELECT on_hand, reserved FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读余额");
    assert_eq!(balance, (2400, 0), "全额退款必须释放预留（reserved=0）");
    let reservation_status: String =
        sqlx::query_scalar("SELECT status FROM reservations WHERE order_id = $1 AND sku_id = $2")
            .bind(order.order_id)
            .bind(fx.sku_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读预留状态");
    assert_eq!(reservation_status, "released");

    // 3) 纸单/打印任务/配送任务均已作废/取消。
    let note_status: String = sqlx::query_scalar("SELECT status FROM delivery_notes WHERE id = $1")
        .bind(note_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读送货单状态");
    assert_eq!(note_status, "void");
    let version_row: (String, Option<String>) =
        sqlx::query_as("SELECT status, void_reason FROM delivery_note_versions WHERE id = $1")
            .bind(version_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读版本状态");
    assert_eq!(
        version_row,
        (
            "void".to_owned(),
            Some("refunded_before_outbound".to_owned())
        )
    );
    let job_status: String = sqlx::query_scalar("SELECT status FROM print_jobs WHERE id = $1")
        .bind(job_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读打印任务状态");
    assert_eq!(job_status, "void");
    let task_row: (String, Option<i64>, Option<String>) = sqlx::query_as(
        "SELECT status, courier_id, abnormal_reason FROM delivery_tasks WHERE task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读配送任务状态");
    assert_eq!(
        task_row,
        (
            "cancelled".to_owned(),
            None,
            Some("refunded_before_outbound".to_owned())
        )
    );

    // 4) 券回退：全额退款回退 min(face,discount)=4000，实例恢复 available。
    let coupon_row: (String, Option<i64>) =
        sqlx::query_as("SELECT status, used_order_id FROM coupon_instances WHERE id = $1")
            .bind(coupon_instance)
            .fetch_one(&fx.pool)
            .await
            .expect("读券实例");
    assert_eq!(coupon_row, ("available".to_owned(), None));
    let restored: i64 =
        sqlx::query_scalar("SELECT restored_cent FROM order_coupons WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读券回退");
    assert_eq!(restored, 4000);

    // 5) 负例：订单不可再打印（建任务/确认出纸）也不可出库。
    let (status, print_confirm) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{job_id}/confirm"),
        &fx.ops,
        &format!("print-confirm-u138-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已全额退款/终态订单不得确认出纸：{print_confirm}"
    );
    assert_eq!(print_confirm["code"], "STATE_CONFLICT");
    let (status, print_create) = post(
        &fx.router,
        &format!("/api/v1/delivery-notes/{note_no}/print-jobs"),
        &fx.ops,
        &format!("print-create-u138-{tag}"),
        json!({"pages": 1, "is_reprint": true, "reprint_reason": "test"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已全额退款/终态订单不得再建打印任务：{print_create}"
    );
    assert_eq!(print_create["code"], "STATE_CONFLICT");
    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/outbound", order.order_no),
        &fx.ops,
        &format!("outbound-u138-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已全额退款/终态订单不得出库：{outbound}"
    );
    assert_eq!(outbound["code"], "STATE_CONFLICT");
    assert_eq!(outbound["current_status"], "closed");
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p2_1_inflight_same_key_returns_existing_refund_not_500() {
    let tag = format!("m404p21{}", run_suffix());
    let fx = fixture(&tag).await;
    let blocking = Arc::new(BlockingGateway::new(LocalGateway::new(
        LocalGatewayConfig::development_default(),
    )));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&blocking) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, _) = fx
        .seed_order("w", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "w", RETURN_PENDING).await;
    let uri = format!("/api/v1/after-sales/{after_sale_no}/refund");
    let key = format!("refund-window-{tag}");
    let body = json!({"remark": "跨事务窗口"});

    let first_router = router.clone();
    let first_token = finance.clone();
    let first_uri = uri.clone();
    let first_key = key.clone();
    let first_body = body.clone();
    let first = tokio::spawn(async move {
        post(
            &first_router,
            &first_uri,
            &first_token,
            &first_key,
            first_body,
        )
        .await
    });

    // 等待首个请求提交事务一并进入渠道 IO。
    let _entered = blocking
        .entered
        .acquire()
        .await
        .expect("等待首个请求进入渠道退款");
    let (status, duplicate) = post(&router, &uri, &finance, &key, body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "跨事务幂等窗口内同键应返回已有退款 200，不得 500：{duplicate}"
    );
    assert!(
        duplicate["refund_no"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "窗口内同键响应必须带已有退款单号"
    );
    let existing_no = duplicate["refund_no"]
        .as_str()
        .expect("已有退款单号")
        .to_owned();

    blocking.release.add_permits(1);
    let (status, first_resp) = first.await.expect("首个请求任务");
    assert_eq!(status, StatusCode::OK, "首个请求恢复后应 200：{first_resp}");
    assert_eq!(first_resp["refund_no"], existing_no.as_str());
    assert_eq!(first_resp["status"], "processing");
    assert_eq!(
        fx.refund_count(order.order_id).await,
        1,
        "窗口内不得生成第二张退款单"
    );
}

/// P1：退款两阶段租约必须覆盖渠道 IO（10–30s 常见）；超过旧 10s 租约后仍不得被接管，
/// 同键同参仍返回 200 已有退款（不撞唯一索引 500、不退化 409）。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p1_refund_long_channel_io_uses_long_lease_and_same_key_replays_200() {
    let tag = format!("m404long{}", run_suffix());
    let fx = fixture(&tag).await;
    let blocking = Arc::new(BlockingGateway::new(LocalGateway::new(
        LocalGatewayConfig::development_default(),
    )));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&blocking) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, _) = fx
        .seed_order("long", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "long", RETURN_PENDING).await;
    let uri = format!("/api/v1/after-sales/{after_sale_no}/refund");
    let key = format!("refund-long-{tag}");
    let body = json!({"remark": "长租约渠道 IO"});

    let first_router = router.clone();
    let first_token = finance.clone();
    let first_uri = uri.clone();
    let first_key = key.clone();
    let first_body = body.clone();
    let first = tokio::spawn(async move {
        post(
            &first_router,
            &first_uri,
            &first_token,
            &first_key,
            first_body,
        )
        .await
    });
    let _entered = blocking
        .entered
        .acquire()
        .await
        .expect("等待首个请求进入渠道退款");

    // 占位租约是 300s 长租约，不是 10s 短租约。
    let (claim_id, lease_seconds, response_code): (i64, f64, Option<i32>) = sqlx::query_as(
        "SELECT id, extract(epoch FROM (expires_at - created_at))::float8, response_code
           FROM idempotency_keys WHERE scope = 'refund.create' AND key = $1",
    )
    .bind(&key)
    .fetch_one(&fx.pool)
    .await
    .expect("直查退款占位租约");
    assert!(response_code.is_none(), "渠道 IO 期间占位尚未回填");
    assert!(
        lease_seconds > 120.0 && lease_seconds <= 300.5,
        "退款两阶段必须用 300s 长租约覆盖渠道 IO：{lease_seconds}s"
    );

    // 超过旧 10s 租约的 IO 窗口：占位不得过期被接管。
    tokio::time::sleep(Duration::from_secs(11)).await;
    let (status, duplicate) = post(&router, &uri, &finance, &key, body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "同键同参在长 IO 窗口内必须 200 已有退款，不得 409/500：{duplicate}"
    );
    assert!(
        duplicate["refund_no"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "应返回已有退款单号：{duplicate}"
    );
    let (row_id, still_null): (i64, Option<i32>) = sqlx::query_as(
        "SELECT id, response_code FROM idempotency_keys
          WHERE scope = 'refund.create' AND key = $1",
    )
    .bind(&key)
    .fetch_one(&fx.pool)
    .await
    .expect("直查 IO 窗口内的占位");
    assert_eq!(row_id, claim_id, "长租约不得过期被接管（行 id 不变）");
    assert!(still_null.is_none(), "窗口内占位仍未回填");

    blocking.release.add_permits(1);
    let (status, first_resp) = first.await.expect("首个请求任务");
    assert_eq!(status, StatusCode::OK, "首个请求恢复后应 200：{first_resp}");
    assert_eq!(first_resp["status"], "processing");
    assert_eq!(first_resp["refund_no"], duplicate["refund_no"]);
    assert_eq!(
        fx.refund_count(order.order_id).await,
        1,
        "长 IO 窗口不得生成第二张退款单/撞唯一索引 500"
    );
    let (stored_code, long_retention): (i32, bool) = sqlx::query_as(
        "SELECT response_code, expires_at > now() + interval '6 days'
           FROM idempotency_keys WHERE scope = 'refund.create' AND key = $1",
    )
    .bind(&key)
    .fetch_one(&fx.pool)
    .await
    .expect("直查回填结果");
    assert_eq!(stored_code, 200);
    assert!(long_retention, "回填后应为 7 天保留期");
}

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p2_2_pending_online_refund_query_converges_to_succeeded() {
    let tag = format!("m404p22{}", run_suffix());
    let fx = fixture(&tag).await;
    let expected_channel_id = format!("WXRF-PENDING-{tag}");
    let scripted = Arc::new(ScriptedGateway::new(
        LocalGateway::new(LocalGatewayConfig::development_default()),
        Vec::new(),
        ChannelRefundResult {
            state: ChannelRefundState::Success,
            channel_refund_id: Some(expected_channel_id.clone()),
            fail_reason: None,
        },
    ));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&scripted) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, _) = fx
        .seed_order("p", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "p", RETURN_PENDING).await;
    let after_sale_id: i64 =
        sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
            .bind(&after_sale_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后 id");
    sqlx::query("UPDATE after_sales SET status = 'refunding' WHERE id = $1")
        .bind(after_sale_id)
        .execute(&fx.pool)
        .await
        .expect("置售后 refunding");
    let refund_no = format!("TK2026{tag}pending");
    let out_refund_no = format!("B2B{refund_no}");
    sqlx::query(
        "INSERT INTO refunds
           (refund_no, order_id, after_sale_id, amount_cent, channel, status,
            out_refund_no, attempt_no, initiated_by, remark)
         VALUES ($1, $2, $3, 9600, 'wechat', 'pending', $4, 1, $5, '进程中断留下的 pending')",
    )
    .bind(&refund_no)
    .bind(order.order_id)
    .bind(after_sale_id)
    .bind(&out_refund_no)
    .bind(fx.finance_user_id)
    .execute(&fx.pool)
    .await
    .expect("种 pending 在线退款");

    let (status, queried) = post(
        &router,
        &format!("/api/v1/refunds/{refund_no}/query"),
        &finance,
        &format!("query-pending-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "pending 在线退款必须允许 query 收敛：{queried}"
    );
    assert_eq!(queried["status"], "succeeded");
    assert_eq!(queried["refund_id"], expected_channel_id.as_str());
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");
}

// ---------------------------------------------------------------------------
// M4-09 门禁 R1 / R2 / R3（M4-04 复评遗留，M4-09 前必须闭合）
// ---------------------------------------------------------------------------

/// 查单阻塞型网关：进入 `query_refund` 时放行 `entered`，等待 `release` 后返回脚本化结果。
/// 用于稳定复现「首次事务已占位、渠道查单/回填尚未完成」的跨事务幂等窗口（R1）。
#[derive(Debug)]
struct QueryBlockingGateway {
    inner: LocalGateway,
    entered: Arc<Semaphore>,
    release: Arc<Semaphore>,
    result: ChannelRefundResult,
}

impl QueryBlockingGateway {
    fn new(inner: LocalGateway, result: ChannelRefundResult) -> Self {
        Self {
            inner,
            entered: Arc::new(Semaphore::new(0)),
            release: Arc::new(Semaphore::new(0)),
            result,
        }
    }
}

impl PaymentGateway for QueryBlockingGateway {
    fn channel(&self) -> &'static str {
        "wechat"
    }

    fn adapter(&self) -> &'static str {
        "query-blocking"
    }

    fn ensure_ready(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn merchant(&self) -> (&str, &str) {
        ("LOCALMCHID", "LOCALAPPID")
    }

    fn prepay<'a>(
        &'a self,
        request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        self.inner.prepay(request)
    }

    fn query<'a>(
        &'a self,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>> {
        self.inner.query(out_trade_no)
    }

    fn verify_and_decrypt<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>> {
        self.inner.verify_and_decrypt(headers, raw_body)
    }

    fn refund<'a>(
        &'a self,
        request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        self.inner.refund(request)
    }

    fn query_refund<'a>(
        &'a self,
        _out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async move {
            self.entered.add_permits(1);
            let _permit = self
                .release
                .acquire()
                .await
                .map_err(|_| AppError::Internal("查单阻塞网关信号关闭".to_owned()))?;
            Ok(self.result.clone())
        })
    }

    fn verify_refund_notification<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        self.inner.verify_refund_notification(headers, raw_body)
    }
}

/// 种一张指定状态的在线退款单（售后置 `refunding`），返回退款单号。
async fn seed_online_refund(
    fx: &Fixture,
    order: &SeededOrder,
    after_sale_no: &str,
    status: &str,
    suffix: &str,
) -> String {
    let after_sale_id: i64 =
        sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
            .bind(after_sale_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后 id");
    sqlx::query("UPDATE after_sales SET status = 'refunding' WHERE id = $1")
        .bind(after_sale_id)
        .execute(&fx.pool)
        .await
        .expect("置售后 refunding");
    let refund_no = format!("TK2026{}{suffix}", fx.tag);
    sqlx::query(
        "INSERT INTO refunds
           (refund_no, order_id, after_sale_id, amount_cent, channel, status,
            out_refund_no, attempt_no, initiated_by, remark)
         VALUES ($1, $2, $3, 9600, 'wechat', $4, $5, 1, $6, 'R1 门禁用例')",
    )
    .bind(&refund_no)
    .bind(order.order_id)
    .bind(after_sale_id)
    .bind(status)
    .bind(format!("B2B{refund_no}"))
    .bind(fx.finance_user_id)
    .execute(&fx.pool)
    .await
    .expect("种在线退款单");
    refund_no
}

/// 种配送员（用户 + `courier` 身份 + 档案 + 会话），返回（档案 id，会话 token）。
async fn add_courier(pool: &PgPool, tag: &str) -> (i64, String) {
    let token = format!("m4-04-{tag}-courier");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_04_courier_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种配送员用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("PS04{tag}"))
    .fetch_one(pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("R2 配送员{tag}"))
    .bind(format!("137{tag}"))
    .fetch_one(pool)
    .await
    .expect("种配送员档案");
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
    .expect("种配送员会话");
    (courier_id, token)
}

/// R1：同键并发查单——跨事务窗口内第二个请求必须 200（回读当前退款单），不得 500。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r1_query_same_key_in_flight_returns_200_not_500() {
    let tag = format!("m404r1a{}", run_suffix());
    let fx = fixture(&tag).await;
    let expected = format!("WXRF-R1A-{tag}");
    let blocking = Arc::new(QueryBlockingGateway::new(
        LocalGateway::new(LocalGatewayConfig::development_default()),
        ChannelRefundResult {
            state: ChannelRefundState::Success,
            channel_refund_id: Some(expected.clone()),
            fail_reason: None,
        },
    ));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&blocking) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, _) = fx
        .seed_order("r1a", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "r1a", RETURN_PENDING).await;
    let refund_no = seed_online_refund(&fx, &order, &after_sale_no, "unknown", "r1a").await;
    let uri = format!("/api/v1/refunds/{refund_no}/query");
    let key = format!("query-r1a-{tag}");

    let first_router = router.clone();
    let first_token = finance.clone();
    let first_uri = uri.clone();
    let first_key = key.clone();
    let first = tokio::spawn(async move {
        post(
            &first_router,
            &first_uri,
            &first_token,
            &first_key,
            json!({}),
        )
        .await
    });
    let _entered = blocking
        .entered
        .acquire()
        .await
        .expect("等待首个查单进入渠道");

    let (status, duplicate) = post(&router, &uri, &finance, &key, json!({})).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "同键窗口内必须 200（回读当前退款单），不得 500：{duplicate}"
    );
    assert_eq!(duplicate["refund_no"], refund_no.as_str());

    blocking.release.add_permits(1);
    let (status, first_resp) = first.await.expect("首个查单任务");
    assert_eq!(status, StatusCode::OK, "首个查单应 200：{first_resp}");
    assert_eq!(first_resp["status"], "succeeded");
    assert_eq!(first_resp["refund_id"], expected.as_str());
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600);
    assert_eq!(fx.refund_count(order.order_id).await, 1);
}

/// R1：不同键并发查单——败者读到 `succeeded` 时幂等收敛 200，不得 409，且只入账一次。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r1_query_different_keys_converge_to_200() {
    let tag = format!("m404r1b{}", run_suffix());
    let fx = fixture(&tag).await;
    let expected = format!("WXRF-R1B-{tag}");
    let blocking = Arc::new(QueryBlockingGateway::new(
        LocalGateway::new(LocalGatewayConfig::development_default()),
        ChannelRefundResult {
            state: ChannelRefundState::Success,
            channel_refund_id: Some(expected.clone()),
            fail_reason: None,
        },
    ));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&blocking) as Arc<dyn PaymentGateway>),
    );
    let finance = staff_login(&router, &format!("m4_04_fin_{tag}")).await;
    let (order, _) = fx
        .seed_order("r1b", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx.seed_after_sale(&order, "r1b", RETURN_PENDING).await;
    let refund_no = seed_online_refund(&fx, &order, &after_sale_no, "processing", "r1b").await;
    let uri = format!("/api/v1/refunds/{refund_no}/query");

    let first_router = router.clone();
    let first_token = finance.clone();
    let first_uri = uri.clone();
    let first_key = format!("query-r1b-1-{tag}");
    let first = tokio::spawn(async move {
        post(
            &first_router,
            &first_uri,
            &first_token,
            &first_key,
            json!({}),
        )
        .await
    });
    let _entered = blocking
        .entered
        .acquire()
        .await
        .expect("等待首个查单进入渠道");
    let second_router = router.clone();
    let second_token = finance.clone();
    let second_uri = uri.clone();
    let second_key = format!("query-r1b-2-{tag}");
    let second = tokio::spawn(async move {
        post(
            &second_router,
            &second_uri,
            &second_token,
            &second_key,
            json!({}),
        )
        .await
    });
    let _entered = blocking
        .entered
        .acquire()
        .await
        .expect("等待第二个查单进入渠道");
    blocking.release.add_permits(2);

    let (first_status, first_resp) = first.await.expect("首个查单任务");
    let (second_status, second_resp) = second.await.expect("第二个查单任务");
    assert_eq!(first_status, StatusCode::OK, "首个查单应 200：{first_resp}");
    assert_eq!(
        second_status,
        StatusCode::OK,
        "不同键并发败者必须幂等收敛 200，不得 409：{second_resp}"
    );
    assert_eq!(first_resp["status"], "succeeded");
    assert_eq!(second_resp["status"], "succeeded");
    assert_eq!(fx.order_finance(order.order_id).await.1, 9600, "只入账一次");
    assert_eq!(fx.line_finance(order.order_item_id).await, (2, 9600));
    assert_eq!(fx.refund_count(order.order_id).await, 1);
    assert_eq!(fx.after_sale_status(&after_sale_no).await, "closed");
}

/// R2：在途（`delivering`）订单全额 `refund_only` 退款后，签收必须 409，不得落签收/代收。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r2_sign_after_full_refund_only_is_rejected_with_409() {
    let tag = format!("m404r2{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("r2", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query("UPDATE orders SET status = 'delivering' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单配送中");
    let (courier_id, courier_token) = add_courier(&fx.pool, &tag).await;
    let task_no = format!("PS2026{tag}r2");
    sqlx::query(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id, started_at)
         VALUES ($1, $2, $3, 'delivering', $4, now())",
    )
    .bind(&task_no)
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(courier_id)
    .execute(&fx.pool)
    .await
    .expect("种配送任务");

    let after_sale_no = fx
        .seed_after_sale(
            &order,
            "r2",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 10,
                refund_cent: 48_000,
            },
        )
        .await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-r2-{tag}"),
        json!({"remark": "R2 在途全额仅退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "R2 发起退款失败：{created}");
    let out_refund_no = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("cb-r2-{tag}"),
        &out_refund_no,
        48_000,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "R2 回调失败：{cb}");

    // D-05 只收口未出库四态：在途订单仍是 delivering，但钱已全额退回。
    let (order_status, refunded, paid) = fx.order_finance(order.order_id).await;
    assert_eq!(order_status, "delivering");
    assert_eq!(refunded, 48_000);
    assert_eq!(paid, 48_000);

    let (status, sign) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &courier_token,
        &format!("sign-r2-{tag}"),
        json!({
            "signer_name": "R2 签收人",
            "items": [{"order_item_id": order.order_item_id, "qty_received": 10}],
            "actual_collected_cent": 0,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已全额退款的在途订单不得签收：{sign}"
    );
    assert_eq!(sign["code"], "STATE_CONFLICT");
    assert_eq!(sign["current_status"], "delivering");
    assert_eq!(sign["allowed_actions"], json!([]));

    let sign_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sign_records sr
           JOIN delivery_tasks t ON t.id = sr.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读签收记录数");
    assert_eq!(sign_count, 0, "不得落签收记录");
    let collection_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_collections c
           JOIN delivery_tasks t ON t.id = c.task_id
          WHERE t.task_no = $1",
    )
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读代收行数");
    assert_eq!(collection_count, 0, "不得落代收行");
    let task_status: String =
        sqlx::query_scalar("SELECT status FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务状态");
    assert_eq!(task_status, "delivering");
}

/// R3：未出库订单部分退款后，确认出库必须 409（已退款行不得随单发出），库存/预留不动。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r3_partial_refund_blocks_outbound_confirm() {
    let tag = format!("m404r3{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("r3", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query("UPDATE orders SET status = 'pending_outbound' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单待出库");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 120, 7800)",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, 120, 'active')",
    )
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种预留");

    let after_sale_no = fx
        .seed_after_sale(
            &order,
            "r3",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 2,
                refund_cent: 9_600,
            },
        )
        .await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-r3-{tag}"),
        json!({"remark": "R3 未出库部分退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "R3 发起退款失败：{created}");
    let out_refund_no = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("cb-r3-{tag}"),
        &out_refund_no,
        9_600,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "R3 回调失败：{cb}");

    let (order_status, refunded, _) = fx.order_finance(order.order_id).await;
    assert_eq!(order_status, "pending_outbound", "部分退款不得关单");
    assert_eq!(refunded, 9_600);

    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/outbound", order.order_no),
        &fx.ops,
        &format!("outbound-r3-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "未出库部分退款后不得确认出库：{outbound}"
    );
    assert_eq!(outbound["code"], "STATE_CONFLICT");
    assert_eq!(outbound["current_status"], "pending_outbound");
    // R3 定稿口径（复评 P1-1）：未出库发生任何退款即禁止出库，409 顶层带 allowed_actions=['refund-and-close']。
    assert_eq!(outbound["allowed_actions"], json!(["refund-and-close"]));

    let outbound_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbounds WHERE order_id = $1")
            .bind(order.order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读出库单数");
    assert_eq!(outbound_count, 0, "不得生成出库单");
    let reservation_status: String =
        sqlx::query_scalar("SELECT status FROM reservations WHERE order_id = $1 AND sku_id = $2")
            .bind(order.order_id)
            .bind(fx.sku_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读预留状态");
    assert_eq!(reservation_status, "active", "预留不得被消耗");
    let balance: (i64, i64) = sqlx::query_as(
        "SELECT on_hand, reserved FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读余额");
    assert_eq!(balance, (2400, 120), "库存不得被扣减");
}

/// R2（M4-09）：`pending_delivery` 订单全额退款后，**开始配送**必须 409（钱已退、货不能再送）。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r2_pending_delivery_full_refund_blocks_start() {
    let tag = format!("m404r2b{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("r2b", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query("UPDATE orders SET status = 'pending_delivery' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单待配送");
    let (courier_id, courier_token) = add_courier(&fx.pool, &tag).await;
    let task_no = format!("PS2026{tag}r2b");
    sqlx::query(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id)
         VALUES ($1, $2, $3, 'pending_delivery', $4)",
    )
    .bind(&task_no)
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(courier_id)
    .execute(&fx.pool)
    .await
    .expect("种配送任务");
    // 全额退款事实（守卫只看订单的已付/已退）：直接落账。
    sqlx::query("UPDATE orders SET refunded_cent = paid_cent WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置全额退款");

    let (status, started) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &courier_token,
        &format!("start-r2b-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "全额退款后不得开始配送：{started}"
    );
    assert_eq!(started["code"], "STATE_CONFLICT");
    assert_eq!(started["current_status"], "pending_delivery");
    assert_eq!(started["allowed_actions"], json!([]));

    let task_status: String =
        sqlx::query_scalar("SELECT status FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务状态");
    assert_eq!(task_status, "pending_delivery", "任务状态不得变化");
}

/// R2（M4-09）：在途全额退款后，拒收退回与异常重派都必须 409，且不改任务状态。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r2_reject_and_retry_blocked_after_full_refund() {
    let tag = format!("m404r2c{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("r2c", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query("UPDATE orders SET status = 'delivering' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单在途");
    let (courier_id, courier_token) = add_courier(&fx.pool, &tag).await;
    let task_no = format!("PS2026{tag}r2c");
    sqlx::query(
        "INSERT INTO delivery_tasks
           (task_no, order_id, warehouse_id, status, courier_id, started_at)
         VALUES ($1, $2, $3, 'delivering', $4, now())",
    )
    .bind(&task_no)
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(courier_id)
    .execute(&fx.pool)
    .await
    .expect("种在途任务");
    sqlx::query("UPDATE orders SET refunded_cent = paid_cent WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置全额退款");

    for (index, action) in ["retry", "return"].iter().enumerate() {
        let (status, body) = post(
            &fx.router,
            &format!("/api/v1/delivery-tasks/{task_no}/reject"),
            &courier_token,
            &format!("reject-r2c-{tag}-{index}"),
            json!({"reason": "R2 全额退款后拒收", "action": action}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "{action} 必须 409（钱已退、货不能再处理）：{body}"
        );
        assert_eq!(body["code"], "STATE_CONFLICT");
        assert_eq!(body["current_status"], "delivering");
        assert_eq!(body["allowed_actions"], json!([]));
    }

    let task_status: String =
        sqlx::query_scalar("SELECT status FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读任务状态");
    assert_eq!(task_status, "delivering", "任务状态不得变化");
    let inbound_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM return_inbounds r JOIN orders o ON o.id = r.order_id WHERE o.id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读退货入库单数");
    assert_eq!(inbound_count, 0, "不得生成退货入库单");
}

/// R3（M4-09）：部分退款 → 出库 409（`allowed_actions=['cancel']`）→ 退款并关单 → 终态。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn r3_refund_and_close_reaches_terminal_state() {
    let tag = format!("m404r3b{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("r3b", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query("UPDATE orders SET status = 'pending_outbound' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单待出库");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 120, 7800)",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, 120, 'active')",
    )
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种预留");

    // 1) 部分退款（真实退款链路）。
    let after_sale_no = fx
        .seed_after_sale(
            &order,
            "r3b",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 2,
                refund_cent: 9_600,
            },
        )
        .await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-r3b-{tag}"),
        json!({"remark": "R3 部分退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "R3 发起退款失败：{created}");
    let out_refund_no = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("cb-r3b-{tag}"),
        &out_refund_no,
        9_600,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "R3 回调失败：{cb}");

    // 2) 出库 409，allowed_actions=['cancel']。
    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/outbound", order.order_no),
        &fx.ops,
        &format!("outbound-r3b-{tag}"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "部分退款后不得出库：{outbound}"
    );
    assert_eq!(outbound["allowed_actions"], json!(["refund-and-close"]));

    // 3) 退款并关单：补退剩余 38 400 并整单关闭。
    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 1024, $2, $3) RETURNING id",
    )
    .bind(format!("upload/test/{tag}.pdf"))
    .bind(format!("{tag}sha256"))
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种退款凭证文件");

    let body = json!({
        "refund_person": "财务 D",
        "payee": "客户甲",
        "voucher_file_id": file_id,
        "remark": "R3 退款并关单",
    });
    let (status, closed) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/refund-and-close", order.order_no),
        &fx.finance,
        &format!("rac-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "退款并关单失败：{closed}");
    assert_eq!(closed["status"], "closed");
    assert_eq!(closed["refunded_cent"], 38_400);
    let refund_no = closed["refund_no"].as_str().expect("退款单号").to_owned();

    let (order_status, refunded, paid) = fx.order_finance(order.order_id).await;
    assert_eq!(order_status, "closed", "订单必须进入终态");
    assert_eq!(refunded, paid, "剩余金额必须补退完");

    let reservation_status: String =
        sqlx::query_scalar("SELECT status FROM reservations WHERE order_id = $1 AND sku_id = $2")
            .bind(order.order_id)
            .bind(fx.sku_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读预留状态");
    assert_ne!(reservation_status, "active", "预留必须释放");
    let reserved: i64 = sqlx::query_scalar(
        "SELECT reserved FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读锁定库存");
    assert_eq!(reserved, 0, "锁定库存必须归零");

    // 台账：退款成功同事务追加 refund_offset（可追溯到退款单）。
    let ledger_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_ledger_entries
          WHERE source_type = 'refund' AND source_no = $1 AND kind = 'refund_offset'
            AND amount_cent = -38400",
    )
    .bind(&refund_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读台账行");
    assert_eq!(ledger_rows, 1, "退款必须同事务追加一条台账行");

    // 4) 同键重放返回首次结果，不产生第二笔退款。
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/refund-and-close", order.order_no),
        &fx.finance,
        &format!("rac-{tag}"),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键重放必须 200：{replay}");
    assert_eq!(replay["refund_no"], refund_no.as_str());
    assert_eq!(fx.refund_count(order.order_id).await, 2, "不得重复退款");
}

/// 复评 P1-1：已支付订单调 `/cancel` 必须拒绝并指向 `refund-and-close`，
/// 随后「退款并关单」一次收口（避免「取消被拒 → 只能退款 → 订单悬空」绕圈）。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p1_paid_order_cancel_points_to_refund_and_close() {
    let tag = format!("m404p1c{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("p1c", "online", 48_000, 0, 48_000, 0, false)
        .await;
    sqlx::query("UPDATE orders SET status = 'pending_outbound' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单待出库");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 120, 7800)",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, 120, 'active')",
    )
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种预留");

    // 1) 客户取消 → 409，allowed_actions 指向 refund-and-close。
    let (status, cancelled) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/cancel", order.order_no),
        &fx.customer_token,
        &format!("cancel-p1c-{tag}"),
        json!({"reason": "P1-1 已支付单取消"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "已支付单不得直接取消：{cancelled}"
    );
    assert_eq!(cancelled["code"], "CANCELLATION_NOT_ALLOWED");
    assert_eq!(cancelled["allowed_actions"], json!(["refund-and-close"]));

    let (order_status, _, _) = fx.order_finance(order.order_id).await;
    assert_eq!(order_status, "pending_outbound", "取消被拒后订单不得变动");

    // 2) 退款并关单一次收口。
    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 1024, $2, $3) RETURNING id",
    )
    .bind(format!("upload/test/p1c-{tag}.pdf"))
    .bind(format!("p1csha{tag}"))
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种退款凭证文件");

    let (status, closed) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/refund-and-close", order.order_no),
        &fx.finance,
        &format!("rac-p1c-{tag}"),
        json!({
            "refund_person": "财务 D",
            "payee": "客户甲",
            "voucher_file_id": file_id,
            "remark": "P1-1 取消被拒后关单",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "退款并关单失败：{closed}");
    assert_eq!(closed["status"], "closed");
    assert_eq!(closed["refunded_cent"], 48_000);

    let (order_status, refunded, paid) = fx.order_finance(order.order_id).await;
    assert_eq!(order_status, "closed");
    assert_eq!(refunded, paid);
}

/// 复评 P2：退款并关单必须直接断言券回退、纸单/版本/打印任务作废、配送任务取消。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p2_refund_and_close_restores_coupon_and_voids_documents_and_task() {
    let tag = format!("m404p2d{}", run_suffix());
    let fx = fixture(&tag).await;
    // 带券订单：商品 48 000 − 券 4 800 = 实付 43 200。
    let (order, coupon_instance) = fx
        .seed_order("p2d", "online", 48_000, 4_800, 43_200, 0, true)
        .await;
    let coupon_instance = coupon_instance.expect("应种券实例");
    sqlx::query("UPDATE orders SET status = 'pending_outbound' WHERE id = $1")
        .bind(order.order_id)
        .execute(&fx.pool)
        .await
        .expect("置订单待出库");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 120, 7800)",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, 120, 'active')",
    )
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种预留");

    // 送货单 + 有效版本 + 待打任务 + 待分配配送任务。
    let note_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_notes (note_no, order_id, status) VALUES ($1, $2, 'active') RETURNING id",
    )
    .bind(format!("SH2026{tag}"))
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种送货单");
    let version_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_note_versions (note_id, version_no, status)
         VALUES ($1, 1, 'active') RETURNING id",
    )
    .bind(note_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种送货单版本");
    let print_job_id: i64 = sqlx::query_scalar(
        "INSERT INTO print_jobs (note_version_id, status, pages) VALUES ($1, 'pending', 2) RETURNING id",
    )
    .bind(version_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种打印任务");
    let task_no = format!("PS2026{tag}p2d");
    let task_id: i64 = sqlx::query_scalar(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
         VALUES ($1, $2, $3, 'pending_assign') RETURNING id",
    )
    .bind(&task_no)
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种配送任务");

    let file_id: i64 = sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
         VALUES ($1, 'private', 'application/pdf', 1024, $2, $3) RETURNING id",
    )
    .bind(format!("upload/test/p2d-{tag}.pdf"))
    .bind(format!("p2dsha{tag}"))
    .bind(fx.finance_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种退款凭证文件");

    let (status, closed) = post(
        &fx.router,
        &format!("/api/v1/orders/{}/refund-and-close", order.order_no),
        &fx.finance,
        &format!("rac-p2d-{tag}"),
        json!({
            "refund_person": "财务 D",
            "payee": "客户甲",
            "voucher_file_id": file_id,
            "remark": "P2 退款并关单资产收口",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "退款并关单失败：{closed}");
    assert_eq!(closed["status"], "closed");
    assert_eq!(closed["refunded_cent"], 43_200);

    // 券回退：实例不再 used、used_order_id 清空；订单券 restored_cent 累加。
    let (coupon_status, used_order): (String, Option<i64>) =
        sqlx::query_as("SELECT status, used_order_id FROM coupon_instances WHERE id = $1")
            .bind(coupon_instance)
            .fetch_one(&fx.pool)
            .await
            .expect("读券实例");
    assert_ne!(coupon_status, "used", "券必须回退");
    assert!(used_order.is_none(), "used_order_id 必须清空");
    let restored: i64 = sqlx::query_scalar(
        "SELECT COALESCE(restored_cent, 0) FROM order_coupons WHERE order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读订单券回退额");
    assert_eq!(restored, 4_800, "券回退额必须等于抵扣额");

    // 纸单 / 版本 / 打印任务作废。
    let note_status: String = sqlx::query_scalar("SELECT status FROM delivery_notes WHERE id = $1")
        .bind(note_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读送货单");
    assert_eq!(note_status, "void", "送货单必须作废");
    let version_status: String =
        sqlx::query_scalar("SELECT status FROM delivery_note_versions WHERE id = $1")
            .bind(version_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读版本");
    assert_eq!(version_status, "void", "版本必须作废");
    let print_status: String = sqlx::query_scalar("SELECT status FROM print_jobs WHERE id = $1")
        .bind(print_job_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读打印任务");
    assert_eq!(print_status, "void", "打印任务必须作废");

    // 配送任务取消。
    let task_status: String = sqlx::query_scalar("SELECT status FROM delivery_tasks WHERE id = $1")
        .bind(task_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读配送任务");
    assert_eq!(task_status, "cancelled", "配送任务必须取消");

    // 台账：退款成功同事务追加 refund_offset。
    let ledger_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cash_ledger_entries
          WHERE source_type = 'refund' AND kind = 'refund_offset' AND amount_cent = -43200
            AND order_id = $1",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读台账行");
    assert_eq!(ledger_rows, 1);
}

/// M4-10：售后详情附最近一笔退款摘要（进度展示）；我的售后列表支持按订单号过滤。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn m4_10_after_sale_detail_carries_refund_summary_and_list_filters_by_order() {
    let tag = format!("m404m10{}", run_suffix());
    let fx = fixture(&tag).await;
    let (order, _) = fx
        .seed_order("m10", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let after_sale_no = fx
        .seed_after_sale(
            &order,
            "m10",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 2,
                refund_cent: 9_600,
            },
        )
        .await;

    // 1) 未发起退款：refund 为 null。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "售后详情失败：{detail}");
    assert!(
        detail["refund"].is_null(),
        "无退款单时必须为 null：{detail}"
    );

    // 2) 发起退款后：详情带退款摘要（单号/金额/状态）。
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.finance,
        &format!("refund-m10-{tag}"),
        json!({"remark": "M4-10 进度"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起退款失败：{created}");
    let refund_no = created["refund_no"].as_str().expect("退款单号").to_owned();

    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "售后详情失败：{detail}");
    assert_eq!(detail["refund"]["refund_no"], refund_no.as_str());
    assert_eq!(detail["refund"]["amount_cent"], 9_600);
    assert!(
        detail["refund"]["status"].is_string(),
        "退款状态必须可见：{}",
        detail["refund"]
    );

    // 3) 我的售后列表按订单号过滤（多订单下只返回目标订单，total 同源）。
    let (other_order, _) = fx
        .seed_order("m10b", "online", 48_000, 0, 48_000, 0, false)
        .await;
    let other_after_sale_no = fx
        .seed_after_sale(
            &other_order,
            "m10b",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 1,
                refund_cent: 4_800,
            },
        )
        .await;
    let (status, all) = get(
        &fx.router,
        "/api/v1/customers/me/after-sales?page=1&page_size=20",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的售后全量列表失败：{all}");
    assert!(
        all["page"]["total"].as_i64().unwrap_or(0) >= 2,
        "夹具应含两笔售后：{all}"
    );
    let (status, mine) = get(
        &fx.router,
        &format!(
            "/api/v1/customers/me/after-sales?order_no={}",
            order.order_no
        ),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的售后列表失败：{mine}");
    assert_eq!(
        mine["page"]["total"], 1,
        "过滤后 total 必须与行同源：{mine}"
    );
    assert_eq!(mine["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(mine["items"][0]["order_no"], order.order_no.as_str());
    assert_eq!(mine["items"][0]["after_sale_no"], after_sale_no.as_str());
    assert_ne!(
        mine["items"][0]["after_sale_no"],
        other_after_sale_no.as_str()
    );

    // 客户视角成本字段必须为 null（R12 / U186）。
    assert!(mine["items"][0]["items"][0]["restock_unit_cost"].is_null());
    assert!(mine["items"][0]["items"][0]["restock_value"].is_null());

    let (status, none) = get(
        &fx.router,
        "/api/v1/customers/me/after-sales?order_no=XS-NOT-EXIST",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(none["page"]["total"], 0);
    assert_eq!(none["items"].as_array().map(Vec::len), Some(0));
}

// ---------------------------------------------------------------------------
// M4-11 验收补片：U135 累计退款与尾差 / U137 多券反序回退 / U185 跨用户幂等隔离
// ---------------------------------------------------------------------------

/// 给订单挂一张已核销券（用于 U137 多券反序回退用例）。
async fn seed_coupon_on_order(
    fx: &Fixture,
    order: &SeededOrder,
    suffix: &str,
    discount_cent: i64,
    sort_no: i32,
) -> i64 {
    let coupon_id: i64 = sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'no_threshold', $2, 0, 10, 9, 1, 1,
                 now() - interval '1 day', now() + interval '10 days', 'active')
         RETURNING id",
    )
    .bind(format!("M4退款券{}{suffix}", fx.tag))
    .bind(discount_cent)
    .fetch_one(&fx.pool)
    .await
    .expect("种多券配置");
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO coupon_instances
           (coupon_id, customer_id, status, source, claimed_at, expires_at,
            used_order_id, used_at)
         VALUES ($1, $2, 'used', 'self', now() - interval '1 day',
                 now() + interval '10 days', $3, now())
         RETURNING id",
    )
    .bind(coupon_id)
    .bind(fx.customer_id)
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种多券实例");
    sqlx::query(
        "INSERT INTO order_coupons
           (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
         VALUES ($1, $2, $3, $4, $4, $5)",
    )
    .bind(order.order_id)
    .bind(instance_id)
    .bind(coupon_id)
    .bind(discount_cent)
    .bind(sort_no)
    .execute(&fx.pool)
    .await
    .expect("种多券分摊");
    instance_id
}

/// U135：两笔累计退款（46.67 + 93.33 = 140.00）结清行净额与尾差；占用后再次申请被拒。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u135_cumulative_refunds_settle_tail_and_reject_over_balance() {
    let tag = format!("m411u135{}", run_suffix());
    let fx = fixture_required(&tag).await;
    // 行净额 140.00 元（10 箱），在线实付 140.00 元。
    let (order, _) = fx
        .seed_order("u135", "online", 14_000, 0, 14_000, 0, false)
        .await;
    sqlx::query(
        "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id, signed_at)
         VALUES ($1, $2, $3, 'completed', $4, now())",
    )
    .bind(format!("PS2026{tag}u135"))
    .bind(order.order_id)
    .bind(fx.warehouse_id)
    .bind(fx.courier_id)
    .execute(&fx.pool)
    .await
    .expect("种签收任务");
    let (flow_login, _) = add_staff(
        &fx.pool,
        &tag,
        "u135flow",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
            "refund.execute".to_owned(),
            "order.view".to_owned(),
        ],
        true,
        Vec::new(),
    )
    .await;
    let flow = staff_login(&fx.router, &flow_login).await;

    // 第一笔：3 箱 / 46.67 元（直接落 refund_pending 夹具，审核/收货主链由 U127–U131 覆盖）。
    let first_no = fx
        .seed_after_sale(
            &order,
            "u135a",
            SeededRefundInput {
                kind: "return_refund",
                status: "refund_pending",
                mismatch: false,
                received_qty: 3,
                restock_qty: 3,
                damage_qty: 0,
                qty: 3,
                refund_cent: 4_667,
            },
        )
        .await;
    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{first_no}/refund"),
        &flow,
        &format!("u135-r1-{tag}"),
        json!({"remark": "第一笔 46.67"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第一笔退款发起失败：{created}");
    assert_eq!(created["amount_cent"], 4_667);
    let first_out = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("u135-cb1-{tag}"),
        &first_out,
        4_667,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "第一笔回调失败：{cb}");
    assert_eq!(
        fx.order_finance(order.order_id).await,
        ("completed".to_owned(), 4_667, 14_000)
    );
    assert_eq!(fx.line_finance(order.order_item_id).await, (3, 4_667));

    // 累计金额上限：剩余可退 93.33，申请 93.34 → 422 AFTER_SALE_AMOUNT_EXCEEDS。
    let create_uri = format!("/api/v1/orders/{}/after-sales", order.order_no);
    let (status, over) = post(
        &fx.router,
        &create_uri,
        &fx.customer_token,
        &format!("u135-over-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "累计金额超额",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 9_334}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "累计超额应 422：{over}"
    );
    assert_eq!(over["code"], "AFTER_SALE_AMOUNT_EXCEEDS");
    assert!(
        over["details"].as_array().is_some_and(|items| items
            .iter()
            .any(|item| item["field"] == "items[0].refund_cent")),
        "details 应指出 items[0].refund_cent：{over}"
    );

    // 第二笔：剩余 7 箱 / 93.33 元，走真实提交与审核（审核通过即占用剩余可退量与金额）。
    let (status, second) = post(
        &fx.router,
        &create_uri,
        &fx.customer_token,
        &format!("u135-create2-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "尾差结清",
            "items": [{"order_item_id": order.order_item_id, "qty": 7, "refund_cent": 9_333}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "第二笔提交失败：{second}");
    assert_eq!(second["status"], "pending_review");
    let second_no = second["after_sale_no"]
        .as_str()
        .expect("第二笔单号")
        .to_owned();
    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{second_no}/review"),
        &flow,
        &format!("u135-review2-{tag}"),
        json!({"decision": "approve"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二笔审核失败：{reviewed}");
    assert_eq!(reviewed["status"], "awaiting_goods");

    // 第二次占用剩余量后再次申请：可申请数量 = 0，直接 422 且不落库。
    let (status, third) = post(
        &fx.router,
        &create_uri,
        &fx.customer_token,
        &format!("u135-create3-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "占用后再申请",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 1}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "占用后再次申请应 422：{third}"
    );
    assert_eq!(third["code"], "AFTER_SALE_QTY_EXCEEDS");
    assert_eq!(
        fx.after_sale_count(order.order_id).await,
        2,
        "被拒申请不得落库"
    );

    // 第二笔进入 refund_pending（收货主链由 U131/U133 覆盖）后完成退款 93.33。
    sqlx::query(
        "UPDATE after_sales
            SET status = 'refund_pending', warehouse_id = $2, received_by = $3,
                received_at = now(), received_mismatch = false
          WHERE after_sale_no = $1",
    )
    .bind(&second_no)
    .bind(fx.warehouse_id)
    .bind(fx.finance_user_id)
    .execute(&fx.pool)
    .await
    .expect("置第二笔待退款");
    sqlx::query(
        "UPDATE after_sale_items
            SET received_qty = qty, restock_qty = qty, damage_qty = 0,
                restock_unit_cost = COALESCE(restock_unit_cost, 0), restock_value = COALESCE(restock_value, 0)
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&second_no)
    .execute(&fx.pool)
    .await
    .expect("补第二笔实收");
    let (status, created2) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{second_no}/refund"),
        &flow,
        &format!("u135-r2-{tag}"),
        json!({"remark": "第二笔 93.33 结清尾差"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二笔退款发起失败：{created2}");
    assert_eq!(created2["amount_cent"], 9_333);
    let second_out = created2["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("u135-cb2-{tag}"),
        &second_out,
        9_333,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "第二笔回调失败：{cb}");

    // 累计退款 = 行净额 140.00：订单/行/退款单三处一致，净收款归零。
    assert_eq!(
        fx.order_finance(order.order_id).await,
        ("completed".to_owned(), 14_000, 14_000)
    );
    assert_eq!(fx.line_finance(order.order_item_id).await, (10, 14_000));
    let succeeded_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cent), 0)::bigint FROM refunds
          WHERE order_id = $1 AND status = 'succeeded'",
    )
    .bind(order.order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读成功退款合计");
    assert_eq!(succeeded_sum, 14_000, "两笔 46.67 + 93.33 = 140.00 结清");
    assert_eq!(fx.after_sale_status(&first_no).await, "closed");
    assert_eq!(fx.after_sale_status(&second_no).await, "closed");
    assert_eq!(14_000 - succeeded_sum, 0, "净收款归零");

    // 结清后再次申请：可退量/可退额均为 0 → 422。
    let (status, after_all) = post(
        &fx.router,
        &create_uri,
        &fx.customer_token,
        &format!("u135-create4-{tag}"),
        json!({
            "kind": "return_refund",
            "reason": "结清后再申请",
            "items": [{"order_item_id": order.order_item_id, "qty": 1, "refund_cent": 1}]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "结清后再次申请应 422：{after_all}"
    );
    assert_eq!(fx.after_sale_count(order.order_id).await, 2);
}

/// U137：多券整单退款按 sort_no 降序反序退回，Σ 回退额 = 总优惠；部分退款尾差落在最低 sort_no。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u137_multi_coupon_full_refund_restores_reverse_order_and_tail() {
    let tag = format!("m411u137{}", run_suffix());
    let fx = fixture_required(&tag).await;

    // 场景 A：整单退款（480.00），两张券 12.00 + 28.00 = 40.00，按 sort_no 反序全部退回。
    let (order_a, _) = fx
        .seed_order("u137a", "online", 52_000, 4_000, 48_000, 0, false)
        .await;
    let coupon_a1 = seed_coupon_on_order(&fx, &order_a, "c1", 1_200, 1).await;
    let coupon_a2 = seed_coupon_on_order(&fx, &order_a, "c2", 2_800, 2).await;
    let after_a = fx
        .seed_after_sale(
            &order_a,
            "u137a",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 10,
                refund_cent: 48_000,
            },
        )
        .await;
    // 退款前：券仍绑定本单（used），未使用前回退额为 0。
    let before: Vec<i64> = sqlx::query_scalar(
        "SELECT restored_cent FROM order_coupons WHERE order_id = $1 ORDER BY sort_no",
    )
    .bind(order_a.order_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读退款前回退额");
    assert_eq!(before, vec![0, 0], "退款成功前券回退额必须为 0");
    let statuses_before: Vec<String> =
        sqlx::query_scalar("SELECT status FROM coupon_instances WHERE id = ANY($1)")
            .bind(vec![coupon_a1, coupon_a2])
            .fetch_all(&fx.pool)
            .await
            .expect("读退款前券实例");
    assert!(statuses_before.iter().all(|status| status == "used"));

    let (status, created) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_a}/refund"),
        &fx.finance,
        &format!("u137-refund-a-{tag}"),
        json!({"remark": "U137 整单退款"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "整单退款发起失败：{created}");
    let out_a = created["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("u137-cb-a-{tag}"),
        &out_a,
        48_000,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "整单退款回调失败：{cb}");

    let restored: Vec<(i32, i64)> = sqlx::query_as(
        "SELECT sort_no, restored_cent FROM order_coupons WHERE order_id = $1 ORDER BY sort_no",
    )
    .bind(order_a.order_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读整单回退");
    assert_eq!(
        restored,
        vec![(1, 1_200), (2, 2_800)],
        "每张券按自身分摊额全额回退"
    );
    assert_eq!(
        restored.iter().map(|(_, cent)| *cent).sum::<i64>(),
        4_000,
        "Σ 回退额 = 总优惠 40.00"
    );
    let instances: Vec<(String, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT status, used_order_id, occupied_order_id FROM coupon_instances WHERE id = ANY($1)",
    )
    .bind(vec![coupon_a1, coupon_a2])
    .fetch_all(&fx.pool)
    .await
    .expect("读整单券实例");
    for row in &instances {
        assert_eq!(
            row,
            &("available".to_owned(), None, None),
            "整单回退恢复 available 并清归属"
        );
    }
    let audit_restored: i64 = sqlx::query_scalar(
        "SELECT (after_data->>'coupon_restored_cent')::bigint FROM audit_logs
          WHERE action = 'refund.succeeded'
            AND object_id = (SELECT id FROM refunds WHERE refund_no = $1)",
    )
    .bind(created["refund_no"].as_str().expect("退款单号"))
    .fetch_one(&fx.pool)
    .await
    .expect("读退款审计回退额");
    assert_eq!(audit_restored, 4_000);

    // 场景 B：部分退款 1.00/3.00，两券各 0.50；按 sort_no 降序计算，尾差 -1 落在最低 sort_no。
    // target = round(100 × 100 / 300) = 33；每券 round(50 × 100 / 300) = 17，Σ=34 → 最低 sort_no 减 1：
    // sort_no=1（最低）得 16，sort_no=2（最高）得 17 —— 直接观测「反序 + 尾差归最后一张」。
    let (order_b, _) = fx
        .seed_order("u137b", "online", 400, 100, 300, 0, false)
        .await;
    let coupon_b1 = seed_coupon_on_order(&fx, &order_b, "b1", 50, 1).await;
    let coupon_b2 = seed_coupon_on_order(&fx, &order_b, "b2", 50, 2).await;
    let after_b = fx
        .seed_after_sale(
            &order_b,
            "u137b",
            SeededRefundInput {
                kind: "refund_only",
                status: "approved",
                mismatch: false,
                received_qty: 0,
                restock_qty: 0,
                damage_qty: 0,
                qty: 10,
                refund_cent: 100,
            },
        )
        .await;
    let (status, created_b) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_b}/refund"),
        &fx.finance,
        &format!("u137-refund-b-{tag}"),
        json!({"remark": "U137 部分退款尾差"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "部分退款发起失败：{created_b}");
    let out_b = created_b["out_refund_no"]
        .as_str()
        .expect("渠道单号")
        .to_owned();
    let (headers, raw) = signed_refund_callback(
        &fx.gateway,
        &format!("u137-cb-b-{tag}"),
        &out_b,
        100,
        "SUCCESS",
    );
    let (status, cb) = post_refund_callback(&fx.router, &headers, raw).await;
    assert_eq!(status, StatusCode::OK, "部分退款回调失败：{cb}");
    let restored_b: Vec<(i32, i64)> = sqlx::query_as(
        "SELECT sort_no, restored_cent FROM order_coupons WHERE order_id = $1 ORDER BY sort_no",
    )
    .bind(order_b.order_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读部分回退");
    assert_eq!(
        restored_b,
        vec![(1, 16), (2, 17)],
        "尾差归最低 sort_no：16 + 17 = 33 = round(100×100/300)"
    );
    assert_eq!(restored_b.iter().map(|(_, cent)| *cent).sum::<i64>(), 33);
    // 部分回退后实例仍按回退计划恢复 available（上限由 restored_cent ≤ discount 约束）。
    let statuses_b: Vec<String> =
        sqlx::query_scalar("SELECT status FROM coupon_instances WHERE id = ANY($1)")
            .bind(vec![coupon_b1, coupon_b2])
            .fetch_all(&fx.pool)
            .await
            .expect("读部分回退券实例");
    assert!(statuses_b.iter().all(|status| status == "available"));
    let _ = fx.order_finance(order_b.order_id).await;
    let _ = fx.line_finance(order_b.order_item_id).await;
}

/// U185：幂等键按 `(scope, key, actor_identity_id)` 隔离——跨用户同键不重放，各自成功。
#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-04 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u185_same_key_across_users_does_not_replay_other_actor() {
    let tag = format!("m411u185{}", run_suffix());
    let fx = fixture_required(&tag).await;
    // 两个客服（不同 identity）与两个财务（不同 identity）。
    let (flow1_login, _) = add_staff(
        &fx.pool,
        &tag,
        "u185a",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
            "order.view".to_owned(),
        ],
        true,
        Vec::new(),
    )
    .await;
    let (flow2_login, _) = add_staff(
        &fx.pool,
        &tag,
        "u185b",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
            "order.view".to_owned(),
        ],
        true,
        Vec::new(),
    )
    .await;
    let (fin2_login, _) = add_staff(
        &fx.pool,
        &tag,
        "u185fin2",
        vec!["refund.execute".to_owned(), "order.view".to_owned()],
        true,
        Vec::new(),
    )
    .await;
    let flow1 = staff_login(&fx.router, &flow1_login).await;
    let flow2 = staff_login(&fx.router, &flow2_login).await;
    let fin2 = staff_login(&fx.router, &fin2_login).await;

    let (order1, _) = fx
        .seed_order("u185a", "online", 14_000, 0, 14_000, 0, false)
        .await;
    let (order2, _) = fx
        .seed_order("u185b", "online", 14_000, 0, 14_000, 0, false)
        .await;
    for (suffix, order) in [("a", &order1), ("b", &order2)] {
        sqlx::query(
            "INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status, courier_id, signed_at)
             VALUES ($1, $2, $3, 'completed', $4, now())",
        )
        .bind(format!("PS2026{tag}u185{suffix}"))
        .bind(order.order_id)
        .bind(fx.warehouse_id)
        .bind(fx.courier_id)
        .execute(&fx.pool)
        .await
        .expect("种签收任务");
    }
    let acting = [("x-acting-customer-id", fx.customer_id.to_string())];

    // 1) 售后提交：客服 1 同键同参重放 200 / 同键异参 409；客服 2 用同一键提交另一单 → 201 新单号。
    let create_key = format!("u185-create-{tag}");
    let body1 = json!({
        "kind": "return_refund",
        "reason": "跨用户幂等",
        "items": [{"order_item_id": order1.order_item_id, "qty": 2, "refund_cent": 2_800}]
    });
    let (status, first) = post_with_idem_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order1.order_no),
        &flow1,
        &create_key,
        body1.clone(),
        &acting,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "客服 1 提交失败：{first}");
    let no1 = first["after_sale_no"].as_str().expect("单号").to_owned();
    let (status, replay) = post_with_idem_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order1.order_no),
        &flow1,
        &create_key,
        body1.clone(),
        &acting,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同用户同键同参应重放：{replay}");
    assert_eq!(replay["after_sale_no"], no1.as_str());
    let (status, conflict) = post_with_idem_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order1.order_no),
        &flow1,
        &create_key,
        json!({
            "kind": "return_refund",
            "reason": "同键异参",
            "items": [{"order_item_id": order1.order_item_id, "qty": 2, "refund_cent": 2_800}]
        }),
        &acting,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同用户同键异参应 409：{conflict}"
    );
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    let body2 = json!({
        "kind": "return_refund",
        "reason": "跨用户幂等",
        "items": [{"order_item_id": order2.order_item_id, "qty": 2, "refund_cent": 2_800}]
    });
    let (status, second) = post_with_idem_headers(
        &fx.router,
        &format!("/api/v1/orders/{}/after-sales", order2.order_no),
        &flow2,
        &create_key,
        body2,
        &acting,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "不同用户复用同键不得重放他人响应，应各自成功：{second}"
    );
    let no2 = second["after_sale_no"].as_str().expect("单号").to_owned();
    assert_ne!(no1, no2, "跨用户同键必须产生各自的新售后单");
    assert_eq!(second["order_no"], order2.order_no.as_str());
    assert_eq!(fx.after_sale_count(order1.order_id).await, 1);
    assert_eq!(fx.after_sale_count(order2.order_id).await, 1);

    // 2) 退款发起：财务 1 与财务 2 用同一键分别对两单发起退款 → 各自 200 且退款单号不同。
    for no in [&no1, &no2] {
        sqlx::query(
            "UPDATE after_sales
                SET status = 'refund_pending', warehouse_id = $2, received_by = $3,
                    received_at = now(), received_mismatch = false
              WHERE after_sale_no = $1",
        )
        .bind(no)
        .bind(fx.warehouse_id)
        .bind(fx.finance_user_id)
        .execute(&fx.pool)
        .await
        .expect("置待退款");
        sqlx::query(
            "UPDATE after_sale_items
                SET received_qty = qty, restock_qty = qty, damage_qty = 0,
                    restock_unit_cost = COALESCE(restock_unit_cost, 0), restock_value = COALESCE(restock_value, 0)
              WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
        )
        .bind(no)
        .execute(&fx.pool)
        .await
        .expect("补实收");
    }
    let refund_key = format!("u185-refund-{tag}");
    let refund_body = json!({"remark": "跨用户幂等退款"});
    let (status, r1) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{no1}/refund"),
        &fx.finance,
        &refund_key,
        refund_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "财务 1 发起退款失败：{r1}");
    let refund_no1 = r1["refund_no"].as_str().expect("退款单号").to_owned();
    let out_no1 = r1["out_refund_no"].as_str().expect("渠道单号").to_owned();
    let (status, r2) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{no2}/refund"),
        &fin2,
        &refund_key,
        refund_body.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "不同财务复用同键不得重放他人退款响应：{r2}"
    );
    let refund_no2 = r2["refund_no"].as_str().expect("退款单号").to_owned();
    let out_no2 = r2["out_refund_no"].as_str().expect("渠道单号").to_owned();
    assert_ne!(refund_no1, refund_no2, "跨用户同键必须生成各自退款单");
    assert_ne!(out_no1, out_no2, "渠道退款单号必须各不相同");
    assert_eq!(r2["order_no"], order2.order_no.as_str());
    assert_eq!(fx.refund_count(order1.order_id).await, 1);
    assert_eq!(fx.refund_count(order2.order_id).await, 1);
    assert_eq!(fx.after_sale_status(&no1).await, "refunding");
    assert_eq!(fx.after_sale_status(&no2).await, "refunding");

    // 同用户同键同参重放首次响应；同用户同键异参 409。
    let (status, replay_r1) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{no1}/refund"),
        &fx.finance,
        &refund_key,
        refund_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "财务 1 同键重放应 200：{replay_r1}");
    assert_eq!(replay_r1["refund_no"], refund_no1.as_str());
    let (status, conflict_r) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{no1}/refund"),
        &fx.finance,
        &refund_key,
        json!({"remark": "换了备注"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同用户同键异参应 409：{conflict_r}"
    );
    assert_eq!(conflict_r["code"], "IDEMPOTENCY_KEY_REUSED");
    assert_eq!(fx.refund_count(order1.order_id).await, 1);
    assert_eq!(fx.refund_count(order2.order_id).await, 1);
}

/// 第五轮安全返工：退款四端点（发起/详情/查单/重试）的 `self`、`assigned`、`all`
/// 三种 `salesperson_scope` 在有权限且客户归属 + 订单快照匹配时正向通过；
/// 跨归属/快照不符 403；空仓库范围 fail-closed 403。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn finance_scope_self_assigned_all_refund_endpoints() {
    let tag = format!("m404fs{}", run_suffix());
    let fx = fixture_required(&tag).await;
    let gateway = LocalGateway::new(LocalGatewayConfig::development_default());
    // ScriptedGateway pop 从尾部取：每次 create 失败 → retry 受理中。
    let scripted = Arc::new(ScriptedGateway::new(
        gateway,
        vec![
            ChannelRefundResult {
                state: ChannelRefundState::Processing,
                channel_refund_id: Some(format!("RF-SCOPE-OK-{tag}")),
                fail_reason: None,
            },
            ChannelRefundResult {
                state: ChannelRefundState::Failed,
                channel_refund_id: None,
                fail_reason: Some("CLOSED".to_owned()),
            },
            ChannelRefundResult {
                state: ChannelRefundState::Processing,
                channel_refund_id: Some(format!("RF-SCOPE-OK2-{tag}")),
                fail_reason: None,
            },
            ChannelRefundResult {
                state: ChannelRefundState::Failed,
                channel_refund_id: None,
                fail_reason: Some("CLOSED".to_owned()),
            },
            ChannelRefundResult {
                state: ChannelRefundState::Processing,
                channel_refund_id: Some(format!("RF-SCOPE-OK3-{tag}")),
                fail_reason: None,
            },
            ChannelRefundResult {
                state: ChannelRefundState::Failed,
                channel_refund_id: None,
                fail_reason: Some("CLOSED".to_owned()),
            },
        ],
        ChannelRefundResult {
            state: ChannelRefundState::Processing,
            channel_refund_id: None,
            fail_reason: None,
        },
    ));
    let router = b2b_app::build_router(
        fx.state
            .clone()
            .with_payment_gateway(Arc::clone(&scripted) as Arc<dyn PaymentGateway>),
    );

    // 空仓库范围：fail-closed 403。
    let (empty_login, _) = add_staff_scoped(
        &fx.pool,
        &tag,
        "empty",
        vec!["refund.execute".to_owned()],
        false,
        Vec::new(),
        "all",
        "all",
    )
    .await;
    let empty_token = staff_login(&router, &empty_login).await;
    // 交叉/快照不符用的他人身份（self 范围）。
    let (other_login, other_identity) = add_staff_scoped(
        &fx.pool,
        &tag,
        "other",
        vec!["refund.execute".to_owned()],
        true,
        Vec::new(),
        "self",
        "all",
    )
    .await;
    let other_token = staff_login(&router, &other_login).await;

    for (index, scope) in ["self", "assigned", "all"].iter().enumerate() {
        let (login, identity_id) = add_staff_scoped(
            &fx.pool,
            &tag,
            &format!("{scope}{index}"),
            vec!["refund.execute".to_owned()],
            true,
            Vec::new(),
            scope,
            "all",
        )
        .await;
        let token = staff_login(&router, &login).await;
        sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
            .bind(identity_id)
            .bind(fx.customer_id)
            .execute(&fx.pool)
            .await
            .expect("客户归属范围员工");
        let (order, _) = fx
            .seed_order(&format!("fs{scope}"), "online", 48_000, 0, 48_000, 0, false)
            .await;
        sqlx::query("UPDATE orders SET salesperson_id = $1 WHERE id = $2")
            .bind(identity_id)
            .bind(order.order_id)
            .execute(&fx.pool)
            .await
            .expect("订单快照归属范围员工");
        let after_sale_no = fx
            .seed_after_sale(&order, &format!("fs{scope}"), RETURN_PENDING)
            .await;

        // 1) 发起（失败 → 200 failed，证明鉴权通过）。
        let (status, failed) = post(
            &router,
            &format!("/api/v1/after-sales/{after_sale_no}/refund"),
            &token,
            &format!("refund-scope-create-{scope}-{tag}"),
            json!({"remark": "scope 回归"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{scope} 发起退款失败：{failed}");
        assert_eq!(failed["status"], "failed");
        let old_no = failed["refund_no"].as_str().expect("退款单号").to_owned();

        // 2) 详情 200。
        let (status, detail) = get(&router, &format!("/api/v1/refunds/{old_no}"), &token).await;
        assert_eq!(status, StatusCode::OK, "{scope} 退款详情失败：{detail}");
        assert_eq!(detail["refund_no"], old_no.as_str());

        // 3) 重试 201（新 attempt），随后查单 200。
        let (status, retried) = post(
            &router,
            &format!("/api/v1/refunds/{old_no}/retry"),
            &token,
            &format!("refund-scope-retry-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{scope} 重试退款失败：{retried}"
        );
        let new_no = retried["refund_no"]
            .as_str()
            .expect("新退款单号")
            .to_owned();
        let (status, queried) = post(
            &router,
            &format!("/api/v1/refunds/{new_no}/query"),
            &token,
            &format!("refund-scope-query-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{scope} 查单失败：{queried}");

        // 4) 空仓库范围 fail-closed 403。
        let (status, _) = get(&router, &format!("/api/v1/refunds/{old_no}"), &empty_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围查退款应 403");
        let (status, _) = post(
            &router,
            &format!("/api/v1/refunds/{old_no}/query"),
            &empty_token,
            &format!("refund-scope-empty-q-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "空范围查单应 403");

        // 5) 跨归属 403（other_self 身份与客户/快照不匹配）：详情/查单/重试/发起。
        let (status, _) = get(&router, &format!("/api/v1/refunds/{old_no}"), &other_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属详情应 403");
        let (status, _) = post(
            &router,
            &format!("/api/v1/refunds/{old_no}/query"),
            &other_token,
            &format!("refund-scope-cross-q-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属查单应 403");
        let (status, _) = post(
            &router,
            &format!("/api/v1/refunds/{old_no}/retry"),
            &other_token,
            &format!("refund-scope-cross-r-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属重试应 403");
        let (status, _) = post(
            &router,
            &format!("/api/v1/after-sales/{after_sale_no}/refund"),
            &other_token,
            &format!("refund-scope-cross-c-{scope}-{tag}"),
            json!({"remark": "跨归属"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 跨归属发起应 403");

        // 6) 快照不符：self/assigned 403；all 为全范围仍可见。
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
        let (status, body) = get(&router, &format!("/api/v1/refunds/{old_no}"), &token).await;
        assert_eq!(status, expected, "{scope} 快照不符详情状态不符：{body}");
        let expected_post = if *scope == "all" {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        let query_no = if *scope == "all" { &new_no } else { &old_no };
        let (status, body) = post(
            &router,
            &format!("/api/v1/refunds/{query_no}/query"),
            &token,
            &format!("refund-scope-snap-q-{scope}-{tag}"),
            json!({}),
        )
        .await;
        assert_eq!(
            status, expected_post,
            "{scope} 快照不符查单状态不符：{body}"
        );
        if *scope != "all" {
            let (status, _) = post(
                &router,
                &format!("/api/v1/refunds/{old_no}/retry"),
                &token,
                &format!("refund-scope-snap-r-{scope}-{tag}"),
                json!({}),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{scope} 快照不符重试应 403");
        }
    }
}
