//! M3-02 出库消费与成本结转（真实数据库）。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_02_fulfillment -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-02 DoD）：
//! - U73 正常出库：`on_hand`/`reserved`/`cost_value` 三联变动、出库单金额与单位成本、
//!   两条流水（`sale_out` + `consume`）、订单 `pending_assign`、自动生成配送任务、
//!   送货单 `outbound_id` 回填；
//! - U87 待打印直接出库：409 + 顶层 `current_status` + `allowed_actions=["confirm_print","cancel"]`，
//!   库存与预留不变；
//! - U110 并发出库（10 个不同幂等键）：1 个成功、其余 409，库存只减一次；
//! - U115 同一幂等键重复 5 次：同一 `outbound_no`、库存只减一次、明细不新增；
//! - U125 出清：`on_hand` 与 `cost_value` 同时归零，`CHECK` 不触发；
//! - 账实核对三条 SQL 全部 0 行（M3-02 DoD）。

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::hash_password;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PHONE: &str = "13900030001";
const ADMIN_CODE: &str = "M3SP0001";
const PASSWORD: &str = "M3-outbound-pass";

fn database_url() -> Option<String> {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => Some(url),
        _ => {
            eprintln!("跳过：未设置 B2B_TEST_DATABASE_URL");
            None
        }
    }
}

struct Fixture {
    pool: PgPool,
    router: Router,
    admin: String,
    warehouse_id: i64,
    customer_id: i64,
    sku_id: i64,
    unit_id: i64,
    user_id: i64,
}

impl Fixture {
    /// 种一张待出库订单（含报价、订单行、预留、库存余额、送货单）。
    ///
    /// `status` 决定从哪个状态发起（`pending_print` 用于 U87）。
    #[allow(clippy::too_many_arguments)]
    async fn seed_order(
        &self,
        tag: &str,
        status: &str,
        base_qty: i64,
        on_hand: i64,
        cost_value: &str,
        with_note: bool,
    ) -> String {
        let order_no = format!("XS2026121{tag}");
        sqlx::query(
            "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
             VALUES ($1, $2, $3, $4, $5::numeric, 1)
             ON CONFLICT (warehouse_id, sku_id) DO UPDATE SET
               on_hand = EXCLUDED.on_hand,
               reserved = EXCLUDED.reserved,
               cost_value = EXCLUDED.cost_value",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(on_hand)
        .bind(base_qty)
        .bind(cost_value)
        .execute(&self.pool)
        .await
        .expect("种库存余额");

        // 期初流水：让「余额 = 流水累计」这条账实核对从种数据时就成立。
        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
             VALUES ($1, $2, 'opening', $3, $4::numeric, 'opening_import_row_seed')",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(on_hand)
        .bind(cost_value)
        .execute(&self.pool)
        .await
        .expect("种期初流水");

        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 46800, 46800, now() + interval '1 day')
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
                payment_method, status, goods_amount_cent, payable_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', $6, 46800, 46800,
                     '丁老板', $7, '上海市浦东新区 M4 路 1 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.user_id)
        .bind(self.warehouse_id)
        .bind(status)
        .bind(PHONE)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        sqlx::query(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent)
             VALUES ($1, $2, $3, 'M3 出库测试品', '500ml×12', '箱', 12, $4, $5, 3900, 'base',
                     39000, 39000)",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.unit_id)
        .bind(base_qty / 12)
        .bind(base_qty)
        .execute(&self.pool)
        .await
        .expect("种订单行");

        sqlx::query(
            "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
             VALUES ($1, $2, $3, $4, 'active')",
        )
        .bind(order_id)
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(base_qty)
        .execute(&self.pool)
        .await
        .expect("种预留");

        // 锁定流水：与 `reservations` 同源，保证 `reserved = Σ reserved_delta`。
        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
             VALUES ($1, $2, 'reserve', 0, $3, 'order', $4)",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .bind(base_qty)
        .bind(order_id)
        .execute(&self.pool)
        .await
        .expect("种锁定流水");

        if with_note {
            sqlx::query(
                "INSERT INTO delivery_notes (note_no, order_id) VALUES ($1, $2)
                 ON CONFLICT (order_id) DO NOTHING",
            )
            .bind(format!("SH2026121{tag}"))
            .bind(order_id)
            .execute(&self.pool)
            .await
            .expect("种送货单");
        }

        order_no
    }

    async fn outbound(&self, order_no: &str, key: &str) -> (StatusCode, Value) {
        let (status, _, body) = call_with_idem(
            &self.router,
            &format!("/api/v1/orders/{order_no}/outbound"),
            &self.admin,
            key,
        )
        .await;
        (status, body)
    }

    /// 库存三元组 + 预留状态。
    async fn stock(&self) -> (i64, i64, String) {
        sqlx::query_as(
            "SELECT on_hand, reserved, cost_value::text FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(self.warehouse_id)
        .bind(self.sku_id)
        .fetch_one(&self.pool)
        .await
        .expect("读库存余额")
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
    }

    async fn movement_kinds(&self, order_no: &str) -> Vec<(String, i64, Option<String>)> {
        sqlx::query_as(
            "SELECT m.kind, m.qty_delta, m.ref_type
               FROM stock_movements m
               JOIN orders o ON o.id = m.ref_id AND m.ref_type = 'order'
              WHERE o.order_no = $1 AND m.kind IN ('sale_out','consume')
              UNION ALL
             SELECT m.kind, m.qty_delta, m.ref_type
               FROM stock_movements m
               JOIN outbound_items oi ON oi.id = m.ref_id AND m.ref_type = 'outbound_item'
               JOIN outbounds ob ON ob.id = oi.outbound_id
              WHERE ob.order_id = (SELECT id FROM orders WHERE order_no = $1)",
        )
        .bind(order_no)
        .fetch_all(&self.pool)
        .await
        .expect("读流水")
    }
}

/// 账实核对三条（DoD）：任何一条非 0 行都说明出库与库存脱钩。
async fn assert_reconciliation_clean(pool: &PgPool, warehouse_id: i64, sku_id: i64) {
    let drift: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT b.on_hand, COALESCE(SUM(m.qty_delta), 0) AS moved
             FROM stock_balances b
             LEFT JOIN stock_movements m
               ON m.warehouse_id = b.warehouse_id AND m.sku_id = b.sku_id
            WHERE b.warehouse_id = $1 AND b.sku_id = $2
            GROUP BY b.on_hand
           HAVING b.on_hand <> COALESCE(SUM(m.qty_delta), 0)
         ) t",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("核对 1：余额 vs 流水");
    assert_eq!(drift, 0, "核对 1 失败：库存余额与流水累计不一致");

    let reserved_drift: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
           SELECT b.reserved, COALESCE(SUM(m.reserved_delta), 0) AS moved
             FROM stock_balances b
             LEFT JOIN stock_movements m
               ON m.warehouse_id = b.warehouse_id AND m.sku_id = b.sku_id
            WHERE b.warehouse_id = $1 AND b.sku_id = $2
            GROUP BY b.reserved
           HAVING b.reserved <> COALESCE(SUM(m.reserved_delta), 0)
         ) t",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("核对 1b：锁定 vs 锁定流水");
    assert_eq!(reserved_drift, 0, "核对 1b 失败：锁定余额与锁定流水不一致");

    let head_mismatch: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbounds ob
          WHERE ob.warehouse_id = $1
            AND ob.total_cost <> (SELECT COALESCE(SUM(amount), 0) FROM outbound_items
                                   WHERE outbound_id = ob.id)",
    )
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("核对 2：出库单金额 vs 明细");
    assert_eq!(head_mismatch, 0, "核对 2 失败：出库单总额与明细不符");

    let item_missing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbound_items oi
           JOIN outbounds ob ON ob.id = oi.outbound_id
          WHERE ob.warehouse_id = $1
            AND NOT EXISTS (
              SELECT 1 FROM stock_movements m
               WHERE m.ref_type = 'outbound_item' AND m.ref_id = oi.id
                 AND m.kind = 'sale_out')",
    )
    .bind(warehouse_id)
    .fetch_one(pool)
    .await
    .expect("核对 3：出库明细 vs 结转流水");
    assert_eq!(item_missing, 0, "核对 3 失败：出库明细缺 sale_out 流水");
}

async fn call_with_idem(
    router: &Router,
    uri: &str,
    token: &str,
    idempotency_key: &str,
) -> (StatusCode, HeaderMap, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", idempotency_key)
        .header("content-type", "application/json")
        .body(Body::empty())
        .expect("构造请求");
    send(router, request).await
}

async fn call(router: &Router, uri: &str, token: &str) -> (StatusCode, HeaderMap, Value) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("构造请求");
    send(router, request).await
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

/// 每次执行使用唯一后缀：`b2b_login` 无权删 `order_status_logs`（R4 只追加），
/// 复用固定编号会因残留行导致外键冲突，与 M2 用例的隔离方式一致。
fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() % 1_000_000)
        .unwrap_or(0)
        .to_string()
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
    let login_name = format!("m3_out_admin_{tag}");
    let url = database_url()?;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M3 出库仓', false)
         RETURNING id",
    )
    .bind(format!("M3WH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 出库测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 3900) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种销售单位");

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, false)
         ON CONFLICT (name) DO UPDATE SET permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(format!("M3-outbound-group-{tag}"))
    .bind(vec!["outbound.confirm".to_owned(), "order.view".to_owned()])
    .fetch_one(&pool)
    .await
    .expect("种权限组");

    let admin_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_outbound_admin_{tag}"))
        .fetch_one(&pool)
        .await
        .expect("种员工用户");
    let admin_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(admin_user)
    .bind(format!("{ADMIN_CODE}{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种员工身份");
    sqlx::query("DELETE FROM staff_credentials WHERE login_name = $1")
        .bind(&login_name)
        .execute(&pool)
        .await
        .expect("清理旧凭据");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(admin_identity)
    .bind(&login_name)
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(group_id)
    .execute(&pool)
    .await
    .expect("种员工凭据");

    let customer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m3_customer_{tag}"))
            .bind(format!("{}{tag}", &PHONE[..8]))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3KH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, 'M3 出库客户', $2, 'approved', now()) RETURNING id",
    )
    .bind(customer_identity)
    .bind(format!("{}{tag}", &PHONE[..8]))
    .fetch_one(&pool)
    .await
    .expect("种客户");

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        std::time::Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let admin = staff_login(&router, &login_name).await;

    Some(Fixture {
        pool,
        router,
        admin,
        warehouse_id,
        customer_id,
        sku_id,
        unit_id,
        user_id: admin_user,
    })
}

/// 按前缀清理本用例造的数据（外键顺序），不碰其他用例的行。
async fn cleanup(pool: &PgPool, tag: &str) {
    let statements = [
        format!(
            "DELETE FROM stock_movements WHERE ref_type = 'order' AND ref_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!(
            "DELETE FROM stock_movements WHERE ref_type = 'outbound_item' AND ref_id IN
               (SELECT id FROM outbound_items WHERE outbound_id IN
                  (SELECT id FROM outbounds WHERE order_id IN
                     (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')))"
        ),
        format!(
            "DELETE FROM outbound_items WHERE outbound_id IN
               (SELECT id FROM outbounds WHERE order_id IN
                  (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%'))"
        ),
        format!(
            "DELETE FROM outbounds WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!(
            "DELETE FROM delivery_tasks WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!(
            "DELETE FROM delivery_notes WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!(
            "DELETE FROM reservations WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026121{tag}%')"
        ),
        format!("DELETE FROM orders WHERE order_no LIKE 'XS2026121{tag}%'"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name = 'M3 出库客户' AND phone LIKE '%{tag}')"
        ),
        format!(
            "DELETE FROM idempotency_keys WHERE scope = 'outbound.confirm' AND key LIKE 'm3-{tag}%'"
        ),
        format!(
            "DELETE FROM stock_balances WHERE sku_id IN
               (SELECT id FROM skus WHERE code = 'M3SKU{tag}')"
        ),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M3SKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M3SKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M3PT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3分类{tag}'"),
        format!(
            "DELETE FROM customers WHERE company_name = 'M3 出库客户' AND phone LIKE '%{tag}'"
        ),
        format!(
            "DELETE FROM sessions WHERE user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}' OR phone LIKE '%{tag}')"
        ),
        format!(
            "DELETE FROM principal_auth_version WHERE identity_id IN
               (SELECT id FROM identities WHERE code LIKE '%{tag}' OR user_id IN
                  (SELECT id FROM users WHERE openid LIKE '%{tag}' OR phone LIKE '%{tag}'))"
        ),
        format!("DELETE FROM staff_credentials WHERE login_name LIKE 'm3\\_%{tag}'"),
        format!(
            "DELETE FROM identities WHERE code LIKE '%{tag}' OR user_id IN
               (SELECT id FROM users WHERE openid LIKE '%{tag}' OR phone LIKE '%{tag}')"
        ),
        format!("DELETE FROM users WHERE openid LIKE '%{tag}' OR phone LIKE '%{tag}'"),
        format!("DELETE FROM warehouses WHERE code = 'M3WH{tag}'"),
        format!("DELETE FROM permission_groups WHERE name = 'M3-outbound-group-{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// U73 + U115：正常出库一次，同键重复 5 次不重复扣减。
#[tokio::test]
async fn m3_02_outbound_u73_and_idempotency_u115() {
    let tag = format!("u73{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    let order_no = fx
        .seed_order(&tag, "pending_outbound", 120, 2280, "7410.00", true)
        .await;

    let (status, body) = fx.outbound(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::OK, "出库失败：{body}");
    assert_eq!(body["kind"], "sale");
    assert_eq!(
        body["total_cost"], "390.00000000",
        "出库总成本应为 390 元：{body}"
    );
    assert_eq!(body["items"][0]["qty"], 120);
    assert_eq!(body["items"][0]["unit_cost"], "3.25000000");
    let outbound_no = body["outbound_no"].as_str().expect("outbound_no");
    assert!(
        outbound_no.starts_with("CK"),
        "出库单号应为 CK 前缀：{outbound_no}"
    );

    // U73：库存三元组 + 预留 + 订单状态 + 配送任务 + 送货单回填 + 两条流水。
    let (on_hand, reserved, cost_value) = fx.stock().await;
    assert_eq!(on_hand, 2160, "on_hand 应 2280 → 2160");
    assert_eq!(reserved, 0, "锁定应全部解除");
    assert_eq!(cost_value, "7020.00000000", "cost_value 应 7410 → 7020");

    assert_eq!(fx.order_status(&order_no).await, "pending_assign");

    let consumed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reservations r JOIN orders o ON o.id = r.order_id
          WHERE o.order_no = $1 AND r.status = 'consumed'",
    )
    .bind(&order_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读预留状态");
    assert_eq!(consumed, 1, "预留应转为 consumed");

    let task: (String, i64) = sqlx::query_as(
        "SELECT t.status, t.id FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
          WHERE o.order_no = $1",
    )
    .bind(&order_no)
    .fetch_one(&fx.pool)
    .await
    .expect("应自动生成配送任务");
    assert_eq!(task.0, "pending_assign", "出库即生成待分配任务");

    let note_backfill: Option<Option<i64>> = sqlx::query_scalar(
        "SELECT n.outbound_id FROM delivery_notes n JOIN orders o ON o.id = n.order_id
          WHERE o.order_no = $1",
    )
    .bind(&order_no)
    .fetch_optional(&fx.pool)
    .await
    .expect("读送货单回填");
    assert!(
        note_backfill.flatten().is_some(),
        "送货单应回填 outbound_id"
    );

    let kinds = fx.movement_kinds(&order_no).await;
    assert_eq!(kinds.len(), 2, "应有 sale_out 与 consume 各一条：{kinds:?}");
    assert!(
        kinds
            .iter()
            .any(|(kind, delta, _)| kind == "sale_out" && *delta == -120),
        "sale_out 应为 -120：{kinds:?}"
    );
    assert!(
        kinds
            .iter()
            .any(|(kind, delta, _)| kind == "consume" && *delta == 0),
        "consume 的 qty_delta 应为 0（只动 reserved_delta）：{kinds:?}"
    );

    let logs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM order_status_logs l JOIN orders o ON o.id = l.order_id
          WHERE o.order_no = $1 AND l.event = 'outbound_confirmed'",
    )
    .bind(&order_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读状态流水");
    assert_eq!(logs, 1, "应有一条出库状态流水");

    // U115：同一幂等键再发 4 次，返回同一 outbound_no 且不再影响库存。
    for _ in 0..4 {
        let (status, body) = fx.outbound(&order_no, &format!("m3-{tag}-1")).await;
        assert_eq!(status, StatusCode::OK, "幂等重放必须 200：{body}");
        assert_eq!(body["outbound_no"], outbound_no, "必须返回同一出库单号");
    }
    let (on_hand, _, _) = fx.stock().await;
    assert_eq!(on_hand, 2160, "幂等重放不得再次扣减库存");
    let items: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbound_items oi JOIN outbounds ob ON ob.id = oi.outbound_id
          WHERE ob.outbound_no = $1",
    )
    .bind(outbound_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读出库明细");
    assert_eq!(items, 1, "幂等重放不得新增出库明细");

    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    cleanup(&fx.pool, &tag).await;
}

/// U87：待打印（未确认出纸）直接出库 → 409 + 顶层 allowed_actions，库存不变。
#[tokio::test]
async fn m3_02_outbound_u87_rejects_pending_print() {
    let tag = format!("u87{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order_no = fx
        .seed_order(&tag, "pending_print", 120, 2280, "7410.00", false)
        .await;

    let (status, body) = fx.outbound(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::CONFLICT, "待打印出库必须 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");
    assert_eq!(
        body["current_status"], "pending_print",
        "current_status 必须平铺顶层"
    );
    assert_eq!(
        body["allowed_actions"],
        json!(["confirm_print", "cancel"]),
        "allowed_actions 必须在顶层且为闭集取值（待打印可确认出纸或未出库取消）"
    );
    assert!(
        body.get("details").is_none() || body["details"].is_null(),
        "409 不携带 details"
    );

    let (on_hand, reserved, cost_value) = fx.stock().await;
    assert_eq!(on_hand, 2280, "出库被拒不得改库存");
    assert_eq!(reserved, 120, "出库被拒不得改锁定");
    assert_eq!(cost_value, "7410.00000000", "出库被拒不得改成本");
    assert_eq!(fx.order_status(&order_no).await, "pending_print");

    cleanup(&fx.pool, &tag).await;
}

/// U110：10 个并发请求（不同幂等键）只允许 1 个成功，库存只减一次。
#[tokio::test]
async fn m3_02_outbound_u110_concurrent() {
    let tag = format!("u110{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order_no = fx
        .seed_order(&tag, "pending_outbound", 120, 2280, "7410.00", false)
        .await;

    let mut handles = Vec::new();
    for index in 0..10 {
        let router = fx.router.clone();
        let token = fx.admin.clone();
        let order = order_no.clone();
        let key = format!("m3-{tag}-{index}");
        handles.push(tokio::spawn(async move {
            call_with_idem(
                &router,
                &format!("/api/v1/orders/{order}/outbound"),
                &token,
                &key,
            )
            .await
            .0
        }));
    }

    let mut ok = 0;
    let mut conflict = 0;
    for handle in handles {
        match handle.await.expect("并发任务") {
            StatusCode::OK => ok += 1,
            StatusCode::CONFLICT => conflict += 1,
            other => panic!("并发结果只能是 200 或 409，实际 {other}"),
        }
    }
    assert_eq!(ok, 1, "并发只允许 1 个成功");
    assert_eq!(conflict, 9, "其余必须 409（已出库）");

    let (on_hand, reserved, cost_value) = fx.stock().await;
    assert_eq!(on_hand, 2160, "库存只能减一次");
    assert_eq!(reserved, 0);
    assert_eq!(cost_value, "7020.00000000");

    let outbounds: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbounds ob JOIN orders o ON o.id = ob.order_id
          WHERE o.order_no = $1 AND ob.kind = 'sale'",
    )
    .bind(&order_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读出库单数");
    assert_eq!(outbounds, 1, "只能有 1 张销售出库单");

    let tasks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM delivery_tasks t JOIN orders o ON o.id = t.order_id
          WHERE o.order_no = $1",
    )
    .bind(&order_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读配送任务数");
    assert_eq!(tasks, 1, "只能生成 1 个配送任务");

    let movements = fx.movement_kinds(&order_no).await;
    assert_eq!(movements.len(), 2, "流水只能各一条：{movements:?}");

    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    cleanup(&fx.pool, &tag).await;
}

/// U125：出清时 `cost_value` 归零，`CHECK ((on_hand=0)=(cost_value=0))` 不触发。
#[tokio::test]
async fn m3_02_outbound_u125_clears_cost_value() {
    let tag = format!("u125{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order_no = fx
        .seed_order(&tag, "pending_outbound", 12, 12, "39.00", false)
        .await;

    let (status, body) = fx.outbound(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::OK, "出清失败：{body}");
    assert_eq!(body["total_cost"], "39.00000000");

    let (on_hand, reserved, cost_value) = fx.stock().await;
    assert_eq!(on_hand, 0, "出清后库存应为 0");
    assert_eq!(reserved, 0);
    assert_eq!(cost_value, "0.00000000", "出清后金额必须归零");

    assert_reconciliation_clean(&fx.pool, fx.warehouse_id, fx.sku_id).await;
    cleanup(&fx.pool, &tag).await;
}

/// 未授权：无 `outbound.confirm` 的员工一律 403，库存不变。
#[tokio::test]
async fn m3_02_outbound_requires_permission() {
    let tag = format!("perm{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let order_no = fx
        .seed_order(&tag, "pending_outbound", 120, 2280, "7410.00", false)
        .await;

    // 造一个只有 order.view 的登录，用它出库必须 403。
    let viewer_group: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, false)
         ON CONFLICT (name) DO UPDATE SET permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(format!("M3-viewer-group-{tag}"))
    .bind(vec!["order.view".to_owned()])
    .fetch_one(&fx.pool)
    .await
    .expect("种只读权限组");
    let viewer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_viewer_{tag}"))
            .fetch_one(&fx.pool)
            .await
            .expect("种只读用户");
    let viewer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1,'staff',$2) RETURNING id",
    )
    .bind(viewer_user)
    .bind(format!("M3SP9{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种只读身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(viewer_identity)
    .bind(format!("m3_viewer_{tag}"))
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(viewer_group)
    .execute(&fx.pool)
    .await
    .expect("种只读凭据");

    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/staff/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"login_name": format!("m3_viewer_{tag}"), "password": PASSWORD}).to_string(),
        ))
        .expect("构造登录请求");
    let (status, _, body) = send(&fx.router, request).await;
    assert_eq!(status, StatusCode::OK, "只读账号登录失败：{body}");
    let viewer_token = body["token"].as_str().expect("token").to_owned();

    let (status, _, body) = call_with_idem(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/outbound"),
        &viewer_token,
        &format!("m3-{tag}-1"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 outbound.confirm 必须 403：{body}"
    );

    let (on_hand, reserved, _) = fx.stock().await;
    assert_eq!((on_hand, reserved), (2280, 120), "越权请求不得改库存");

    // 订单详情仍可读（order.view 有效），确认会话本身可用。
    let (status, _, _) = call(
        &fx.router,
        &format!("/api/v1/orders/{order_no}"),
        &viewer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    cleanup(&fx.pool, &tag).await;
}

/// 再种一个规格（同一商品下，6 瓶/箱），返回 `(sku_id, unit_id)`。
async fn seed_second_sku(pool: &PgPool, tag: &str) -> (i64, i64) {
    let product_id: i64 = sqlx::query_scalar("SELECT id FROM products WHERE code = $1")
        .bind(format!("M3PT{tag}"))
        .fetch_one(pool)
        .await
        .expect("读商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '1L×6', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3SKU2{tag}"))
    .fetch_one(pool)
    .await
    .expect("种第二规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 6, 3900) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(pool)
    .await
    .expect("种第二销售单位");
    (sku_id, unit_id)
}

/// 给某规格铺底库存（含期初流水，保证账实核对从种数据时就成立）。
async fn seed_balance(pool: &PgPool, warehouse_id: i64, sku_id: i64, on_hand: i64, cost: &str) {
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
         VALUES ($1, $2, $3, 0, $4::numeric, 1)
         ON CONFLICT (warehouse_id, sku_id) DO UPDATE SET
           on_hand = EXCLUDED.on_hand, reserved = 0, cost_value = EXCLUDED.cost_value",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(on_hand)
    .bind(cost)
    .execute(pool)
    .await
    .expect("铺底库存");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', $3, $4::numeric, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .bind(on_hand)
    .bind(cost)
    .execute(pool)
    .await
    .expect("种期初流水");
}

/// 种一张双行待出库订单；`lines` 的顺序决定**预留行的插入顺序**（行序相反用）。
async fn seed_two_line_order(fx: &Fixture, order_no: &str, lines: &[(i64, i64)]) {
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, 93600, 93600, now() + interval '1 day')
         RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种报价");

    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent,
            receiver, receiver_phone, receiver_address)
         VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'pending_outbound', 93600, 93600,
                 '丁老板', $6, '上海市浦东新区 M4 路 1 号')
         RETURNING id",
    )
    .bind(order_no)
    .bind(quote_id)
    .bind(fx.customer_id)
    .bind(fx.user_id)
    .bind(fx.warehouse_id)
    .bind(PHONE)
    .fetch_one(&fx.pool)
    .await
    .expect("种订单");

    for (sku_id, unit_id) in lines {
        sqlx::query(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent)
             VALUES ($1, $2, $3, 'M3 并发测试品', '500ml×12', '箱', 12, 1, 12, 3900, 'base',
                     3900, 3900)",
        )
        .bind(order_id)
        .bind(sku_id)
        .bind(unit_id)
        .execute(&fx.pool)
        .await
        .expect("种订单行");

        sqlx::query(
            "INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
             VALUES ($1, $2, $3, 12, 'active')",
        )
        .bind(order_id)
        .bind(fx.warehouse_id)
        .bind(sku_id)
        .execute(&fx.pool)
        .await
        .expect("种预留");

        sqlx::query(
            "INSERT INTO stock_movements
               (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
             VALUES ($1, $2, 'reserve', 0, 12, 'order', $3)",
        )
        .bind(fx.warehouse_id)
        .bind(sku_id)
        .bind(order_id)
        .execute(&fx.pool)
        .await
        .expect("种锁定流水");

        sqlx::query(
            "UPDATE stock_balances SET reserved = reserved + 12
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(fx.warehouse_id)
        .bind(sku_id)
        .execute(&fx.pool)
        .await
        .expect("累加锁定");
    }
}

/// 两张订单共享同一组 sku、预留行插入顺序相反，并发出库：
/// 断言不出现 40P01/500，且两单都按库存条件扣减（U110 的锁序变体）。
#[tokio::test]
async fn m3_02_outbound_shared_skus_lock_order() {
    let tag = format!("dl{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (sku2, unit2) = seed_second_sku(&fx.pool, &tag).await;
    seed_balance(&fx.pool, fx.warehouse_id, fx.sku_id, 1000, "3250.00").await;
    seed_balance(&fx.pool, fx.warehouse_id, sku2, 1000, "3250.00").await;

    let order_a = format!("XS2026121{tag}a");
    let order_b = format!("XS2026121{tag}b");
    // A：小 sku 先；B：大 sku 先——只有按 sku_id 升序加锁才不会交叉等待。
    seed_two_line_order(&fx, &order_a, &[(fx.sku_id, fx.unit_id), (sku2, unit2)]).await;
    seed_two_line_order(&fx, &order_b, &[(sku2, unit2), (fx.sku_id, fx.unit_id)]).await;

    let key_a = format!("m3-{tag}-a");
    let key_b = format!("m3-{tag}-b");
    let (result_a, result_b) =
        tokio::join!(fx.outbound(&order_a, &key_a), fx.outbound(&order_b, &key_b),);
    for (label, (status, body)) in [("A", result_a), ("B", result_b)] {
        assert_eq!(
            status,
            StatusCode::OK,
            "订单 {label} 出库失败（出现 40P01 或 500 说明锁序不确定）：{body}"
        );
    }

    for sku_id in [fx.sku_id, sku2] {
        let (on_hand, reserved): (i64, i64) = sqlx::query_as(
            "SELECT on_hand, reserved FROM stock_balances
              WHERE warehouse_id = $1 AND sku_id = $2",
        )
        .bind(fx.warehouse_id)
        .bind(sku_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读库存");
        assert_eq!(on_hand, 976, "两单各扣 12 瓶：sku={sku_id}");
        assert_eq!(reserved, 0, "锁定应全部解除：sku={sku_id}");
        assert_reconciliation_clean(&fx.pool, fx.warehouse_id, sku_id).await;
    }

    assert_eq!(fx.order_status(&order_a).await, "pending_assign");
    assert_eq!(fx.order_status(&order_b).await, "pending_assign");

    cleanup(&fx.pool, &tag).await;
}

/// 契约阻塞返工：出库建配送任务时，`courier_fee_cent` 独立按 `delivery_fee_rules`
/// 业务规则快照；未配置规则时为 NULL（不拿成本/预估配送费字段顶替）。
#[tokio::test]
async fn m3_02_outbound_snapshots_courier_fee_from_rule_or_null() {
    let tag = format!("cf{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let _ = sqlx::query("DELETE FROM delivery_fee_rules WHERE sku_unit_id = $1")
        .bind(fx.unit_id)
        .execute(&fx.pool)
        .await;

    // 配置业务规则：150 分/箱；订单 2 箱 → 收益快照 300 分。
    sqlx::query("INSERT INTO delivery_fee_rules (sku_unit_id, amount_cent) VALUES ($1, 150)")
        .bind(fx.unit_id)
        .execute(&fx.pool)
        .await
        .expect("种配送费规则");
    let order_with_rule = fx
        .seed_order(
            &format!("{tag}r"),
            "pending_outbound",
            24,
            120,
            "7410.00",
            false,
        )
        .await;
    let (status, body) = fx
        .outbound(&order_with_rule, &format!("m3-{tag}-rule"))
        .await;
    assert_eq!(status, StatusCode::OK, "出库失败：{body}");
    let task_with_rule: i64 = sqlx::query_scalar(
        "SELECT t.courier_fee_cent FROM delivery_tasks t
           JOIN orders o ON o.id = t.order_id WHERE o.order_no = $1",
    )
    .bind(&order_with_rule)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务收益");
    assert_eq!(task_with_rule, 300, "规则 150 × 2 箱 = 300 分");

    // 删除规则：未配置收益规则的任务必须为 NULL。
    sqlx::query("DELETE FROM delivery_fee_rules WHERE sku_unit_id = $1")
        .bind(fx.unit_id)
        .execute(&fx.pool)
        .await
        .expect("删规则");
    let order_without_rule = fx
        .seed_order(
            &format!("{tag}n"),
            "pending_outbound",
            12,
            120,
            "7410.00",
            false,
        )
        .await;
    let (status, body) = fx
        .outbound(&order_without_rule, &format!("m3-{tag}-none"))
        .await;
    assert_eq!(status, StatusCode::OK, "出库失败：{body}");
    let task_without_rule: Option<i64> = sqlx::query_scalar(
        "SELECT t.courier_fee_cent FROM delivery_tasks t
           JOIN orders o ON o.id = t.order_id WHERE o.order_no = $1",
    )
    .bind(&order_without_rule)
    .fetch_one(&fx.pool)
    .await
    .expect("读任务收益");
    assert_eq!(task_without_rule, None, "未配置规则必须为 NULL");

    let _ = sqlx::query("DELETE FROM delivery_fee_rules WHERE sku_unit_id = $1")
        .bind(fx.unit_id)
        .execute(&fx.pool)
        .await;
    cleanup(&fx.pool, &tag).await;
}
