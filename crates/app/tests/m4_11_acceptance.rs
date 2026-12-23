//! M4-11 验收片（真库）：§15.1 第 6–7 步端到端、U188 六项账实独立核对、
//! U189 非法迁移矩阵回归、U190 跨角色越权矩阵。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m4_11_acceptance -- --nocapture
//! ```
//! 未设置 `B2B_TEST_DATABASE_URL` 时整条测试跳过。
//!
//! 本片不改生产逻辑；夹具与断言只用于验收取证。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M4-11-pass";

struct Staff {
    token: String,
    #[allow(dead_code)]
    user_id: i64,
}

struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    warehouse_id: i64,
    other_warehouse_id: i64,
    sku_id: i64,
    sku_code: String,
    box_unit_id: i64,
    supplier_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    customer_token: String,
    salesperson_id: i64,
    courier_id: i64,
    courier_token: String,
    /// 全流程验收账号（全部仓库、可看成本）。
    ops: Staff,
    /// 采购账号（无销售/客户/发票权限）。
    buyer: Staff,
    /// 采购 + 成本可见账号（采购退货用）。
    buyer_cost: Staff,
    /// 客服账号（仅售后 + 订单只读）。
    cs: Staff,
    /// 仓管账号（仅库存作业）。
    warehouse: Staff,
    /// 只授提成结算。
    commission_only: Staff,
    /// 只授配送费结算。
    delivery_only: Staff,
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
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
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
    let (status, value) = send(router, request).await;
    (status, value)
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, token, None, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, token, Some(key), body).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<String>,
    can_view_cost: bool,
) -> (String, i64) {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, $3, NULL)
         RETURNING id",
    )
    .bind(format!("M4-11-group-{suffix}-{tag}"))
    .bind(permissions)
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m4_11_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m4_11_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M4ST11{suffix}{tag}"))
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

async fn fixture(tag: &str) -> Fixture {
    // fail-closed：验收证据用例缺库必须显式失败（CI 由 sqlx job 的 M4-11 步骤注入并 --include-ignored 执行）。
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m4_11_acceptance 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 验收仓', false) RETURNING id",
    )
    .bind(format!("M11W{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let other_warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M4 验收二仓', false) RETURNING id",
    )
    .bind(format!("M11WB{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种二仓");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M4验分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M4 验收测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M11P{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_code = format!("M11S{tag}");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '330ml×12', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(&sku_code)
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
    // 配送员收益业务规则：300 分/箱（出库建任务时快照为 courier_fee_cent）。
    sqlx::query("INSERT INTO delivery_fee_rules (sku_unit_id, amount_cent) VALUES ($1, 300)")
        .bind(box_unit_id)
        .execute(&pool)
        .await
        .expect("种配送费规则");
    // 期初库存：2400 瓶 / 7800 元（均价 3.25 元/瓶），与 §15.1 基线一致。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 2400, 0, 7800)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 2400, 7800, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种期初流水");
    // 二仓备少量库存（U189 调拨用）。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 0, 0, 0)",
    )
    .bind(other_warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种二仓余额");

    let supplier_id: i64 = sqlx::query_scalar(
        "INSERT INTO suppliers (code, name, contact_name, phone)
         VALUES ($1, 'M4 验收供应商', '王经理', '13900009999') RETURNING id",
    )
    .bind(format!("M11SUP{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种供应商");

    // 客户 + 客户会话（客户自助提交售后用）。
    let customer_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m4_11_customer_{tag}"))
            .bind(format!("136{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user_id)
    .bind(format!("M11KH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    // 业务员身份（提成归属；无登录凭据）。
    let salesperson_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m4_11_sales_{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种业务员用户");
    let salesperson_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(salesperson_user_id)
    .bind(format!("M11SA{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种业务员身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at, salesperson_id)
         VALUES ($1, $2, $3, 'approved', now(), $4) RETURNING id",
    )
    .bind(customer_identity_id)
    .bind(format!("M4 验收客户{tag}"))
    .bind(format!("136{tag}"))
    .bind(salesperson_id)
    .fetch_one(&pool)
    .await
    .expect("种客户");
    let customer_token = format!("m4-11-{tag}-customer");
    sqlx::query(
        "INSERT INTO sessions
           (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(customer_user_id)
    .bind(session_token_hash(&customer_token))
    .bind(customer_identity_id)
    .execute(&pool)
    .await
    .expect("种客户会话");

    // 配送员 + 配送员会话（签收用）。
    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m4_11_courier_{tag}"))
            .bind(format!("138{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("M11PS{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, 'M4验收配送员', $2) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(format!("138{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员");
    let courier_token = format!("m4-11-{tag}-courier");
    sqlx::query(
        "INSERT INTO sessions
           (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(courier_user_id)
    .bind(session_token_hash(&courier_token))
    .bind(courier_identity_id)
    .execute(&pool)
    .await
    .expect("种配送员会话");

    let ops_login = add_staff(
        &pool,
        tag,
        "ops",
        vec![
            "print.execute".to_owned(),
            "order.view".to_owned(),
            "order.edit".to_owned(),
            "outbound.confirm".to_owned(),
            "delivery.manage".to_owned(),
            "collection.confirm".to_owned(),
            "receipt.confirm".to_owned(),
            "cost.view".to_owned(),
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
            "refund.execute".to_owned(),
            "invoice.manage".to_owned(),
            "commission.settle".to_owned(),
            "delivery_fee.settle".to_owned(),
            "finance.reconcile".to_owned(),
            "export.execute".to_owned(),
            "purchase.view".to_owned(),
            "purchase.manage".to_owned(),
            "purchase.pay".to_owned(),
            "stock.operate".to_owned(),
            "file.upload".to_owned(),
        ],
        true,
    )
    .await;
    let buyer_login = add_staff(
        &pool,
        tag,
        "buyer",
        vec![
            "purchase.view".to_owned(),
            "purchase.manage".to_owned(),
            "purchase.pay".to_owned(),
        ],
        false,
    )
    .await;
    let buyer_cost_login = add_staff(
        &pool,
        tag,
        "buyercost",
        vec![
            "purchase.view".to_owned(),
            "purchase.manage".to_owned(),
            "purchase.pay".to_owned(),
            "cost.view".to_owned(),
        ],
        true,
    )
    .await;
    let cs_login = add_staff(
        &pool,
        tag,
        "cs",
        vec![
            "after_sale.view".to_owned(),
            "after_sale.manage".to_owned(),
            "after_sale.receive".to_owned(),
            "order.view".to_owned(),
        ],
        false,
    )
    .await;
    let warehouse_login =
        add_staff(&pool, tag, "wh", vec!["stock.operate".to_owned()], false).await;
    let commission_login = add_staff(
        &pool,
        tag,
        "comm",
        vec!["commission.settle".to_owned()],
        false,
    )
    .await;
    let delivery_login = add_staff(
        &pool,
        tag,
        "deliv",
        vec!["delivery_fee.settle".to_owned()],
        false,
    )
    .await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let ops_token = staff_login(&router, &ops_login.0).await;
    let buyer_token = staff_login(&router, &buyer_login.0).await;
    let buyer_cost_token = staff_login(&router, &buyer_cost_login.0).await;
    let cs_token = staff_login(&router, &cs_login.0).await;
    let warehouse_token = staff_login(&router, &warehouse_login.0).await;
    let commission_token = staff_login(&router, &commission_login.0).await;
    let delivery_token = staff_login(&router, &delivery_login.0).await;

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        warehouse_id,
        other_warehouse_id,
        sku_id,
        sku_code,
        box_unit_id,
        supplier_id,
        customer_id,
        customer_user_id,
        customer_token,
        salesperson_id,
        courier_id,
        courier_token,
        ops: Staff {
            token: ops_token,
            user_id: ops_login.1,
        },
        buyer: Staff {
            token: buyer_token,
            user_id: buyer_login.1,
        },
        buyer_cost: Staff {
            token: buyer_cost_token,
            user_id: buyer_cost_login.1,
        },
        cs: Staff {
            token: cs_token,
            user_id: cs_login.1,
        },
        warehouse: Staff {
            token: warehouse_token,
            user_id: warehouse_login.1,
        },
        commission_only: Staff {
            token: commission_token,
            user_id: commission_login.1,
        },
        delivery_only: Staff {
            token: delivery_token,
            user_id: delivery_login.1,
        },
    }
}

impl Fixture {
    async fn shop_dates(&self) -> (String, String) {
        let start: String = sqlx::query_scalar(
            "SELECT to_char(date_trunc('month', (now() AT TIME ZONE 'Asia/Shanghai')::date), 'YYYY-MM-DD')",
        )
        .fetch_one(&self.pool)
        .await
        .expect("读月初");
        let end: String = sqlx::query_scalar(
            "SELECT to_char((date_trunc('month', (now() AT TIME ZONE 'Asia/Shanghai')::date)
                             + interval '1 month - 1 day')::date, 'YYYY-MM-DD')",
        )
        .fetch_one(&self.pool)
        .await
        .expect("读月末");
        (start, end)
    }

    async fn seed_voucher_file(&self, suffix: &str) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
             VALUES ($1, 'private', 'application/pdf', 128, $2, $3) RETURNING id",
        )
        .bind(format!("m4-11/{}/{suffix}", self.tag))
        .bind("e".repeat(64))
        .bind(self.ops.user_id)
        .fetch_one(&self.pool)
        .await
        .expect("种凭证文件")
    }

    /// 种一张已签收订单（供结算/越权/迁移矩阵用，不触碰库存流水）。
    async fn seed_signed_order(&self, suffix: &str) -> (i64, i64, i64, String) {
        let order_no = format!("XS2026{}{suffix}", self.tag);
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 48000, 48000, now() + interval '1 day') RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, salesperson_id, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent, paid_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', (SELECT salesperson_id FROM customers WHERE id = $3), $5, 'online', 'completed',
                     48000, 48000, 48000, '丁老板', '13900004444', '上海市 M4 验收路 11 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.customer_user_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");
        let order_item_id: i64 = sqlx::query_scalar(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent,
                commission_kind, commission_amount_cent, commission_cent)
             VALUES ($1, $2, $3, 'M4 验收测试品', '330ml×12', '箱', 12, 10, 120,
                     4800, 'base', 48000, 48000, 300, 'fixed', 200, 2000)
             RETURNING id",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.box_unit_id)
        .fetch_one(&self.pool)
        .await
        .expect("种订单行");
        sqlx::query(
            "INSERT INTO payments
               (payment_no, order_id, channel, amount_cent, status, out_trade_no,
                transaction_id, paid_at)
             VALUES ($1, $2, 'wechat', 48000, 'succeeded', $3, $4, now())",
        )
        .bind(format!("ZF2026{}{suffix}", self.tag))
        .bind(order_id)
        .bind(format!("B2BZF2026{}{suffix}", self.tag))
        .bind(format!("WXTX{}{suffix}", self.tag))
        .execute(&self.pool)
        .await
        .expect("种成功支付");
        let task_no = format!("PS2026{}{suffix}", self.tag);
        let task_id: i64 = sqlx::query_scalar(
            "INSERT INTO delivery_tasks
               (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at,
                delivery_fee_cent, courier_fee_cent, collected_cent)
             VALUES ($1, $2, $3, 'completed', $4, now(), now(), 3000, 3000, 0)
             RETURNING id",
        )
        .bind(&task_no)
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.courier_id)
        .fetch_one(&self.pool)
        .await
        .expect("种已完成任务");
        let sign_id: i64 = sqlx::query_scalar(
            "INSERT INTO sign_records (task_id, signer_name, courier_id, pay_channel, actual_collected_cent)
             VALUES ($1, '丁老板', $2, 'cash', 0) RETURNING id",
        )
        .bind(task_id)
        .bind(self.courier_id)
        .fetch_one(&self.pool)
        .await
        .expect("种签收");
        sqlx::query(
            "INSERT INTO sign_items (sign_id, order_item_id, qty_received) VALUES ($1, $2, 10)",
        )
        .bind(sign_id)
        .bind(order_item_id)
        .execute(&self.pool)
        .await
        .expect("种签收明细");
        (order_id, order_item_id, task_id, task_no)
    }

    #[allow(clippy::too_many_arguments)]
    async fn seed_after_sale(
        &self,
        suffix: &str,
        order_id: i64,
        order_item_id: i64,
        kind: &str,
        status: &str,
        qty: i64,
        refund_cent: i64,
    ) -> String {
        let after_sale_no = format!("AS2026{}{suffix}", self.tag);
        let hit_return = kind == "return_refund";
        let after_sale_id: i64 = sqlx::query_scalar(
            "INSERT INTO after_sales
               (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason,
                reviewed_by, reviewed_at, warehouse_id, received_by, received_at, received_mismatch)
             VALUES ($1, $2, $3, $4::text, $5::text, 'customer', 'M4-11 验收售后',
                     CASE WHEN $5::text = 'pending_review' THEN NULL ELSE $6 END,
                     CASE WHEN $5::text = 'pending_review' THEN NULL ELSE now() END,
                     CASE WHEN $7::boolean THEN $8::bigint ELSE NULL END,
                     CASE WHEN $7::boolean THEN $6 ELSE NULL END,
                     CASE WHEN $7::boolean THEN now() ELSE NULL END,
                     false)
             RETURNING id",
        )
        .bind(&after_sale_no)
        .bind(order_id)
        .bind(self.customer_id)
        .bind(kind)
        .bind(status)
        .bind(self.ops.user_id)
        .bind(hit_return)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种售后单");
        sqlx::query(
            "INSERT INTO after_sale_items
               (after_sale_id, order_item_id, qty, refund_cent, received_qty, restock_qty,
                damage_qty, restock_unit_cost, restock_value)
             VALUES ($1, $2, $3, $4,
                     CASE WHEN $5::boolean THEN $3 ELSE 0 END,
                     CASE WHEN $5::boolean THEN $3 ELSE 0 END,
                     0,
                     CASE WHEN $5::boolean THEN 0::numeric ELSE NULL END,
                     0)",
        )
        .bind(after_sale_id)
        .bind(order_item_id)
        .bind(qty)
        .bind(refund_cent)
        .bind(hit_return)
        .execute(&self.pool)
        .await
        .expect("种售后明细");
        after_sale_no
    }

    async fn seed_pending_offline_refund(
        &self,
        suffix: &str,
        order_id: i64,
        after_sale_no: &str,
        amount_cent: i64,
    ) -> String {
        let after_sale_id: i64 =
            sqlx::query_scalar("SELECT id FROM after_sales WHERE after_sale_no = $1")
                .bind(after_sale_no)
                .fetch_one(&self.pool)
                .await
                .expect("读售后 id");
        let refund_no = format!("TK2026{}{suffix}", self.tag);
        let voucher = self.seed_voucher_file(&format!("rf-{suffix}")).await;
        sqlx::query(
            "INSERT INTO refunds
               (refund_no, order_id, after_sale_id, amount_cent, channel, status,
                out_refund_no, attempt_no, initiated_by, refund_person, payee,
                voucher_file_id, remark)
             VALUES ($1, $2, $3, $4, 'offline', 'pending', $5, 1, $6,
                     '财务甲', '丁老板', $7, 'M4-11 迁移矩阵夹具')",
        )
        .bind(&refund_no)
        .bind(order_id)
        .bind(after_sale_id)
        .bind(amount_cent)
        .bind(format!("B2B{refund_no}"))
        .bind(self.ops.user_id)
        .bind(voucher)
        .execute(&self.pool)
        .await
        .expect("种待确认线下退款");
        refund_no
    }

    async fn stock(&self) -> (i64, i64, String) {
        sqlx::query_as(
            "SELECT on_hand, reserved, cost_value::text FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("读库存")
    }
}

// ---------------------------------------------------------------------------
// U188 / §15.1 第 6–7 步：退货退款 96 元、回库 24 瓶/78 元、净收 384 元、
// 销售成本 312 元、毛利 72 元、提成 16 元（比例提成 19.20 元）、配送费 30 元、
// 收益 26 元；随后按六项恒等式独立 SQL 核对（按本用例范围隔离）。
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-11 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u188_m4_end_to_end_steps_6_to_7_and_six_identities_independent_queries() {
    let tag = format!("m411e2e{}", run_suffix());
    let fx = fixture(&tag).await;
    let (month_start, month_end) = fx.shop_dates().await;
    let scope_like = format!("XS2026%{tag}%");

    // ---- 采购入库：200 箱 × 39.00 元 = 7800.00 元（2400 瓶，均价 3.25 元/瓶）----
    let (status, po) = post(
        &fx.router,
        "/api/v1/admin/purchase-orders",
        &fx.buyer.token,
        &format!("e2e-po-{tag}"),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "sku_code": fx.sku_code,
                "unit_name": "箱",
                "qty_ordered": 200,
                "unit_price_cent": 3900,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建采购单失败：{po}");
    let po_no = po["po_no"].as_str().expect("采购单号").to_owned();
    let po_item_id = po["items"][0]["id"].as_i64().expect("采购明细 id");
    let (status, submitted) = post(
        &fx.router,
        &format!("/api/v1/admin/purchase-orders/{po_no}/submit"),
        &fx.buyer.token,
        &format!("e2e-posub-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交采购单失败：{submitted}");
    let (status, receipt) = post(
        &fx.router,
        "/api/v1/admin/purchase-receipts",
        &fx.buyer.token,
        &format!("e2e-pr-{tag}"),
        Some(json!({
            "po_no": po_no,
            "items": [{"po_item_id": po_item_id, "qty_base": 2400}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建入库单失败：{receipt}");
    let receipt_no = receipt["receipt_no"].as_str().expect("入库单号").to_owned();
    let receipt_item_id = receipt["items"][0]["id"].as_i64().expect("入库明细 id");
    let (status, receipt_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/purchase-receipts/{receipt_no}/confirm"),
        &fx.buyer.token,
        &format!("e2e-prc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认入库失败：{receipt_confirmed}");
    assert_eq!(fx.stock().await, (4800, 0, "15600.00000000".to_owned()));

    // ---- 第 2 步种子：订单 pending_print（500 元商品 / 20 元券 / 应付 480 元）、
    //      锁定 120 瓶、固定提成 20 元、配送费 30 元 ----
    let order_no = format!("XS2026{tag}e2e");
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, discount_cent,
            payable_cent, expires_at)
         VALUES ($1, 'self', $2, 50000, 2000, 48000, now() + interval '1 day')
         RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, salesperson_id, warehouse_id,
            payment_method, status, goods_amount_cent, discount_cent, payable_cent,
            paid_cent, receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', (SELECT salesperson_id FROM customers WHERE id = $3), $5, 'cod', 'pending_print',
                 50000, 2000, 48000, 0, '客户甲收货人', '13900001111', '深圳市 M4 验收路 15 号')
         RETURNING id",
    )
    .bind(&order_no)
    .bind(quote_id)
    .bind(fx.customer_id)
    .bind(fx.customer_user_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单");
    let coupon_id: i64 = sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'no_threshold', 2000, 0, 10, 9, 1, 1,
                 now() - interval '1 day', now() + interval '30 days', 'active')
         RETURNING id",
    )
    .bind(format!("M4验收券{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种券");
    let coupon_instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO coupon_instances
           (coupon_id, customer_id, status, source, expires_at, occupied_order_id)
         VALUES ($1, $2, 'occupied', 'self', now() + interval '30 days', $3)
         RETURNING id",
    )
    .bind(coupon_id)
    .bind(fx.customer_id)
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种券实例");
    sqlx::query(
        "INSERT INTO order_coupons
           (order_id, coupon_instance_id, coupon_id, face_cent, discount_cent, sort_no)
         VALUES ($1, $2, $3, 2000, 2000, 1)",
    )
    .bind(order_id)
    .bind(coupon_instance_id)
    .bind(coupon_id)
    .execute(&fx.pool)
    .await
    .expect("种订单券");
    sqlx::query("UPDATE orders SET coupon_instance_id = $2 WHERE id = $1")
        .bind(order_id)
        .bind(coupon_instance_id)
        .execute(&fx.pool)
        .await
        .expect("回填订单券");
    sqlx::query("UPDATE quotes SET coupon_instance_id = $2 WHERE id = $1")
        .bind(quote_id)
        .bind(coupon_instance_id)
        .execute(&fx.pool)
        .await
        .expect("回填报价券");
    let order_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, discount_share_cent, net_amount_cent,
            commission_kind, commission_amount_cent, commission_cent, delivery_fee_cent)
         VALUES ($1, $2, $3, 'M4 验收测试品', '330ml×12', '箱', 12, 10, 120,
                 5000, 'customer', 50000, 2000, 48000, 'fixed', 200, 2000, 300)
         RETURNING id",
    )
    .bind(order_id)
    .bind(fx.sku_id)
    .bind(fx.box_unit_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单行");
    sqlx::query(
        "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
         VALUES ($1, $2, $3, 120, 'active')",
    )
    .bind(order_id)
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .execute(&fx.pool)
    .await
    .expect("种预留");
    sqlx::query("UPDATE stock_balances SET reserved = 120 WHERE warehouse_id = $1 AND sku_id = $2")
        .bind(fx.warehouse_id)
        .bind(fx.sku_id)
        .execute(&fx.pool)
        .await
        .expect("抬锁定数");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
         VALUES ($1, $2, 'reserve', 0, 120, 'order', $3)",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .bind(order_id)
    .execute(&fx.pool)
    .await
    .expect("种锁定流水");

    // ---- 第 3 步：送货单 → 打印任务 → 确认出纸 → 确认出库（成本 390.00 元）----
    let (status, note) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/delivery-note"),
        &fx.ops.token,
        &format!("e2e-note-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建送货单失败：{note}");
    let note_no = note["note_no"].as_str().expect("送货单号").to_owned();
    let (status, job) = post(
        &fx.router,
        &format!("/api/v1/delivery-notes/{note_no}/print-jobs"),
        &fx.ops.token,
        &format!("e2e-job-{tag}"),
        Some(json!({"pages": 1, "is_reprint": false, "reprint_reason": null})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建打印任务失败：{job}");
    let job_id = job["job_id"].as_i64().expect("job_id");
    let (status, printed) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{job_id}/confirm"),
        &fx.ops.token,
        &format!("e2e-print-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出纸失败：{printed}");
    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/outbound"),
        &fx.ops.token,
        &format!("e2e-out-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出库失败：{outbound}");
    assert_eq!(outbound["total_cost"], "390.00000000");
    assert_eq!(fx.stock().await, (4680, 0, "15210.00000000".to_owned()));

    // ---- 第 4 步：派单 → 开始配送 → 签收代收 480 元 ----
    let task_no: String =
        sqlx::query_scalar("SELECT task_no FROM delivery_tasks WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读出库任务");
    let (status, assigned) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/assign"),
        &fx.ops.token,
        &format!("e2e-assign-{tag}"),
        Some(json!({"courier_id": fx.courier_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{assigned}");
    let (status, started) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_token,
        &format!("e2e-start-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");
    let (status, signed) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &fx.courier_token,
        &format!("e2e-sign-{tag}"),
        Some(json!({
            "signer_name": "客户甲收货人",
            "items": [{"order_item_id": order_item_id, "qty_received": 10}],
            "recovery_items": [],
            "actual_collected_cent": 48000,
            "pay_channel": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{signed}");
    assert_eq!(signed["order_status"], "completed");
    assert_eq!(signed["actual_collected_cent"], 48000);
    assert_eq!(signed["courier_fee_cent"], 3000);

    // ---- 第 5 步：财务确认上交 480 元 ----
    let (status, collection) = post(
        &fx.router,
        &format!("/api/v1/cash-collections/{task_no}/confirm"),
        &fx.ops.token,
        &format!("e2e-collect-{tag}"),
        Some(json!({"amount_cent": 48000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认交款失败：{collection}");
    assert_eq!(collection["status"], "cleared");

    // ---- 第 6 步：客户退货退款 2 箱 96 元 → 审核 → 收货回库 → 线下退款 ----
    let (status, applied) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/after-sales"),
        &fx.customer_token,
        &format!("e2e-as-{tag}"),
        Some(json!({
            "kind": "return_refund",
            "reason": "破损起泡",
            "description": "到货 2 箱破损",
            "items": [{"order_item_id": order_item_id, "qty": 2, "refund_cent": 9600}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交售后失败：{applied}");
    let after_sale_no = applied["after_sale_no"]
        .as_str()
        .expect("售后单号")
        .to_owned();
    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/review"),
        &fx.ops.token,
        &format!("e2e-review-{tag}"),
        Some(json!({"decision": "approve"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核失败：{reviewed}");
    assert_eq!(reviewed["status"], "awaiting_goods");
    let (status, received) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/receive"),
        &fx.ops.token,
        &format!("e2e-receive-{tag}"),
        Some(json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "回库 2 箱 24 瓶",
            "items": [{
                "order_item_id": order_item_id,
                "received_qty": 2,
                "restock_qty": 2,
                "damage_qty": 0,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "收货失败：{received}");
    assert_eq!(received["status"], "refund_pending");
    // 回库 24 瓶 × 原出库成本 3.25 元 = 78.00 元。
    assert_eq!(fx.stock().await, (4704, 0, "15288.00000000".to_owned()));
    let voucher = fx.seed_voucher_file("e2e").await;
    let (status, refund) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.ops.token,
        &format!("e2e-refund-{tag}"),
        Some(json!({
            "channel": "offline",
            "refund_person": "财务甲",
            "payee": "丁老板",
            "voucher_file_id": voucher,
            "offline_paid_date": "2026-12-21",
            "remark": "M4-11 验收退款 96 元",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起线下退款失败：{refund}");
    assert_eq!(refund["amount_cent"], 9600);
    let refund_no = refund["refund_no"].as_str().expect("退款单号").to_owned();
    let (status, confirmed) = post(
        &fx.router,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.ops.token,
        &format!("e2e-confirm-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认退款失败：{confirmed}");
    assert_eq!(confirmed["status"], "succeeded");

    // 第 6 步核心断言：退 96 元、回库 24 瓶/78 元、净收 384 元、销售成本 312 元、毛利 72 元。
    let order_finance: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT paid_cent, collected_cent, refunded_cent, payable_cent FROM orders WHERE id = $1",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读订单金额");
    assert_eq!(order_finance, (0, 48000, 9600, 48000));
    let net_collected = order_finance.1 + order_finance.0 - order_finance.2;
    assert_eq!(net_collected, 38400, "净收 384.00 元");
    let (returned_qty, line_refunded): (i64, i64) =
        sqlx::query_as("SELECT returned_qty, refunded_cent FROM order_items WHERE id = $1")
            .bind(order_item_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单行");
    assert_eq!((returned_qty, line_refunded), (2, 9600));
    let outbound_cost_cent: i64 = sqlx::query_scalar(
        "SELECT (total_cost * 100)::bigint FROM outbounds WHERE order_id = $1 AND kind = 'sale'",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读出库成本");
    let restock_value_cent: i64 = sqlx::query_scalar(
        "SELECT (restock_value * 100)::bigint FROM after_sale_items
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读回库货值");
    let sale_cost_cent = outbound_cost_cent - restock_value_cent;
    let gross_margin_cent = net_collected - sale_cost_cent;
    assert_eq!(outbound_cost_cent, 39000, "原销售成本 390.00 元");
    assert_eq!(restock_value_cent, 7800, "回库货值 78.00 元");
    assert_eq!(sale_cost_cent, 31200, "销售成本 312.00 元");
    assert_eq!(gross_margin_cent, 7200, "毛利 72.00 元");

    // 固定提成 20 元冲 4 元剩 16 元；配送费 30 元不提冲；收益 26 元。
    let (commission_cent, reversal_cent): (i64, i64) = sqlx::query_as(
        "SELECT oi.commission_cent, COALESCE(asi.commission_reversal_cent, 0)
           FROM order_items oi
           LEFT JOIN after_sale_items asi ON asi.order_item_id = oi.id
          WHERE oi.id = $1",
    )
    .bind(order_item_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读提成冲减");
    assert_eq!(commission_cent, 2000);
    assert_eq!(reversal_cent, 400, "固定提成按退回 2 箱冲 4 元");
    let task_fee: i64 =
        sqlx::query_scalar("SELECT delivery_fee_cent FROM delivery_tasks WHERE task_no = $1")
            .bind(&task_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读配送费");
    assert_eq!(task_fee, 3000, "退货保留配送费 30 元");
    let net_income_cent = gross_margin_cent - (commission_cent - reversal_cent) - task_fee;
    assert_eq!(net_income_cent, 2600, "收益 26.00 元");
    // 券按比例回退 2000 × 9600 / 48000 = 400 分。
    let restored_coupon: (i64, String) = sqlx::query_as(
        "SELECT oc.restored_cent, ci.status FROM order_coupons oc
           JOIN coupon_instances ci ON ci.id = oc.coupon_instance_id
          WHERE oc.order_id = $1",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读券回退");
    assert_eq!(restored_coupon, (400, "available".to_owned()));
    assert_eq!(
        fx.stock().await,
        (4704, 0, "15288.00000000".to_owned()),
        "退款不重复动库存"
    );

    // ---- 比例提成场景：另一单 commission_kind=ratio，提成 24.00 元，
    //      仅退款 96 元 → 冲减 round(2400×9600/48000)=480 → 剩余 19.20 元 ----
    let ratio_order_no = format!("XS2026{tag}ratio");
    let ratio_quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 48000, 48000, now() + interval '1 day') RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种比例单报价");
    let ratio_order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, salesperson_id, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', (SELECT salesperson_id FROM customers WHERE id = $3), $5, 'online', 'completed',
                 48000, 48000, 48000, '丁老板', '13900004444', '上海市 M4 验收路 12 号')
         RETURNING id",
    )
    .bind(&ratio_order_no)
    .bind(ratio_quote_id)
    .bind(fx.customer_id)
    .bind(fx.customer_user_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种比例单");
    let ratio_item_id: i64 = sqlx::query_scalar(
        "INSERT INTO order_items
           (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
            factor_to_base, qty, base_qty, unit_price_cent, price_source,
            line_amount_cent, net_amount_cent, delivery_fee_cent,
            commission_kind, commission_amount_cent, commission_cent)
         VALUES ($1, $2, $3, 'M4 验收测试品', '330ml×12', '箱', 12, 10, 120,
                 4800, 'base', 48000, 48000, 300, 'ratio', 500, 2400)
         RETURNING id",
    )
    .bind(ratio_order_id)
    .bind(fx.sku_id)
    .bind(fx.box_unit_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种比例单行");
    sqlx::query(
        "INSERT INTO payments
           (payment_no, order_id, channel, amount_cent, status, out_trade_no,
            transaction_id, paid_at)
         VALUES ($1, $2, 'wechat', 48000, 'succeeded', $3, $4, now())",
    )
    .bind(format!("ZF2026{tag}ratio"))
    .bind(ratio_order_id)
    .bind(format!("B2BZF2026{tag}ratio"))
    .bind(format!("WXTX{tag}ratio"))
    .execute(&fx.pool)
    .await
    .expect("种比例单支付");
    sqlx::query(
        "INSERT INTO delivery_tasks
           (task_no, order_id, warehouse_id, status, courier_id, started_at, signed_at,
            delivery_fee_cent, collected_cent)
         VALUES ($1, $2, $3, 'completed', $4, now(), now(), 0, 0)",
    )
    .bind(format!("PS2026{tag}ratio"))
    .bind(ratio_order_id)
    .bind(fx.warehouse_id)
    .bind(fx.courier_id)
    .execute(&fx.pool)
    .await
    .expect("种比例单任务");
    let ratio_after = fx
        .seed_after_sale(
            "ratio",
            ratio_order_id,
            ratio_item_id,
            "refund_only",
            "approved",
            2,
            9600,
        )
        .await;
    let voucher_ratio = fx.seed_voucher_file("ratio").await;
    let (status, ratio_refund) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{ratio_after}/refund"),
        &fx.ops.token,
        &format!("e2e-ratio-rf-{tag}"),
        Some(json!({
            "channel": "offline",
            "refund_person": "财务甲",
            "payee": "丁老板",
            "voucher_file_id": voucher_ratio,
            "offline_paid_date": "2026-12-21",
            "remark": "比例提成场景退款 96 元",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "比例单发起退款失败：{ratio_refund}");
    let ratio_refund_no = ratio_refund["refund_no"]
        .as_str()
        .expect("退款单号")
        .to_owned();
    let (status, ratio_ok) = post(
        &fx.router,
        &format!("/api/v1/refunds/{ratio_refund_no}/confirm"),
        &fx.ops.token,
        &format!("e2e-ratio-cf-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "比例单确认退款失败：{ratio_ok}");
    let ratio_reversal: i64 = sqlx::query_scalar(
        "SELECT commission_reversal_cent FROM after_sale_items
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&ratio_after)
    .fetch_one(&fx.pool)
    .await
    .expect("读比例冲减");
    assert_eq!(
        ratio_reversal, 480,
        "比例提成冲减 round(2400×9600/48000)=480"
    );
    assert_eq!(2400 - ratio_reversal, 1920, "比例提成剩余 19.20 元");

    // ---- 采购退货 10 箱（120 瓶，按当前均价 3.25 出库=390 元，按原退价 39 元/箱冲应付 390 元）----
    let (status, purchase_return) = post(
        &fx.router,
        "/api/v1/admin/purchase-returns",
        &fx.buyer_cost.token,
        &format!("e2e-pret-{tag}"),
        Some(json!({
            "receipt_no": receipt_no,
            "reason": "验收退货",
            "items": [{"receipt_item_id": receipt_item_id, "qty_base": 120}],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "建采购退货失败：{purchase_return}"
    );
    let return_no = purchase_return["return_no"]
        .as_str()
        .expect("退货单号")
        .to_owned();
    let (status, return_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/purchase-returns/{return_no}/confirm"),
        &fx.buyer_cost.token,
        &format!("e2e-pretc-{tag}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "确认采购退货失败：{return_confirmed}"
    );
    assert_eq!(fx.stock().await, (4584, 0, "14898.00000000".to_owned()));

    // 供应商付款 3000 元 + 收回退款 100 元。
    let (status, payment) = post(
        &fx.router,
        "/api/v1/admin/supplier-payments",
        &fx.buyer.token,
        &format!("e2e-pay-{tag}"),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 300000,
            "method": "bank",
            "note": "验收付款",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "登记付款失败：{payment}");
    let payment_no = payment["payment_no"].as_str().expect("付款单号").to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/supplier-payments/{payment_no}/confirm"),
        &fx.buyer.token,
        &format!("e2e-payc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, supplier_refund) = post(
        &fx.router,
        "/api/v1/admin/supplier-payments",
        &fx.buyer.token,
        &format!("e2e-sref-{tag}"),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "supplier_refund",
            "amount_cent": 10000,
            "method": "cash",
            "note": "验收收回退款",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "登记收回退款失败：{supplier_refund}"
    );
    let supplier_refund_no = supplier_refund["payment_no"]
        .as_str()
        .expect("单号")
        .to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/supplier-payments/{supplier_refund_no}/confirm"),
        &fx.buyer.token,
        &format!("e2e-srefc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // ---- 第 7 步：提成结算（固定 16.00 + 比例 19.20 = 35.20 元）与配送费结算（30.00 元）----
    let (status, commission_settlement) = post(
        &fx.router,
        "/api/v1/admin/commission/settlements",
        &fx.ops.token,
        &format!("e2e-cs-{tag}"),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": month_start,
            "period_end": month_end,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成提成结算失败：{commission_settlement}"
    );
    assert_eq!(commission_settlement["accrual_cent"], 3520);
    let commission_settlement_no = commission_settlement["settlement_no"]
        .as_str()
        .expect("提成结算单号")
        .to_owned();
    let (status, commission_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/commission/settlements/{commission_settlement_no}/confirm"),
        &fx.ops.token,
        &format!("e2e-csc-{tag}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "确认提成结算失败：{commission_confirmed}"
    );
    let (status, commission_paid) = post(
        &fx.router,
        &format!("/api/v1/admin/commission/settlements/{commission_settlement_no}/pay"),
        &fx.ops.token,
        &format!("e2e-csp-{tag}"),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "提成结算付款失败：{commission_paid}"
    );
    assert_eq!(commission_paid["status"], "paid");

    let (status, fee_settlement) = post(
        &fx.router,
        "/api/v1/admin/delivery-fee/settlements",
        &fx.ops.token,
        &format!("e2e-dfs-{tag}"),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": month_start,
            "period_end": month_end,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "生成配送费结算失败：{fee_settlement}"
    );
    assert_eq!(
        fee_settlement["accrual_cent"], 3000,
        "配送费 30.00 元（退货不提冲）"
    );
    let fee_settlement_no = fee_settlement["settlement_no"]
        .as_str()
        .expect("配送费结算单号")
        .to_owned();
    let (status, fee_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/delivery-fee/settlements/{fee_settlement_no}/confirm"),
        &fx.ops.token,
        &format!("e2e-dfc-{tag}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "确认配送费结算失败：{fee_confirmed}"
    );
    let (status, fee_paid) = post(
        &fx.router,
        &format!("/api/v1/admin/delivery-fee/settlements/{fee_settlement_no}/pay"),
        &fx.ops.token,
        &format!("e2e-dfp-{tag}"),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费结算付款失败：{fee_paid}");
    assert_eq!(fee_paid["status"], "paid");

    // ---- U188：六项账实恒等式独立查询（0 行 = 无差异）----
    // ① 订单实付 = 成功支付 + COD 已代收。
    let q1: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orders o
          WHERE o.order_no LIKE $1
            AND o.paid_cent + o.collected_cent <> (
                COALESCE((SELECT sum(p.amount_cent) FROM payments p
                           WHERE p.order_id = o.id AND p.status = 'succeeded'), 0)
              + COALESCE((SELECT sum(c.receivable_cent) FROM cash_collections c
                            JOIN delivery_tasks t ON t.id = c.task_id
                           WHERE t.order_id = o.id AND t.status = 'completed'), 0))",
    )
    .bind(&scope_like)
    .fetch_one(&fx.pool)
    .await
    .expect("U188①");
    println!("U188 ① 订单实付 = 成功支付 + COD 已代收：{q1} 行");
    assert_eq!(q1, 0, "U188① 不成立");
    let q1_orders: i64 = sqlx::query_scalar("SELECT count(*) FROM orders WHERE order_no LIKE $1")
        .bind(&scope_like)
        .fetch_one(&fx.pool)
        .await
        .expect("U188① 范围");
    assert_eq!(q1_orders, 2, "本用例范围应含两单（固定 + 比例）");

    // ② 净收款 = 实付 − 成功退款（与 v_customer_settlement 同源比对）。
    let q2: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orders o
           JOIN v_customer_settlement v ON v.order_id = o.id
          WHERE o.order_no LIKE $1
            AND v.net_paid_cent <> (o.paid_cent + o.collected_cent - o.refunded_cent)",
    )
    .bind(&scope_like)
    .fetch_one(&fx.pool)
    .await
    .expect("U188②");
    println!("U188 ② 净收款 = 实付 − 成功退款：{q2} 行");
    assert_eq!(q2, 0, "U188② 不成立");
    let nets: Vec<i64> = sqlx::query_scalar(
        "SELECT v.net_paid_cent FROM v_customer_settlement v
           JOIN orders o ON o.id = v.order_id
          WHERE o.order_no LIKE $1 ORDER BY v.order_id",
    )
    .bind(&scope_like)
    .fetch_all(&fx.pool)
    .await
    .expect("U188② 净额");
    assert_eq!(nets, vec![38400, 38400], "两单净收均 384.00 元");

    // ③ 库存 on_hand/cost_value 与流水合计一致，且 (on_hand=0)=(cost_value=0)。
    let q3_balance: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT b.on_hand, b.cost_value, b.reserved,
                  COALESCE(SUM(m.qty_delta), 0) AS qty_sum,
                  COALESCE(SUM(m.reserved_delta), 0) AS reserved_sum,
                  COALESCE(SUM(m.amount_delta), 0) AS amount_sum
             FROM stock_balances b
             LEFT JOIN stock_movements m
                    ON m.warehouse_id = b.warehouse_id AND m.sku_id = b.sku_id
            WHERE b.warehouse_id = $1
            GROUP BY b.warehouse_id, b.sku_id, b.on_hand, b.cost_value, b.reserved
           HAVING b.on_hand <> COALESCE(SUM(m.qty_delta), 0)
               OR b.reserved <> COALESCE(SUM(m.reserved_delta), 0)
               OR b.cost_value <> COALESCE(SUM(m.amount_delta), 0)
         ) t",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U188③ 余额流水");
    println!("U188 ③a 库存余额 = 流水合计：{q3_balance} 行");
    assert_eq!(q3_balance, 0, "U188③a 库存与流水不一致");
    let q3_zero: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM stock_balances
          WHERE warehouse_id = $1 AND ((on_hand = 0) <> (cost_value = 0))",
    )
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U188③ 零库存零金额");
    println!("U188 ③b (on_hand=0)=(cost_value=0)：{q3_zero} 行");
    assert_eq!(q3_zero, 0, "U188③b 零库存零金额不成立");
    assert_eq!(fx.stock().await, (4584, 0, "14898.00000000".to_owned()));

    // ④ 供应商期末 = 期初 + 入库 − 退货 − 付款 + 收回退款。
    let supplier_row: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'opening'), 0)::bigint,
                COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'receipt'), 0)::bigint,
                COALESCE(-SUM(e.amount_cent) FILTER (WHERE e.kind = 'return'), 0)::bigint,
                COALESCE(-SUM(e.amount_cent) FILTER (WHERE e.kind = 'payment'), 0)::bigint,
                COALESCE(SUM(e.amount_cent) FILTER (WHERE e.kind = 'supplier_refund'), 0)::bigint,
                COALESCE(SUM(e.amount_cent), 0)::bigint
           FROM supplier_ledger_entries e WHERE e.supplier_id = $1",
    )
    .bind(fx.supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U188④ 台账");
    let view_balance: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT receipt_cent, return_cent, payment_cent, supplier_refund_cent, balance_cent, 0::bigint
           FROM v_supplier_balance WHERE supplier_id = $1",
    )
    .bind(fx.supplier_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U188④ 视图");
    let (opening, receipt_sum, return_sum, payment_sum, refund_sum, ledger_sum) = supplier_row;
    assert_eq!(
        (receipt_sum, return_sum, payment_sum, refund_sum),
        (780000, 39000, 300000, 10000)
    );
    assert_eq!(opening, 0);
    assert_eq!(
        opening + receipt_sum - return_sum - payment_sum + refund_sum,
        ledger_sum,
        "U188④ 恒等式成立"
    );
    assert_eq!(ledger_sum, 451000);
    assert_eq!(view_balance.4, 451000, "v_supplier_balance 与流水合计一致");
    println!(
        "U188 ④ 供应商期末 = 期初 {opening} + 入库 {receipt_sum} − 退货 {return_sum} − 付款 {payment_sum} + 收回 {refund_sum} = {ledger_sum}"
    );

    // ⑤ 提成/配送费结算合计 = 原明细。
    let commission_items: Vec<(String, i64)> = sqlx::query_as(
        "SELECT csi.kind, csi.amount_cent
           FROM commission_settlement_items csi
           JOIN commission_settlements cs ON cs.id = csi.settlement_id
          WHERE cs.settlement_no = $1 ORDER BY csi.amount_cent",
    )
    .bind(&commission_settlement_no)
    .fetch_all(&fx.pool)
    .await
    .expect("U188⑤ 提成明细");
    assert_eq!(
        commission_items,
        vec![("accrual".to_owned(), 1600), ("accrual".to_owned(), 1920)],
        "固定 16.00 + 比例 19.20 两条原明细"
    );
    let commission_head: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent
           FROM commission_settlements WHERE settlement_no = $1",
    )
    .bind(&commission_settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U188⑤ 提成单头");
    assert_eq!(commission_head, (3520, 0, 0, 3520, 0));
    let commission_source_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(oi.commission_cent - COALESCE(rev.total, 0)), 0)::bigint
           FROM order_items oi
           JOIN orders o ON o.id = oi.order_id
           LEFT JOIN (
             SELECT asi.order_item_id, SUM(asi.commission_reversal_cent) AS total
               FROM after_sale_items asi
               JOIN after_sales s ON s.id = asi.after_sale_id
              WHERE s.status IN ('refunded','closed')
              GROUP BY asi.order_item_id
           ) rev ON rev.order_item_id = oi.id
          WHERE o.order_no LIKE $1",
    )
    .bind(&scope_like)
    .fetch_one(&fx.pool)
    .await
    .expect("U188⑤ 提成原明细");
    assert_eq!(commission_source_sum, 3520, "结算合计 = 原明细净额");
    let fee_items: Vec<i64> = sqlx::query_scalar(
        "SELECT dsi.amount_cent FROM delivery_fee_settlement_items dsi
           JOIN delivery_fee_settlements ds ON ds.id = dsi.settlement_id
          WHERE ds.settlement_no = $1",
    )
    .bind(&fee_settlement_no)
    .fetch_all(&fx.pool)
    .await
    .expect("U188⑤ 配送费明细");
    assert_eq!(
        fee_items,
        vec![3000],
        "配送费结算合计 30.00 元 = 原任务明细"
    );
    let fee_head: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT accrual_cent, reversal_cent, adjustment_cent, paid_cent, closing_unpaid_cent
           FROM delivery_fee_settlements WHERE settlement_no = $1",
    )
    .bind(&fee_settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U188⑤ 配送费单头");
    assert_eq!(fee_head, (3000, 0, 0, 3000, 0));
    let fee_source_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(dt.courier_fee_cent), 0)::bigint
           FROM delivery_tasks dt JOIN orders o ON o.id = dt.order_id
          WHERE o.order_no LIKE $1 AND dt.status = 'completed'",
    )
    .bind(&scope_like)
    .fetch_one(&fx.pool)
    .await
    .expect("U188⑤ 配送费原明细");
    assert_eq!(fee_source_sum, 3000);
    let q5_mismatch: i64 = sqlx::query_scalar(
        "SELECT
           (SELECT count(*) FROM commission_settlements cs
             WHERE cs.settlement_no = $1
               AND cs.accrual_cent - cs.reversal_cent + cs.adjustment_cent
                   <> COALESCE((SELECT sum(csi.amount_cent)
                                  FROM commission_settlement_items csi
                                 WHERE csi.settlement_id = cs.id), 0))
         + (SELECT count(*) FROM delivery_fee_settlements ds
             WHERE ds.settlement_no = $2
               AND ds.accrual_cent - ds.reversal_cent + ds.adjustment_cent
                   <> COALESCE((SELECT sum(dsi.amount_cent)
                                  FROM delivery_fee_settlement_items dsi
                                 WHERE dsi.settlement_id = ds.id), 0))",
    )
    .bind(&commission_settlement_no)
    .bind(&fee_settlement_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U188⑤ 合计核对");
    println!("U188 ⑤ 提成/配送费结算合计 = 原明细：{q5_mismatch} 行");
    assert_eq!(q5_mismatch, 0, "U188⑤ 不成立");

    // ⑥ 订单行已退数量 ≤ 原购数量。
    let q6: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_items oi JOIN orders o ON o.id = oi.order_id
          WHERE o.order_no LIKE $1
            AND (oi.returned_qty > oi.qty OR oi.returned_qty < 0)",
    )
    .bind(&scope_like)
    .fetch_one(&fx.pool)
    .await
    .expect("U188⑥");
    println!("U188 ⑥ 订单行已退数量 ≤ 原购数量：{q6} 行");
    assert_eq!(q6, 0, "U188⑥ 不成立");
    println!(
        "§15.1 第 6–7 步：退 96 元、回库 24 瓶/78 元、净收 384 元、销售成本 312 元、毛利 72 元、提成 16 元（比例提成 19.20 元）与配送费 30 元、收益 26 元"
    );
    let _ = Utc::now();
}

fn fixture_staff_ids(fx: &Fixture) -> Vec<i64> {
    vec![
        fx.ops.user_id,
        fx.buyer.user_id,
        fx.buyer_cost.user_id,
        fx.cs.user_id,
        fx.warehouse.user_id,
        fx.commission_only.user_id,
        fx.delivery_only.user_id,
    ]
}

/// 仅统计本用例夹具操作者产生的审计（避免同二进制并行用例互相干扰）。
async fn audit_count(fx: &Fixture) -> i64 {
    let ids = fixture_staff_ids(fx);
    sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE actor_user_id = ANY($1)")
        .bind(ids)
        .fetch_one(&fx.pool)
        .await
        .expect("读本用例审计数")
}

async fn doc_log_count(fx: &Fixture) -> i64 {
    let ids = fixture_staff_ids(fx);
    sqlx::query_scalar("SELECT count(*) FROM doc_status_logs WHERE operator_id = ANY($1)")
        .bind(ids)
        .fetch_one(&fx.pool)
        .await
        .expect("读本用例单据状态流水数")
}

/// 断言 409 平铺形状且非法迁移不追加任何审计/状态流水。
async fn expect_conflict_flat(
    fx: &Fixture,
    uri: &str,
    token: &str,
    key: &str,
    body: Option<Value>,
) -> Value {
    let audit_before = audit_count(fx).await;
    let docs_before = doc_log_count(fx).await;
    let (status, conflict) = post(&fx.router, uri, token, key, body).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{uri} 非法迁移应 409：{conflict}"
    );
    // 409 可带资源专属错误码（如采购 RECEIPT_ALREADY_CONFIRMED），但形状必须平铺。
    assert!(
        conflict["code"]
            .as_str()
            .is_some_and(|code| !code.is_empty()),
        "{uri} 409 必须带业务码：{conflict}"
    );
    assert!(
        conflict["current_status"].is_string(),
        "{uri} 409 必须平铺顶层 current_status：{conflict}"
    );
    assert!(
        conflict["allowed_actions"].is_array(),
        "{uri} 409 必须平铺顶层 allowed_actions：{conflict}"
    );
    assert!(
        conflict["details"].get("current_status").is_none(),
        "{uri} current_status 不得放在 details：{conflict}"
    );
    assert_eq!(
        audit_count(fx).await,
        audit_before,
        "{uri} 非法迁移不得追加审计"
    );
    assert_eq!(
        doc_log_count(fx).await,
        docs_before,
        "{uri} 非法迁移不得追加状态流水"
    );
    conflict
}

// ---------------------------------------------------------------------------
// U189：非法迁移矩阵回归（售后/退款/发票/提成/配送费/采购/库存作业）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-11 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u189_illegal_transition_matrix_flat_409_and_append_only_evidence() {
    let tag = format!("m411u189{}", run_suffix());
    let fx = fixture(&tag).await;
    let (month_start, month_end) = fx.shop_dates().await;

    // 1) 售后：待审核直接收货 → 409（顶层 current_status=pending_review + 允许动作）。
    let (order_id, order_item_id, _task_id, _task_no) = fx.seed_signed_order("a").await;
    let pending_no = fx
        .seed_after_sale(
            "pending",
            order_id,
            order_item_id,
            "refund_only",
            "pending_review",
            1,
            1000,
        )
        .await;
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/after-sales/{pending_no}/receive"),
        &fx.ops.token,
        &format!("u189-as-receive-{tag}"),
        Some(json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "非法收货",
            "items": [{"order_item_id": order_item_id, "received_qty": 1, "restock_qty": 1, "damage_qty": 0}],
        })),
    )
    .await;
    assert_eq!(conflict["current_status"], "pending_review");
    assert_eq!(
        conflict["allowed_actions"],
        json!(["withdraw_after_sale", "review_after_sale"])
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM after_sales WHERE after_sale_no = $1")
            .bind(&pending_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读售后状态"),
        "pending_review"
    );

    // 2) 退款：已成功线下退款再次确认 → 409（顶层 current_status=succeeded，allowed_actions=[]）。
    let refunding_no = fx
        .seed_after_sale(
            "refunding",
            order_id,
            order_item_id,
            "refund_only",
            "refunding",
            1,
            1000,
        )
        .await;
    let refund_no = fx
        .seed_pending_offline_refund("offline", order_id, &refunding_no, 1000)
        .await;
    sqlx::query(
        "UPDATE refunds SET status = 'succeeded', finished_at = now() WHERE refund_no = $1",
    )
    .bind(&refund_no)
    .execute(&fx.pool)
    .await
    .expect("置退款成功");
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.ops.token,
        &format!("u189-rf-confirm-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(conflict["current_status"], "succeeded");
    assert_eq!(conflict["allowed_actions"], json!([]));

    // 3) 发票：已受理申请再次退回/受理 → 409（顶层 current_status=accepted）。
    let app_no = format!("KP2026{tag}app");
    sqlx::query(
        "INSERT INTO invoice_applications
           (application_no, customer_id, order_id, title_type, title_name,
            amount_requested_cent, status, reviewed_by, reviewed_at, created_by)
         VALUES ($1, $2, $3, 'personal', '个人抬头',
                 1000, 'accepted', $4, now(), $4)",
    )
    .bind(&app_no)
    .bind(fx.customer_id)
    .bind(order_id)
    .bind(fx.ops.user_id)
    .execute(&fx.pool)
    .await
    .expect("种已受理发票申请");
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/invoice-applications/{app_no}/review"),
        &fx.ops.token,
        &format!("u189-inv-review-{tag}"),
        Some(json!({"decision": "reject", "reject_reason": "重复处理"})),
    )
    .await;
    assert_eq!(conflict["current_status"], "accepted");

    // 4) 提成结算：已确认再次确认 → 409；合法确认必须追加审计（只追加证据）。
    let (status, cs) = post(
        &fx.router,
        "/api/v1/admin/commission/settlements",
        &fx.ops.token,
        &format!("u189-cs-{tag}"),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": month_start,
            "period_end": month_end,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成提成结算失败：{cs}");
    let cs_no = cs["settlement_no"].as_str().expect("结算单号").to_owned();
    let audit_before_confirm = audit_count(&fx).await;
    let (status, cs_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/commission/settlements/{cs_no}/confirm"),
        &fx.ops.token,
        &format!("u189-csc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认提成结算失败：{cs_confirmed}");
    assert!(
        audit_count(&fx).await > audit_before_confirm,
        "合法确认必须追加审计（只追加）"
    );
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/commission/settlements/{cs_no}/confirm"),
        &fx.ops.token,
        &format!("u189-csc2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "confirmed");

    // 5) 配送费结算：已确认再次确认 → 409。
    let (status, dfs) = post(
        &fx.router,
        "/api/v1/admin/delivery-fee/settlements",
        &fx.ops.token,
        &format!("u189-dfs-{tag}"),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": month_start,
            "period_end": month_end,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "生成配送费结算失败：{dfs}");
    let dfs_no = dfs["settlement_no"].as_str().expect("结算单号").to_owned();
    let (status, dfs_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/delivery-fee/settlements/{dfs_no}/confirm"),
        &fx.ops.token,
        &format!("u189-dfc-{tag}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "确认配送费结算失败：{dfs_confirmed}"
    );
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/delivery-fee/settlements/{dfs_no}/confirm"),
        &fx.ops.token,
        &format!("u189-dfc2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "confirmed");

    // 6) 采购：采购单已提交再次提交 → 409；入库单/付款单已确认再次确认 → 409。
    let (status, po) = post(
        &fx.router,
        "/api/v1/admin/purchase-orders",
        &fx.buyer.token,
        &format!("u189-po-{tag}"),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "warehouse_id": fx.warehouse_id,
            "items": [{
                "sku_code": fx.sku_code,
                "unit_name": "箱",
                "qty_ordered": 1,
                "unit_price_cent": 3600,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建采购单失败：{po}");
    let po_no = po["po_no"].as_str().expect("采购单号").to_owned();
    let po_item_id = po["items"][0]["id"].as_i64().expect("采购明细");
    let docs_before_submit = doc_log_count(&fx).await;
    let (status, po_submitted) = post(
        &fx.router,
        &format!("/api/v1/admin/purchase-orders/{po_no}/submit"),
        &fx.buyer.token,
        &format!("u189-posub-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提交采购单失败：{po_submitted}");
    assert!(
        doc_log_count(&fx).await > docs_before_submit,
        "合法提交必须写状态流水（只追加）"
    );
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/purchase-orders/{po_no}/submit"),
        &fx.buyer.token,
        &format!("u189-posub2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "submitted");

    let (status, receipt) = post(
        &fx.router,
        "/api/v1/admin/purchase-receipts",
        &fx.buyer.token,
        &format!("u189-pr-{tag}"),
        Some(json!({
            "po_no": po_no,
            "items": [{"po_item_id": po_item_id, "qty_base": 12}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建入库单失败：{receipt}");
    let receipt_no = receipt["receipt_no"].as_str().expect("入库单号").to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/purchase-receipts/{receipt_no}/confirm"),
        &fx.buyer.token,
        &format!("u189-prc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/purchase-receipts/{receipt_no}/confirm"),
        &fx.buyer.token,
        &format!("u189-prc2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "confirmed");

    let (status, payment) = post(
        &fx.router,
        "/api/v1/admin/supplier-payments",
        &fx.buyer.token,
        &format!("u189-sp-{tag}"),
        Some(json!({
            "supplier_id": fx.supplier_id,
            "kind": "payment",
            "amount_cent": 1000,
            "method": "bank",
            "note": "迁移矩阵",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建付款单失败：{payment}");
    let payment_no = payment["payment_no"].as_str().expect("付款单号").to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/supplier-payments/{payment_no}/confirm"),
        &fx.buyer.token,
        &format!("u189-spc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/supplier-payments/{payment_no}/confirm"),
        &fx.buyer.token,
        &format!("u189-spc2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "confirmed");

    // 7) 库存作业：盘点已确认再次确认 → 409；报损出库已确认再次确认 → 409；
    //    调拨已调出再次 confirm-out → 409。
    let (on_hand, _, _) = fx.stock().await;
    let (status, count) = post(
        &fx.router,
        "/api/v1/admin/stock-counts",
        &fx.ops.token,
        &format!("u189-cnt-{tag}"),
        Some(json!({
            "warehouse_id": fx.warehouse_id,
            "scope": "sku",
            "sku_ids": [fx.sku_id],
            "remark": "迁移矩阵盘点",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建盘点单失败：{count}");
    let count_no = count["count_no"].as_str().expect("盘点单号").to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/stock-counts/{count_no}/start"),
        &fx.ops.token,
        &format!("u189-cnts-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/stock-counts/{count_no}/count"),
        &fx.ops.token,
        &format!("u189-cntr-{tag}"),
        Some(json!({"items": [{"sku_id": fx.sku_id, "counted_qty": on_hand}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, cnt_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/stock-counts/{count_no}/confirm"),
        &fx.ops.token,
        &format!("u189-cntc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认盘点失败：{cnt_confirmed}");
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/stock-counts/{count_no}/confirm"),
        &fx.ops.token,
        &format!("u189-cntc2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "confirmed");

    let (status, loss) = post(
        &fx.router,
        "/api/v1/admin/stock-outbounds",
        &fx.ops.token,
        &format!("u189-loss-{tag}"),
        Some(json!({
            "warehouse_id": fx.warehouse_id,
            "kind": "loss",
            "reason": "迁移矩阵报损",
            "items": [{"sku_id": fx.sku_id, "qty": 1}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建报损出库失败：{loss}");
    let loss_no = loss["outbound_no"].as_str().expect("出库单号").to_owned();
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/stock-outbounds/{loss_no}/confirm"),
        &fx.ops.token,
        &format!("u189-lossc-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/stock-outbounds/{loss_no}/confirm"),
        &fx.ops.token,
        &format!("u189-lossc2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "confirmed");

    let (status, transfer) = post(
        &fx.router,
        "/api/v1/admin/transfers",
        &fx.ops.token,
        &format!("u189-trf-{tag}"),
        Some(json!({
            "from_warehouse_id": fx.warehouse_id,
            "to_warehouse_id": fx.other_warehouse_id,
            "remark": "迁移矩阵调拨",
            "items": [{"sku_id": fx.sku_id, "qty": 1}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建调拨单失败：{transfer}");
    let transfer_no = transfer["transfer_no"]
        .as_str()
        .expect("调拨单号")
        .to_owned();
    let (status, trf_out) = post(
        &fx.router,
        &format!("/api/v1/admin/transfers/{transfer_no}/confirm-out"),
        &fx.ops.token,
        &format!("u189-trfo-{tag}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "调拨调出失败：{trf_out}");
    let conflict = expect_conflict_flat(
        &fx,
        &format!("/api/v1/admin/transfers/{transfer_no}/confirm-out"),
        &fx.ops.token,
        &format!("u189-trfo2-{tag}"),
        None,
    )
    .await;
    assert_eq!(conflict["current_status"], "in_transit");
    println!(
        "U189 非法迁移矩阵：8 类资源（售后/退款/发票/提成/配送费/采购单/入库单/付款单/盘点/报损/调拨）均 409 平铺且不追加流水/审计"
    );
}

// ---------------------------------------------------------------------------
// U190：跨角色越权矩阵（采购 / 客服 / 仓管 / 提成-only / 配送费-only）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M4-11 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u190_cross_role_permission_matrix() {
    let tag = format!("m411u190{}", run_suffix());
    let fx = fixture(&tag).await;

    // 夹具：一张待退款售后 + 一笔待确认线下退款 + 一张订单（供资源级鉴权走真实对象）。
    let (order_id, order_item_id, _task_id, _task_no) = fx.seed_signed_order("p").await;
    let refund_pending_no = fx
        .seed_after_sale(
            "pending",
            order_id,
            order_item_id,
            "refund_only",
            "refund_pending",
            1,
            1000,
        )
        .await;
    let offline_refund_no = fx
        .seed_pending_offline_refund("pending", order_id, &refund_pending_no, 1000)
        .await;
    let _ = fx.seed_signed_order("q").await;

    // 1) 采购不触达客户 / 订单 / 售后 / 发票接口。
    for uri in [
        "/api/v1/admin/customers",
        "/api/v1/admin/orders",
        "/api/v1/admin/after-sales",
        "/api/v1/admin/invoices",
        "/api/v1/admin/invoice-applications",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.buyer.token).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "采购账号访问 {uri} 必须 403：{body}"
        );
    }

    // 2) 客服（无 refund.execute / invoice.manage）不可发起或确认退款，也不可触达发票管理。
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{refund_pending_no}/refund"),
        &fx.cs.token,
        &format!("u190-cs-refund-{tag}"),
        Some(json!({"remark": "客服越权退款"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客服发起退款必须 403：{body}"
    );
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/refunds/{offline_refund_no}/confirm"),
        &fx.cs.token,
        &format!("u190-cs-confirm-{tag}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "客服确认退款必须 403：{body}"
    );
    for uri in [
        "/api/v1/admin/invoices",
        "/api/v1/admin/invoice-applications",
        "/api/v1/admin/commission/settlements",
        "/api/v1/admin/delivery-fee/settlements",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.cs.token).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "客服访问 {uri} 必须 403：{body}"
        );
    }
    // 客服自己的授权项仍可用（对照：不是把账号停用）。
    let (status, body) = get(&fx.router, "/api/v1/admin/after-sales", &fx.cs.token).await;
    assert_eq!(status, StatusCode::OK, "客服售后列表应可用：{body}");

    // 3) 仓管（仅 stock.operate）不可改费用：提成/配送费读写与付款均 403。
    for uri in [
        "/api/v1/admin/commission/items",
        "/api/v1/admin/commission/settlements",
        "/api/v1/admin/delivery-fee/items",
        "/api/v1/admin/delivery-fee/settlements",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.warehouse.token).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "仓管访问 {uri} 必须 403：{body}"
        );
    }
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/commission/settlements",
        &fx.warehouse.token,
        &format!("u190-wh-cs-{tag}"),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2026-12-01",
            "period_end": "2026-12-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仓管生成提成结算必须 403：{body}"
    );
    // 说明：此处用不存在的结算单号验证「授权判定先于资源查找」，仅证明越权 403；
    // 资源级范围（跨仓/跨对象）由既有 m4_06/m4_09 用例覆盖。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/delivery-fee/settlements/ANY/pay",
        &fx.warehouse.token,
        &format!("u190-wh-pay-{tag}"),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仓管付款配送费必须 403：{body}"
    );

    // 4) 只授提成结算不可看/操作配送费结算；只授配送费结算不可看/操作提成结算。
    for uri in [
        "/api/v1/admin/delivery-fee/items",
        "/api/v1/admin/delivery-fee/settlements",
        "/api/v1/admin/delivery-fee/settlements/export",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.commission_only.token).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "仅提成结算访问 {uri} 必须 403：{body}"
        );
    }
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/delivery-fee/settlements",
        &fx.commission_only.token,
        &format!("u190-comm-dfs-{tag}"),
        Some(json!({
            "subject_id": fx.courier_id,
            "period_start": "2026-12-01",
            "period_end": "2026-12-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅提成结算生成配送费结算必须 403：{body}"
    );
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/commission/items",
        &fx.commission_only.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "提成账号自身授权项应可用：{body}");

    for uri in [
        "/api/v1/admin/commission/items",
        "/api/v1/admin/commission/settlements",
        "/api/v1/admin/commission/settlements/export",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.delivery_only.token).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "仅配送费结算访问 {uri} 必须 403：{body}"
        );
    }
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/commission/settlements",
        &fx.delivery_only.token,
        &format!("u190-deliv-cs-{tag}"),
        Some(json!({
            "subject_id": fx.salesperson_id,
            "period_start": "2026-12-01",
            "period_end": "2026-12-31",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "仅配送费结算生成提成结算必须 403：{body}"
    );
    let (status, body) = get(
        &fx.router,
        "/api/v1/admin/delivery-fee/items",
        &fx.delivery_only.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费账号自身授权项应可用：{body}");

    // 越权尝试不得改动夹具状态。
    let refund_status: String =
        sqlx::query_scalar("SELECT status FROM refunds WHERE refund_no = $1")
            .bind(&offline_refund_no)
            .fetch_one(&fx.pool)
            .await
            .expect("读退款状态");
    assert_eq!(refund_status, "pending", "越权确认不得改变退款单状态");
    println!(
        "U190 越权矩阵：采购→客户/订单/售后/发票、客服→退款/发票、仓管→费用、提成↔配送费双向隔离均 403"
    );
}
