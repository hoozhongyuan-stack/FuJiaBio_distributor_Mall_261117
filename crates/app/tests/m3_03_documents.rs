//! M3-03 送货单与版本快照（真实数据库）。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_03_documents -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-03 DoD）：
//! - U71 建单：201、`SH` 单号、`version_no=1`、`active`、`page_total≥1`、订单仍 `pending_print`；
//!   重复建单 200 且同一单号，同键重放返回首次响应；
//! - 同一订单并发建单只产生 1 个 `active` 版本；
//! - U89 升版次：v1 `void`（`void_reason` 有值、快照保留）、v2 `active`，仍只有 1 个 active；
//! - 快照与下单时金额一致：改价后重打印视图仍取旧快照，升版后才取新值；
//! - 打印视图白名单：不含成本/等级/提成/配送费/内部备注；
//! - 无 `print.execute` 的账号四个入口一律 403。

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

const PHONE: &str = "13900040001";
const ADMIN_CODE: &str = "M3DN0001";
const PASSWORD: &str = "M3-doc-pass";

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
    /// 种一张 `pending_print` 的 COD 订单（10 箱 / 120 瓶，箱价 3900 分）。
    async fn seed_order(&self, tag: &str) -> (String, i64) {
        let quote_id: i64 = sqlx::query_scalar(
            "INSERT INTO quotes
               (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
             VALUES ($1, 'self', $2, 39000, 39000, now() + interval '1 day')
             RETURNING id",
        )
        .bind(self.customer_id)
        .bind(self.warehouse_id)
        .fetch_one(&self.pool)
        .await
        .expect("种报价");

        let order_no = format!("XS2026122{tag}");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', 'pending_print', 39000, 39000,
                     '丁老板', $6, '上海市浦东新区 M3 路 3 号')
             RETURNING id",
        )
        .bind(&order_no)
        .bind(quote_id)
        .bind(self.customer_id)
        .bind(self.user_id)
        .bind(self.warehouse_id)
        .bind(PHONE)
        .fetch_one(&self.pool)
        .await
        .expect("种订单");

        sqlx::query(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent)
             VALUES ($1, $2, $3, 'M3 送货单测试品', '330ml', '箱', 12, 10, 120, 3900, 'base',
                     39000, 39000)",
        )
        .bind(order_id)
        .bind(self.sku_id)
        .bind(self.unit_id)
        .execute(&self.pool)
        .await
        .expect("种订单行");

        (order_no, order_id)
    }

    async fn ensure_note(&self, order_no: &str, key: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/orders/{order_no}/delivery-note"))
            .header("authorization", format!("Bearer {}", self.admin))
            .header("idempotency-key", key)
            .body(Body::empty())
            .expect("构造建单请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn reissue_note(&self, note_no: &str, key: &str, reason: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/delivery-notes/{note_no}/reissue"))
            .header("authorization", format!("Bearer {}", self.admin))
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"reason": reason, "changes": ["receiver_address"]}).to_string(),
            ))
            .expect("构造升版请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn print_view(&self, order_no: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::GET)
            .uri(format!("/api/v1/orders/{order_no}/delivery-note"))
            .header("authorization", format!("Bearer {}", self.admin))
            .body(Body::empty())
            .expect("构造打印视图请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn history(&self, note_no: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::GET)
            .uri(format!("/api/v1/delivery-notes/{note_no}"))
            .header("authorization", format!("Bearer {}", self.admin))
            .body(Body::empty())
            .expect("构造历史请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn active_versions(&self, note_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM delivery_note_versions v
               JOIN delivery_notes n ON n.id = v.note_id
              WHERE n.note_no = $1 AND v.status = 'active'",
        )
        .bind(note_no)
        .fetch_one(&self.pool)
        .await
        .expect("读 active 版本数")
    }

    async fn note_count(&self, order_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM delivery_notes n
               JOIN orders o ON o.id = n.order_id WHERE o.order_no = $1",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读送货单数")
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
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

/// 每次执行使用唯一后缀（`order_status_logs` 等只追加表不能清理）。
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
    let login_name = format!("m3_doc_admin_{tag}");
    let url = database_url()?;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name) VALUES ($1, 'M3 送货仓') RETURNING id",
    )
    .bind(format!("M3DNWH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3DN分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 送货单测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3DNPT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '330ml', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3DNSKU{tag}"))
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
    .bind(format!("M3-doc-group-{tag}"))
    .bind(vec!["print.execute".to_owned(), "order.view".to_owned()])
    .fetch_one(&pool)
    .await
    .expect("种权限组");

    let admin_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_doc_admin_{tag}"))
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
            .bind(format!("m3_doc_customer_{tag}"))
            .bind(format!("{}{tag}", &PHONE[..8]))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3DNKH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, 'M3 送货客户', $2, 'approved', now()) RETURNING id",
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
            "DELETE FROM delivery_notes WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026122{tag}%')"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026122{tag}%')"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026122{tag}%')"
        ),
        format!("DELETE FROM orders WHERE order_no LIKE 'XS2026122{tag}%'"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name = 'M3 送货客户' AND phone LIKE '%{tag}')"
        ),
        format!(
            "DELETE FROM idempotency_keys WHERE (scope = 'note.ensure' OR scope = 'note.reissue')
               AND (key LIKE '%{tag}%' OR key LIKE 'm3-{tag}%')"
        ),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M3DNSKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M3DNSKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M3DNPT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3DN分类{tag}'"),
        format!(
            "DELETE FROM customers WHERE company_name = 'M3 送货客户' AND phone LIKE '%{tag}'"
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
        format!("DELETE FROM warehouses WHERE code = 'M3DNWH{tag}'"),
        format!("DELETE FROM permission_groups WHERE name = 'M3-doc-group-{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

/// U71：建单 → 201 + SH 单号 + v1 active + 页面数据；重复建单与同键重放不重复建单。
#[tokio::test]
async fn m3_03_note_u71_ensure_and_idempotent() {
    let tag = format!("u71{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag).await;

    let (status, body) = fx.ensure_note(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::CREATED, "首次建单应 201：{body}");
    let note_no = body["note_no"].as_str().expect("note_no").to_owned();
    assert!(note_no.starts_with("SH"), "送货单号应为 SH 前缀：{note_no}");
    assert_eq!(body["status"], "active");
    assert_eq!(body["current_version_no"], 1);
    assert_eq!(body["versions"][0]["version_no"], 1);
    assert_eq!(body["versions"][0]["status"], "active");
    assert!(
        body["versions"][0]["page_total"].as_i64().unwrap_or(0) >= 1,
        "page_total 至少 1：{body}"
    );
    assert_eq!(
        fx.order_status(&order_no).await,
        "pending_print",
        "建单不得推进订单主状态"
    );

    // 同键重放：200 + 首次那份响应。
    let (status, replayed) = fx.ensure_note(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replayed}");
    assert_eq!(replayed["note_no"], note_no);

    // 换键重复建单：200 + 同一单号，不升版次、不建第二张单。
    let (status, again) = fx.ensure_note(&order_no, &format!("m3-{tag}-2")).await;
    assert_eq!(status, StatusCode::OK, "已有有效版本应 200：{again}");
    assert_eq!(again["note_no"], note_no);
    assert_eq!(again["current_version_no"], 1);
    assert_eq!(fx.note_count(&order_no).await, 1, "一单一送货单");
    assert_eq!(
        fx.active_versions(&note_no).await,
        1,
        "只能有一个 active 版本"
    );

    // 打印视图：三联数据 + 快照金额 + 包装说明。
    let (status, view) = fx.print_view(&order_no).await;
    assert_eq!(status, StatusCode::OK, "打印视图失败：{view}");
    assert_eq!(view["note_no"], note_no);
    assert_eq!(view["order_no"], order_no);
    assert_eq!(view["version_no"], 1);
    assert_eq!(view["copies"].as_array().map(Vec::len), Some(3));
    assert_eq!(view["receiver"], "丁老板");
    assert_eq!(view["receiver_address"], "上海市浦东新区 M3 路 3 号");
    assert_eq!(view["customer_company"], "M3 送货客户");
    assert_eq!(view["warehouse_name"], "M3 送货仓");
    assert_eq!(view["goods_amount_cent"], 39000);
    assert_eq!(view["payable_cent"], 39000);
    assert_eq!(view["paid_cent"], 0);
    assert_eq!(view["receivable_cent"], 39000, "COD 应收 = 应付 − 已付");
    assert_eq!(view["payment_method"], "cod");
    assert_eq!(view["lines"][0]["qty"], 10);
    assert_eq!(view["lines"][0]["unit_name"], "箱");
    assert_eq!(view["lines"][0]["packing_text"], "12瓶/箱");
    assert_eq!(view["lines"][0]["line_amount_cent"], 39000);
    assert_eq!(view["printed"], false, "未创建打印任务时 printed=false");

    // 白名单：成本/等级/提成/配送费/内部备注不得出现。
    let serialized = view.to_string();
    for forbidden in [
        "total_cost",
        "unit_cost",
        "commission",
        "delivery_fee",
        "customer_level",
        "remark",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "打印视图出现禁用字段 {forbidden}：{serialized}"
        );
    }

    cleanup(&fx.pool, &tag).await;
}

/// 同一订单并发建单：只产生 1 张送货单、1 个 active 版本。
#[tokio::test]
async fn m3_03_note_concurrent_ensure_single_active() {
    let tag = format!("cc{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag).await;

    let mut handles = Vec::new();
    for index in 0..8 {
        let router = fx.router.clone();
        let token = fx.admin.clone();
        let order = order_no.clone();
        let key = format!("m3-{tag}-{index}");
        handles.push(tokio::spawn(async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/orders/{order}/delivery-note"))
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", key)
                .body(Body::empty())
                .expect("构造建单请求");
            send(&router, request).await
        }));
    }

    let mut created = 0;
    let mut existed = 0;
    let mut note_nos = Vec::new();
    for handle in handles {
        let (status, _, body) = handle.await.expect("并发任务");
        match status {
            StatusCode::CREATED => created += 1,
            StatusCode::OK => existed += 1,
            other => panic!("并发建单只允许 201/200，实际 {other}：{body}"),
        }
        note_nos.push(body["note_no"].as_str().expect("note_no").to_owned());
    }
    assert_eq!(created, 1, "并发建单只允许 1 个 201");
    assert_eq!(existed, 7, "其余应读到已有有效版本返回 200");
    assert!(
        note_nos.windows(2).all(|pair| pair[0] == pair[1]),
        "并发返回的送货单号必须一致：{note_nos:?}"
    );

    let note_no = note_nos.remove(0);
    assert_eq!(fx.note_count(&order_no).await, 1, "只能有 1 张送货单");
    assert_eq!(
        fx.active_versions(&note_no).await,
        1,
        "只能有 1 个 active 版本"
    );

    cleanup(&fx.pool, &tag).await;
}

/// U89：升版次 → v1 void（有原因、快照保留）+ v2 active；改价后重打仍取旧快照。
#[tokio::test]
async fn m3_03_note_u89_reissue_and_snapshot() {
    let tag = format!("u89{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, order_id) = fx.seed_order(&tag).await;

    let (status, body) = fx.ensure_note(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{body}");
    let note_no = body["note_no"].as_str().expect("note_no").to_owned();

    // 下单后改价 + 改收货地址：已建版本不受影响。
    sqlx::query(
        "UPDATE order_items SET unit_price_cent = 5000, line_amount_cent = 50000,
                net_amount_cent = 50000 WHERE order_id = $1",
    )
    .bind(order_id)
    .execute(&fx.pool)
    .await
    .expect("改价");
    sqlx::query("UPDATE orders SET goods_amount_cent = 50000, payable_cent = 50000, receiver_address = '上海市浦东新区 M3 新路 9 号' WHERE id = $1")
        .bind(order_id)
        .execute(&fx.pool)
        .await
        .expect("改地址");

    let (status, view) = fx.print_view(&order_no).await;
    assert_eq!(status, StatusCode::OK, "打印视图失败：{view}");
    assert_eq!(view["payable_cent"], 39000, "重打必须取建单时的快照");
    assert_eq!(
        view["receiver_address"], "上海市浦东新区 M3 路 3 号",
        "旧版快照保留原收货信息"
    );

    // 升版次（改址）：v1 void、v2 active。
    let (status, reissued) = fx
        .reissue_note(&note_no, &format!("m3-{tag}-2"), "改收货地址")
        .await;
    assert_eq!(status, StatusCode::CREATED, "升版次失败：{reissued}");
    assert_eq!(reissued["current_version_no"], 2);
    assert_eq!(reissued["versions"].as_array().map(Vec::len), Some(2));

    let (status, history) = fx.history(&note_no).await;
    assert_eq!(status, StatusCode::OK, "版本历史失败：{history}");
    assert_eq!(history["versions"][0]["status"], "void");
    assert_eq!(history["versions"][0]["version_no"], 1);
    assert_eq!(
        history["versions"][0]["void_reason"], "改收货地址",
        "作废原因只记在版本表"
    );
    assert!(
        history["versions"][0]["void_reason"].as_str().is_some(),
        "v1 必须有作废原因"
    );
    assert_eq!(history["versions"][1]["status"], "active");
    assert_eq!(history["versions"][1]["version_no"], 2);
    assert_eq!(
        fx.active_versions(&note_no).await,
        1,
        "只能有一个 active 版本"
    );

    // 新版快照取当前订单事实；旧版快照仍在库里可追溯。
    let (status, view) = fx.print_view(&order_no).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["version_no"], 2);
    assert_eq!(view["payable_cent"], 50000, "新版本取当前订单金额");
    assert_eq!(view["receiver_address"], "上海市浦东新区 M3 新路 9 号");

    let old_snapshot: Value = sqlx::query_scalar(
        "SELECT v.snapshot FROM delivery_note_versions v
           JOIN delivery_notes n ON n.id = v.note_id
          WHERE n.note_no = $1 AND v.version_no = 1",
    )
    .bind(&note_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读旧版快照");
    assert_eq!(
        old_snapshot["payable_cent"], 39000,
        "作废版快照保留建版时的金额"
    );

    // 同键重放：不重复升版。
    let (status, replayed) = fx
        .reissue_note(&note_no, &format!("m3-{tag}-2"), "改收货地址")
        .await;
    assert_eq!(status, StatusCode::OK, "同键重放应 200：{replayed}");
    assert_eq!(replayed["current_version_no"], 2);
    assert_eq!(fx.active_versions(&note_no).await, 1);

    cleanup(&fx.pool, &tag).await;
}

/// 无 `print.execute` 的员工：四个入口一律 403，且不产生送货单。
#[tokio::test]
async fn m3_03_note_requires_print_permission() {
    let tag = format!("perm{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag).await;

    let viewer_group: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, false)
         ON CONFLICT (name) DO UPDATE SET permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(format!("M3-doc-viewer-{tag}"))
    .bind(vec!["order.view".to_owned()])
    .fetch_one(&fx.pool)
    .await
    .expect("种只读权限组");
    let viewer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_doc_viewer_{tag}"))
            .fetch_one(&fx.pool)
            .await
            .expect("种只读用户");
    let viewer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1,'staff',$2) RETURNING id",
    )
    .bind(viewer_user)
    .bind(format!("M3DN9{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种只读身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(viewer_identity)
    .bind(format!("m3_doc_viewer_{tag}"))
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
            json!({"login_name": format!("m3_doc_viewer_{tag}"), "password": PASSWORD}).to_string(),
        ))
        .expect("构造登录请求");
    let (status, _, body) = send(&fx.router, request).await;
    assert_eq!(status, StatusCode::OK, "只读账号登录失败：{body}");
    let viewer = body["token"].as_str().expect("token").to_owned();

    // 先用有权限的账号建单，保证接下来测的是「授权」而不是「不存在」。
    let (status, created) = fx.ensure_note(&order_no, &format!("m3-{tag}-1")).await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{created}");
    let note_no = created["note_no"].as_str().expect("note_no").to_owned();

    // 另一张订单：只读账号建单必须 403 且不落单。
    let (other_order, _) = fx.seed_order(&format!("{tag}b")).await;
    let ensure = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/orders/{other_order}/delivery-note"))
        .header("authorization", format!("Bearer {viewer}"))
        .header("idempotency-key", format!("m3-{tag}-v1"))
        .body(Body::empty())
        .expect("构造建单请求");
    let (status, _, _) = send(&fx.router, ensure).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 print.execute 建单必须 403"
    );
    assert_eq!(fx.note_count(&other_order).await, 0, "越权请求不得建单");

    let view = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/orders/{order_no}/delivery-note"))
        .header("authorization", format!("Bearer {viewer}"))
        .body(Body::empty())
        .expect("构造视图请求");
    let (status, _, _) = send(&fx.router, view).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 print.execute 看视图必须 403"
    );

    let history = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/delivery-notes/{note_no}"))
        .header("authorization", format!("Bearer {viewer}"))
        .body(Body::empty())
        .expect("构造历史请求");
    let (status, _, _) = send(&fx.router, history).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 print.execute 看历史必须 403"
    );

    let reissue = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/delivery-notes/{note_no}/reissue"))
        .header("authorization", format!("Bearer {viewer}"))
        .header("idempotency-key", format!("m3-{tag}-v2"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"reason": "越权"}).to_string()))
        .expect("构造升版请求");
    let (status, _, _) = send(&fx.router, reissue).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 print.execute 升版必须 403"
    );
    assert_eq!(fx.active_versions(&note_no).await, 1, "越权升版不得改版本");

    cleanup(&fx.pool, &tag).await;
}
