//! M5-06 验收片（真库）：U210 M5 端到端与账实、U212 跨角色权限矩阵、
//! U213 幂等跨操作者、U214 非法迁移矩阵、U215 独立账实查询。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   FILE_STORAGE_DIR=/tmp/b2b-files \
//!   cargo test -p b2b-app --test m5_06_acceptance -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。
//! 本片不改生产逻辑；夹具与断言只用于验收取证。

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M5-06-pass";
const PNG_BYTES: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
];

/// 验收片同一二进制内各用例串行（通知开关/报表/归档批次作用全店）。
fn suite_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

struct Staff {
    token: String,
    user_id: i64,
    #[allow(dead_code)]
    identity_id: i64,
}

#[allow(dead_code)]
struct Fixture {
    tag: String,
    pool: PgPool,
    router: Router,
    state: b2b_app::AppState,
    warehouse_id: i64,
    sku_id: i64,
    sku_code: String,
    box_unit_id: i64,
    level_id: i64,
    customer_id: i64,
    customer_user_id: i64,
    customer_token: String,
    address_id: i64,
    customer_b_id: i64,
    customer_b_token: String,
    salesperson_id: i64,
    courier_id: i64,
    courier_token: String,
    ops: Staff,
    editor: Staff,
    editor2: Staff,
    decorator: Staff,
    decorator2: Staff,
    notifier: Staff,
    notifier2: Staff,
    reporter: Staff,
    report_manager: Staff,
    exporter: Staff,
    exporter2: Staff,
    archive_manager: Staff,
    archive_manager2: Staff,
    archive_viewer: Staff,
}

fn run_suffix() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .to_string()
}

fn short_tag(tag: &str) -> &str {
    &tag[tag.len().saturating_sub(8)..]
}

fn norm_decimal(value: &Value) -> String {
    let raw = value.as_str().expect("numeric 字段应为字符串");
    if !raw.contains('.') {
        return raw.trim_start_matches('+').to_owned();
    }
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn norm_decimal_str(raw: &str) -> String {
    norm_decimal(&Value::String(raw.to_owned()))
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            '"' if current.is_empty() => in_quotes = true,
            ',' if !in_quotes => fields.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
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

async fn send_bytes(router: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>, String) {
    let response = router.clone().oneshot(request).await.expect("路由必须可用");
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("读取响应体")
        .to_bytes()
        .to_vec();
    (status, bytes, content_type)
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

#[allow(dead_code)]
async fn delete(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::DELETE, uri, Some(token), None, None).await
}

#[allow(clippy::too_many_arguments)]
async fn upload_material(
    router: &Router,
    token: Option<&str>,
    name: &str,
    kind: &str,
    content_type: &str,
    bytes: &[u8],
    key: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/admin/materials?name={name}&kind={kind}"))
        .header("content-type", content_type);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    let request = builder
        .body(Body::from(bytes.to_vec()))
        .expect("构造上传请求");
    send(router, request).await
}

async fn download_file(
    router: &Router,
    token: Option<&str>,
    file_id: i64,
) -> (StatusCode, Vec<u8>, String) {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/v1/files/{file_id}"));
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let request = builder.body(Body::empty()).expect("构造下载请求");
    send_bytes(router, request).await
}

async fn add_staff(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    permissions: Vec<&str>,
    can_view_cost: bool,
) -> Staff {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, $3, NULL)
         RETURNING id",
    )
    .bind(format!("M5-06-group-{suffix}-{tag}"))
    .bind(
        permissions
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    )
    .bind(can_view_cost)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_06_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_06_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST06{suffix}{}", short_tag(tag)))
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
    Staff {
        token: login_name,
        user_id,
        identity_id,
    }
}

async fn staff_login(router: &Router, staff: &Staff) -> String {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/staff/login")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"login_name": staff.token, "password": PASSWORD}).to_string(),
        ))
        .expect("构造登录请求");
    let (status, body) = send(router, request).await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    level_id: i64,
) -> (i64, i64, i64, i64) {
    let tiny = short_tag(tag);
    let token = format!("m5-06-c-{suffix}-{tag}");
    let phone = format!("137{suffix}{tiny}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_06_customer_{suffix}_{tiny}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5KH06{suffix}{tiny}"))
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
    .bind(format!("M5-06客户{suffix}{tiny}"))
    .bind(&phone)
    .bind(format!("M5-06分组{suffix}{tiny}"))
    .fetch_one(pool)
    .await
    .expect("种客户");
    let address_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_addresses
           (customer_id, receiver, phone, province, city, district, detail, is_default)
         VALUES ($1, 'M5-06收货人', $2, '上海市', '上海市', '浦东新区', 'M5-06 路 6 号', true)
         RETURNING id",
    )
    .bind(customer_id)
    .bind(&phone)
    .fetch_one(pool)
    .await
    .expect("种客户地址");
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
    (customer_id, user_id, identity_id, address_id)
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_06_acceptance 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let tiny = short_tag(tag);

    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M5-06验收仓', false) RETURNING id",
    )
    .bind(format!("M506W{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M5-06类别{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5-06验收商品', $2, 'on') RETURNING id",
    )
    .bind(format!("M506P{tiny}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_code = format!("M506S{tiny}");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(&sku_code)
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let box_unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent)
         VALUES ($1, '箱', 12, 5000) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种销售单位");
    // 提成/配送费规则：固定提成 2.00 元/箱、配送费 15.00 元/箱（2 箱 → 提成 400 分、配送费 3000 分）。
    sqlx::query(
        "INSERT INTO commission_rules (sku_unit_id, kind, amount_cent) VALUES ($1, 'fixed', 200)",
    )
    .bind(box_unit_id)
    .execute(&pool)
    .await
    .expect("种提成规则");
    sqlx::query("INSERT INTO delivery_fee_rules (sku_unit_id, amount_cent) VALUES ($1, 1500)")
        .bind(box_unit_id)
        .execute(&pool)
        .await
        .expect("种配送费规则");
    // 期初库存 1200 瓶 / 3900.00 元（均价 3.25 元/瓶 = 39.00 元/箱），当日入账。
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 1200, 0, 3900)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存余额");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 1200, 3900, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种期初流水");

    let level_id: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5-06等级{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种等级");
    let (customer_id, customer_user_id, _customer_identity_id, address_id) =
        seed_customer(&pool, tag, "a", level_id).await;
    let customer_token = format!("m5-06-c-a-{tag}");
    let (customer_b_id, _, _, _) = seed_customer(&pool, tag, "b", level_id).await;
    let customer_b_token = format!("m5-06-c-b-{tag}");
    // 业务员身份（提成归属：客户 A 的 salesperson_id）。
    let salesperson_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
            .bind(format!("m5_06_sales_{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种业务员用户");
    let salesperson_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(salesperson_user_id)
    .bind(format!("M506SA{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种业务员身份");
    sqlx::query("UPDATE customers SET salesperson_id = $1 WHERE id = $2")
        .bind(salesperson_id)
        .bind(customer_id)
        .execute(&pool)
        .await
        .expect("设置客户归属业务员");

    let courier_user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_06_courier_{tiny}"))
            .bind(format!("138{tiny}"))
            .fetch_one(&pool)
            .await
            .expect("种配送员用户");
    let courier_identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'courier', $2) RETURNING id",
    )
    .bind(courier_user_id)
    .bind(format!("M506PS{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员身份");
    let courier_id: i64 = sqlx::query_scalar(
        "INSERT INTO couriers (identity_id, name, phone) VALUES ($1, 'M5-06配送员', $2) RETURNING id",
    )
    .bind(courier_identity_id)
    .bind(format!("138{tiny}"))
    .fetch_one(&pool)
    .await
    .expect("种配送员");
    let courier_token = format!("m5-06-courier-{tag}");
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

    let ops_staff = add_staff(
        &pool,
        tag,
        "ops",
        vec![
            "print.execute",
            "order.view",
            "order.edit",
            "outbound.confirm",
            "delivery.manage",
            "collection.confirm",
            "receipt.confirm",
            "cost.view",
            "after_sale.view",
            "after_sale.manage",
            "after_sale.receive",
            "refund.execute",
            "invoice.manage",
            "commission.settle",
            "delivery_fee.settle",
            "finance.reconcile",
            "export.execute",
            "purchase.view",
            "purchase.manage",
            "purchase.pay",
            "stock.operate",
            "file.upload",
            "marketing.view",
            "marketing.edit",
            "marketing.decorate",
            "material.manage",
            "notification.manage",
            "report.view",
            "report.manage",
            "archive.manage",
            "archive.view",
        ],
        true,
    )
    .await;
    let editor_staff = add_staff(
        &pool,
        tag,
        "editor",
        vec!["marketing.view", "marketing.edit"],
        false,
    )
    .await;
    let editor2_staff = add_staff(
        &pool,
        tag,
        "editor2",
        vec!["marketing.view", "marketing.edit"],
        false,
    )
    .await;
    let decorator_staff = add_staff(&pool, tag, "decor", vec!["marketing.decorate"], false).await;
    let decorator2_staff = add_staff(&pool, tag, "decor2", vec!["marketing.decorate"], false).await;
    let notifier_staff = add_staff(&pool, tag, "notif", vec!["notification.manage"], false).await;
    let notifier2_staff = add_staff(&pool, tag, "notif2", vec!["notification.manage"], false).await;
    let reporter_staff = add_staff(&pool, tag, "rep", vec!["report.view"], false).await;
    let report_manager_staff = add_staff(
        &pool,
        tag,
        "repm",
        vec!["report.view", "report.manage"],
        true,
    )
    .await;
    let exporter_staff = add_staff(
        &pool,
        tag,
        "exp",
        vec!["export.execute", "report.view"],
        true,
    )
    .await;
    let exporter2_staff = add_staff(
        &pool,
        tag,
        "exp2",
        vec!["export.execute", "report.view"],
        true,
    )
    .await;
    let archive_manager_staff = add_staff(&pool, tag, "arcm", vec!["archive.manage"], false).await;
    let archive_manager2_staff =
        add_staff(&pool, tag, "arcm2", vec!["archive.manage"], false).await;
    let archive_viewer_staff = add_staff(&pool, tag, "arcv", vec!["archive.view"], false).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state.clone());

    let ops = Staff {
        token: staff_login(&router, &ops_staff).await,
        user_id: ops_staff.user_id,
        identity_id: ops_staff.identity_id,
    };
    let editor = Staff {
        token: staff_login(&router, &editor_staff).await,
        user_id: editor_staff.user_id,
        identity_id: editor_staff.identity_id,
    };
    let editor2 = Staff {
        token: staff_login(&router, &editor2_staff).await,
        user_id: editor2_staff.user_id,
        identity_id: editor2_staff.identity_id,
    };
    let decorator = Staff {
        token: staff_login(&router, &decorator_staff).await,
        user_id: decorator_staff.user_id,
        identity_id: decorator_staff.identity_id,
    };
    let decorator2 = Staff {
        token: staff_login(&router, &decorator2_staff).await,
        user_id: decorator2_staff.user_id,
        identity_id: decorator2_staff.identity_id,
    };
    let notifier = Staff {
        token: staff_login(&router, &notifier_staff).await,
        user_id: notifier_staff.user_id,
        identity_id: notifier_staff.identity_id,
    };
    let notifier2 = Staff {
        token: staff_login(&router, &notifier2_staff).await,
        user_id: notifier2_staff.user_id,
        identity_id: notifier2_staff.identity_id,
    };
    let reporter = Staff {
        token: staff_login(&router, &reporter_staff).await,
        user_id: reporter_staff.user_id,
        identity_id: reporter_staff.identity_id,
    };
    let report_manager = Staff {
        token: staff_login(&router, &report_manager_staff).await,
        user_id: report_manager_staff.user_id,
        identity_id: report_manager_staff.identity_id,
    };
    let exporter = Staff {
        token: staff_login(&router, &exporter_staff).await,
        user_id: exporter_staff.user_id,
        identity_id: exporter_staff.identity_id,
    };
    let exporter2 = Staff {
        token: staff_login(&router, &exporter2_staff).await,
        user_id: exporter2_staff.user_id,
        identity_id: exporter2_staff.identity_id,
    };
    let archive_manager = Staff {
        token: staff_login(&router, &archive_manager_staff).await,
        user_id: archive_manager_staff.user_id,
        identity_id: archive_manager_staff.identity_id,
    };
    let archive_manager2 = Staff {
        token: staff_login(&router, &archive_manager2_staff).await,
        user_id: archive_manager2_staff.user_id,
        identity_id: archive_manager2_staff.identity_id,
    };
    let archive_viewer = Staff {
        token: staff_login(&router, &archive_viewer_staff).await,
        user_id: archive_viewer_staff.user_id,
        identity_id: archive_viewer_staff.identity_id,
    };

    Fixture {
        tag: tag.to_owned(),
        pool,
        router,
        state,
        warehouse_id,
        sku_id,
        sku_code,
        box_unit_id,
        level_id,
        customer_id,
        customer_user_id,
        customer_token,
        address_id,
        customer_b_id,
        customer_b_token,
        salesperson_id,
        courier_id,
        courier_token,
        ops,
        editor,
        editor2,
        decorator,
        decorator2,
        notifier,
        notifier2,
        reporter,
        report_manager,
        exporter,
        exporter2,
        archive_manager,
        archive_manager2,
        archive_viewer,
    }
}

impl Fixture {
    async fn shop_today(&self) -> String {
        sqlx::query_scalar(
            "SELECT to_char((now() AT TIME ZONE 'Asia/Shanghai')::date, 'YYYY-MM-DD')",
        )
        .fetch_one(&self.pool)
        .await
        .expect("读店铺今日")
    }

    async fn shop_month(&self) -> (String, String) {
        sqlx::query_as(
            "SELECT to_char(date_trunc('month', (now() AT TIME ZONE 'Asia/Shanghai')::date), 'YYYY-MM-DD'),
                    to_char((date_trunc('month', (now() AT TIME ZONE 'Asia/Shanghai')::date)
                             + interval '1 month - 1 day')::date, 'YYYY-MM-DD')",
        )
        .fetch_one(&self.pool)
        .await
        .expect("读店铺本月")
    }

    async fn seed_voucher_file(&self, suffix: &str) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256, created_by)
             VALUES ($1, 'private', 'application/pdf', 128, $2, $3) RETURNING id",
        )
        .bind(format!("m5-06/{}/{suffix}", self.tag))
        .bind("f".repeat(64))
        .bind(self.ops.user_id)
        .fetch_one(&self.pool)
        .await
        .expect("种凭证文件")
    }

    async fn run_outbox(&self) {
        let worker = self
            .state
            .outbox_worker(Arc::new(b2b_app::worker::dispatcher(&self.state)));
        for _ in 0..40 {
            let handled = worker.run_once().await.expect("outbox 消费");
            if handled == 0 {
                return;
            }
        }
        panic!("outbox 消费未在 40 轮内清空");
    }

    async fn process_exports(&self, job_no: &str) {
        let workflow = self.state.report_workflow();
        for _ in 0..40 {
            let status: String =
                sqlx::query_scalar("SELECT status FROM export_jobs WHERE job_no = $1")
                    .bind(job_no)
                    .fetch_one(&self.pool)
                    .await
                    .expect("查询导出任务状态");
            if status != "pending" && status != "running" {
                return;
            }
            workflow
                .run_pending_export_jobs_once(20)
                .await
                .expect("导出 worker 批次");
        }
        panic!("导出任务未在预期轮次内处理完成：{job_no}");
    }

    async fn audit_count(&self, action: &str, key: &str, value: &str) -> i64 {
        sqlx::query_scalar(&format!(
            "SELECT count(*)::bigint FROM audit_logs WHERE action = $1 AND after_data->>'{key}' = $2"
        ))
        .bind(action)
        .bind(value)
        .fetch_one(&self.pool)
        .await
        .expect("查询审计")
    }

    /// 创建一个启用券（面额 face_cent、适用等级 fx.level_id）。
    async fn create_active_coupon(&self, suffix: &str, face_cent: i64) -> i64 {
        let now = chrono::Utc::now();
        let (status, created) = post(
            &self.router,
            "/api/v1/admin/coupons",
            &self.ops.token,
            None,
            Some(json!({
                "name": format!("M5-06券{}{suffix}", self.tag),
                "kind": "no_threshold",
                "face_cent": face_cent,
                "threshold_cent": 0,
                "total_qty": 10,
                "per_user_limit": 2,
                "valid_from": (now - chrono::Duration::hours(1)).to_rfc3339(),
                "valid_to": (now + chrono::Duration::days(10)).to_rfc3339(),
                "level_ids": [self.level_id],
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "建券配置失败：{created}");
        let coupon_id = created["coupon_id"].as_i64().expect("coupon_id");
        let (status, active) = put(
            &self.router,
            &format!("/api/v1/admin/coupons/{coupon_id}/status"),
            &self.ops.token,
            None,
            Some(json!({"status": "active"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "启用券失败：{active}");
        coupon_id
    }
}

/// U210：M5 端到端（定向发券→小程序可见→下单用券→出库→签收→退款回退；装修发布→首页读取；
/// 通知触发与未触达留痕；报表日结/快照；导出任务→文件下载；归档批次一致）
/// + U215：独立账实查询（0 行 = 无差异）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u210_u215_m5_end_to_end_and_independent_reconciliation() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m506a{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();
    let today = fx.shop_today().await;

    // 通知开关：站内开 + 订阅开 + 本地网关成功（客户 A 无订阅意向 → 未触达留痕 not_authorized）。
    let (status, settings) = put(
        &fx.router,
        "/api/v1/admin/notification-settings",
        &fx.ops.token,
        Some(&format!("u210-settings-{tag}")),
        Some(json!({
            "inapp_enabled": true,
            "subscribe_enabled": true,
            "gateway_mode": "success",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "更新通知设置失败：{settings}");

    // ---- 1. 定向发券 → 小程序「我的券」可见 ----
    let coupon_id = fx.create_active_coupon("e2e", 2000).await;
    let coupon_key = format!("u210-cb-{tag}");
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.ops.token,
        Some(&coupon_key),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_id],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "定向发券失败：{batch}");
    let batch_no = batch["batch_no"].as_str().expect("batch_no").to_owned();
    assert!(batch_no.starts_with("FF"), "批次号前缀应为 FF：{batch_no}");
    assert_eq!(batch["success_count"], 1);
    assert_eq!(batch["fail_count"], 0);
    assert_eq!(
        fx.audit_count("coupon_batch.issued", "batch_no", &batch_no)
            .await,
        1
    );
    let (status, mine) = get(
        &fx.router,
        "/api/v1/customers/me/coupons?status=available",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的券失败：{mine}");
    let directed = mine["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["coupon_id"].as_i64() == Some(coupon_id))
        .expect("小程序我的券应包含定向券");
    assert_eq!(directed["source"], "directed");
    assert_eq!(directed["status"], "available");
    let instance_id: i64 = sqlx::query_scalar(
        "SELECT ci.id FROM coupon_instances ci
           JOIN coupon_batches b ON b.id = ci.batch_id
          WHERE b.batch_no = $1",
    )
    .bind(&batch_no)
    .fetch_one(&fx.pool)
    .await
    .expect("查定向券实例");

    // ---- 2. 下单用券（COD 2 箱 × 50.00 − 券 20.00 = 应付 80.00）----
    let (status, quote) = post(
        &fx.router,
        "/api/v1/quotes",
        &fx.customer_token,
        None,
        Some(json!({
            "warehouse_id": fx.warehouse_id,
            "address_id": fx.address_id,
            "items": [{"sku_unit_id": fx.box_unit_id, "qty": 2}],
            "coupon_instance_ids": [instance_id],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "带券报价失败：{quote}");
    assert_eq!(quote["goods_amount_cent"], 10000);
    assert_eq!(quote["discount_cent"], 2000);
    assert_eq!(quote["payable_cent"], 8000);
    let quote_id = quote["quote_id"].as_i64().expect("quote_id");
    let quote_version = quote["quote_version"].as_str().expect("quote_version");
    let order_key = format!("u210-order-{tag}");
    let (status, order) = post(
        &fx.router,
        "/api/v1/orders",
        &fx.customer_token,
        Some(&order_key),
        Some(json!({
            "quote_id": quote_id,
            "payment_method": "cod",
            "quote_version": quote_version,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交订单失败：{order}");
    let order_no = order["order_no"].as_str().expect("order_no").to_owned();
    assert_eq!(order["status"], "pending_print");
    assert_eq!(order["payable_cent"], 8000);
    assert_eq!(order["coupons"].as_array().map(Vec::len), Some(1));
    let order_id: i64 = sqlx::query_scalar("SELECT id FROM orders WHERE order_no = $1")
        .bind(&order_no)
        .fetch_one(&fx.pool)
        .await
        .expect("查订单 id");
    let order_item_id: i64 = sqlx::query_scalar("SELECT id FROM order_items WHERE order_id = $1")
        .bind(order_id)
        .fetch_one(&fx.pool)
        .await
        .expect("查订单行");
    let item_rules: (i64, i64, String) = sqlx::query_as(
        "SELECT commission_cent, delivery_fee_cent, commission_kind FROM order_items WHERE id = $1",
    )
    .bind(order_item_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查订单行提成/配送费规则快照");
    assert_eq!(
        item_rules,
        (400, 1500, "fixed".to_owned()),
        "2 箱：固定提成 2.00×2=4.00，单位配送费 15.00/箱"
    );

    // ---- 3. 装修发布（公共素材 → Banner + 微页面）→ 小程序首页/微页面读取 ----
    let slug = format!("m5-06-page-{tiny}");
    let (status, material) = upload_material(
        &fx.router,
        Some(&fx.ops.token),
        &format!("m5-06-img-{tiny}"),
        "image",
        "image/png",
        PNG_BYTES,
        Some(&format!("u210-mat-{tag}")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "上传公共素材失败：{material}");
    let file_id = material["file_id"].as_i64().expect("file_id");
    let (status, banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.ops.token,
        None,
        Some(json!({
            "title": format!("M5-06首页Banner{tiny}"),
            "image_file_id": file_id,
            "link_type": "page",
            "link_ref": slug,
            "sort_no": 1,
            "status": "enabled",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "绑定 Banner 失败：{banner}");
    let banner_id = banner["id"].as_i64().expect("banner id");
    let (status, page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.ops.token,
        None,
        Some(json!({
            "slug": slug,
            "title": "M5-06验收页",
            "components": [
                {"component_type": "notice", "sort_no": 1, "title": "公告", "config": {"text": "M5 验收公告"}},
                {"component_type": "image", "sort_no": 2, "title": "主图", "config": {"file_id": file_id, "alt": "主图"}, "ref_ids": [file_id]},
            ],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建微页面失败：{page}");
    let page_id = page["page_id"].as_i64().expect("page_id");
    let (status, published) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.ops.token,
        Some(&format!("u210-pub-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布微页面失败：{published}");
    let (status, layout) = get(&fx.router, "/api/v1/home-layout", &fx.customer_token).await;
    assert_eq!(status, StatusCode::OK, "读首页布局失败：{layout}");
    let seen_banner = layout["banners"]
        .as_array()
        .expect("banners")
        .iter()
        .find(|item| item["id"] == banner_id)
        .expect("首页应包含已发布 Banner");
    assert_eq!(seen_banner["image_file_id"], file_id);
    assert!(
        layout["pages"]
            .as_array()
            .expect("pages")
            .iter()
            .any(|item| item["slug"] == slug && item["title"] == "M5-06验收页"),
        "首页应包含已发布微页面摘要"
    );
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/pages/{slug}"),
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读微页面失败：{detail}");
    assert_eq!(detail["components"][0]["config"]["text"], "M5 验收公告");
    assert_eq!(detail["components"][1]["config"]["file_id"], file_id);
    let (status, bytes, content_type) =
        download_file(&fx.router, Some(&fx.customer_token), file_id).await;
    assert_eq!(status, StatusCode::OK, "客户下载公开素材失败");
    assert_eq!(bytes, PNG_BYTES);
    assert_eq!(content_type, "image/png");

    // ---- 4. 打印/出库 → 派单/开始配送/签收代收 80.00 → 售后退货退款 40.00 ----
    let (status, note) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/delivery-note"),
        &fx.ops.token,
        Some(&format!("u210-note-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建送货单失败：{note}");
    let note_no = note["note_no"].as_str().expect("note_no").to_owned();
    let (status, job) = post(
        &fx.router,
        &format!("/api/v1/delivery-notes/{note_no}/print-jobs"),
        &fx.ops.token,
        Some(&format!("u210-job-{tag}")),
        Some(json!({"pages": 1, "is_reprint": false, "reprint_reason": null})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建打印任务失败：{job}");
    let job_id = job["job_id"].as_i64().expect("job_id");
    let (status, printed) = post(
        &fx.router,
        &format!("/api/v1/print-jobs/{job_id}/confirm"),
        &fx.ops.token,
        Some(&format!("u210-print-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出纸失败：{printed}");
    let (status, outbound) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/outbound"),
        &fx.ops.token,
        Some(&format!("u210-out-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认出库失败：{outbound}");
    assert_eq!(norm_decimal(&outbound["total_cost"]), "78");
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
        Some(&format!("u210-assign-{tag}")),
        Some(json!({"courier_id": fx.courier_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "派单失败：{assigned}");
    let (status, started) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/start"),
        &fx.courier_token,
        Some(&format!("u210-start-{tag}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "开始配送失败：{started}");
    let (status, signed) = post(
        &fx.router,
        &format!("/api/v1/delivery-tasks/{task_no}/sign"),
        &fx.courier_token,
        Some(&format!("u210-sign-{tag}")),
        Some(json!({
            "signer_name": "M5-06收货人",
            "items": [{"order_item_id": order_item_id, "qty_received": 2}],
            "recovery_items": [],
            "actual_collected_cent": 8000,
            "pay_channel": "cash",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "签收失败：{signed}");
    assert_eq!(signed["order_status"], "completed");
    assert_eq!(signed["actual_collected_cent"], 8000);
    assert_eq!(
        signed["courier_fee_cent"], 3000,
        "配送员收益快照 = 15.00 元/箱 × 2 箱 = 30.00 元"
    );

    let (status, applied) = post(
        &fx.router,
        &format!("/api/v1/orders/{order_no}/after-sales"),
        &fx.customer_token,
        Some(&format!("u210-as-{tag}")),
        Some(json!({
            "kind": "return_refund",
            "reason": "破损",
            "description": "退 1 箱",
            "items": [{"order_item_id": order_item_id, "qty": 1, "refund_cent": 4000}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "提交售后失败：{applied}");
    let after_sale_no = applied["after_sale_no"]
        .as_str()
        .expect("after_sale_no")
        .to_owned();
    let (status, reviewed) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/review"),
        &fx.ops.token,
        Some(&format!("u210-review-{tag}")),
        Some(json!({"decision": "approve"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "审核失败：{reviewed}");
    let (status, received) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/receive"),
        &fx.ops.token,
        Some(&format!("u210-receive-{tag}")),
        Some(json!({
            "warehouse_id": fx.warehouse_id,
            "remark": "回库 1 箱",
            "items": [{
                "order_item_id": order_item_id,
                "received_qty": 1,
                "restock_qty": 1,
                "damage_qty": 0,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "售后收货失败：{received}");
    let voucher = fx.seed_voucher_file("e2e-refund").await;
    let (status, refund) = post(
        &fx.router,
        &format!("/api/v1/after-sales/{after_sale_no}/refund"),
        &fx.ops.token,
        Some(&format!("u210-refund-{tag}")),
        Some(json!({
            "channel": "offline",
            "refund_person": "财务甲",
            "payee": "M5-06收货人",
            "voucher_file_id": voucher,
            "offline_paid_date": today,
            "remark": "M5-06 验收退款 40 元",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发起线下退款失败：{refund}");
    assert_eq!(refund["amount_cent"], 4000);
    let refund_no = refund["refund_no"].as_str().expect("refund_no").to_owned();
    let (status, confirmed) = post(
        &fx.router,
        &format!("/api/v1/refunds/{refund_no}/confirm"),
        &fx.ops.token,
        Some(&format!("u210-confirm-{tag}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认退款失败：{confirmed}");
    assert_eq!(confirmed["status"], "succeeded");

    let order_finance: (i64, i64, i64) =
        sqlx::query_as("SELECT paid_cent, collected_cent, refunded_cent FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单金额");
    assert_eq!(order_finance, (0, 8000, 4000));
    let item_state: (i64, i64) =
        sqlx::query_as("SELECT returned_qty, refunded_cent FROM order_items WHERE id = $1")
            .bind(order_item_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单行");
    assert_eq!(item_state, (1, 4000));
    let coupon_state: (i64, String) = sqlx::query_as(
        "SELECT oc.restored_cent, ci.status FROM order_coupons oc
           JOIN coupon_instances ci ON ci.id = oc.coupon_instance_id
          WHERE oc.order_id = $1",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读券回退");
    assert_eq!(coupon_state, (1000, "available".to_owned()));
    let commission_reversal: i64 = sqlx::query_scalar(
        "SELECT commission_reversal_cent FROM after_sale_items
          WHERE after_sale_id = (SELECT id FROM after_sales WHERE after_sale_no = $1)",
    )
    .bind(&after_sale_no)
    .fetch_one(&fx.pool)
    .await
    .expect("查退 1 箱提成冲减");
    assert_eq!(
        commission_reversal, 200,
        "固定提成 2.00 元/箱 × 退 1 箱 = 2.00 元"
    );
    assert_eq!(
        fx.audit_count("coupon_batch.issued", "batch_no", &batch_no)
            .await,
        1
    );

    // ---- 5. 通知：触发 outbox → 站内通知 + 未触达留痕（客户 A 未授权订阅）----
    fx.run_outbox().await;
    let notification_nodes: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT node FROM notifications
          WHERE customer_id = $1 AND user_id IS NULL
          ORDER BY node",
    )
    .bind(fx.customer_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读站内通知节点");
    for expected in ["order_submitted", "order_signed", "refund_result"] {
        assert!(
            notification_nodes.iter().any(|node| node == expected),
            "应触发通知节点 {expected}：{notification_nodes:?}"
        );
    }
    let untouched: Vec<(String, String)> = sqlx::query_as(
        "SELECT node, reason FROM notification_untouched
          WHERE customer_id = $1 ORDER BY node",
    )
    .bind(fx.customer_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读未触达留痕");
    assert!(
        untouched
            .iter()
            .any(|(node, reason)| node == "order_submitted" && reason == "not_authorized"),
        "未授权订阅应留痕 not_authorized：{untouched:?}"
    );
    let (status, notifications) = get(
        &fx.router,
        "/api/v1/customers/me/notifications?page=1&page_size=50",
        &fx.customer_token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户通知中心失败：{notifications}");
    assert!(
        notifications["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["node"] == "order_submitted"),
        "客户通知中心应可见订单提交通知"
    );

    // ---- 6. 报表日结与快照：净收 40.00、销售成本 39.00、毛利 1.00 ----
    // 选一个未被任何已确认 daily_orders 快照覆盖的历史业务日作为本次验收日（报表重建会校验任意仓库重叠，
    // 共享测试库重复运行时仍可稳定重跑）；把本次端到端订单的下单时间归到该业务日。
    let report_date: String = sqlx::query_scalar(
        "SELECT to_char(d, 'YYYY-MM-DD')
           FROM generate_series(DATE '2019-01-01',
                                (now() AT TIME ZONE 'Asia/Shanghai')::date - 30,
                                interval '1 day') d
          WHERE NOT EXISTS (
                  SELECT 1 FROM report_snapshots s
                   WHERE s.report_type = 'daily_orders'
                     AND d BETWEEN s.period_start AND s.period_end)
          ORDER BY d DESC
          LIMIT 1",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("选空闲报表业务日");
    sqlx::query("UPDATE orders SET placed_at = ($1 || ' 10:00:00+08')::timestamptz WHERE id = $2")
        .bind(&report_date)
        .bind(order_id)
        .execute(&fx.pool)
        .await
        .expect("归集订单下单日期");
    let (status, rebuilt_orders) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.ops.token,
        Some(&format!("u210-rbo-{tag}")),
        Some(json!({"report_type": "daily_orders", "date_from": report_date, "date_to": report_date})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "重算日订单报表失败：{rebuilt_orders}"
    );
    let (status, report_orders) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/reports/daily-orders?date_from={report_date}&date_to={report_date}&warehouse_id={}",
            fx.warehouse_id
        ),
        &fx.ops.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "查日订单报表失败：{report_orders}");
    let rows = report_orders["items"].as_array().expect("items");
    let report_row = rows
        .iter()
        .find(|row| row["business_date"] == report_date.as_str())
        .unwrap_or_else(|| panic!("日订单报表应包含验收业务日行：{report_orders}"));
    assert_eq!(report_row["order_count"], 1);
    assert_eq!(report_row["gross_amount_cent"], 10000);
    assert_eq!(report_row["discount_cent"], 2000);
    assert_eq!(report_row["net_received_cent"], 4000);
    assert_eq!(report_row["refund_cent"], 4000);
    assert_eq!(norm_decimal(&report_row["sale_cost"]), "39");
    assert_eq!(norm_decimal(&report_row["gross_profit"]), "1");
    assert_eq!(report_orders["cost_visible"], true);

    let (status, snapshot) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.ops.token,
        Some(&format!("u210-snap-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": report_date,
            "period_end": report_date,
            "warehouse_id": fx.warehouse_id,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认报表快照失败：{snapshot}");
    let snapshot_id = snapshot["snapshot_id"].as_i64().expect("snapshot_id");
    assert_eq!(snapshot["row_count"], 1);
    assert_eq!(snapshot["total_net_received_cent"], 4000);
    assert_eq!(norm_decimal(&snapshot["total_sale_cost"]), "39");
    assert_eq!(norm_decimal(&snapshot["total_gross_profit"]), "1");
    assert_eq!(
        fx.audit_count("report.snapshot_confirmed", "period_start", &report_date)
            .await,
        1
    );

    // ---- 7. 导出任务 → worker 生成私有 CSV → 创建人下载 ----
    let (status, export_job) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.ops.token,
        Some(&format!("u210-export-{tag}")),
        Some(json!({
            "export_type": "daily_orders",
            "filters": {
                "date_from": report_date,
                "date_to": report_date,
                "warehouse_id": fx.warehouse_id,
            },
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建导出任务失败：{export_job}"
    );
    let export_no = export_job["job_no"].as_str().expect("job_no").to_owned();
    fx.process_exports(&export_no).await;
    let (status, export_done) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{export_no}"),
        &fx.ops.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "导出详情失败：{export_done}");
    assert_eq!(export_done["status"], "succeeded");
    assert_eq!(export_done["row_count"], 1);
    let export_file_id = export_done["file_id"].as_i64().expect("file_id");
    let (status, bytes, content_type) =
        download_file(&fx.router, Some(&fx.ops.token), export_file_id).await;
    assert_eq!(status, StatusCode::OK, "下载导出产物失败");
    assert!(content_type.contains("text/csv"));
    let csv = String::from_utf8(bytes).expect("CSV UTF-8");
    let mut lines = csv.lines();
    assert_eq!(
        lines.next(),
        Some(
            "business_date,warehouse_code,warehouse_name,order_count,gross_amount_cent,discount_cent,net_received_cent,refund_cent,sale_cost,gross_profit"
        )
    );
    let data_line = lines.next().expect("CSV 数据行");
    let fields = parse_csv_line(data_line);
    assert_eq!(fields.len(), 10);
    assert_eq!(fields[0], report_date);
    assert_eq!(fields[3], "1");
    assert_eq!(fields[4], "10000");
    assert_eq!(fields[5], "2000");
    assert_eq!(fields[6], "4000");
    assert_eq!(fields[7], "4000");
    assert_eq!(norm_decimal_str(&fields[8]), "39");
    assert_eq!(norm_decimal_str(&fields[9]), "1");
    assert!(lines.next().is_none());

    // ---- 8. 归档批次（订单 + 库存）一致 ----
    let old_order_no = format!("XSOLD06{tiny}");
    // 直接插入旧订单（placed_at 超过 24 个月）。
    let _old_order_id: i64 = sqlx::query_scalar(
        "WITH q AS (
           INSERT INTO quotes
             (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
           VALUES ($1, 'self', $2, 1234, 1234, now() + interval '1 day') RETURNING id
         )
         INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent,
            receiver, receiver_phone, receiver_address, placed_at)
         SELECT $3, q.id, $1, $4, 'self', $2, 'online', 'completed', 1234, 1234, 1234,
                '旧收货人', '13800000000', '旧地址', '2024-01-10 10:00:00+08'::timestamptz
           FROM q RETURNING id",
    )
    .bind(fx.customer_id)
    .bind(fx.warehouse_id)
    .bind(&old_order_no)
    .bind(fx.customer_user_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧订单");
    let old_mv_id: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, created_at)
         VALUES ($1, $2, 'purchase_in', 10, 2, 20, '2024-01-10 09:00:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧库存流水");
    // 配平流水（净 0）：历史归档探针不改变当前库存余额，使「库存余额 = 流水累计」全表恒等式无例外。
    let _old_mv_offset_id: i64 = sqlx::query_scalar(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, reason, created_at)
         VALUES ($1, $2, 'adjust_out', -10, 2, -20, 'M5-06 历史归档探针配平',
                 '2024-01-10 09:05:00+08'::timestamptz)
         RETURNING id",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("种旧库存配平流水");

    let (status, orders_batch) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.ops.token,
        Some(&format!("u210-arc-orders-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建订单归档批次失败：{orders_batch}"
    );
    let orders_batch_no = orders_batch["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（orders）");
    let (status, orders_done) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{orders_batch_no}"),
        &fx.ops.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        orders_done["status"], "completed",
        "订单归档批次应完成：{orders_done}"
    );
    assert_eq!(orders_done["cost_visible"], true);
    assert_eq!(
        fx.audit_count("archive.batch_completed", "batch_no", &orders_batch_no)
            .await,
        1
    );

    let (status, stock_batch) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.ops.token,
        Some(&format!("u210-arc-stock-{tag}")),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "创建库存归档批次失败：{stock_batch}"
    );
    let stock_batch_no = stock_batch["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker（stock）");
    let (status, stock_done) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{stock_batch_no}"),
        &fx.ops.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        stock_done["status"], "completed",
        "库存归档批次应完成：{stock_done}"
    );
    assert_eq!(
        fx.audit_count("archive.batch_completed", "batch_no", &stock_batch_no)
            .await,
        1,
        "库存归档批次应写 archive.batch_completed 审计"
    );
    let (status, cold_orders) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/archive-orders?from=2024-01-01&to=2024-01-31&warehouse_id={}",
            fx.warehouse_id
        ),
        &fx.ops.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "查冷表订单失败：{cold_orders}");
    assert!(
        cold_orders["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["order_no"] == old_order_no.as_str()),
        "冷表查询应返回旧订单：{cold_orders}"
    );

    // ---- 9. U215 独立账实查询（0 行 / 精确值）----
    // ① 券批次恒等式：target_count = success + fail = deducted_qty；余量不超卖。
    let coupon_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM coupon_batches
          WHERE batch_no = $1
            AND (success_count + fail_count <> target_count
                 OR deducted_qty <> target_count
                 OR withdrawn_at IS NOT NULL)",
    )
    .bind(&batch_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U215① 券批次口径");
    assert_eq!(coupon_bad, 0, "U215① 券批次恒等式不成立");
    let (issued, remaining, total): (i32, i32, i32) =
        sqlx::query_as("SELECT issued_qty, remaining_qty, total_qty FROM coupons WHERE id = $1")
            .bind(coupon_id)
            .fetch_one(&fx.pool)
            .await
            .expect("U215① 券余量");
    assert_eq!((issued, remaining, total), (1, 9, 10));
    assert!(issued + remaining <= total);
    println!("U215 ① 券批次恒等式与余量：{coupon_bad} 行");

    // ② 订单净收 = 实付 + 代收 − 退款，且与现金代收/退款记录一致。
    let net_mismatch: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM orders
          WHERE id = $1 AND paid_cent + collected_cent - refunded_cent <> 4000",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215② 净收");
    assert_eq!(net_mismatch, 0, "U215② 订单净收应为 4000 分");
    let (collected_cc, refund_amount): (i64, i64) = sqlx::query_as(
        "SELECT
           (SELECT COALESCE(SUM(receivable_cent), 0)::bigint FROM cash_collections
             WHERE task_id = (SELECT id FROM delivery_tasks WHERE task_no = $1)),
           (SELECT COALESCE(SUM(amount_cent), 0)::bigint FROM refunds
             WHERE order_id = $2 AND status = 'succeeded')",
    )
    .bind(&task_no)
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215② 代收/退款");
    assert_eq!((collected_cc, refund_amount), (8000, 4000));
    println!("U215 ② 订单净收/代收/退款：{net_mismatch} 行");

    // ③ 券退款回退：restored_cent = face × refund ÷ net = 2000×4000÷8000 = 1000，实例可用。
    let coupon_restore_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM order_coupons oc
           JOIN coupon_instances ci ON ci.id = oc.coupon_instance_id
          WHERE oc.order_id = $1 AND (oc.restored_cent <> 1000 OR ci.status <> 'available')",
    )
    .bind(order_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215③ 券回退");
    assert_eq!(coupon_restore_bad, 0, "U215③ 券回退口径不成立");
    println!("U215 ③ 券退款回退：{coupon_restore_bad} 行");

    // ④ 日订单报表与独立源表聚合一致（净收 4000 / 销售成本 3900 分 / 毛利 100 分）。
    let report_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM report_daily_orders r
          WHERE r.business_date = $1::date AND r.warehouse_id = $2
            AND (r.net_received_cent <> (
                   SELECT COALESCE(SUM(o.paid_cent + o.collected_cent - o.refunded_cent), 0)::bigint
                     FROM orders o
                    WHERE o.warehouse_id = $2 AND o.status <> 'cancelled'
                      AND (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date = $1::date)
                 OR (r.sale_cost * 100)::bigint <> 3900
                 OR (r.gross_profit * 100)::bigint <> 100)",
    )
    .bind(&report_date)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215④ 日订单报表对账");
    assert_eq!(report_bad, 0, "U215④ 日订单报表与源表不一致");
    println!("U215 ④ 日订单报表 = 源表聚合：{report_bad} 行");

    // ⑤ 库存余额 = 流水累计（数量与成本金额均一致；历史归档探针与配平流水净 0，全表恒等式无例外）。
    let flow_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM stock_balances b
          WHERE b.warehouse_id = $1 AND b.sku_id = $2
            AND (b.on_hand <> (SELECT COALESCE(SUM(qty_delta), 0)::bigint FROM stock_movements
                                WHERE warehouse_id = $1 AND sku_id = $2)
                 OR b.cost_value <> (SELECT COALESCE(SUM(amount_delta), 0) FROM stock_movements
                                      WHERE warehouse_id = $1 AND sku_id = $2))",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑤ 库存余额对账");
    assert_eq!(flow_bad, 0, "U215⑤ 库存余额与流水不一致");
    let stock_balance: (i64, String) = sqlx::query_as(
        "SELECT on_hand, cost_value::text FROM stock_balances
          WHERE warehouse_id = $1 AND sku_id = $2",
    )
    .bind(fx.warehouse_id)
    .bind(fx.sku_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑤ 库存余额");
    assert_eq!(stock_balance.0, 1188, "期初 1200 - 出库 24 + 回库 12");
    assert_eq!(norm_decimal_str(&stock_balance.1), "3861");
    println!("U215 ⑤ 库存余额 = 流水累计：{flow_bad} 行");

    // ⑥ 导出产物：任务 succeeded + 文件私有 text/csv + 行数 = 报表行数；快照只落 1 条。
    let export_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM export_jobs j
           LEFT JOIN files f ON f.id = j.file_id
          WHERE j.job_no = $1
            AND (j.status <> 'succeeded'
                 OR f.id IS NULL OR f.visibility <> 'private' OR f.mime <> 'text/csv'
                 OR j.row_count <> (SELECT count(*)::bigint FROM report_daily_orders
                                     WHERE business_date = $2::date AND warehouse_id = $3))",
    )
    .bind(&export_no)
    .bind(&report_date)
    .bind(fx.warehouse_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑥ 导出对账");
    assert_eq!(export_bad, 0, "U215⑥ 导出任务/文件不一致");
    let snapshot_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM report_snapshots
          WHERE id = $1
            AND (total_net_received_cent <> 4000
                 OR total_sale_cost <> 39
                 OR total_gross_profit <> 1)",
    )
    .bind(snapshot_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑥ 快照对账");
    assert_eq!(snapshot_bad, 0, "U215⑥ 快照合计不一致");
    println!("U215 ⑥ 导出任务/快照一致：{export_bad} + {snapshot_bad} 行");

    // ⑦ 归档台账与冷表一致、热表保留；通知站内按 (客户, 节点, 订单) 不重复。
    let archive_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_batches b
          WHERE b.batch_no = $1
            AND (b.status <> 'completed'
                 OR b.row_count <> (SELECT count(*)::bigint FROM archived_orders
                                     WHERE batch_id = b.id)
                 OR b.amount_cent <> (SELECT COALESCE(SUM(paid_cent), 0)::bigint FROM archived_orders
                                       WHERE batch_id = b.id))",
    )
    .bind(&orders_batch_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑦ 归档台账");
    assert_eq!(archive_bad, 0, "U215⑦ 归档台账与冷表不一致");
    let cold_old: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM archived_orders WHERE order_no = $1")
            .bind(&old_order_no)
            .fetch_one(&fx.pool)
            .await
            .expect("U215⑦ 冷表旧订单");
    assert_eq!(cold_old, 1);
    let hot_old: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM orders WHERE order_no = $1")
            .bind(&old_order_no)
            .fetch_one(&fx.pool)
            .await
            .expect("U215⑦ 热表旧订单");
    assert_eq!(hot_old, 1, "归档不得删除热表数据");
    let archive_stock_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archive_batches b
          WHERE b.batch_no = $1
            AND (b.status <> 'completed'
                 OR b.row_count <> (SELECT count(*)::bigint FROM archived_stock_movements
                                     WHERE batch_id = b.id)
                 OR b.qty_total <> (SELECT COALESCE(SUM(qty_delta), 0)::bigint
                                     FROM archived_stock_movements WHERE batch_id = b.id)
                 OR b.cost_total <> (SELECT COALESCE(SUM(amount_delta), 0)
                                      FROM archived_stock_movements WHERE batch_id = b.id))",
    )
    .bind(&stock_batch_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑦ 库存归档台账");
    assert_eq!(archive_stock_bad, 0, "U215⑦ 库存归档台账不一致");
    let cold_old_mv: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM archived_stock_movements WHERE movement_id = $1",
    )
    .bind(old_mv_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑦ 冷表旧流水");
    assert_eq!(cold_old_mv, 1);
    let notif_dup: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM (
           SELECT dedupe_key FROM notifications
            WHERE customer_id = $1
            GROUP BY 1 HAVING count(*) > 1
         ) duplicated",
    )
    .bind(fx.customer_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑦ 通知去重");
    assert_eq!(notif_dup, 0, "通知 dedupe_key 不得重复");
    let untouched_dup: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM (
           SELECT customer_id, node, order_id FROM notification_untouched
            WHERE customer_id = $1
            GROUP BY 1, 2, 3 HAVING count(*) > 1
         ) duplicated",
    )
    .bind(fx.customer_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑦ 未触达去重");
    assert_eq!(
        untouched_dup, 0,
        "未触达按客户+节点+订单不得重复（重复事件只落一条）"
    );
    println!("U215 ⑦ 通知/未触达去重：{notif_dup} + {untouched_dup} 行");
    let attempt_dup: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM (
           SELECT dedupe_key, count(*) AS c FROM notification_send_attempts
            GROUP BY 1 HAVING count(*) > 1
         ) duplicated",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑦ 发送尝试去重");
    assert_eq!(attempt_dup, 0, "发送尝试 dedupe_key 不得重复");
    println!(
        "U215 ⑦ 归档台账/冷表/热表/通知去重：{archive_bad} + {archive_stock_bad} + {notif_dup} + {attempt_dup} 行"
    );

    // ⑧ 佣金 / 配送费 / 结算闭环：本单固定提成 4.00 退 1 箱冲 2.00 → 净提成 2.00；
    //    配送费 15.00/箱 × 2 箱 = 30.00（退货不冲）；生成/确认/付款两结算单后账实一致。
    let (month_start, month_end) = fx.shop_month().await;
    let (status, commission_settlement) = post(
        &fx.router,
        "/api/v1/admin/commission/settlements",
        &fx.ops.token,
        Some(&format!("u215-cs-{tag}")),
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
    assert_eq!(
        commission_settlement["accrual_cent"], 200,
        "净提成 = 4.00 − 冲减 2.00 = 2.00 元"
    );
    let commission_no = commission_settlement["settlement_no"]
        .as_str()
        .expect("提成结算单号")
        .to_owned();
    let (status, commission_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/commission/settlements/{commission_no}/confirm"),
        &fx.ops.token,
        Some(&format!("u215-csc-{tag}")),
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
        &format!("/api/v1/admin/commission/settlements/{commission_no}/pay"),
        &fx.ops.token,
        Some(&format!("u215-csp-{tag}")),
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
        Some(&format!("u215-dfs-{tag}")),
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
        "配送费 15.00 元/箱 × 2 箱 = 30.00 元（退货不冲）"
    );
    let fee_no = fee_settlement["settlement_no"]
        .as_str()
        .expect("配送费结算单号")
        .to_owned();
    let (status, fee_confirmed) = post(
        &fx.router,
        &format!("/api/v1/admin/delivery-fee/settlements/{fee_no}/confirm"),
        &fx.ops.token,
        Some(&format!("u215-dfc-{tag}")),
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
        &format!("/api/v1/admin/delivery-fee/settlements/{fee_no}/pay"),
        &fx.ops.token,
        Some(&format!("u215-dfp-{tag}")),
        Some(json!({"method": "bank", "account": "6222***0001"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "配送费结算付款失败：{fee_paid}");
    assert_eq!(fee_paid["status"], "paid");

    let commission_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM commission_settlements cs
           JOIN order_items oi ON oi.id = $2
           LEFT JOIN after_sale_items asi ON asi.order_item_id = oi.id
          WHERE cs.settlement_no = $1
            AND (cs.status <> 'paid'
                 OR cs.accrual_cent <> 200 OR cs.reversal_cent <> 0
                 OR cs.paid_cent <> 200 OR cs.closing_unpaid_cent <> 0
                 OR oi.commission_cent <> 400
                 OR COALESCE(asi.commission_reversal_cent, 0) <> 200
                 OR cs.accrual_cent <> (SELECT COALESCE(SUM(amount_cent), 0)::bigint
                                         FROM commission_settlement_items
                                        WHERE settlement_id = cs.id)
                 OR cs.paid_cent <> (SELECT COALESCE(SUM(amount_cent), 0)::bigint
                                      FROM settlement_payments
                                     WHERE object_type = 'commission_settlement'
                                       AND settlement_id = cs.id))",
    )
    .bind(&commission_no)
    .bind(order_item_id)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑧ 提成结算对账");
    assert_eq!(commission_bad, 0, "U215⑧ 提成/冲减/结算/付款不一致");
    let fee_bad: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM delivery_fee_settlements ds
           JOIN delivery_tasks dt ON dt.task_no = $2
          WHERE ds.settlement_no = $1
            AND (ds.status <> 'paid'
                 OR ds.accrual_cent <> 3000 OR ds.reversal_cent <> 0
                 OR ds.paid_cent <> 3000 OR ds.closing_unpaid_cent <> 0
                 OR dt.courier_fee_cent <> 3000
                 OR ds.accrual_cent <> (SELECT COALESCE(SUM(amount_cent), 0)::bigint
                                         FROM delivery_fee_settlement_items
                                        WHERE settlement_id = ds.id)
                 OR ds.paid_cent <> (SELECT COALESCE(SUM(amount_cent), 0)::bigint
                                      FROM settlement_payments
                                     WHERE object_type = 'delivery_fee_settlement'
                                       AND settlement_id = ds.id))",
    )
    .bind(&fee_no)
    .bind(&task_no)
    .fetch_one(&fx.pool)
    .await
    .expect("U215⑧ 配送费结算对账");
    assert_eq!(fee_bad, 0, "U215⑧ 配送费/任务/结算/付款不一致");
    println!("U215 ⑧ 佣金/配送费/结算闭环：{commission_bad} + {fee_bad} 行");

    // U215 提醒：清理今日本仓报表快照不可删（只追加），留作验收证据。
    assert!(snapshot_id > 0);
}

/// 断言 409 平铺：code=STATE_CONFLICT、顶层 current_status/allowed_actions，details 不含 current_status。
fn assert_conflict_flat(
    status: StatusCode,
    body: &Value,
    expected_status: &str,
    expected_actions: Value,
) {
    assert_eq!(status, StatusCode::CONFLICT, "应 409：{body}");
    assert_eq!(body["code"], "STATE_CONFLICT", "冲突业务码：{body}");
    assert_eq!(
        body["current_status"], expected_status,
        "current_status：{body}"
    );
    assert_eq!(
        body["allowed_actions"], expected_actions,
        "allowed_actions：{body}"
    );
    if let Some(details) = body.get("details").and_then(Value::as_array) {
        assert!(
            details
                .iter()
                .all(|detail| detail.get("current_status").is_none()),
            "current_status 不得放在 details：{body}"
        );
    }
}

/// U212：M5 跨角色越权矩阵（发券 / 装修素材 / 通知 / 报表 / 导出 / 归档六向隔离 + 客户 403）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u212_cross_role_permission_matrix() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m506b{}", run_suffix());
    let fx = fixture(&tag).await;
    let today = fx.shop_today().await;
    let orders_uri =
        format!("/api/v1/admin/reports/daily-orders?date_from={today}&date_to={today}");
    let stock_uri = format!("/api/v1/admin/reports/daily-stock?date_from={today}&date_to={today}");
    let arch_orders = "/api/v1/admin/archive-orders?from=2024-01-01&to=2024-01-31";
    let arch_stock = "/api/v1/admin/archive-stock?from=2024-01-01&to=2024-01-31";

    let count = |sql: &'static str| {
        let pool = fx.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let coupon_batches_before = count("SELECT count(*)::bigint FROM coupon_batches").await;
    let export_jobs_before = count("SELECT count(*)::bigint FROM export_jobs").await;
    let pages_before = count("SELECT count(*)::bigint FROM pages").await;
    let orders_before = count("SELECT count(*)::bigint FROM orders").await;
    let refunds_before = count("SELECT count(*)::bigint FROM refunds").await;
    let movements_before = count("SELECT count(*)::bigint FROM stock_movements").await;
    let notifications_before = count("SELECT count(*)::bigint FROM notifications").await;
    let snapshots_before = count("SELECT count(*)::bigint FROM report_snapshots").await;
    let payments_before = count("SELECT count(*)::bigint FROM settlement_payments").await;
    let access_denied_before =
        count("SELECT count(*)::bigint FROM audit_logs WHERE action = 'access.denied'").await;
    let business_audit_before =
        count("SELECT count(*)::bigint FROM audit_logs WHERE action <> 'access.denied'").await;

    // 营销编辑：可看券配置，不能装饰/通知/报表/导出/归档。
    let edit_cases = [
        ("/api/v1/admin/coupon-batches", StatusCode::OK),
        ("/api/v1/admin/pages", StatusCode::FORBIDDEN),
        ("/api/v1/admin/materials", StatusCode::FORBIDDEN),
        ("/api/v1/admin/notification-settings", StatusCode::FORBIDDEN),
        (orders_uri.as_str(), StatusCode::FORBIDDEN),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
        (arch_orders, StatusCode::FORBIDDEN),
    ];
    for (uri, expected) in edit_cases {
        let (status, body) = get(&fx.router, uri, &fx.editor.token).await;
        assert_eq!(status, expected, "editor GET {uri}：{body}");
    }

    // 装修：可看页面/素材，不能发券/通知/报表/导出/归档。
    for (uri, expected) in [
        ("/api/v1/admin/pages", StatusCode::OK),
        ("/api/v1/admin/materials", StatusCode::OK),
        ("/api/v1/admin/coupon-batches", StatusCode::FORBIDDEN),
        (
            "/api/v1/admin/notification-templates",
            StatusCode::FORBIDDEN,
        ),
        (orders_uri.as_str(), StatusCode::FORBIDDEN),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.decorator.token).await;
        assert_eq!(status, expected, "decorator GET {uri}：{body}");
    }
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.decorator.token,
        Some(&format!("u212-decor-cb-{tag}")),
        Some(json!({"coupon_id": 1, "target_type": "customers", "customer_ids": [1]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "decorator 不可发券");

    // 通知管理：可看模板/开关，不能发券/装修/报表/导出/归档。
    for (uri, expected) in [
        ("/api/v1/admin/notification-settings", StatusCode::OK),
        ("/api/v1/admin/notification-templates", StatusCode::OK),
        ("/api/v1/admin/coupon-batches", StatusCode::FORBIDDEN),
        ("/api/v1/admin/pages", StatusCode::FORBIDDEN),
        ("/api/v1/admin/materials", StatusCode::FORBIDDEN),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.notifier.token).await;
        assert_eq!(status, expected, "notifier GET {uri}：{body}");
    }

    // 报表只读：可看两类报表，不能重算/确认快照/导出/发券/归档。
    for (uri, expected) in [
        (orders_uri.as_str(), StatusCode::OK),
        (stock_uri.as_str(), StatusCode::OK),
        ("/api/v1/admin/coupon-batches", StatusCode::FORBIDDEN),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
        ("/api/v1/admin/pages", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.reporter.token).await;
        assert_eq!(status, expected, "reporter GET {uri}：{body}");
    }
    let bad_rebuild = json!({
        "report_type": "daily_orders",
        "date_from": "2020-01-01",
        "date_to": "2022-01-01",
    });
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.reporter.token,
        Some(&format!("u212-rep-rb-{tag}")),
        Some(bad_rebuild.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "reporter 不可重算报表");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.reporter.token,
        Some(&format!("u212-rep-snap-{tag}")),
        Some(json!({
            "report_type": "daily_orders",
            "period_start": "2020-01-01",
            "period_end": "2020-01-01",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "reporter 不可确认快照");

    // 报表管理：权限通过但超 366 天参数 422（不落库）；仍不能导出/归档/发券。
    for (uri, expected) in [
        (orders_uri.as_str(), StatusCode::OK),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
        ("/api/v1/admin/coupon-batches", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.report_manager.token).await;
        assert_eq!(status, expected, "report_manager GET {uri}：{body}");
    }
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.report_manager.token,
        Some(&format!("u212-repm-rb-{tag}")),
        Some(bad_rebuild),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "report.manage 权限通过应进入校验 422 而非 403：{body}"
    );

    // 导出：可列本人任务、可查报表（daily_* 导出建任务需 report.view），非法筛选 422；
    // 不能管归档/发券。
    let (status, body) = get(&fx.router, "/api/v1/admin/export-jobs", &fx.exporter.token).await;
    assert_eq!(status, StatusCode::OK, "exporter 列表：{body}");
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter.token,
        Some(&format!("u212-exp-bad-{tag}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "export.execute 权限通过应进入校验 422：{body}"
    );
    for (uri, expected) in [
        (orders_uri.as_str(), StatusCode::OK),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
        ("/api/v1/admin/coupon-batches", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.exporter.token).await;
        assert_eq!(status, expected, "exporter GET {uri}：{body}");
    }

    // 归档管理：可管批次，不能查冷表/报表/导出/发券。
    for (uri, expected) in [
        ("/api/v1/admin/archive-batches", StatusCode::OK),
        (arch_orders, StatusCode::FORBIDDEN),
        (arch_stock, StatusCode::FORBIDDEN),
        (orders_uri.as_str(), StatusCode::FORBIDDEN),
        ("/api/v1/admin/coupon-batches", StatusCode::FORBIDDEN),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.archive_manager.token).await;
        assert_eq!(status, expected, "archive_manager GET {uri}：{body}");
    }

    // 归档只读：可查冷表，不能管批次/报表/装修/导出。
    for (uri, expected) in [
        (arch_orders, StatusCode::OK),
        (arch_stock, StatusCode::OK),
        ("/api/v1/admin/archive-batches", StatusCode::FORBIDDEN),
        (orders_uri.as_str(), StatusCode::FORBIDDEN),
        ("/api/v1/admin/pages", StatusCode::FORBIDDEN),
        ("/api/v1/admin/export-jobs", StatusCode::FORBIDDEN),
    ] {
        let (status, body) = get(&fx.router, uri, &fx.archive_viewer.token).await;
        assert_eq!(status, expected, "archive_viewer GET {uri}：{body}");
    }

    // 客户会话全部 403（M5 后台接口均需员工授权项）。
    for uri in [
        "/api/v1/admin/coupon-batches",
        "/api/v1/admin/pages",
        "/api/v1/admin/materials",
        "/api/v1/admin/notification-settings",
        orders_uri.as_str(),
        "/api/v1/admin/export-jobs",
        "/api/v1/admin/archive-batches",
        arch_orders,
        "/api/v1/admin/dashboard",
    ] {
        let (status, body) = get(&fx.router, uri, &fx.customer_token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "客户 GET {uri}：{body}");
    }
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.customer_token,
        Some(&format!("u212-cust-cb-{tag}")),
        Some(json!({"coupon_id": 1, "target_type": "customers", "customer_ids": [1]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "客户不可发券");

    // 匿名 401（无会话）。
    for uri in ["/api/v1/admin/coupon-batches", "/api/v1/admin/export-jobs"] {
        let (status, body) = get(&fx.router, uri, "anonymous-bogus").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "匿名 GET {uri}：{body}");
    }

    // 越权无业务副作用：业务单据/资金/库存/通知/快照零新增，业务审计不变；
    // 403 按设计写 access.denied 安全审计：48 个越权请求中 47 个由路由 require_permission 拒绝并落安全审计，
    // 另 1 个为客户端访问 /admin/dashboard 由工作台用例层拒绝（非授权项入口，不落 access.denied）。
    assert_eq!(
        count("SELECT count(*)::bigint FROM coupon_batches").await,
        coupon_batches_before,
        "越权发券不得落批次"
    );
    assert_eq!(
        count("SELECT count(*)::bigint FROM export_jobs").await,
        export_jobs_before,
        "越权/非法导出不得落任务"
    );
    assert_eq!(
        count("SELECT count(*)::bigint FROM pages").await,
        pages_before,
        "越权不得落页面"
    );
    for (label, sql, before) in [
        (
            "orders",
            "SELECT count(*)::bigint FROM orders",
            orders_before,
        ),
        (
            "refunds",
            "SELECT count(*)::bigint FROM refunds",
            refunds_before,
        ),
        (
            "stock_movements",
            "SELECT count(*)::bigint FROM stock_movements",
            movements_before,
        ),
        (
            "notifications",
            "SELECT count(*)::bigint FROM notifications",
            notifications_before,
        ),
        (
            "report_snapshots",
            "SELECT count(*)::bigint FROM report_snapshots",
            snapshots_before,
        ),
        (
            "settlement_payments",
            "SELECT count(*)::bigint FROM settlement_payments",
            payments_before,
        ),
    ] {
        assert_eq!(count(sql).await, before, "越权不得写业务表 {label}");
    }
    let access_denied_after =
        count("SELECT count(*)::bigint FROM audit_logs WHERE action = 'access.denied'").await;
    assert_eq!(
        access_denied_after - access_denied_before,
        47,
        "47 次路由授权拒绝各写 1 条 access.denied 安全审计（/admin/dashboard 客户 403 由用例层拒绝）"
    );
    let business_audit_after =
        count("SELECT count(*)::bigint FROM audit_logs WHERE action <> 'access.denied'").await;
    assert_eq!(
        business_audit_after, business_audit_before,
        "越权不得新增业务审计（仅允许安全审计 access.denied）"
    );
    println!(
        "U212 跨角色越权矩阵：六向隔离 + 客户 403 + 匿名 401 + 业务零副作用 + access.denied 安全审计 47 条均通过"
    );
}

/// U213：幂等按 `(scope, key, actor_identity_id)` 隔离（跨操作者同键不重放/不冲突；同键异参 409）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u213_idempotency_cross_actor_matrix() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m506c{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();

    // 1) 定向发券：两个营销编辑同键同参各成一批；同键同人重放；同人同键异参 409。
    let coupon_id = fx.create_active_coupon("idem", 1000).await;
    let issue_body = json!({
        "coupon_id": coupon_id,
        "target_type": "customers",
        "customer_ids": [fx.customer_b_id],
    });
    let issue_key = format!("u213-issue-{tag}");
    let (status, issue1) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor.token,
        Some(&issue_key),
        Some(issue_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "editor 发券失败：{issue1}");
    let batch1 = issue1["batch_no"].as_str().expect("batch_no").to_owned();
    let (status, issue2) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor2.token,
        Some(&issue_key),
        Some(issue_body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "另一操作者同键同参应各自成功而非重放：{issue2}"
    );
    let batch2 = issue2["batch_no"].as_str().expect("batch_no").to_owned();
    assert_ne!(batch1, batch2, "跨操作者同键不得重放同一批次");
    assert_eq!(issue1["success_count"], 1);
    assert_eq!(issue2["success_count"], 1);
    let (status, replayed1) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor.token,
        Some(&issue_key),
        Some(issue_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同人同键重放应 200：{replayed1}");
    assert_eq!(replayed1["batch_no"], batch1.as_str());
    let (status, replayed2) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor2.token,
        Some(&issue_key),
        Some(issue_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "第二操作者重放应 200：{replayed2}");
    assert_eq!(replayed2["batch_no"], batch2.as_str());
    let (status, conflict_issue) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor.token,
        Some(&issue_key),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_id],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同键异参应 409：{conflict_issue}"
    );
    assert_eq!(
        fx.audit_count("coupon_batch.issued", "batch_no", &batch1)
            .await,
        1
    );
    assert_eq!(
        fx.audit_count("coupon_batch.issued", "batch_no", &batch2)
            .await,
        1
    );

    // 2) 微页面发布：两个装修员同键各自发布各自页面；同人重放同结果；同人同键换页 409。
    let create_page = |slug: String, title: &'static str| {
        let router = fx.router.clone();
        let token = fx.decorator.token.clone();
        async move {
            let (status, body) = post(
                &router,
                "/api/v1/admin/pages",
                &token,
                None,
                Some(json!({
                    "slug": slug,
                    "title": title,
                    "components": [{"component_type": "notice", "sort_no": 1, "title": "公告", "config": {"text": "M5-06"}}],
                })),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "建页面失败：{body}");
            body["page_id"].as_i64().expect("page_id")
        }
    };
    let page1 = create_page(format!("u213-p1-{tiny}"), "幂等页1").await;
    let page2 = create_page(format!("u213-p2-{tiny}"), "幂等页2").await;
    let pub_key = format!("u213-pub-{tag}");
    let (status, pub1) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page1}/publish"),
        &fx.decorator.token,
        Some(&pub_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "decorator 发布 p1 失败：{pub1}");
    let v1 = pub1["published_version_id"].as_i64().expect("v1");
    let (status, pub2) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page2}/publish"),
        &fx.decorator2.token,
        Some(&pub_key),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "另一操作者同键发布另一页面应成功：{pub2}"
    );
    let v2 = pub2["published_version_id"].as_i64().expect("v2");
    assert_ne!(v1, v2, "跨操作者同键不得重放同一版本");
    let (status, replayed_pub) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page1}/publish"),
        &fx.decorator.token,
        Some(&pub_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同人同键重放应 200：{replayed_pub}");
    assert_eq!(replayed_pub["published_version_id"], v1);
    let (status, conflict_pub) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page2}/publish"),
        &fx.decorator.token,
        Some(&pub_key),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同人同键异参应 409：{conflict_pub}"
    );

    // 3) 通知模板 upsert：同键跨操作者按各自请求执行（后写生效），同人重放不覆盖。
    let template_key = format!("u213-tpl-{tag}");
    let (status, tpl1) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/order_submitted",
        &fx.notifier.token,
        Some(&template_key),
        Some(json!({"title": "M5-06模板A", "body_template": "订单 {{order_no}}"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "notifier 写模板失败：{tpl1}");
    let (status, tpl2) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/order_submitted",
        &fx.notifier2.token,
        Some(&template_key),
        Some(json!({"title": "M5-06模板B", "body_template": "订单B {{order_no}}"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "另一操作者同键写模板应成功：{tpl2}");
    let current_title: String = sqlx::query_scalar(
        "SELECT title FROM notification_templates WHERE node = 'order_submitted'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读模板");
    assert_eq!(current_title, "M5-06模板B", "跨操作者同键不得重放旧响应");
    let (status, replay_tpl) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/order_submitted",
        &fx.notifier.token,
        Some(&template_key),
        Some(json!({"title": "M5-06模板A", "body_template": "订单 {{order_no}}"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同人同键重放应 200：{replay_tpl}");
    let title_after_replay: String = sqlx::query_scalar(
        "SELECT title FROM notification_templates WHERE node = 'order_submitted'",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("读模板");
    assert_eq!(title_after_replay, "M5-06模板B", "同键重放不得再次执行覆盖");
    let (status, conflict_tpl) = put(
        &fx.router,
        "/api/v1/admin/notification-templates/order_submitted",
        &fx.notifier.token,
        Some(&template_key),
        Some(json!({"title": "M5-06模板C", "body_template": "订单C {{order_no}}"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同人同键异参应 409：{conflict_tpl}"
    );

    // 4) 导出任务创建：同键跨操作者各自建任务；同人重放；同人异参 409。
    let filters = json!({"date_from": "2024-01-02", "date_to": "2024-01-02"});
    let export_key = format!("u213-export-{tag}");
    let export_body = json!({"export_type": "daily_orders", "filters": filters});
    let (status, job1) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter.token,
        Some(&export_key),
        Some(export_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "exporter 建任务失败：{job1}");
    let job1_no = job1["job_no"].as_str().expect("job_no").to_owned();
    let (status, job2) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter2.token,
        Some(&export_key),
        Some(export_body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "另一操作者同键建任务应成功：{job2}"
    );
    let job2_no = job2["job_no"].as_str().expect("job_no").to_owned();
    assert_ne!(job1_no, job2_no);
    let (status, replayed_job) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter.token,
        Some(&export_key),
        Some(export_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同人同键重放应 200：{replayed_job}");
    assert_eq!(replayed_job["job_no"], job1_no.as_str());
    let (status, conflict_job) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter.token,
        Some(&export_key),
        Some(json!({
            "export_type": "daily_orders",
            "filters": {"date_from": "2024-01-03", "date_to": "2024-01-03"},
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同人同键异参应 409：{conflict_job}"
    );

    // 5) 归档批次创建：同键跨操作者不重放（活跃冲突），释放槽位后第二操作者可用同键创建。
    let archive_key = format!("u213-archive-{tag}");
    let (status, arc1) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager.token,
        Some(&archive_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "archive_manager 建批次失败：{arc1}"
    );
    let arc1_no = arc1["batch_no"].as_str().expect("batch_no").to_owned();
    let (status, replayed_arc) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager.token,
        Some(&archive_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同人同键重放应 200：{replayed_arc}");
    assert_eq!(replayed_arc["batch_no"], arc1_no.as_str());
    let (status, conflict_arc) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager.token,
        Some(&archive_key),
        Some(json!({"archive_type": "stock"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同人同键异参应 409：{conflict_arc}"
    );
    let (status, other_actor_conflict) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager2.token,
        Some(&archive_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "第二操作者同键不应重放首批次（活跃冲突 409）：{other_actor_conflict}"
    );
    assert_eq!(other_actor_conflict["current_status"], "pending");
    assert_conflict_flat(status, &other_actor_conflict, "pending", json!([]));
    let (status, cancelled) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{arc1_no}/cancel"),
        &fx.archive_manager.token,
        Some(&format!("u213-cancel1-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "取消首批次失败：{cancelled}");
    let (status, arc2) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager2.token,
        Some(&archive_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "释放槽位后第二操作者同键应新建自己的批次：{arc2}"
    );
    let arc2_no = arc2["batch_no"].as_str().expect("batch_no").to_owned();
    assert_ne!(arc1_no, arc2_no);
    let (status, replayed_arc2) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager2.token,
        Some(&archive_key),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "第二操作者重放应 200：{replayed_arc2}"
    );
    assert_eq!(replayed_arc2["batch_no"], arc2_no.as_str());
    // 收尾：取消第二批次，释放活跃槽位。
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{arc2_no}/cancel"),
        &fx.archive_manager2.token,
        Some(&format!("u213-cancel2-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        fx.audit_count("archive.batch_created", "batch_no", &arc1_no)
            .await,
        1
    );
    assert_eq!(
        fx.audit_count("archive.batch_created", "batch_no", &arc2_no)
            .await,
        1
    );
    println!(
        "U213 幂等跨操作者矩阵：发券/页面发布/通知模板/导出/归档五资源均按 actor 隔离且同键异参 409"
    );
}

/// U214：M5 非法迁移矩阵（409 平铺 current_status + allowed_actions，不追加审计）与只追加证据。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL / FILE_STORAGE_DIR）"]
async fn u214_illegal_transition_matrix_flat_409_and_append_only_evidence() {
    let _guard = suite_lock().lock().await;
    let tag = format!("m506d{}", run_suffix());
    let fx = fixture(&tag).await;
    let tiny = short_tag(&tag).to_owned();

    let audit_total = || {
        let pool = fx.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*)::bigint FROM audit_logs")
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };

    // 1) 定向发放批次：撤回两次（第二次 409 current_status=withdrawn）。
    let coupon_id = fx.create_active_coupon("illegal", 500).await;
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor.token,
        Some(&format!("u214-issue-{tag}")),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_id],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "发券失败：{batch}");
    let batch_no = batch["batch_no"].as_str().expect("batch_no").to_owned();
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor.token,
        Some(&format!("u214-withdraw-{tag}")),
        Some(json!({"reason": "验收撤回"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{withdrawn}");
    let before = audit_total().await;
    let (status, duplicate_withdraw) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor.token,
        Some(&format!("u214-withdraw2-{tag}")),
        Some(json!({"reason": "重复撤回"})),
    )
    .await;
    assert_conflict_flat(status, &duplicate_withdraw, "withdrawn", json!([]));
    assert_eq!(audit_total().await, before, "非法重复撤回不得新增审计");
    assert!(
        fx.audit_count("coupon_batch.withdrawn", "batch_no", &batch_no)
            .await
            >= 1,
        "合法撤回应写审计"
    );

    // 2) 微页面：无草稿再发布 / 回滚到 published / 已下线再下线 → 409 平铺。
    let slug = format!("u214-page-{tiny}");
    let (status, page) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator.token,
        None,
        Some(json!({
            "slug": slug,
            "title": "M5-06非法迁移页",
            "components": [{"component_type": "notice", "sort_no": 1, "title": "公告", "config": {"text": "M5-06"}}],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建页面失败：{page}");
    let page_id = page["page_id"].as_i64().expect("page_id");
    let (status, published) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator.token,
        Some(&format!("u214-pub-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{published}");
    let published_version_id: i64 = sqlx::query_scalar(
        "SELECT id FROM page_versions WHERE page_id = $1 AND status = 'published'",
    )
    .bind(page_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读已发布版本");
    let before = audit_total().await;
    let (status, republish) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator.token,
        Some(&format!("u214-pub2-{tag}")),
        None,
    )
    .await;
    assert_conflict_flat(status, &republish, "published", json!([]));
    let (status, rollback_published) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator.token,
        Some(&format!("u214-rb-pub-{tag}")),
        Some(json!({"version_id": published_version_id})),
    )
    .await;
    assert_conflict_flat(status, &rollback_published, "published", json!([]));
    assert_eq!(audit_total().await, before, "非法发布/回滚不得新增审计");
    let (status, offlined) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/offline"),
        &fx.decorator.token,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "下线失败：{offlined}");
    let before = audit_total().await;
    let (status, offline_again) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/offline"),
        &fx.decorator.token,
        None,
        None,
    )
    .await;
    assert_conflict_flat(status, &offline_again, "offline", json!([]));
    assert_eq!(audit_total().await, before, "非法下线不得新增审计");
    let page_audit: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM audit_logs
          WHERE object_type = 'page' AND object_id = $1
            AND action IN ('page.published', 'page.offlined')",
    )
    .bind(page_id)
    .fetch_one(&fx.pool)
    .await
    .expect("查页面审计");
    assert!(page_audit >= 2, "合法发布与下线应写审计：{page_audit}");

    // 3) 运营位 Banner：重复上线 409 current_status=enabled + allowed_actions=["disabled"]。
    let (status, banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator.token,
        None,
        Some(json!({
            "title": format!("M5-06非法迁移Banner{tiny}"),
            "link_type": "none",
            "sort_no": 1,
            "status": "enabled",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建 Banner 失败：{banner}");
    let banner_id = banner["id"].as_i64().expect("banner id");
    let before = audit_total().await;
    let (status, banner_conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/banners/{banner_id}/status"),
        &fx.decorator.token,
        None,
        Some(json!({"status": "enabled"})),
    )
    .await;
    assert_conflict_flat(status, &banner_conflict, "enabled", json!(["disabled"]));
    assert_eq!(
        audit_total().await,
        before,
        "非法 Banner 状态迁移不得新增审计"
    );

    // 4) 报表快照：确认后重复确认 / 已确认期间重建 → 409 current_status=confirmed。
    let report_date: String = sqlx::query_scalar(
        "SELECT to_char(d, 'YYYY-MM-DD')
           FROM generate_series(DATE '2019-01-01',
                                (now() AT TIME ZONE 'Asia/Shanghai')::date - 60,
                                interval '1 day') d
          WHERE NOT EXISTS (
                  SELECT 1 FROM report_snapshots s
                   WHERE s.report_type = 'daily_orders'
                     AND d BETWEEN s.period_start AND s.period_end)
          ORDER BY d DESC
          LIMIT 1",
    )
    .fetch_one(&fx.pool)
    .await
    .expect("选空闲报表业务日");
    let (status, rebuilt) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.ops.token,
        Some(&format!("u214-rb-{tag}")),
        Some(json!({"report_type": "daily_orders", "date_from": report_date, "date_to": report_date})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "重算报表失败：{rebuilt}");
    let snapshot_body = json!({
        "report_type": "daily_orders",
        "period_start": report_date,
        "period_end": report_date,
        "warehouse_id": fx.warehouse_id,
    });
    let (status, snapshot) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.ops.token,
        Some(&format!("u214-snap-{tag}")),
        Some(snapshot_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "确认快照失败：{snapshot}");
    let before = audit_total().await;
    let (status, duplicate_snapshot) = post(
        &fx.router,
        "/api/v1/admin/reports/snapshots",
        &fx.ops.token,
        Some(&format!("u214-snap-dup-{tag}")),
        Some(snapshot_body),
    )
    .await;
    assert_conflict_flat(status, &duplicate_snapshot, "confirmed", json!([]));
    let (status, blocked_rebuild) = post(
        &fx.router,
        "/api/v1/admin/reports/rebuild",
        &fx.ops.token,
        Some(&format!("u214-rb-again-{tag}")),
        Some(json!({"report_type": "daily_orders", "date_from": report_date, "date_to": report_date})),
    )
    .await;
    assert_conflict_flat(status, &blocked_rebuild, "confirmed", json!([]));
    assert_eq!(audit_total().await, before, "非法快照/重建不得新增审计");
    assert!(
        fx.audit_count("report.snapshot_confirmed", "period_start", &report_date)
            .await
            >= 1,
        "合法确认快照应写审计"
    );

    // 5) 导出任务：pending 重试 409 current_status=pending；succeeded 再重试 409。
    let filters = json!({
        "date_from": "2024-01-04",
        "date_to": "2024-01-04",
        "warehouse_id": fx.warehouse_id,
    });
    let (status, job) = post(
        &fx.router,
        "/api/v1/admin/export-jobs",
        &fx.exporter.token,
        Some(&format!("u214-export-{tag}")),
        Some(json!({"export_type": "daily_orders", "filters": filters})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建导出任务失败：{job}");
    let job_no = job["job_no"].as_str().expect("job_no").to_owned();
    let before = audit_total().await;
    let (status, retry_pending) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}/retry"),
        &fx.exporter.token,
        Some(&format!("u214-retry-p-{tag}")),
        None,
    )
    .await;
    assert_conflict_flat(status, &retry_pending, "pending", json!([]));
    assert_eq!(audit_total().await, before, "pending 重试不得新增审计");
    fx.process_exports(&job_no).await;
    let (status, done) = get(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}"),
        &fx.exporter.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(done["status"], "succeeded", "导出任务应成功：{done}");
    let before = audit_total().await;
    let (status, retry_succeeded) = post(
        &fx.router,
        &format!("/api/v1/admin/export-jobs/{job_no}/retry"),
        &fx.exporter.token,
        Some(&format!("u214-retry-s-{tag}")),
        None,
    )
    .await;
    assert_conflict_flat(status, &retry_succeeded, "succeeded", json!([]));
    assert_eq!(audit_total().await, before, "succeeded 重试不得新增审计");
    assert!(
        fx.audit_count("export.succeeded", "job_no", &job_no).await >= 1,
        "合法导出成功应写审计"
    );

    // 6) 归档批次：completed 再取消 409；活跃冲突 409 pending；failed 再取消 409 failed。
    let (status, arc_done_batch) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager.token,
        Some(&format!("u214-arc1-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "建归档批次失败：{arc_done_batch}"
    );
    let arc_done_no = arc_done_batch["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    fx.state
        .archive_center_workflow()
        .run_pending_archive_batches_once(10)
        .await
        .expect("归档 worker");
    let (status, arc_done_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{arc_done_no}"),
        &fx.archive_manager.token,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(arc_done_detail["status"], "completed");
    let before = audit_total().await;
    let (status, cancel_completed) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{arc_done_no}/cancel"),
        &fx.archive_manager.token,
        Some(&format!("u214-cancel-done-{tag}")),
        None,
    )
    .await;
    assert_conflict_flat(status, &cancel_completed, "completed", json!([]));
    assert_eq!(audit_total().await, before, "completed 再取消不得新增审计");
    assert!(
        fx.audit_count("archive.batch_completed", "batch_no", &arc_done_no)
            .await
            >= 1,
        "合法归档完成应写审计"
    );

    let (status, arc_pending) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager.token,
        Some(&format!("u214-arc2-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "建待取消归档批次失败：{arc_pending}"
    );
    let arc_pending_no = arc_pending["batch_no"]
        .as_str()
        .expect("batch_no")
        .to_owned();
    let (status, active_conflict) = post(
        &fx.router,
        "/api/v1/admin/archive-batches",
        &fx.archive_manager.token,
        Some(&format!("u214-arc3-{tag}")),
        Some(json!({"archive_type": "orders"})),
    )
    .await;
    assert_conflict_flat(status, &active_conflict, "pending", json!([]));
    let (status, cancelled) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{arc_pending_no}/cancel"),
        &fx.archive_manager.token,
        Some(&format!("u214-cancel2-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "取消 pending 批次失败：{cancelled}");
    let before = audit_total().await;
    let (status, cancel_failed) = post(
        &fx.router,
        &format!("/api/v1/admin/archive-batches/{arc_pending_no}/cancel"),
        &fx.archive_manager.token,
        Some(&format!("u214-cancel3-{tag}")),
        None,
    )
    .await;
    assert_conflict_flat(status, &cancel_failed, "failed", json!([]));
    assert_eq!(audit_total().await, before, "failed 再取消不得新增审计");
    assert!(
        fx.audit_count("archive.batch_cancelled", "batch_no", &arc_pending_no)
            .await
            >= 1,
        "合法手工取消应写审计"
    );

    println!(
        "U214 非法迁移矩阵：券批次/微页面/Banner/报表快照与重建/导出任务/归档批次均 409 平铺且不追加审计"
    );
}
