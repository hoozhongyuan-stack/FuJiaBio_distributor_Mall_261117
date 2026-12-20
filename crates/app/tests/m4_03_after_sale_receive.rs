//! M4-03 售后收货与退货回库成本（真实数据库，U131/U133/U146/U26/U184）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_03_after_sale_receive -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖：
//! - U131：退货售后审核通过 → 仓库登记 2 箱实收/可回库 → `refund_pending`；
//!   回库 24 瓶、金额 78 元（原出库成本 3.25），流水 `return_in` 1 条（`ref_type='after_sale_item'`）；
//!   订单状态/订单行退款退货字段不变（P3-9：留给 M4-04 同事务更新）；
//! - U133：实收 2 箱其中 1 箱破损 → 仅 12 瓶/39 元回库，`received_mismatch=true`，流水 1 条；
//! - U146/U26：按原出库成本回补并重算加权均价；当前库存为 0 时以回库成本为新均价；
//! - U184：并发收货只回补一次（状态条件更新串行 + 唯一索引兜底）；
//! - 授权：`after_sale.receive` + 仓库范围；客户/无权限/跨仓 403；行级超量 422。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use tower::ServiceExt;

const PASSWORD: &str = "M4-03-pass";

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    other_warehouse_id: i64,
    customer_id: i64,
    customer_token: String,
    sku_id: i64,
    box_unit_id: i64,
    courier_id: i64,
    /// after_sale.view/manage/receive，全部仓库。
    staff: String,
    /// 仅 after_sale.receive，全部仓库。
    receive_only: String,
    /// after_sale.receive，但仅可见另一个仓库。
    restricted: String,
    /// 仅 order.view。
    no_perm: String,
    /// after_sale.view/receive + cost.view（can_view_cost=true）。
    cost_viewer: String,
}

struct SeededOrder {
    order_no: String,
    order_id: i64,
    order_item_id: i64,
}

impl Fixture {
    async fn seed_order(&self, suffix: &str) -> SeededOrder {
        let suffix = format!("{}{suffix}", self.tag);
        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 52000, 52000, now() + interval '1 day')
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
                     'self', $4, 'cod', 'completed', 52000, 52000, 52000,
                     '丁老板', '13900003333', '上海市浦东新区 M4 路 3 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M4 收货测试品', '500ml×12', '箱', 12, 10, 120,
                     5200, 'base', 52000, 52000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at)
             VALUES ($1, $2, $3, 'completed', $4, now(), now())",
        )
        .bind(format!("PS2026{suffix}"))
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.courier_id)
        .execute(&self.pool)
        .await
        .expect("种已完成任务");
        // 原销售出库成本快照：3.25 元/瓶；10 箱 = 120 瓶，出库总额 390 元。
        let outbound_id: i64 = sqlx::query_scalar(
            "INSERT INTO outbounds
               (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_at)
             VALUES ($1, $2, $3, 'sale', 'confirmed', 390, now())
             RETURNING id",
        )
        .bind(format!("CK2026{suffix}"))
        .bind(order_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种销售出库单");
        sqlx::query(
            "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
             VALUES ($1, $2, 120, 3.25, 390)",
        )
        .bind(outbound_id)
        .bind(self.sku_id)
        .execute(&self.pool)
        .await
        .expect("种销售出库明细");
        SeededOrder {
            order_no,
            order_id,
            order_item_id,
        }
    }

    /// 种零成本赠品单：新 SKU 原销售出库成本 0。
    ///
    /// 期初库存 100 瓶 / 400 元：`ck_stock_zero_balance_zero_value` 禁止
    /// `on_hand > 0` 且 `cost_value = 0`，因此零成本回库在已有正货值余额上验证
    /// 「货值不变（回库金额 0）、数量照常增加、均价按余额自然重算」。
    async fn seed_zero_cost_order(&self, suffix: &str) -> (SeededOrder, i64) {
        let suffix = format!("{}{suffix}", self.tag);
        let gift_sku_id: i64 = sqlx::query_scalar(
            "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
             SELECT product_id, $1, '500ml×12', '瓶', 0.5, 'on'
               FROM skus WHERE id = $2
             RETURNING id",
        )
        .bind(format!("M4G3{suffix}"))
        .bind(self.sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("种零成本规格");
        let gift_unit_id: i64 = sqlx::query_scalar(
            "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
             VALUES ($1, '箱', 12, 5200) RETURNING id",
        )
        .bind(gift_sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("种零成本箱");
        sqlx::query(
            "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
             VALUES ($1, $2, 100, 0, 400)",
        )
        .bind(self.warehouse_id)
        .bind(gift_sku_id)
        .execute(&self.pool)
        .await
        .expect("种零成本库存");

        let order_no = format!("XS2026{suffix}");
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 52000, 52000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种赠品报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3,
                     (SELECT user_id FROM identities WHERE id =
                        (SELECT identity_id FROM customers WHERE id = $3)),
                     'self', $4, 'cod', 'completed', 52000, 52000, 52000,
                     '丁老板', '13900003333', '上海市浦东新区 M4 路 3 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种赠品订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, 'M4 零成本赠品', '500ml×12', '箱', 12, 10, 120,
                     5200, 'base', 52000, 52000, 300)
             RETURNING id",
        )
        .bind(order_id)
        .bind(gift_sku_id)
        .bind(gift_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种赠品订单行");
        sqlx::query(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at)
             VALUES ($1, $2, $3, 'completed', $4, now(), now())",
        )
        .bind(format!("PS2026{suffix}"))
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.courier_id)
        .execute(&self.pool)
        .await
        .expect("种赠品已完成任务");
        // 原销售出库成本为 0（赠品/零成本期初）。
        let outbound_id: i64 = sqlx::query_scalar(
            "INSERT INTO outbounds
               (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_at)
             VALUES ($1, $2, $3, 'sale', 'confirmed', 0, now())
             RETURNING id",
        )
        .bind(format!("CK2026{suffix}"))
        .bind(order_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种零成本出库单");
        sqlx::query(
            "INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
             VALUES ($1, $2, 120, 0, 0)",
        )
        .bind(outbound_id)
        .bind(gift_sku_id)
        .execute(&self.pool)
        .await
        .expect("种零成本出库明细");
        (
            SeededOrder {
                order_no,
                order_id,
                order_item_id,
            },
            gift_sku_id,
        )
    }

    /// 客户提交退货退款并由客服审核通过 → `awaiting_goods`，返回售后单号。
    async fn approved_return(&self, suffix: &str, order: &SeededOrder) -> String {
        let (status, created) = post(
            &self.router,
            &format!("/api/v1/orders/{}/after-sales", order.order_no),
            &self.customer_token,
            &format!("create-{suffix}-{}", self.tag),
            json!({
                "kind": "return_refund",
                "reason": "退货",
                "items": [{"order_item_id": order.order_item_id, "qty": 2, "refund_cent": 9600}]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "提交退货售后失败：{created}");
        let after_sale_no = created["after_sale_no"].as_str().expect("单号").to_owned();
        let (status, reviewed) = post(
            &self.router,
            &format!("/api/v1/after-sales/{after_sale_no}/review"),
            &self.staff,
            &format!("review-{suffix}-{}", self.tag),
            json!({"decision": "approve"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "审核失败：{reviewed}");
        assert_eq!(reviewed["status"], "awaiting_goods");
        after_sale_no
    }

    async fn stock_balance(&self) -> (i64, String) {
        self.stock_balance_of(self.sku_id).await
    }

    async fn stock_balance_of(&self, sku_id: i64) -> (i64, String) {
        sqlx::query_as(
            "SELECT on_hand, cost_value::text FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("读库存余额")
    }

    async fn movement_count(&self, after_sale_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM stock_movements m
               JOIN after_sale_items asi ON asi.id = m.ref_id
               JOIN after_sales a ON a.id = asi.after_sale_id
              WHERE m.ref_type = 'after_sale_item' AND a.after_sale_no = $1",
        )
        .bind(after_sale_no)
        .fetch_one(&self.pool)
        .await
        .expect("读售后回库流水数")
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
    let (status, _, value) = send(router, request).await;
    (status, value)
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

async fn seed_customer(pool: &PgPool, tag: &str) -> (i64, String) {
    let token = format!("m4-03-{tag}-customer");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m4_03_customer_{tag}"))
            .bind(format!("136{tag}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4KH03{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, $2, $3, 'approved', now()) RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("M4 收货客户{tag}"))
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
    can_view_cost: bool,
) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, $2, $3, 'all', 'all', $4, $5, NULL)
         RETURNING id",
    )
    .bind(format!("M4-03-group-{suffix}-{tag}"))
    .bind(all_warehouses)
    .bind(warehouse_ids)
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_03_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_03_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST03{suffix}{tag}"))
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
         VALUES ($1, 'M4 收货一仓', false) RETURNING id",
    )
    .bind(format!("M4W3{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, 'M4 收货二仓', false) RETURNING id",
    )
    .bind(format!("M4W3{tag}B"))
    .fetch_one(&pool)
    .await
    .expect("种二仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4收货分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 收货测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M4P3{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M4S3{tag}"))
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
    // 期初库存 100 瓶 / 400 元（均价 4.00，用来验证回库后加权均价重算）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 100, 0, 400)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");

    let courier_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_03_courier_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user)
    .bind(format!("M4PS03{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, '收货配送员', $2) RETURNING id",
    )
    .bind(courier_identity)
    .bind(format!("138{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员");

    let (customer_id, customer_token) = seed_customer(&pool, tag).await;

    let full = add_staff(
        &pool,
        tag,
        "full",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
        ],
        true,
        Vec::new(),
        false,
    )
    .await;
    let receive_only = add_staff(
        &pool,
        tag,
        "recv",
        vec!["after_sale.receive".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let restricted = add_staff(
        &pool,
        tag,
        "restrict",
        vec!["after_sale.receive".to_owned()],
        false,
        vec![other_warehouse_id],
        false,
    )
    .await;
    let no_perm = add_staff(
        &pool,
        tag,
        "none",
        vec!["order.view".to_owned()],
        true,
        Vec::new(),
        false,
    )
    .await;
    let cost_viewer = add_staff(
        &pool,
        tag,
        "cost",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.receive".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
        Vec::new(),
        true,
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
    let receive_only = staff_login(&router, &receive_only).await;
    let restricted = staff_login(&router, &restricted).await;
    let no_perm = staff_login(&router, &no_perm).await;
    let cost_viewer = staff_login(&router, &cost_viewer).await;

    Some(Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        other_warehouse_id,
        customer_id,
        customer_token,
        sku_id,
        box_unit_id,
        courier_id,
        staff,
        receive_only,
        restricted,
        no_perm,
        cost_viewer,
    })
}

#[tokio::test]
async fn u131_u133_receive_restock_mismatch_idempotency_and_auth() {
    let tag = format!("m403{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let _ = (fx.other_warehouse_id, fx.customer_id);

    let order = fx.seed_order("a").await;
    let after_sale_no = fx.approved_return("a", &order).await;
    let body = json!({
        "warehouse_id": fx.warehouse_id,
        "remark": "完好",
        "items": [{
            "order_item_id": order.order_item_id,
            "received_qty": 2,
            "restock_qty": 2,
            "damage_qty": 0
        }]
    });
    let uri = format!("/api/v1/after-sales/{after_sale_no}/receive");

    // 授权：客户、无权限、跨仓均 403。
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.customer_token,
        &format!("recv-cust-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不得登记收货");
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.no_perm,
        &format!("recv-none-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 after_sale.receive 应 403"
    );
    let (status, _) = post(
        &fx.router,
        &uri,
        &fx.restricted,
        &format!("recv-cross-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "跨仓收货应 403");

    // 行级校验：实收超申请量、可回库+破损超实收 → 422 RETURN_QTY_EXCEEDS。
    let (status, over) = post(
        &fx.router,
        &uri,
        &fx.receive_only,
        &format!("recv-over-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "order_item_id": order.order_item_id,
                "received_qty": 3,
                "restock_qty": 3,
                "damage_qty": 0
            }]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "超实收应 422：{over}"
    );
    assert_eq!(over["code"], "RETURN_QTY_EXCEEDS");
    let (status, split_over) = post(
        &fx.router,
        &uri,
        &fx.receive_only,
        &format!("recv-split-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "order_item_id": order.order_item_id,
                "received_qty": 2,
                "restock_qty": 2,
                "damage_qty": 1
            }]
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "可回库+破损超实收应 422：{split_over}"
    );
    assert_eq!(split_over["code"], "RETURN_QTY_EXCEEDS");

    // U131：登记实收 2 箱、可回库 2、破损 0（用仅 after_sale.receive 的身份）。
    let (status, received) = post(
        &fx.router,
        &uri,
        &fx.receive_only,
        &format!("recv-ok-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "收货登记失败：{received}");
    assert_eq!(received["status"], "refund_pending");
    assert_eq!(received["warehouse_id"], fx.warehouse_id);
    assert!(received["received_at"].is_string());
    assert!(received["received_by"].is_i64());
    assert_eq!(received["received_mismatch"], false);
    assert_eq!(received["items"][0]["received_qty"], 2);
    assert_eq!(received["items"][0]["restock_qty"], 2);
    assert_eq!(received["items"][0]["damage_qty"], 0);
    // P1：无 cost.view 的收货身份响应不得返回成本/货值（R12/U186）。
    assert!(
        received["items"][0]["restock_unit_cost"].is_null(),
        "无 cost.view 的收货响应不得含成本：{received}"
    );
    assert!(
        received["items"][0]["restock_value"].is_null(),
        "无 cost.view 的收货响应不得含货值：{received}"
    );

    // 库存：100+24=124 瓶；400+78=478 元；流水 1 条 return_in/after_sale_item。
    assert_eq!(fx.stock_balance().await, (124, "478.00000000".to_owned()));
    assert_eq!(fx.movement_count(&after_sale_no).await, 1);
    let movement: (String, String, i64, String, String, String, i64) = sqlx::query_as(
        "SELECT m.kind, m.ref_type, m.qty_delta, m.unit_cost::text, m.amount_delta::text, a.status,
                (SELECT count(*)::bigint FROM after_sale_status_logs l
                  JOIN after_sales a2 ON a2.id = l.after_sale_id
                 WHERE a2.after_sale_no = $1)
           FROM stock_movements m
           JOIN after_sale_items asi ON asi.id = m.ref_id
           JOIN after_sales a ON a.id = asi.after_sale_id
          WHERE m.ref_type = 'after_sale_item' AND a.after_sale_no = $1",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读回库流水");
    assert_eq!(
        movement,
        (
            "return_in".to_owned(),
            "after_sale_item".to_owned(),
            24,
            "3.25000000".to_owned(),
            "78.00000000".to_owned(),
            "refund_pending".to_owned(),
            3,
        )
    );

    // 成本快照与订单不变（P3-9：订单行退款/退货字段留给 M4-04 退款成功同事务更新）。
    let item_row: (i64, i64, i64, String, String) = sqlx::query_as(
        "SELECT received_qty, restock_qty, damage_qty, restock_unit_cost::text, restock_value::text
           FROM after_sale_items
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读售后明细");
    assert_eq!(
        item_row,
        (2, 2, 0, "3.25000000".to_owned(), "78.00000000".to_owned())
    );
    let order_row: (String, i64, i64, i64) = sqlx::query_as(
        "SELECT o.status, o.refunded_cent, oi.returned_qty, oi.refunded_cent
           FROM orders o JOIN order_items oi ON oi.order_id = o.id
          WHERE o.id = $1 AND oi.id = $2",
    )
    .bind(order.order_id)
    .bind(order.order_item_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读订单行");
    assert_eq!(order_row, ("completed".to_owned(), 0, 0, 0));

    // P1（R12/U186）：成本/货值按 cost_visible() 过滤。
    let detail_uri = format!("/api/v1/after-sales/{after_sale_no}");
    let (status, customer_detail) = get(&fx.router, &detail_uri, &fx.customer_token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "客户查看售后详情应 200：{customer_detail}"
    );
    assert!(
        customer_detail["items"][0]["restock_unit_cost"].is_null(),
        "客户不得看到回库成本：{customer_detail}"
    );
    assert!(
        customer_detail["items"][0]["restock_value"].is_null(),
        "客户不得看到回库货值：{customer_detail}"
    );

    let (status, staff_detail) = get(&fx.router, &detail_uri, &fx.staff).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "无 cost.view 员工查看详情应 200：{staff_detail}"
    );
    assert!(
        staff_detail["items"][0]["restock_unit_cost"].is_null(),
        "无 cost.view 员工不得看到回库成本：{staff_detail}"
    );
    assert!(
        staff_detail["items"][0]["restock_value"].is_null(),
        "无 cost.view 员工不得看到回库货值：{staff_detail}"
    );

    let (status, cost_detail) = get(&fx.router, &detail_uri, &fx.cost_viewer).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "有 cost.view 员工查看详情应 200：{cost_detail}"
    );
    assert_eq!(cost_detail["items"][0]["restock_unit_cost"], "3.25000000");
    assert_eq!(cost_detail["items"][0]["restock_value"], "78.00000000");

    // 列表同口径：客户「我的售后」/ 无 cost.view 后台 / 有 cost.view 后台。
    let (status, mine) = get(
        &fx.router,
        "/api/v1/customers/me/after-sales",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户售后列表应 200：{mine}");
    let mine_row = mine["items"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["after_sale_no"].as_str() == Some(after_sale_no.as_str()))
        })
        .expect("客户列表应含本售后单");
    assert!(mine_row["items"][0]["restock_unit_cost"].is_null());
    assert!(mine_row["items"][0]["restock_value"].is_null());

    let (status, admin_list) = get(&fx.router, "/api/v1/admin/after-sales", &fx.staff).await;
    assert_eq!(status, StatusCode::OK, "后台售后列表应 200：{admin_list}");
    let admin_row = admin_list["items"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["after_sale_no"].as_str() == Some(after_sale_no.as_str()))
        })
        .expect("后台列表应含本售后单");
    assert!(admin_row["items"][0]["restock_unit_cost"].is_null());
    assert!(admin_row["items"][0]["restock_value"].is_null());

    let (status, admin_cost_list) =
        get(&fx.router, "/api/v1/admin/after-sales", &fx.cost_viewer).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "有 cost.view 后台列表应 200：{admin_cost_list}"
    );
    let admin_cost_row = admin_cost_list["items"]
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row["after_sale_no"].as_str() == Some(after_sale_no.as_str()))
        })
        .expect("有成本权限列表应含本售后单");
    assert_eq!(
        admin_cost_row["items"][0]["restock_unit_cost"],
        "3.25000000"
    );
    assert_eq!(admin_cost_row["items"][0]["restock_value"], "78.00000000");

    // 幂等重放 + 同键异参 409 + 重复收货 409。
    let (status, replay) = post(
        &fx.router,
        &uri,
        &fx.receive_only,
        &format!("recv-ok-{tag}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重放应 200：{replay}");
    assert_eq!(replay["status"], "refund_pending");
    assert_eq!(fx.stock_balance().await, (124, "478.00000000".to_owned()));
    assert_eq!(fx.movement_count(&after_sale_no).await, 1);
    let (status, conflict) = post(
        &fx.router,
        &uri,
        &fx.receive_only,
        &format!("recv-ok-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "换了备注",
            "items": [{
                "order_item_id": order.order_item_id,
                "received_qty": 2,
                "restock_qty": 2,
                "damage_qty": 0
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{conflict}");
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");
    let (status, repeated) = post(
        &fx.router,
        &uri,
        &fx.receive_only,
        &format!("recv-again-{tag}"),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复收货应 409：{repeated}");
    assert_eq!(repeated["code"], "STATE_CONFLICT");
    assert_eq!(repeated["current_status"], "refund_pending");
    assert_eq!(repeated["allowed_actions"], json!(["initiate_refund"]));

    // U133：第二单实收 2 箱，1 箱可回库、1 箱破损 → 仅 12 瓶/39 元入库，mismatch=true。
    let order2 = fx.seed_order("b").await;
    let after_sale2 = fx.approved_return("b", &order2).await;
    let (status, damaged) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale2}/receive"),
        &fx.receive_only,
        &format!("recv-damaged-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "一箱破损",
            "items": [{
                "order_item_id": order2.order_item_id,
                "received_qty": 2,
                "restock_qty": 1,
                "damage_qty": 1
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "破损收货失败：{damaged}");
    assert_eq!(damaged["status"], "refund_pending");
    assert_eq!(damaged["received_mismatch"], true, "破损应转人工核对");
    assert_eq!(damaged["items"][0]["restock_qty"], 1);
    assert_eq!(damaged["items"][0]["damage_qty"], 1);
    assert_eq!(fx.stock_balance().await, (136, "517.00000000".to_owned()));
    assert_eq!(fx.movement_count(&after_sale2).await, 1);
    let damaged_item: (String, String) = sqlx::query_as(
        "SELECT restock_unit_cost::text, restock_value::text
           FROM after_sale_items
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&after_sale2)
    .fetch_one(&fx.pool)
    .await
    .expect("读破损明细");
    assert_eq!(
        damaged_item,
        ("3.25000000".to_owned(), "39.00000000".to_owned())
    );
}

#[tokio::test]
async fn u146_weighted_average_and_zero_stock_fallback() {
    let tag = format!("m403w{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let _ = (fx.customer_id, fx.courier_id, fx.box_unit_id);

    // 期初 100 瓶 / 400 元；退 2 箱按原出库成本 3.25 回补 24 瓶 / 78 元。
    let order = fx.seed_order("w1").await;
    let after_sale_no = fx.approved_return("w1", &order).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/receive"),
        &fx.staff,
        &format!("recv-w1-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "order_item_id": order.order_item_id,
                "received_qty": 2,
                "restock_qty": 2,
                "damage_qty": 0
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "加权均价收货失败：{body}");
    // 新均价 = (400 + 78) / (100 + 24) = 478 / 124 ≈ 3.85483871。
    assert_eq!(fx.stock_balance().await, (124, "478.00000000".to_owned()));
    let avg: (String,) = sqlx::query_as(
        "SELECT round(cost_value / on_hand, 8)::text FROM stock_balances
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读均价");
    assert_eq!(avg.0, "3.85483871");

    // 当前库存为 0：置零后回库 1 箱应以回库成本 3.25 为新均价，且恒等约束成立。
    sqlx::query(
        "UPDATE stock_balances SET on_hand = 0, reserved = 0, cost_value = 0
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("置零库存");
    let order2 = fx.seed_order("w2").await;
    let after_sale2 = fx.approved_return("w2", &order2).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale2}/receive"),
        &fx.staff,
        &format!("recv-w2-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "order_item_id": order2.order_item_id,
                "received_qty": 2,
                "restock_qty": 1,
                "damage_qty": 1
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "零库存回库失败：{body}");
    assert_eq!(fx.stock_balance().await, (12, "39.00000000".to_owned()));
    let avg2: (String, bool) = sqlx::query_as(
        "SELECT round(cost_value / on_hand, 8)::text, ((on_hand = 0) = (cost_value = 0))
           FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读零库存均价");
    assert_eq!(avg2.0, "3.25000000");
    assert!(avg2.1, "(on_hand=0)=(cost_value=0) 必须成立");
}

#[tokio::test]
async fn zero_cost_gift_sku_restock_succeeds_with_zero_cost_and_unchanged_value() {
    let tag = format!("m403g{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let _ = (fx.customer_id, fx.courier_id, fx.box_unit_id);
    let (order, gift_sku_id) = fx.seed_zero_cost_order("g").await;
    let after_sale_no = fx.approved_return("g", &order).await;
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/receive"),
        &fx.staff,
        &format!("recv-gift-{tag}"),
        json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "赠品退回",
            "items": [{
                "order_item_id": order.order_item_id,
                "received_qty": 2,
                "restock_qty": 2,
                "damage_qty": 0
            }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "零成本 SKU 回库应成功：{body}");
    assert_eq!(body["status"], "refund_pending");
    assert_eq!(body["items"][0]["restock_qty"], 2);
    assert_eq!(body["items"][0]["restock_unit_cost"], Value::Null);
    assert_eq!(body["items"][0]["restock_value"], Value::Null);

    // 数量照常回补 100+24=124 瓶；回库金额 0 → 库存货值保持 400 元不变，
    // 加权均价按余额自然重算为 400/124 ≈ 3.22580645，且零库存零金额恒等式成立。
    assert_eq!(
        fx.stock_balance_of(gift_sku_id).await,
        (124, "400.00000000".to_owned())
    );
    let avg: (String, bool) = sqlx::query_as(
        "SELECT round(cost_value / on_hand, 8)::text, ((on_hand = 0) = (cost_value = 0))
           FROM stock_balances WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(gift_sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读零成本均价");
    assert_eq!(avg.0, "3.22580645");
    assert!(avg.1, "(on_hand=0)=(cost_value=0) 必须成立");

    let snapshot: (String, String) = sqlx::query_as(
        "SELECT restock_unit_cost::text, restock_value::text
           FROM after_sale_items
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读零成本明细快照");
    assert_eq!(snapshot, ("0.00000000".to_owned(), "0.00000000".to_owned()));

    let movement: (String, i64, String, String) = sqlx::query_as(
        "SELECT m.kind, m.qty_delta, m.unit_cost::text, m.amount_delta::text
           FROM stock_movements m
           JOIN after_sale_items asi ON asi.id = m.ref_id
           JOIN after_sales a ON a.id = asi.after_sale_id
          WHERE m.ref_type = 'after_sale_item' AND a.after_sale_no = $1",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读零成本回库流水");
    assert_eq!(
        movement,
        (
            "return_in".to_owned(),
            24,
            "0.00000000".to_owned(),
            "0.00000000".to_owned()
        )
    );
}

#[tokio::test]
async fn u184_concurrent_receive_only_restocks_once() {
    let tag = format!("m403c{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let _ = (fx.customer_id, fx.courier_id, fx.box_unit_id);
    let order = fx.seed_order("c").await;
    let after_sale_no = fx.approved_return("c", &order).await;
    let uri = format!("/api/v1/after-sales/{after_sale_no}/receive");
    let body = json!({
        "warehouse_id": fx.warehouse_id,
        "items": [{
            "order_item_id": order.order_item_id,
            "received_qty": 2,
            "restock_qty": 2,
            "damage_qty": 0
        }]
    });

    let mut set = JoinSet::new();
    for index in 0..2 {
        let router = fx.router.clone();
        let token = fx.receive_only.clone();
        let key = format!("recv-conc-{index}-{tag}");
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
            assert_eq!(body["status"], "refund_pending");
        } else if status == StatusCode::CONFLICT {
            conflict += 1;
            assert_eq!(body["code"], "STATE_CONFLICT");
        } else {
            panic!("意外状态 {status}: {body}");
        }
    }
    assert_eq!((ok, conflict), (1, 1), "并发收货只能成功一次");
    assert_eq!(fx.stock_balance().await, (124, "478.00000000".to_owned()));
    assert_eq!(fx.movement_count(&after_sale_no).await, 1);
    let logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM after_sale_status_logs l
           JOIN after_sales a ON a.id = l.after_sale_id
          WHERE a.after_sale_no = $1",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读状态流水");
    assert_eq!(logs, 3, "提交/审核通过/收货各一条");
}
