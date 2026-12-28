//! M5-03 通知中心与订阅（真实数据库，U202–U204）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test m5_03_notification_center -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::auth::{hash_password, session_token_hash};
use b2b_core::{OutboxEventId, ShopTimeZone};
use b2b_modules::OutboxEvent;
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M5-03-pass";

/// 通知开关为全店单例设置：同一测试二进制内两条用例串行执行，避免互相污染。
fn settings_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

struct Fixture {
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    customer_a_id: i64,
    customer_a_token: String,
    customer_b_id: i64,
    customer_b_token: String,
    order_id: i64,
    order_no: String,
    coupon_id: i64,
    notifier: String,
    no_perm: String,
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

async fn call(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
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
    call(router, Method::GET, uri, Some(token), None, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, Some(token), key, body).await
}

async fn put(
    router: &Router,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::PUT, uri, Some(token), key, body).await
}

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("M5-03-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_03_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_03_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST03{suffix}{tag}"))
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
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn seed_customer(pool: &PgPool, tag: &str, suffix: &str) -> (i64, String, i64) {
    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5-03等级{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种等级");
    let token = format!("m5-03-{suffix}-{tag}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_03_customer_{suffix}_{tag}"))
            .bind(format!("1380{tag}{suffix}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5KH03{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, contact_name, phone, status, group_name,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, '联系人', $4, 'approved', $5, true, true, now())
         RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("M5-03客户{suffix}{tag}"))
    .bind(format!("1380{tag}{suffix}"))
    .bind(format!("M5-03分组{suffix}{tag}"))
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
    (customer_id, token, user_id)
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_03_notification_center 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    let (customer_a_id, customer_a_token, user_a_id) = seed_customer(&pool, tag, "a").await;
    let (customer_b_id, customer_b_token, _) = seed_customer(&pool, tag, "b").await;
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M5-03仓', false) RETURNING id",
    )
    .bind(format!("M5W03{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 100, 100, now() + interval '1 day') RETURNING id",
    )
    .bind(customer_a_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种报价");
    let order_no = format!("XS20261230{}", &tag[tag.len().saturating_sub(8)..]);
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, discount_cent, payable_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'completed', 100, 0, 100,
                 '收货人', '13800000000', '测试地址') RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(customer_a_id)
    .bind(user_a_id)
    .bind(warehouse_id)
    .fetch_one(&pool)
    .await
    .expect("种订单");
    let coupon_id: i64 = sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'no_threshold', 500, 0, 10, 10, 0, 1, now() - interval '1 hour',
                 now() + interval '10 days', 'active') RETURNING id",
    )
    .bind(format!("M5-03券{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种券");

    let notifier_login = add_staff(
        &pool,
        tag,
        "notifier",
        vec!["notification.manage".to_owned()],
    )
    .await;
    let no_perm_login = add_staff(&pool, tag, "none", vec!["order.view".to_owned()]).await;
    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());
    let notifier = staff_login(&router, &notifier_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;

    Fixture {
        pool,
        router,
        state,
        customer_a_id,
        customer_a_token,
        customer_b_id,
        customer_b_token,
        order_id,
        order_no,
        coupon_id,
        notifier,
        no_perm,
    }
}

impl Fixture {
    async fn handle_event(
        &self,
        event_type: &str,
        aggregate_type: &str,
        aggregate_id: i64,
        payload: Value,
    ) {
        let event = OutboxEvent {
            id: OutboxEventId::new(1),
            event_type: event_type.to_owned(),
            aggregate_type: aggregate_type.to_owned(),
            aggregate_id,
            payload,
            attempts: 1,
        };
        self.state
            .notification_workflow()
            .handle(&event)
            .await
            .expect("通知消费应成功");
    }

    async fn event_payload(
        &self,
        event_type: &str,
        aggregate_id: i64,
        customer_id: i64,
    ) -> (Value, &'static str, i64) {
        let now = Utc::now().to_rfc3339();
        match event_type {
            "order.submitted" => (
                json!({"order_no": self.order_no, "customer_id": customer_id, "channel": "self"}),
                "order",
                self.order_id,
            ),
            "payment.succeeded" => (
                json!({"order_no": self.order_no, "order_id": self.order_id, "customer_id": customer_id, "amount_cent": 100}),
                "payment",
                9001,
            ),
            "outbound.confirmed" => (
                json!({"outbound_no": "CK-M5-03", "order_id": self.order_id, "order_no": self.order_no, "customer_id": customer_id}),
                "outbound",
                9002,
            ),
            "delivery.assigned" => (
                json!({"task_no": "PS-M5-03", "order_id": self.order_id, "order_no": self.order_no,
                       "customer_id": customer_id, "courier_name": "配送员甲", "courier_phone": "13900001111"}),
                "delivery_task",
                9003,
            ),
            "delivery.started" => (
                json!({"task_no": "PS-M5-03", "order_id": self.order_id, "order_no": self.order_no,
                       "customer_id": customer_id, "courier_name": "配送员甲", "courier_phone": "13900001111"}),
                "delivery_task",
                9003,
            ),
            "order.signed" => (
                json!({"order_no": self.order_no, "order_id": self.order_id, "customer_id": customer_id,
                       "signed_at": now, "collected_cent": 100, "recovery_cent": 0}),
                "order",
                self.order_id,
            ),
            "after_sale.updated" => (
                json!({"after_sale_no": format!("AS-{aggregate_id}"), "order_id": self.order_id,
                       "order_no": self.order_no, "customer_id": customer_id, "status": "approved"}),
                "after_sale",
                aggregate_id,
            ),
            "refund.succeeded" => (
                json!({"refund_no": format!("TK-{aggregate_id}"), "order_id": self.order_id,
                       "order_no": self.order_no, "customer_id": customer_id, "amount_cent": 100}),
                "refund",
                aggregate_id,
            ),
            "coupon.arrived" => (
                json!({"customer_id": customer_id, "coupon_id": self.coupon_id,
                       "coupon_instance_id": aggregate_id, "name": "测试优惠券"}),
                "coupon_instance",
                aggregate_id,
            ),
            other => panic!("unknown event {other}"),
        }
    }

    async fn set_settings(&self, inapp: bool, subscribe: bool, gateway: &str, key: &str) {
        let (status, body) = put(
            &self.router,
            "/api/v1/admin/notification-settings",
            &self.notifier,
            Some(key),
            Some(json!({
                "inapp_enabled": inapp,
                "subscribe_enabled": subscribe,
                "gateway_mode": gateway,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "更新通知开关失败：{body}");
    }

    async fn set_preference(&self, token: &str, node: &str, subscribed: bool, key: &str) {
        let (status, body) = post(
            &self.router,
            "/api/v1/customers/me/subscription-preferences",
            token,
            Some(key),
            Some(json!({"node": node, "subscribed": subscribed})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "更新订阅意向失败：{body}");
    }

    async fn run_outbox(&self) {
        let worker = self
            .state
            .outbox_worker(Arc::new(b2b_app::worker::dispatcher(&self.state)));
        for _ in 0..20 {
            let handled = worker.run_once().await.expect("outbox 消费");
            if handled == 0 {
                return;
            }
        }
        panic!("outbox 消费未在 20 轮内清空");
    }
}

/// U202/U203：九节点全量触发与去重、模板覆盖、开关/订阅意向/本地适配器三路径与发送记录。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u202_u203_nodes_templates_settings_and_subscription_paths() {
    let _settings_guard = settings_lock().lock().await;
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    fx.set_settings(true, true, "success", &format!("init-{tag}"))
        .await;
    let events = [
        ("order.submitted", 9101_i64),
        ("payment.succeeded", 9102),
        ("outbound.confirmed", 9103),
        ("delivery.assigned", 9104),
        ("delivery.started", 9105),
        ("order.signed", 9106),
        ("after_sale.updated", 9107),
        ("refund.succeeded", 9108),
        ("coupon.arrived", 9109),
    ];
    // 1) 全 9 节点各处理两次（重复事件幂等）：通知/未触达/发送记录均只 1 条/节点。
    for (event_type, aggregate_id) in events {
        let (payload, aggregate_type, id) = fx
            .event_payload(event_type, aggregate_id, fx.customer_a_id)
            .await;
        fx.handle_event(event_type, aggregate_type, id, payload.clone())
            .await;
        fx.handle_event(event_type, aggregate_type, id, payload)
            .await;
    }
    let nodes: Vec<String> = sqlx::query_scalar(
        "SELECT node FROM notifications WHERE customer_id = $1 AND user_id IS NULL ORDER BY node",
    )
    .bind(fx.customer_a_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读通知");
    assert_eq!(nodes.len(), 9, "九节点各一条站内通知：{nodes:?}");
    for expected in [
        "order_submitted",
        "payment_succeeded",
        "outbound_created",
        "delivery_assigned",
        "delivery_started",
        "order_signed",
        "after_sale_updated",
        "refund_result",
        "coupon_arrived",
    ] {
        assert!(
            nodes.iter().any(|node| node == expected),
            "缺少节点 {expected}：{nodes:?}"
        );
    }
    let inapp_statuses: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT status FROM notifications WHERE customer_id = $1 AND channel = 'inapp'",
    )
    .bind(fx.customer_a_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读状态");
    assert_eq!(
        inapp_statuses,
        vec!["sent".to_owned()],
        "站内通知 must be sent"
    );
    let untouched_total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM notification_untouched WHERE customer_id = $1")
            .bind(fx.customer_a_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读未触达");
    assert_eq!(
        untouched_total, 9,
        "未授权路径应每节点一行未触达（重复事件不重复）"
    );
    let attempts_total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_send_attempts WHERE customer_id = $1",
    )
    .bind(fx.customer_a_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读发送记录");
    assert_eq!(attempts_total, 9, "每节点一条发送尝试（未授权→untouched）");
    let reasons: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT node, status, reason FROM notification_send_attempts WHERE customer_id = $1 ORDER BY node",
    )
    .bind(fx.customer_a_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读发送原因");
    assert!(
        reasons
            .iter()
            .all(|(_, status, reason)| status == "untouched" && reason == "not_authorized")
    );

    // 2) 模板覆盖：customer B 的 delivery_assigned 使用自定义模板渲染。
    let (status, body) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/delivery_assigned",
        &fx.notifier,
        Some(&format!("u203-tpl-{tag}")),
        Some(json!({
            "title": "派单通知 {{courier_name}}",
            "body_template": "订单 {{order_no}} 已派给 {{courier_name}}（{{courier_phone}}）",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "模板更新失败：{body}");
    assert_eq!(body["custom"], true);
    let (payload, aggregate_type, id) = fx
        .event_payload("delivery.assigned", 9201, fx.customer_b_id)
        .await;
    fx.handle_event("delivery.assigned", aggregate_type, id, payload)
        .await;
    let (title, body_text): (String, String) = sqlx::query_as(
        "SELECT title, body FROM notifications
          WHERE customer_id = $1 AND node = 'delivery_assigned'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读模板通知");
    assert_eq!(title, "派单通知 配送员甲");
    assert_eq!(
        body_text,
        format!("订单 {} 已派给 配送员甲（13900001111）", fx.order_no)
    );

    // 3) 订阅意向/适配器三路径（customer B，按节点区分）。
    // 3a) 显式未订阅（no_subscription）
    fx.set_preference(
        &fx.customer_b_token,
        "after_sale_updated",
        false,
        &format!("pref-f-{tag}"),
    )
    .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("after_sale.updated", 9301, fx.customer_b_id)
        .await;
    fx.handle_event("after_sale.updated", aggregate_type, id, payload)
        .await;
    let row: (String, String) = sqlx::query_as(
        "SELECT status, reason FROM notification_send_attempts
          WHERE customer_id = $1 AND node = 'after_sale_updated'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读未订阅尝试");
    assert_eq!(row, ("untouched".to_owned(), "no_subscription".to_owned()));
    let untouched_reason: String = sqlx::query_scalar(
        "SELECT reason FROM notification_untouched
          WHERE customer_id = $1 AND node = 'after_sale_updated'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读未订阅未触达");
    assert_eq!(untouched_reason, "no_subscription");

    // 3b) 已订阅 + 本地网关成功 → sent（不落未触达）
    fx.set_preference(
        &fx.customer_b_token,
        "refund_result",
        true,
        &format!("pref-t-{tag}"),
    )
    .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("refund.succeeded", 9302, fx.customer_b_id)
        .await;
    fx.handle_event("refund.succeeded", aggregate_type, id, payload)
        .await;
    let sent_row: (String, String) = sqlx::query_as(
        "SELECT status, reason FROM notification_send_attempts
          WHERE customer_id = $1 AND node = 'refund_result'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读成功尝试");
    assert_eq!(sent_row, ("sent".to_owned(), String::new()));
    let untouched_refund: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_untouched WHERE customer_id = $1 AND node = 'refund_result'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读未触达");
    assert_eq!(untouched_refund, 0, "发送成功不落未触达");

    // 3c) 已订阅 + 网关模拟失败 → failed + 未触达 send_failed
    fx.set_settings(true, true, "failure", &format!("set-fail-{tag}"))
        .await;
    fx.set_preference(
        &fx.customer_b_token,
        "coupon_arrived",
        true,
        &format!("pref-c-{tag}"),
    )
    .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("coupon.arrived", 9303, fx.customer_b_id)
        .await;
    fx.handle_event("coupon.arrived", aggregate_type, id, payload)
        .await;
    let failed_row: (String, String) = sqlx::query_as(
        "SELECT status, reason FROM notification_send_attempts
          WHERE customer_id = $1 AND node = 'coupon_arrived'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读失败尝试");
    assert_eq!(failed_row, ("failed".to_owned(), "send_failed".to_owned()));
    let failed_untouched: String = sqlx::query_scalar(
        "SELECT reason FROM notification_untouched WHERE customer_id = $1 AND node = 'coupon_arrived'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读失败未触达");
    assert_eq!(failed_untouched, "send_failed");

    // 3d) 已订阅 + 网关未启用（disabled）→ untouched gateway_disabled
    fx.set_settings(true, true, "disabled", &format!("set-off-{tag}"))
        .await;
    fx.set_preference(
        &fx.customer_b_token,
        "payment_succeeded",
        true,
        &format!("pref-p-{tag}"),
    )
    .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("payment.succeeded", 9304, fx.customer_b_id)
        .await;
    fx.handle_event("payment.succeeded", aggregate_type, id, payload)
        .await;
    let disabled_row: (String, String) = sqlx::query_as(
        "SELECT status, reason FROM notification_send_attempts
          WHERE customer_id = $1 AND node = 'payment_succeeded'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读未启用尝试");
    assert_eq!(
        disabled_row,
        ("untouched".to_owned(), "gateway_disabled".to_owned())
    );
    let disabled_reason: String = sqlx::query_scalar(
        "SELECT reason FROM notification_untouched WHERE customer_id = $1 AND node = 'payment_succeeded'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读未启用未触达");
    assert_eq!(disabled_reason, "gateway_disabled");

    // 3e) 管理端关闭订阅开关 → 仍写站内通知，订阅尝试 untouched subscribe_disabled
    fx.set_settings(true, false, "success", &format!("set-sub-off-{tag}"))
        .await;
    fx.set_preference(
        &fx.customer_b_token,
        "outbound_created",
        true,
        &format!("pref-o-{tag}"),
    )
    .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("outbound.confirmed", 9305, fx.customer_b_id)
        .await;
    fx.handle_event("outbound.confirmed", aggregate_type, id, payload)
        .await;
    let sub_off_row: (String, String) = sqlx::query_as(
        "SELECT status, reason FROM notification_send_attempts
          WHERE customer_id = $1 AND node = 'outbound_created'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读订阅关闭尝试");
    assert_eq!(
        sub_off_row,
        ("untouched".to_owned(), "subscribe_disabled".to_owned())
    );
    let inapp_outbound: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE customer_id = $1 AND node = 'outbound_created'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读站内通知");
    assert_eq!(inapp_outbound, 1, "关闭订阅开关不影响站内通知");

    // 3f) P2-1：关闭站内通知 + 重复消费同一事件，发送尝试先占位去重，只调用一次网关。
    fx.set_settings(false, true, "success", &format!("set-inapp-off-{tag}"))
        .await;
    fx.set_preference(
        &fx.customer_b_token,
        "order_signed",
        true,
        &format!("pref-s-{tag}"),
    )
    .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("order.signed", 9306, fx.customer_b_id)
        .await;
    fx.handle_event("order.signed", aggregate_type, id, payload.clone())
        .await;
    fx.handle_event("order.signed", aggregate_type, id, payload)
        .await;
    let no_inapp: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE customer_id = $1 AND node = 'order_signed'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读站内通知");
    assert_eq!(no_inapp, 0, "inapp_enabled=false 不写站内通知");
    let duplicate_attempts: Vec<(String, String)> = sqlx::query_as(
        "SELECT status, reason FROM notification_send_attempts
          WHERE customer_id = $1 AND node = 'order_signed' ORDER BY id",
    )
    .bind(fx.customer_b_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读发送尝试");
    assert_eq!(
        duplicate_attempts,
        vec![("sent".to_owned(), String::new())],
        "关闭站内通知时重复消费也只能占位一次、只发送一次"
    );

    // 恢复默认设置（避免影响其他用例）。
    fx.set_settings(true, true, "success", &format!("set-restore-{tag}"))
        .await;

    // 4) 授权/模板/开关审计落库。
    let subscription_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'subscription.preference_updated' AND object_id = $1",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读订阅审计");
    assert!(
        subscription_audits >= 4,
        "订阅意向更新应逐次留痕：{subscription_audits}"
    );
    let template_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'notification.template_updated'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读模板审计");
    assert!(template_audits >= 1);
    let settings_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'notification.settings_updated'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读开关审计");
    assert!(settings_audits >= 4);

    // 5) 领券生产 `coupon.arrived` 同事务入 outbox → worker → 通知（端到端）。
    let (status, claimed) = post(
        &fx.router,
        &format!("/api/v1/coupons/{}/claim", fx.coupon_id),
        &fx.customer_a_token,
        Some(&format!("claim-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "领券失败：{claimed}");
    let instance_id: i64 = sqlx::query_scalar(
        "SELECT id FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2 ORDER BY id DESC LIMIT 1",
    )
    .bind(fx.coupon_id)
    .bind(fx.customer_a_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读券实例");
    let outbox_status: String =
        sqlx::query_scalar("SELECT status FROM outbox_events WHERE dedupe_key = $1")
            .bind(format!("coupon.arrived:{instance_id}"))
            .fetch_one(&fx.pool)
            .await
            .expect("领券应同事务入 outbox coupon.arrived");
    assert_eq!(outbox_status, "pending");
    fx.run_outbox().await;
    let now_done: String =
        sqlx::query_scalar("SELECT status FROM outbox_events WHERE dedupe_key = $1")
            .bind(format!("coupon.arrived:{instance_id}"))
            .fetch_one(&fx.pool)
            .await
            .expect("读 outbox 状态");
    assert_eq!(now_done, "done");
    let claimed_note: String = sqlx::query_scalar(
        "SELECT body FROM notifications
          WHERE customer_id = $1 AND node = 'coupon_arrived' AND body LIKE '%测试优惠券%'",
    )
    .bind(fx.customer_a_id)
    .fetch_optional(&fx.pool)
    .await
    .expect("读领券到账通知")
    .unwrap_or_default();
    assert!(
        claimed_note.contains("测试优惠券"),
        "领券到账通知应包含券名：{claimed_note}"
    );

    // 还原模板为内置默认文案（避免自定义模板影响其他用例）。
    let (status, _) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/delivery_assigned",
        &fx.notifier,
        Some(&format!("u203-tpl-restore-{tag}")),
        Some(json!({
            "title": "订单已派单",
            "body_template": "订单 {{order_no}} 已分配配送员 {{courier_name}}（{{courier_phone}}）",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// U204：通知中心鉴权（本人隔离/跨客户 403/已读幂等）+ 后台模板/开关/重发（notification.manage）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u204_notification_center_auth_and_admin_resend() {
    let _settings_guard = settings_lock().lock().await;
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    fx.set_settings(true, true, "success", &format!("init-{tag}"))
        .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("order.submitted", 9401, fx.customer_a_id)
        .await;
    fx.handle_event("order.submitted", aggregate_type, id, payload)
        .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("after_sale.updated", 9402, fx.customer_a_id)
        .await;
    fx.handle_event("after_sale.updated", aggregate_type, id, payload)
        .await;
    let (payload, aggregate_type, id) = fx
        .event_payload("order.submitted", 9403, fx.customer_b_id)
        .await;
    fx.handle_event("order.submitted", aggregate_type, id, payload)
        .await;

    // 列表：客户只见本人，分页与未读正确。
    let (status, list_a) = get(
        &fx.router,
        "/api/v1/customers/me/notifications?page=1&page_size=1",
        &fx.customer_a_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list_a}");
    let items = list_a["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "分页 page_size=1");
    assert_eq!(list_a["page"]["total"], 2, "客户 A 共 2 条通知");
    assert_eq!(list_a["page"]["unread"], 2);
    assert_eq!(items[0]["is_read"], false);
    let a_notification_ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM notifications WHERE customer_id = $1 ORDER BY id")
            .bind(fx.customer_a_id)
            .fetch_all(&fx.pool)
            .await
            .expect("读 A 通知 id");
    let (status, list_b) = get(
        &fx.router,
        "/api/v1/customers/me/notifications",
        &fx.customer_b_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list_b}");
    assert_eq!(list_b["page"]["total"], 1, "客户 B 只见本人 1 条");
    let b_items = list_b["items"].as_array().unwrap();
    assert!(
        b_items
            .iter()
            .all(|item| !a_notification_ids.contains(&item["notification_id"].as_i64().unwrap()))
    );
    let (status, _) = call(
        &fx.router,
        Method::GET,
        "/api/v1/customers/me/notifications",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 已读：缺幂等键 422；跨客户 403；本人成功且重放一致。
    let target_id = a_notification_ids[0];
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/customers/me/notifications/{target_id}/read"),
        &fx.customer_a_token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "缺幂等键应 422");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/customers/me/notifications/{target_id}/read"),
        &fx.customer_b_token,
        Some(&format!("read-cross-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨客户已读应 403");
    let read_key = format!("read-{tag}");
    let (status, read_body) = post(
        &fx.router,
        &format!("/api/v1/customers/me/notifications/{target_id}/read"),
        &fx.customer_a_token,
        Some(&read_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read_body}");
    assert_eq!(read_body["is_read"], true);
    assert!(read_body["read_at"].as_str().is_some());
    let (status, replay_body) = post(
        &fx.router,
        &format!("/api/v1/customers/me/notifications/{target_id}/read"),
        &fx.customer_a_token,
        Some(&read_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        replay_body["read_at"], read_body["read_at"],
        "重放已读时间一致"
    );
    let (status, list_after) = get(
        &fx.router,
        "/api/v1/customers/me/notifications",
        &fx.customer_a_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list_after["page"]["unread"], 1, "已读后未读数减一");

    // 订阅意向：9 节点默认、缺键 422、非法节点 422、授权留痕。
    let (status, prefs) = get(
        &fx.router,
        "/api/v1/customers/me/subscription-preferences",
        &fx.customer_a_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{prefs}");
    assert_eq!(prefs["items"].as_array().unwrap().len(), 9);
    assert!(
        prefs["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["subscribed"] == false)
    );
    let (status, _) = post(
        &fx.router,
        "/api/v1/customers/me/subscription-preferences",
        &fx.customer_a_token,
        None,
        Some(json!({"node": "order_submitted", "subscribed": true})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = post(
        &fx.router,
        "/api/v1/customers/me/subscription-preferences",
        &fx.customer_a_token,
        Some(&format!("pref-bad-{tag}")),
        Some(json!({"node": "unknown_node", "subscribed": true})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    fx.set_preference(
        &fx.customer_a_token,
        "order_submitted",
        true,
        &format!("pref-a-{tag}"),
    )
    .await;
    let (status, prefs_after) = get(
        &fx.router,
        "/api/v1/customers/me/subscription-preferences",
        &fx.customer_a_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let order_pref = prefs_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["node"] == "order_submitted")
        .unwrap();
    assert_eq!(order_pref["subscribed"], true);
    assert!(
        order_pref["authorized_at"].as_str().is_some(),
        "订阅授权应留痕"
    );

    // 后台鉴权：无 notification.manage 403；缺键 422。
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/notification-templates",
        &fx.no_perm,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/notification-settings",
        &fx.no_perm,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/notifications/{target_id}/resend"),
        &fx.no_perm,
        Some(&format!("resend-deny-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, templates) = get(
        &fx.router,
        "/api/v1/admin/notification-templates",
        &fx.notifier,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{templates}");
    assert_eq!(templates["items"].as_array().unwrap().len(), 9);
    let (status, body) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/order_submitted",
        &fx.notifier,
        None,
        Some(json!({"title": "自定义标题", "body_template": "订单 {{order_no}}"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "模板缺幂等键应 422：{body}"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/notification-settings",
        &fx.notifier,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = put(
        &fx.router,
        "/api/v1/admin/notification-settings",
        &fx.notifier,
        Some(&format!("bad-gw-{tag}")),
        Some(json!({"inapp_enabled": true, "subscribe_enabled": true, "gateway_mode": "wechat"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法网关模式应 422：{body}"
    );

    // 重发：缺键 422、成功幂等、同键异参 409、失败/未授权路径、审计。
    let resend_uri = format!("/api/v1/admin/notifications/{target_id}/resend");
    let (status, _) = post(&fx.router, &resend_uri, &fx.notifier, None, None).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "重发缺幂等键应 422"
    );
    let resend_key = format!("resend-{tag}");
    let (status, first) = post(
        &fx.router,
        &resend_uri,
        &fx.notifier,
        Some(&resend_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重发失败：{first}");
    assert_eq!(
        first["status"], "sent",
        "客户已订阅且网关成功应 sent：{first}"
    );
    let attempt_id = first["attempt_id"].as_i64().expect("attempt_id");
    let (status, replay) = post(
        &fx.router,
        &resend_uri,
        &fx.notifier,
        Some(&resend_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["attempt_id"], attempt_id, "重放返回同一发送记录");
    let attempts_for_notification: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_send_attempts WHERE notification_id = $1 AND dedupe_key LIKE 'resend:%'",
    )
    .bind(target_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读重发次数");
    assert_eq!(attempts_for_notification, 1, "同键重放不重复发送");
    let resent_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action = 'notification.resent' AND object_id = $1",
    )
    .bind(target_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读重发审计");
    assert_eq!(resent_audits, 1);
    // 同键异参（换通知 id）→ 409
    let other_notification = a_notification_ids[1];
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/notifications/{other_notification}/resend"),
        &fx.notifier,
        Some(&resend_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{conflict}");
    // 失败路径：网关模拟失败 → failed + 未触达 send_failed
    fx.set_settings(true, true, "failure", &format!("resend-fail-set-{tag}"))
        .await;
    let (status, failed) = post(
        &fx.router,
        &resend_uri,
        &fx.notifier,
        Some(&format!("resend-fail-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{failed}");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["reason"], "send_failed");
    // 未授权路径：客户 B 未订阅 order_submitted → untouched not_authorized
    let b_notification_id: i64 = sqlx::query_scalar(
        "SELECT id FROM notifications WHERE customer_id = $1 AND node = 'order_submitted'",
    )
    .bind(fx.customer_b_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读 B 通知");
    let (status, untouched) = post(
        &fx.router,
        &format!("/api/v1/admin/notifications/{b_notification_id}/resend"),
        &fx.notifier,
        Some(&format!("resend-b-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{untouched}");
    assert_eq!(untouched["status"], "untouched");
    assert_eq!(untouched["reason"], "not_authorized");
    let (status, missing) = post(
        &fx.router,
        "/api/v1/admin/notifications/999999999/resend",
        &fx.notifier,
        Some(&format!("resend-missing-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    // 恢复设置。
    fx.set_settings(true, true, "success", &format!("resend-restore-{tag}"))
        .await;
}
