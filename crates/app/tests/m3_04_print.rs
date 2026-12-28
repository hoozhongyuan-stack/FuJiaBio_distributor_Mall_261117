//! M3-04 打印任务 / 批量 / 确认 / 补打（真实数据库）。
//!
//! 开启方式（CI 的 sqlx job 会显式注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m3_04_print -- --nocapture
//! ```
//! 未设置时整条测试跳过。
//!
//! 覆盖（M3 §6.2 M3-04 DoD + 评审 B/C/D/F）：
//! - U72 建任务 → 预览不推进 → 确认出纸推进 `pending_outbound`，库存/收款不变；
//! - U88 卡纸 `failed` → 补打 `attempt_no=2`、订单停留 `pending_print` → 确认才推进；
//! - U89 升版次作废 v1 的 `pending` 打印任务（评审 C）；
//! - U90 两页版本按页补打不升版次、打印视图按页展开（评审 F）；
//! - U105 无 `print.execute` 四类入口 403（评审 D）；
//! - U112 并发建任务只成功 1 个，其余 409 `PRINT_JOB_INFLIGHT`；
//! - U116 同键改参 409 `IDEMPOTENCY_KEY_REUSED`，不生成第二个任务；
//! - 批量 10 单 ≤3s；订单取消作废送货单/版本/待打任务（评审 B）。

use std::sync::Arc;
use std::time::Instant;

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

const PHONE: &str = "13900050001";
const PASSWORD: &str = "M3-print-pass";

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
    /// 种一张订单（默认 `pending_print`，COD，10 箱 / 120 瓶）。
    async fn seed_order(&self, tag: &str, status: &str) -> (String, i64) {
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

        let order_no = format!("XS2026123{tag}");
        let order_id: i64 = sqlx::query_scalar(
            "INSERT INTO orders
               (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                payment_method, status, goods_amount_cent, payable_cent,
                receiver, receiver_phone, receiver_address)
             VALUES ($1, $2, $3, $4, 'self', $5, 'cod', $6, 39000, 39000,
                     '丁老板', $7, '上海市浦东新区 M3 打印路 4 号')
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
             VALUES ($1, $2, $3, 'M3 打印测试品', '330ml', '箱', 12, 10, 120, 3900, 'base',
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

    /// 追加订单行把明细凑到 `total` 行（每行独立销售单位，满足唯一键）。
    async fn grow_order_items(&self, order_id: i64, total: usize) {
        for index in 1..total {
            let factor = 12 + index as i64;
            let unit_id: i64 = sqlx::query_scalar(
                "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
                 VALUES ($1, $2, $3, 100) RETURNING id",
            )
            .bind(self.sku_id)
            .bind(format!("箱{index}"))
            .bind(factor)
            .fetch_one(&self.pool)
            .await
            .expect("种附加销售单位");
            sqlx::query(
                "INSERT INTO order_items
                   (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                    factor_to_base, qty, base_qty, unit_price_cent, price_source,
                    line_amount_cent, net_amount_cent)
                 VALUES ($1, $2, $3, $4, '330ml', $5, $6, 1, $6, 100, 'base', 100, 100)",
            )
            .bind(order_id)
            .bind(self.sku_id)
            .bind(unit_id)
            .bind(format!("M3 打印测试品{index}"))
            .bind(format!("箱{index}"))
            .bind(factor)
            .execute(&self.pool)
            .await
            .expect("种附加订单行");
        }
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

    async fn create_job(
        &self,
        note_no: &str,
        key: &str,
        pages: i32,
        is_reprint: bool,
        reason: Option<&str>,
    ) -> (StatusCode, Value) {
        self.create_job_as(&self.admin, note_no, key, pages, is_reprint, reason)
            .await
    }

    async fn create_job_as(
        &self,
        token: &str,
        note_no: &str,
        key: &str,
        pages: i32,
        is_reprint: bool,
        reason: Option<&str>,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/delivery-notes/{note_no}/print-jobs"))
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"pages": pages, "is_reprint": is_reprint, "reprint_reason": reason})
                    .to_string(),
            ))
            .expect("构造建任务请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn confirm_as(&self, token: &str, job_id: i64, key: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/print-jobs/{job_id}/confirm"))
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key)
            .body(Body::empty())
            .expect("构造确认请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn fail_as(
        &self,
        token: &str,
        job_id: i64,
        key: &str,
        reason: &str,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/print-jobs/{job_id}/fail"))
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(json!({"reason": reason}).to_string()))
            .expect("构造失败登记请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn batch_as(&self, token: &str, order_nos: &[String], key: &str) -> (StatusCode, Value) {
        self.batch_as_flag(token, order_nos, key, true).await
    }

    async fn batch_as_flag(
        &self,
        token: &str,
        order_nos: &[String],
        key: &str,
        skip_printed: bool,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/print-jobs/batch")
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"order_nos": order_nos, "skip_printed": skip_printed}).to_string(),
            ))
            .expect("构造批量请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn audit_count(&self, action: &str, job_id: i64) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = $1 AND object_id = $2")
            .bind(action)
            .bind(job_id)
            .fetch_one(&self.pool)
            .await
            .expect("读审计条数")
    }

    async fn job_count_for_order(&self, order_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM print_jobs j
               JOIN delivery_note_versions v ON v.id = j.note_version_id
               JOIN delivery_notes n ON n.id = v.note_id
               JOIN orders o ON o.id = n.order_id
              WHERE o.order_no = $1",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读订单任务数")
    }

    async fn job_reprint_flags(&self, job_id: i64) -> (bool, Option<String>) {
        sqlx::query_as("SELECT is_reprint, reprint_reason FROM print_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_one(&self.pool)
            .await
            .expect("读补打标记")
    }

    async fn print_view_at(&self, order_no: &str, page: Option<i32>) -> (StatusCode, Value) {
        let uri = match page {
            Some(page) => format!("/api/v1/orders/{order_no}/delivery-note?page={page}"),
            None => format!("/api/v1/orders/{order_no}/delivery-note"),
        };
        let request = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header("authorization", format!("Bearer {}", self.admin))
            .body(Body::empty())
            .expect("构造打印视图请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn list_jobs(&self, token: &str, query: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(Method::GET)
            .uri(format!("/api/v1/admin/print-jobs{query}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("构造打印队列请求");
        let (status, _, body) = send(&self.router, request).await;
        (status, body)
    }

    async fn order_status(&self, order_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM orders WHERE order_no = $1")
            .bind(order_no)
            .fetch_one(&self.pool)
            .await
            .expect("读订单状态")
    }

    async fn job_status(&self, job_id: i64) -> String {
        sqlx::query_scalar("SELECT status FROM print_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_one(&self.pool)
            .await
            .expect("读任务状态")
    }

    async fn job_count_for_note(&self, note_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM print_jobs j
               JOIN delivery_note_versions v ON v.id = j.note_version_id
               JOIN delivery_notes n ON n.id = v.note_id
              WHERE n.note_no = $1",
        )
        .bind(note_no)
        .fetch_one(&self.pool)
        .await
        .expect("读任务数")
    }

    async fn pending_count_for_note(&self, note_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM print_jobs j
               JOIN delivery_note_versions v ON v.id = j.note_version_id
               JOIN delivery_notes n ON n.id = v.note_id
              WHERE n.note_no = $1 AND j.status = 'pending'",
        )
        .bind(note_no)
        .fetch_one(&self.pool)
        .await
        .expect("读进行中任务数")
    }

    async fn note_status(&self, note_no: &str) -> String {
        sqlx::query_scalar("SELECT status FROM delivery_notes WHERE note_no = $1")
            .bind(note_no)
            .fetch_one(&self.pool)
            .await
            .expect("读送货单状态")
    }

    async fn status_log_count(&self, order_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM order_status_logs WHERE order_id =
               (SELECT id FROM orders WHERE order_no = $1)",
        )
        .bind(order_no)
        .fetch_one(&self.pool)
        .await
        .expect("读状态流水")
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
    let login_name = format!("m3_print_admin_{tag}");
    let url = database_url()?;
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();

    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库"));
    let pool = PgPool::connect(&url).await.expect("测试用连接池");
    cleanup(&pool, tag).await;

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name) VALUES ($1, 'M3 打印仓') RETURNING id",
    )
    .bind(format!("M3PRWH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");

    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M3PR分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M3 打印测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M3PRPT{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '330ml', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M3PRSKU{tag}"))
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
    .bind(format!("M3-print-group-{tag}"))
    .bind(vec![
        "print.execute".to_owned(),
        "order.view".to_owned(),
        "order.edit".to_owned(),
    ])
    .fetch_one(&pool)
    .await
    .expect("种权限组");

    let admin_user: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m3_print_admin_{tag}"))
        .fetch_one(&pool)
        .await
        .expect("种员工用户");
    let admin_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(admin_user)
    .bind(format!("M3PR{tag}"))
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
            .bind(format!("m3_print_customer_{tag}"))
            .bind(format!("{}{tag}", &PHONE[..8]))
            .fetch_one(&pool)
            .await
            .expect("种客户用户");
    let customer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(customer_user)
    .bind(format!("M3PRKH{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers (identity_id, company_name, phone, status, approved_at)
         VALUES ($1, 'M3 打印客户', $2, 'approved', now()) RETURNING id",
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

/// 按前缀清理本用例造的数据（外键顺序）；不删用户/身份（审计日志有外键）。
async fn cleanup(pool: &PgPool, tag: &str) {
    let statements = [
        format!(
            "DELETE FROM delivery_notes WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026123{tag}%')"
        ),
        format!(
            "DELETE FROM order_status_logs WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026123{tag}%')"
        ),
        format!(
            "DELETE FROM order_items WHERE order_id IN
               (SELECT id FROM orders WHERE order_no LIKE 'XS2026123{tag}%')"
        ),
        format!("DELETE FROM orders WHERE order_no LIKE 'XS2026123{tag}%'"),
        format!(
            "DELETE FROM quotes WHERE customer_id IN
               (SELECT id FROM customers WHERE company_name = 'M3 打印客户' AND phone LIKE '%{tag}')"
        ),
        format!("DELETE FROM idempotency_keys WHERE key LIKE 'm3-{tag}%'"),
        format!(
            "DELETE FROM sku_units WHERE sku_id IN (SELECT id FROM skus WHERE code = 'M3PRSKU{tag}')"
        ),
        format!("DELETE FROM skus WHERE code = 'M3PRSKU{tag}'"),
        format!("DELETE FROM products WHERE code = 'M3PRPT{tag}'"),
        format!("DELETE FROM categories WHERE name = 'M3PR分类{tag}'"),
        format!(
            "DELETE FROM customers WHERE company_name = 'M3 打印客户' AND phone LIKE '%{tag}'"
        ),
        format!("DELETE FROM warehouses WHERE code = 'M3PRWH{tag}'"),
    ];
    for statement in statements {
        let _ = sqlx::query(&statement).execute(pool).await;
    }
}

fn job_id_of(body: &Value) -> i64 {
    body["job_id"].as_i64().expect("响应必须有 job_id")
}

/// U72：建任务（不确认）订单不动；确认出纸推进 `pending_outbound`；库存/收款不变。
#[tokio::test]
async fn m3_04_u72_create_confirm_advances_order() {
    let tag = format!("u72{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _order_id) = fx.seed_order(&tag, "pending_print").await;
    let (status, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{note}");
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    let logs_before = fx.status_log_count(&order_no).await;

    let (status, job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j1"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "建打印任务失败：{job}");
    let job_id = job_id_of(&job);
    assert_eq!(job["status"], "pending");
    assert_eq!(job["attempt_no"], 1);
    assert_eq!(job["pages"], 1);
    assert_eq!(job["is_reprint"], false);
    assert_eq!(
        fx.order_status(&order_no).await,
        "pending_print",
        "只建任务不推进订单（U72）"
    );
    assert_eq!(
        fx.status_log_count(&order_no).await,
        logs_before,
        "建任务不得写订单状态流水"
    );

    // 打印队列能查到该任务。
    let (status, queue) = fx
        .list_jobs(
            &fx.admin,
            &format!("?status=pending&warehouse_id={}", fx.warehouse_id),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "打印队列失败：{queue}");
    assert!(
        queue["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["job_id"] == job_id)),
        "打印队列必须包含刚建的任务：{queue}"
    );

    let (status, confirmed) = fx
        .confirm_as(&fx.admin, job_id, &format!("m3-{tag}-c1"))
        .await;
    assert_eq!(status, StatusCode::OK, "确认出纸失败：{confirmed}");
    assert_eq!(confirmed["status"], "printed");
    assert!(confirmed["printed_at"].as_str().is_some());
    assert_eq!(
        fx.order_status(&order_no).await,
        "pending_outbound",
        "确认出纸推进订单（PJ2）"
    );
    assert_eq!(
        fx.status_log_count(&order_no).await,
        logs_before + 1,
        "确认出纸写 1 条订单状态流水"
    );

    let (status, view) = fx.print_view_at(&order_no, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["printed"], true, "确认后打印视图 printed=true");
    assert_eq!(view["page_no"], 1);

    // 打印不触发库存变动（无库存行即无扣减）。
    let stock_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM stock_balances WHERE sku_id = $1")
            .bind(fx.sku_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读库存");
    assert_eq!(stock_rows, 0, "打印确认不得写库存");

    // 已确认再确认：409 STATE_CONFLICT（换键，不走幂等重放）。
    let (status, body) = fx
        .confirm_as(&fx.admin, job_id, &format!("m3-{tag}-c2"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复确认必须 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT");

    cleanup(&fx.pool, &tag).await;
}

/// U88：卡纸失败 → 订单停留 → 补打 attempt_no=2 → 确认才推进；failed 行保留。
#[tokio::test]
async fn m3_04_u88_fail_then_reprint() {
    let tag = format!("u88{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag, "pending_print").await;
    let (_, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();

    let (status, job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j1"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "建任务失败：{job}");
    let job_id = job_id_of(&job);

    let (status, failed) = fx
        .fail_as(&fx.admin, job_id, &format!("m3-{tag}-f1"), "卡纸")
        .await;
    assert_eq!(status, StatusCode::OK, "登记失败失败：{failed}");
    assert_eq!(failed["status"], "failed");
    assert_eq!(
        fx.order_status(&order_no).await,
        "pending_print",
        "卡纸不得推进订单（Q04）"
    );

    // 补打：新任务、attempt_no=2、沿用原单号与原版次（不升版）。
    let (status, reprint) = fx
        .create_job(&note_no, &format!("m3-{tag}-j2"), 1, true, Some("卡纸补打"))
        .await;
    assert_eq!(status, StatusCode::CREATED, "补打失败：{reprint}");
    let reprint_id = job_id_of(&reprint);
    assert_eq!(reprint["attempt_no"], 2);
    assert_eq!(reprint["is_reprint"], true);
    assert_eq!(reprint["reprint_reason"], "卡纸补打");
    assert_eq!(reprint["note_no"], note_no);
    assert_eq!(reprint["note_version_id"], job["note_version_id"]);
    assert_eq!(fx.order_status(&order_no).await, "pending_print");
    assert_eq!(fx.job_status(job_id).await, "failed", "failed 行必须保留");

    let (status, confirmed) = fx
        .confirm_as(&fx.admin, reprint_id, &format!("m3-{tag}-c1"))
        .await;
    assert_eq!(status, StatusCode::OK, "补打确认失败：{confirmed}");
    assert_eq!(fx.order_status(&order_no).await, "pending_outbound");
    assert_eq!(fx.job_count_for_note(&note_no).await, 2, "两次任务都保留");
    assert_eq!(
        fx.audit_count("print.job.failed", job_id).await,
        1,
        "失败登记必须落审计（含原因）"
    );

    // 服务端自证补打：版本已出纸，客户端再传 is_reprint=false 也不能伪装成首次打印。
    let (status, body) = fx
        .create_job(&note_no, &format!("m3-{tag}-j3"), 1, false, None)
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已出纸版本不填补打原因必须 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "reprint_reason");

    let (status, disguised) = fx
        .create_job(
            &note_no,
            &format!("m3-{tag}-j4"),
            1,
            false,
            Some("再次出纸"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "补建任务失败：{disguised}");
    assert_eq!(
        disguised["is_reprint"], true,
        "已出纸版本必须由服务端标记为补打"
    );
    assert_eq!(disguised["reprint_reason"], "再次出纸");
    assert_eq!(
        fx.audit_count("print.job.reprint_forced", job_id_of(&disguised))
            .await,
        1,
        "强制补打必须落审计"
    );

    cleanup(&fx.pool, &tag).await;
}

/// U89 剩余期望（评审 C）：升版次时 v1 的 pending 打印任务被 void。
#[tokio::test]
async fn m3_04_u89_reissue_voids_pending_job() {
    let tag = format!("u89{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag, "pending_print").await;
    let (_, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    let (status, job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j1"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "建任务失败：{job}");
    let job_id = job_id_of(&job);

    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/delivery-notes/{note_no}/reissue"))
        .header("authorization", format!("Bearer {}", fx.admin))
        .header("idempotency-key", format!("m3-{tag}-r1"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"reason": "改收货地址", "changes": ["receiver_address"]}).to_string(),
        ))
        .expect("构造升版请求");
    let (status, _, reissued) = send(&fx.router, request).await;
    assert_eq!(status, StatusCode::CREATED, "升版次失败：{reissued}");
    assert_eq!(reissued["current_version_no"], 2);

    assert_eq!(
        fx.job_status(job_id).await,
        "void",
        "评审 C：v1 的 pending 打印任务必须随版本作废"
    );
    let (status, body) = fx
        .confirm_as(&fx.admin, job_id, &format!("m3-{tag}-c1"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "作废任务不得确认：{body}");
    assert_eq!(body["code"], "NOTE_VERSION_VOID");

    // 新版本可继续建任务。
    let (status, new_job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j2"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "v2 建任务失败：{new_job}");
    assert_eq!(new_job["attempt_no"], 1, "新版本 attempt_no 从 1 重新计");

    cleanup(&fx.pool, &tag).await;
}

/// U90 + 评审 F：两页版本按页补打不升版次；打印视图按页展开且页码正确。
#[tokio::test]
async fn m3_04_u90_page_reprint_and_page_view() {
    let tag = format!("u90{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, order_id) = fx.seed_order(&tag, "pending_print").await;
    fx.grow_order_items(order_id, 13).await;

    let (status, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    assert_eq!(status, StatusCode::CREATED, "建单失败：{note}");
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    assert_eq!(note["versions"][0]["page_total"], 2, "13 行应分 2 页");

    // 第 1 页 12 行、第 2 页 1 行；续页带固定提示。
    let (status, page1) = fx.print_view_at(&order_no, Some(1)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page1["page_no"], 1);
    assert_eq!(page1["page_total"], 2);
    assert_eq!(page1["lines"].as_array().map(Vec::len), Some(12));
    assert!(page1["continuation_note"].is_null());
    assert!(
        page1["payable_cent"].is_null() && page1["receivable_cent"].is_null(),
        "非末页不展示整单金额/应收（契约）：{page1}"
    );
    let (status, page2) = fx.print_view_at(&order_no, Some(2)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page2["page_no"], 2, "评审 F：按页展开不能恒为 1");
    assert_eq!(page2["lines"].as_array().map(Vec::len), Some(1));
    assert_eq!(page2["continuation_note"], "续页，不单独收款");
    assert_eq!(page2["payable_cent"], 39000, "整单应收只在末页展示");
    assert_eq!(page2["receivable_cent"], 39000, "COD 末页展示本次应收");
    let (status, _) = fx.print_view_at(&order_no, Some(3)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "越界页码 422");

    // 整版任务（2 页）→ 卡纸 → 只补第 2 页（pages=1），版次不变。
    let (status, job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j1"), 2, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED, "建任务失败：{job}");
    let job_id = job_id_of(&job);
    let (status, _) = fx
        .fail_as(&fx.admin, job_id, &format!("m3-{tag}-f1"), "第 2 页卡纸")
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, reprint) = fx
        .create_job(
            &note_no,
            &format!("m3-{tag}-j2"),
            1,
            true,
            Some("第 2 页卡纸补打"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "按页补打失败：{reprint}");
    assert_eq!(reprint["pages"], 1);
    assert_eq!(reprint["attempt_no"], 2);
    assert_eq!(
        reprint["note_version_id"], job["note_version_id"],
        "补打不升版次"
    );

    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/delivery-notes/{note_no}"))
        .header("authorization", format!("Bearer {}", fx.admin))
        .body(Body::empty())
        .expect("构造历史请求");
    let (status, _, history) = send(&fx.router, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        history["versions"].as_array().map(Vec::len),
        Some(1),
        "补打不得新增版本"
    );
    assert_eq!(history["versions"][0]["page_total"], 2, "应交页数不变");

    cleanup(&fx.pool, &tag).await;
}

/// U105 + 评审 D：无 `print.execute` 的账号四类入口 403，且不产生任务。
#[tokio::test]
async fn m3_04_u105_requires_print_permission() {
    let tag = format!("u105{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag, "pending_print").await;
    let (_, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    let (status, job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j1"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let job_id = job_id_of(&job);

    let viewer_group: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost)
         VALUES ($1, true, '{}', 'all', 'all', $2, false)
         ON CONFLICT (name) DO UPDATE SET permissions = EXCLUDED.permissions
         RETURNING id",
    )
    .bind(format!("M3-print-viewer-{tag}"))
    .bind(vec!["order.view".to_owned()])
    .fetch_one(&fx.pool)
    .await
    .expect("种只读权限组");
    let viewer_user: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m3_print_viewer_{tag}"))
            .fetch_one(&fx.pool)
            .await
            .expect("种只读用户");
    let viewer_identity: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1,'staff',$2) RETURNING id",
    )
    .bind(viewer_user)
    .bind(format!("M3PR9{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("种只读身份");
    sqlx::query(
        "INSERT INTO staff_credentials (identity_id, login_name, password_hash, group_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(viewer_identity)
    .bind(format!("m3_print_viewer_{tag}"))
    .bind(hash_password(PASSWORD).expect("口令摘要"))
    .bind(viewer_group)
    .execute(&fx.pool)
    .await
    .expect("种只读凭据");
    let viewer = staff_login(&fx.router, &format!("m3_print_viewer_{tag}")).await;

    let (status, body) = fx.print_view_at(&order_no, None).await;
    assert_eq!(status, StatusCode::OK, "管理员看视图应成功：{body}");
    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/orders/{order_no}/delivery-note"))
        .header("authorization", format!("Bearer {viewer}"))
        .body(Body::empty())
        .expect("构造越权视图请求");
    let (status, _, _) = send(&fx.router, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 print.execute 看视图 403");

    let (status, _) = fx
        .create_job_as(&viewer, &note_no, &format!("m3-{tag}-j2"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 print.execute 建任务 403");
    let (status, _) = fx
        .confirm_as(&viewer, job_id, &format!("m3-{tag}-c1"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 print.execute 确认 403");
    let (status, _) = fx
        .fail_as(&viewer, job_id, &format!("m3-{tag}-f1"), "越权")
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "缺 print.execute 登记失败 403"
    );
    let (status, _) = fx
        .batch_as(&viewer, &[order_no.clone()], &format!("m3-{tag}-b1"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 print.execute 批量 403");
    let (status, _) = fx.list_jobs(&viewer, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "缺 print.execute 队列 403");
    assert_eq!(fx.job_count_for_note(&note_no).await, 1, "越权不得建任务");
    assert_eq!(fx.order_status(&order_no).await, "pending_print");

    cleanup(&fx.pool, &tag).await;
}

/// U112：5 个并发建任务只成功 1 个，其余 409 `PRINT_JOB_INFLIGHT`。
#[tokio::test]
async fn m3_04_u112_concurrent_create_single_inflight() {
    let tag = format!("u112{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag, "pending_print").await;
    let (_, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();

    let mut handles = Vec::new();
    for index in 0..5 {
        let router = fx.router.clone();
        let token = fx.admin.clone();
        let note_no = note_no.clone();
        let key = format!("m3-{tag}-j{index}");
        handles.push(tokio::spawn(async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/delivery-notes/{note_no}/print-jobs"))
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", key)
                .header("content-type", "application/json")
                .body(Body::from(json!({"pages": 1}).to_string()))
                .expect("构造建任务请求");
            send(&router, request).await
        }));
    }

    let mut created = 0;
    let mut inflight = 0;
    for handle in handles {
        let (status, _, body) = handle.await.expect("并发任务");
        match status {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => {
                assert_eq!(
                    body["code"], "PRINT_JOB_INFLIGHT",
                    "并发冲突必须是 PRINT_JOB_INFLIGHT：{body}"
                );
                assert_eq!(
                    body["current_status"], "pending",
                    "409 顶层带 current_status"
                );
                inflight += 1;
            }
            other => panic!("并发建任务只允许 201/409，实际 {other}：{body}"),
        }
    }
    assert_eq!(created, 1, "只允许 1 个 201");
    assert_eq!(inflight, 4, "其余 4 个应 409");
    assert_eq!(
        fx.pending_count_for_note(&note_no).await,
        1,
        "ux_print_jobs_inflight 下仅 1 行 pending"
    );

    cleanup(&fx.pool, &tag).await;
}

/// U116：同键改参 409 `IDEMPOTENCY_KEY_REUSED`；同键同参 200 重放同一任务。
#[tokio::test]
async fn m3_04_u116_idempotency_key_reuse() {
    let tag = format!("u116{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag, "pending_print").await;
    let (_, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    let key = format!("m3-{tag}-j1");

    let (status, first) = fx.create_job(&note_no, &key, 1, false, None).await;
    assert_eq!(status, StatusCode::CREATED, "首次建任务失败：{first}");
    let job_id = job_id_of(&first);

    let (status, replay) = fx.create_job(&note_no, &key, 1, false, None).await;
    assert_eq!(status, StatusCode::OK, "同键同参应 200 重放：{replay}");
    assert_eq!(job_id_of(&replay), job_id);

    let (status, reused) = fx.create_job(&note_no, &key, 1, true, Some("改参数")).await;
    assert_eq!(status, StatusCode::CONFLICT, "同键改参必须 409：{reused}");
    assert_eq!(reused["code"], "IDEMPOTENCY_KEY_REUSED");
    assert_eq!(
        fx.job_count_for_note(&note_no).await,
        1,
        "不得生成第二个任务"
    );

    cleanup(&fx.pool, &tag).await;
}

/// 批量：10 单 ≤3s；重复批量对已存在进行中任务的单跳过。
#[tokio::test]
async fn m3_04_batch_prints_ten_orders_under_three_seconds() {
    let tag = format!("bat{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let mut order_nos = Vec::new();
    for index in 0..10 {
        let (order_no, _) = fx
            .seed_order(&format!("{tag}{index:02}"), "pending_print")
            .await;
        order_nos.push(order_no);
    }

    let started = Instant::now();
    let (status, result) = fx
        .batch_as(&fx.admin, &order_nos, &format!("m3-{tag}-b1"))
        .await;
    let elapsed = started.elapsed();
    assert_eq!(status, StatusCode::OK, "批量打印失败：{result}");
    assert!(
        elapsed.as_secs_f64() <= 3.0,
        "服务端生成 10 单必须 ≤3s，实际 {elapsed:?}"
    );
    let results = result["results"].as_array().expect("results 数组");
    assert_eq!(results.len(), 10);
    for (index, item) in results.iter().enumerate() {
        assert_eq!(item["order_no"], order_nos[index], "结果顺序与入参一致");
        assert!(item["job_id"].as_i64().is_some(), "每单都要建任务：{item}");
        assert_eq!(item["skipped"], false);
        assert!(item["error"].is_null());
    }

    // 再批一次：进行中任务未确认，按契约跳过（不生成第二个任务）。
    let (status, again) = fx
        .batch_as(&fx.admin, &order_nos, &format!("m3-{tag}-b2"))
        .await;
    assert_eq!(status, StatusCode::OK, "重复批量失败：{again}");
    for item in again["results"].as_array().expect("results 数组") {
        assert_eq!(item["skipped"], true, "已有进行中任务应跳过：{item}");
        assert!(item["job_id"].is_null());
    }

    // P0-1：幂等前置——同键同参回放首次响应，同键改参 409 且不落任何任务。
    let (status, replay) = fx
        .batch_as(&fx.admin, &order_nos, &format!("m3-{tag}-b1"))
        .await;
    assert_eq!(status, StatusCode::OK, "同键同参批量应 200 重放：{replay}");
    assert_eq!(
        replay["results"][0]["job_id"], results[0]["job_id"],
        "重放必须返回首次那份结果"
    );
    let before_reused = fx.job_count_for_order(&order_nos[0]).await;
    let (status, reused) = fx
        .batch_as(&fx.admin, &order_nos[..2], &format!("m3-{tag}-b1"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键改参必须 409：{reused}");
    assert_eq!(reused["code"], "IDEMPOTENCY_KEY_REUSED");
    assert_eq!(
        fx.job_count_for_order(&order_nos[0]).await,
        before_reused,
        "占位失败不得产生任何新任务"
    );

    // 服务端自证补打：已出纸的版本再批量建任务必须标记为补打并落审计。
    let first_job = job_id_of(&results[0]);
    let (status, _) = fx
        .confirm_as(&fx.admin, first_job, &format!("m3-{tag}-c1"))
        .await;
    assert_eq!(status, StatusCode::OK);
    let single = vec![order_nos[0].clone()];
    let (status, forced) = fx
        .batch_as_flag(&fx.admin, &single, &format!("m3-{tag}-b3"), false)
        .await;
    assert_eq!(status, StatusCode::OK, "已出纸批量补建失败：{forced}");
    let forced_job = job_id_of(&forced["results"][0]);
    let (is_reprint, reason) = fx.job_reprint_flags(forced_job).await;
    assert!(is_reprint, "批量对已出纸版本必须标记补打");
    assert!(reason.is_some_and(|reason| reason.contains("批量补打")));
    assert_eq!(
        fx.audit_count("print.job.reprint_forced", forced_job).await,
        1,
        "批量强制补打必须落审计"
    );

    cleanup(&fx.pool, &tag).await;
}

/// P0-2：建任务与升版并发——不许在已作废版本上留下 pending 任务。
#[tokio::test]
async fn m3_04_create_job_vs_reissue_keeps_no_pending_on_void_version() {
    let tag = format!("race{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };

    for round in 0..3 {
        let (order_no, _) = fx
            .seed_order(&format!("{tag}{round}"), "pending_print")
            .await;
        let (status, note) = fx
            .ensure_note(&order_no, &format!("m3-{tag}-n{round}"))
            .await;
        assert_eq!(status, StatusCode::CREATED, "建单失败：{note}");
        let note_no = note["note_no"].as_str().expect("note_no").to_owned();

        let router = fx.router.clone();
        let token = fx.admin.clone();
        let job_router = router.clone();
        let job_token = token.clone();
        let job_note = note_no.clone();
        let job_key = format!("m3-{tag}-j{round}");
        let create = tokio::spawn(async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/delivery-notes/{job_note}/print-jobs"))
                .header("authorization", format!("Bearer {job_token}"))
                .header("idempotency-key", job_key)
                .header("content-type", "application/json")
                .body(Body::from(json!({"pages": 1}).to_string()))
                .expect("构造并发建任务请求");
            send(&job_router, request).await
        });
        let reissue_key = format!("m3-{tag}-r{round}");
        let reissue_note = note_no.clone();
        let reissue = tokio::spawn(async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/delivery-notes/{reissue_note}/reissue"))
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", reissue_key)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"reason": "并发改址", "changes": ["receiver_address"]}).to_string(),
                ))
                .expect("构造并发升版请求");
            send(&router, request).await
        });

        let (create_status, _, create_body) = create.await.expect("建任务任务");
        let (reissue_status, _, reissue_body) = reissue.await.expect("升版任务");
        assert_eq!(
            reissue_status,
            StatusCode::CREATED,
            "升版必须成功：{reissue_body}"
        );
        assert!(
            create_status == StatusCode::CREATED || create_status == StatusCode::CONFLICT,
            "建任务只允许 201 或 409，实际 {create_status}：{create_body}"
        );

        let pending_on_void: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM print_jobs j
               JOIN delivery_note_versions v ON v.id = j.note_version_id
               JOIN delivery_notes n ON n.id = v.note_id
              WHERE n.note_no = $1 AND j.status = 'pending' AND v.status = 'void'",
        )
        .bind(&note_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读作废版本上的待打任务");
        assert_eq!(
            pending_on_void, 0,
            "第 {round} 轮：作废版本上不得出现 pending 任务（锁序 订单 → 版本 → 任务）"
        );
    }

    cleanup(&fx.pool, &tag).await;
}

/// 评审 B：订单取消（`/cancel`）作废送货单、版本与待打任务。
#[tokio::test]
async fn m3_04_cancel_voids_note_version_and_pending_job() {
    let tag = format!("cnl{}", run_suffix());
    let Some(fx) = fixture(&tag).await else {
        return;
    };
    let (order_no, _) = fx.seed_order(&tag, "pending_print").await;
    let (_, note) = fx.ensure_note(&order_no, &format!("m3-{tag}-n1")).await;
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    let (status, job) = fx
        .create_job(&note_no, &format!("m3-{tag}-j1"), 1, false, None)
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let job_id = job_id_of(&job);

    // 构造「未支付但已有纸单」的取消入口（当前 `/cancel` 只接受 pending_payment）。
    sqlx::query("UPDATE orders SET status = 'pending_payment' WHERE order_no = $1")
        .bind(&order_no)
        .execute(&fx.pool)
        .await
        .expect("回置待付款");

    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/orders/{order_no}/cancel"))
        .header("authorization", format!("Bearer {}", fx.admin))
        .header("idempotency-key", format!("m3-{tag}-cancel"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"reason": "客户取消"}).to_string()))
        .expect("构造取消请求");
    let (status, _, body) = send(&fx.router, request).await;
    assert_eq!(status, StatusCode::OK, "取消失败：{body}");
    assert_eq!(fx.order_status(&order_no).await, "cancelled");
    assert_eq!(fx.note_status(&note_no).await, "void", "取消作废送货单");
    assert_eq!(fx.job_status(job_id).await, "void", "取消作废待打任务");
    let version_status: String = sqlx::query_scalar(
        "SELECT v.status FROM delivery_note_versions v
           JOIN delivery_notes n ON n.id = v.note_id WHERE n.note_no = $1",
    )
    .bind(&note_no)
    .fetch_one(&fx.pool)
    .await
    .expect("读版本状态");
    assert_eq!(version_status, "void", "取消作废当前版本");

    let (status, body) = fx
        .confirm_as(&fx.admin, job_id, &format!("m3-{tag}-c1"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "作废任务不得确认：{body}");

    cleanup(&fx.pool, &tag).await;
}
