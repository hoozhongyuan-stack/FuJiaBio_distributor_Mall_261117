//! M4-04 退款执行（真实数据库，U132/U133/U134/U136/U140–U142/U145）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_04_refund_execution -- --nocapture
//! ```
//! 未设置时整条测试跳过。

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
    /// refund.execute，全部仓库。
    finance: String,
    finance_user_id: i64,
    /// refund.execute，仅可见另一个仓库。
    restricted: String,
    /// 仅 order.view。
    no_perm: String,
}

struct SeededOrder {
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

    Some(Fixture {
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
        finance,
        finance_user_id,
        restricted,
        no_perm,
    })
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
async fn u132_u136_u145_online_refund_success_coupon_rollback_and_idempotency() {
    let tag = format!("m404a{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
async fn u133_mismatch_and_zero_or_partial_received_refund_rejected() {
    let tag = format!("m404m{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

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
async fn u134_offline_refund_requires_fields_and_confirm_in_funds_tx() {
    let tag = format!("m404o{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
async fn u140_unknown_query_success_converges_once() {
    let tag = format!("m404q{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
async fn u141_failed_refund_retry_creates_new_attempt_and_succeeds_once() {
    let tag = format!("m404r{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
async fn u142_duplicate_concurrent_callbacks_only_credit_once() {
    let tag = format!("m404c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
async fn concurrent_refund_initiation_only_one_succeeds() {
    let tag = format!("m404s{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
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
