//! V2-B-05 常购清单 + V2-B-06 装修商品网格批量解析（真库）。
//!
//! 运行方式（CI sqlx job 注入并以 `--include-ignored` 运行）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test v2_b_05_06_backend -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式 panic（不得静默跳过）。
//!
//! 覆盖：
//! 1) V2-B-05 `GET /customers/me/frequent-products`：仅客户本人（匿名 401、员工 403、
//!    跨客户隔离）、近 365 天有效订单按 `sku_unit_id` 聚合、状态/时间窗过滤、排序与分页、
//!    空态、下架/停售/停用单位/非可售单位过滤、价格不可见置空；
//! 2) V2-B-06 `GET /products?ids=`：逗号分隔去重保序、上限 100 与非法参数 422、
//!    固定只返回上架商品、忽略 category/keyword/page、游客不返回价格且无库存字段、
//!    审核通过客户返回价格；装修公开页 `/pages/{slug}` 仍只回 `config`/`ref_ids`，
//!    不返回商品价格/库存字段（匿名 401、员工 403）。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

#[path = "support/unique_mobile.rs"]
mod unique_mobile;

use unique_mobile::unique_mobile;

const PASSWORD: &str = "V2B-pass";

fn database_url() -> String {
    match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("必须设置 B2B_TEST_DATABASE_URL；无库时测试不得静默通过"),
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
    let response = router.clone().oneshot(request).await.expect("路由可用");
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

async fn get(router: &Router, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::GET, uri, token, None, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, token, key, body).await
}

async fn fixture() -> (PgPool, Router) {
    let url = database_url();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .try_init();
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));
    let state = b2b_app::AppState::new(
        Some(adapter),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    (pool, b2b_app::build_router(state))
}

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("V2B-group-{tag}-{suffix}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("v2b_{tag}_{suffix}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("v2b_staff_{tag}_{suffix}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("V2BST{tag}{suffix}"))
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
    let (status, body) = post(
        router,
        "/api/v1/auth/staff/login",
        None,
        None,
        Some(json!({"login_name": login_name, "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "后台登录失败：{body}");
    body["token"].as_str().expect("token").to_owned()
}

struct CustomerFixture {
    customer_id: i64,
    user_id: i64,
    token: String,
}

async fn seed_customer(pool: &PgPool, tag: &str, suffix: &str, status: &str) -> CustomerFixture {
    let phone = unique_mobile("138");
    let token = format!("v2b-customer-{tag}-{suffix}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("v2b_customer_{tag}_{suffix}"))
            .bind(&phone)
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("V2BKH{tag}{suffix}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, company_name, contact_name, phone, status,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, '联系人', $3, $4::text, true, true,
                 CASE WHEN $4::text = 'approved' THEN now() ELSE NULL END)
         RETURNING id",
    )
    .bind(identity_id)
    .bind(format!("V2B 客户{tag}{suffix}"))
    .bind(&phone)
    .bind(status)
    .fetch_one(pool)
    .await
    .expect("种客户");
    sqlx::query(
        "INSERT INTO sessions (user_id, token_hash, channel, active_identity_id,
                               auth_version, expires_at)
         VALUES ($1, $2, 'mini', $3, 1, now() + interval '1 day')",
    )
    .bind(user_id)
    .bind(session_token_hash(&token))
    .bind(identity_id)
    .execute(pool)
    .await
    .expect("种客户会话");
    CustomerFixture {
        customer_id,
        user_id,
        token,
    }
}

async fn seed_warehouse(pool: &PgPool, tag: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default)
         VALUES ($1, $2, false) RETURNING id",
    )
    .bind(format!("V2BW{tag}"))
    .bind(format!("V2B 仓{tag}"))
    .fetch_one(pool)
    .await
    .expect("种仓库")
}

struct SeedProduct {
    product_id: i64,
    sku_id: i64,
    unit_id: i64,
    unit_name: String,
}

#[allow(clippy::too_many_arguments)]
async fn seed_product(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    product_status: &str,
    sku_status: &str,
    unit_status: &str,
    sellable: bool,
    base_price_cent: i64,
    image_keys: Vec<String>,
) -> SeedProduct {
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("V2B 分类{tag}{suffix}"))
            .fetch_one(pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status, image_keys, detail_html)
         VALUES ($1, $2, $3, $4, $5, '<p>V2B 详情</p>') RETURNING id",
    )
    .bind(format!("V2BP{tag}{suffix}"))
    .bind(format!("V2B 商品{tag}{suffix}"))
    .bind(category_id)
    .bind(product_status)
    .bind(&image_keys)
    .fetch_one(pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, status)
         VALUES ($1, $2, '500ml×12', '瓶', $3) RETURNING id",
    )
    .bind(product_id)
    .bind(format!("V2BS{tag}{suffix}"))
    .bind(sku_status)
    .fetch_one(pool)
    .await
    .expect("种规格");
    let unit_name = "箱".to_owned();
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units
           (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
         VALUES ($1, $2, 12, $3, 1, $4, $5) RETURNING id",
    )
    .bind(sku_id)
    .bind(&unit_name)
    .bind(base_price_cent)
    .bind(sellable)
    .bind(unit_status)
    .fetch_one(pool)
    .await
    .expect("种销售单位");
    SeedProduct {
        product_id,
        sku_id,
        unit_id,
        unit_name,
    }
}

struct OrderLine<'a> {
    product: &'a SeedProduct,
    qty: i64,
    unit_price_cent: i64,
}

#[allow(clippy::too_many_arguments)]
async fn seed_order(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    customer: &CustomerFixture,
    warehouse_id: i64,
    status: &str,
    placed_at: DateTime<Utc>,
    lines: &[OrderLine<'_>],
) -> i64 {
    let goods_amount: i64 = lines
        .iter()
        .map(|line| line.qty * line.unit_price_cent)
        .sum();
    let quote_id: i64 = sqlx::query_scalar(
        "INSERT INTO quotes
           (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
         VALUES ($1, 'self', $2, $3, $3, now() + interval '1 day') RETURNING id",
    )
    .bind(customer.customer_id)
    .bind(warehouse_id)
    .bind(goods_amount)
    .fetch_one(pool)
    .await
    .expect("种报价");
    let order_id: i64 = sqlx::query_scalar(
        "INSERT INTO orders
           (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
            payment_method, status, goods_amount_cent, payable_cent, paid_cent,
            receiver, receiver_phone, receiver_address, placed_at)
         VALUES ($1, $2, $3, $4, 'self', $5, 'cod', $6, $7, $7, 0,
                 '联系人', '13800000000', '上海市浦东新区 V2B 路 1 号', $8)
         RETURNING id",
    )
    .bind(format!("V2B{tag}{suffix}"))
    .bind(quote_id)
    .bind(customer.customer_id)
    .bind(customer.user_id)
    .bind(warehouse_id)
    .bind(status)
    .bind(goods_amount)
    .bind(placed_at)
    .fetch_one(pool)
    .await
    .expect("种订单");
    for line in lines {
        let line_amount = line.qty * line.unit_price_cent;
        sqlx::query(
            "INSERT INTO order_items
               (order_id, sku_id, sku_unit_id, product_name, spec_text, unit_name,
                factor_to_base, qty, base_qty, unit_price_cent, price_source,
                line_amount_cent, net_amount_cent, delivery_fee_cent)
             VALUES ($1, $2, $3, $4, '500ml×12', $5, 12, $6, $7, $8, 'base', $9, $9, 0)",
        )
        .bind(order_id)
        .bind(line.product.sku_id)
        .bind(line.product.unit_id)
        .bind(format!("V2B 商品快照{}", line.product.product_id))
        .bind(&line.product.unit_name)
        .bind(line.qty)
        .bind(line.qty * 12)
        .bind(line.unit_price_cent)
        .bind(line_amount)
        .execute(pool)
        .await
        .expect("种订单行");
    }
    order_id
}

fn encode_query(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn frequent_products_aggregation_identity_filter_and_pagination() {
    let tag = run_suffix();
    let (pool, router) = fixture().await;
    let warehouse_id = seed_warehouse(&pool, &tag).await;

    let customer_a = seed_customer(&pool, &tag, "a", "approved").await;
    let customer_b = seed_customer(&pool, &tag, "b", "approved").await;
    let customer_pending = seed_customer(&pool, &tag, "p", "pending").await;
    let customer_empty = seed_customer(&pool, &tag, "e", "approved").await;
    let staff_login_name = add_staff(&pool, &tag, "staff", vec![]).await;
    let staff_token = staff_login(&router, &staff_login_name).await;

    let p1 = seed_product(
        &pool,
        &tag,
        "p1",
        "on",
        "on",
        "on",
        true,
        1000,
        vec!["v2b-cover-p1".to_owned()],
    )
    .await;
    let p2 = seed_product(&pool, &tag, "p2", "on", "on", "on", true, 500, vec![]).await;
    let p_off = seed_product(&pool, &tag, "off", "off", "on", "on", true, 800, vec![]).await;
    let p_sku_off = seed_product(&pool, &tag, "soff", "on", "off", "on", true, 800, vec![]).await;
    let p_unit_off = seed_product(&pool, &tag, "uoff", "on", "on", "off", true, 800, vec![]).await;
    let p_unsellable = seed_product(&pool, &tag, "ns", "on", "on", "on", false, 800, vec![]).await;

    let now = Utc::now();
    // 有效订单：p1 箱两单（最近单价 4900）、p1 瓶一单（另一单位分行）、p2 两单（最近单价 1200）。
    seed_order(
        &pool,
        &tag,
        "o1",
        &customer_a,
        warehouse_id,
        "completed",
        now - ChronoDuration::days(10),
        &[
            OrderLine {
                product: &p1,
                qty: 2,
                unit_price_cent: 4800,
            },
            OrderLine {
                product: &p2,
                qty: 5,
                unit_price_cent: 1000,
            },
        ],
    )
    .await;
    seed_order(
        &pool,
        &tag,
        "o2",
        &customer_a,
        warehouse_id,
        "delivering",
        now - ChronoDuration::days(5),
        &[OrderLine {
            product: &p1,
            qty: 3,
            unit_price_cent: 4900,
        }],
    )
    .await;
    // 同一商品另一销售单位（不同 sku_unit_id）单独成行：用 p1 规格的第二个单位。
    let p1_other_unit: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units
           (sku_id, unit_name, factor_to_base, base_price_cent, min_order_qty, sellable, status)
         VALUES ($1, '瓶', 1, 500, 2, true, 'on') RETURNING id",
    )
    .bind(p1.sku_id)
    .fetch_one(&pool)
    .await
    .expect("种瓶单位");
    let p1_bottle = SeedProduct {
        product_id: p1.product_id,
        sku_id: p1.sku_id,
        unit_id: p1_other_unit,
        unit_name: "瓶".to_owned(),
    };
    seed_order(
        &pool,
        &tag,
        "o3",
        &customer_a,
        warehouse_id,
        "pending_print",
        now - ChronoDuration::days(5),
        &[OrderLine {
            product: &p1_bottle,
            qty: 1,
            unit_price_cent: 500,
        }],
    )
    .await;
    seed_order(
        &pool,
        &tag,
        "o4",
        &customer_a,
        warehouse_id,
        "completed",
        now - ChronoDuration::days(4),
        &[OrderLine {
            product: &p2,
            qty: 1,
            unit_price_cent: 1200,
        }],
    )
    .await;
    // 无效状态与超时间窗：不得计入。
    for (suffix, status, days_ago) in [
        ("o5", "pending_payment", 2),
        ("o6", "cancelled", 1),
        ("o7", "closed", 1),
        ("o8", "completed", 400),
    ] {
        seed_order(
            &pool,
            &tag,
            suffix,
            &customer_a,
            warehouse_id,
            status,
            now - ChronoDuration::days(days_ago),
            &[OrderLine {
                product: &p2,
                qty: 100,
                unit_price_cent: 999,
            }],
        )
        .await;
    }
    // 下架商品 / 停售规格 / 停用单位 / 非可售单位：不得返回。
    seed_order(
        &pool,
        &tag,
        "o9",
        &customer_a,
        warehouse_id,
        "completed",
        now - ChronoDuration::days(3),
        &[
            OrderLine {
                product: &p_off,
                qty: 2,
                unit_price_cent: 800,
            },
            OrderLine {
                product: &p_sku_off,
                qty: 2,
                unit_price_cent: 800,
            },
            OrderLine {
                product: &p_unit_off,
                qty: 2,
                unit_price_cent: 800,
            },
            OrderLine {
                product: &p_unsellable,
                qty: 2,
                unit_price_cent: 800,
            },
        ],
    )
    .await;
    // 其他客户订单不得串入。
    seed_order(
        &pool,
        &tag,
        "ob",
        &customer_b,
        warehouse_id,
        "completed",
        now - ChronoDuration::days(2),
        &[OrderLine {
            product: &p2,
            qty: 99,
            unit_price_cent: 111,
        }],
    )
    .await;
    // 待审核客户：可调用但价格不可见（last_unit_price_cent=null）。
    seed_order(
        &pool,
        &tag,
        "op",
        &customer_pending,
        warehouse_id,
        "completed",
        now - ChronoDuration::days(2),
        &[OrderLine {
            product: &p1,
            qty: 1,
            unit_price_cent: 777,
        }],
    )
    .await;

    // 匿名 401；员工 403；客户本人可读。
    let (status, _) = get(&router, "/api/v1/customers/me/frequent-products", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(
        &router,
        "/api/v1/customers/me/frequent-products",
        Some(&staff_token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "员工/非客户身份不得读取客户常购"
    );

    let (status, body) = get(
        &router,
        "/api/v1/customers/me/frequent-products",
        Some(&customer_a.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "常购清单失败：{body}");
    assert_eq!(body["window_days"], 365);
    assert_eq!(body["page"]["page"], 1);
    assert_eq!(body["page"]["total"], 3, "仅 3 个可售聚合项：{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 3, "分页默认返回全部 3 项：{body}");
    // 排序：order_count DESC → total_qty DESC → last_ordered_at DESC。
    assert_eq!(items[0]["product_id"], p2.product_id, "{body}");
    assert_eq!(items[0]["sku_unit_id"], p2.unit_id);
    assert_eq!(items[0]["order_count"], 2);
    assert_eq!(items[0]["total_qty"], 6);
    assert_eq!(items[0]["last_unit_price_cent"], 1200);
    assert!(items[0]["cover_key"].is_null());
    assert_eq!(items[0]["unit_name"], "箱");
    assert_eq!(items[0]["spec_text"], "500ml×12");
    assert_eq!(items[0]["min_order_qty"], 1);

    assert_eq!(items[1]["product_id"], p1.product_id, "{body}");
    assert_eq!(items[1]["sku_unit_id"], p1.unit_id);
    assert_eq!(items[1]["order_count"], 2);
    assert_eq!(items[1]["total_qty"], 5);
    assert_eq!(items[1]["last_unit_price_cent"], 4900);
    assert_eq!(items[1]["cover_key"], "v2b-cover-p1");

    assert_eq!(items[2]["product_id"], p1.product_id, "{body}");
    assert_eq!(items[2]["sku_unit_id"], p1_other_unit);
    assert_eq!(items[2]["order_count"], 1);
    assert_eq!(items[2]["total_qty"], 1);
    assert_eq!(items[2]["last_unit_price_cent"], 500);
    assert_eq!(items[2]["unit_name"], "瓶");
    // 下架/停售/停用/非可售项全部被过滤。
    for item in items {
        for excluded in [
            p_off.product_id,
            p_sku_off.product_id,
            p_unit_off.product_id,
            p_unsellable.product_id,
        ] {
            assert_ne!(item["product_id"], excluded, "不可售项不应出现：{item}");
        }
    }

    // 分页：page_size=2 → 第 1 页 2 条、第 2 页 1 条、第 3 页空页但 total 不变。
    let (status, page1) = get(
        &router,
        "/api/v1/customers/me/frequent-products?page=1&page_size=2",
        Some(&customer_a.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page1}");
    assert_eq!(page1["items"].as_array().unwrap().len(), 2);
    assert_eq!(page1["page"]["page_size"], 2);
    assert_eq!(page1["page"]["total"], 3);
    let (status, page2) = get(
        &router,
        "/api/v1/customers/me/frequent-products?page=2&page_size=2",
        Some(&customer_a.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        page2["items"][0]["sku_unit_id"], p1_other_unit,
        "第 2 页为排序末项"
    );
    let (status, page3) = get(
        &router,
        "/api/v1/customers/me/frequent-products?page=3&page_size=2",
        Some(&customer_a.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page3}");
    assert_eq!(page3["items"].as_array().unwrap().len(), 0);
    assert_eq!(page3["page"]["total"], 3, "空页 total 仍为命中总数");

    // 越界分页归一化：page=0、page_size=1000 → page=1、page_size=50。
    let (status, normalized) = get(
        &router,
        "/api/v1/customers/me/frequent-products?page=0&page_size=1000",
        Some(&customer_a.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{normalized}");
    assert_eq!(normalized["page"]["page"], 1);
    assert_eq!(normalized["page"]["page_size"], 50);

    // 跨客户隔离：B 只看到自己那一单（total_qty=99），看不到 A 的订单。
    let (status, body_b) = get(
        &router,
        "/api/v1/customers/me/frequent-products",
        Some(&customer_b.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body_b}");
    assert_eq!(body_b["page"]["total"], 1);
    assert_eq!(body_b["items"][0]["product_id"], p2.product_id);
    assert_eq!(body_b["items"][0]["order_count"], 1);
    assert_eq!(body_b["items"][0]["total_qty"], 99);
    assert_eq!(body_b["items"][0]["last_unit_price_cent"], 111);

    // 空态：无订单客户返回空数组、total=0。
    let (status, empty) = get(
        &router,
        "/api/v1/customers/me/frequent-products",
        Some(&customer_empty.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["page"]["total"], 0);
    assert_eq!(empty["window_days"], 365);

    // 价格不可见（待审核）：last_unit_price_cent 置空，其余字段仍返回。
    let (status, pending_body) = get(
        &router,
        "/api/v1/customers/me/frequent-products",
        Some(&customer_pending.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pending_body}");
    assert_eq!(pending_body["items"].as_array().unwrap().len(), 1);
    assert!(
        pending_body["items"][0]["last_unit_price_cent"].is_null(),
        "价格不可见时最近成交价必须为 null：{pending_body}"
    );
    assert_eq!(pending_body["items"][0]["order_count"], 1);
}

#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）；CI 以 --include-ignored 显式运行"]
async fn product_ids_batch_and_decoration_page_do_not_leak_price_or_stock() {
    let tag = run_suffix();
    let (pool, router) = fixture().await;

    let customer = seed_customer(&pool, &tag, "c", "approved").await;
    let decorator_login = add_staff(
        &pool,
        &tag,
        "decorate",
        vec!["marketing.decorate".to_owned()],
    )
    .await;
    let decorator_token = staff_login(&router, &decorator_login).await;

    let p1 = seed_product(
        &pool,
        &tag,
        "g1",
        "on",
        "on",
        "on",
        true,
        1000,
        vec!["v2b-grid-cover".to_owned()],
    )
    .await;
    let p2 = seed_product(&pool, &tag, "g2", "on", "on", "on", true, 500, vec![]).await;
    let p_off = seed_product(&pool, &tag, "goff", "off", "on", "on", true, 800, vec![]).await;
    let p_draft = seed_product(
        &pool,
        &tag,
        "gdraft",
        "draft",
        "on",
        "on",
        true,
        800,
        vec![],
    )
    .await;

    // 游客：ids 去重保序 + 固定只返回上架商品 + 不返回价格与库存字段。
    let ids = format!(
        "{},{},{},{},999999999,{}",
        p2.product_id, p1.product_id, p_off.product_id, p_draft.product_id, p2.product_id
    );
    let (status, guest) = get(&router, &format!("/api/v1/products?ids={ids}"), None).await;
    assert_eq!(status, StatusCode::OK, "ids 批量查询失败：{guest}");
    let items = guest["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "下架/草稿/不存在/重复应省略：{guest}");
    assert_eq!(items[0]["product_id"], p2.product_id, "按传入顺序返回");
    assert_eq!(items[1]["product_id"], p1.product_id);
    assert_eq!(guest["page"]["page"], 1);
    assert_eq!(guest["page"]["page_size"], 5, "page_size=去重后 ids 数");
    assert_eq!(guest["page"]["total"], 2);
    for item in items {
        assert!(
            item.get("price_range_cent").is_none() || item["price_range_cent"].is_null(),
            "游客不得返回价格：{item}"
        );
        assert!(
            item.get("stock_available").is_none(),
            "商品摘要不得返回库存字段：{item}"
        );
        assert!(
            item.get("skus").is_none(),
            "商品摘要不得返回规格库存明细：{item}"
        );
        assert_eq!(item["spec_text"], "500ml×12");
        assert_eq!(item["can_add_to_cart"], true);
    }
    assert_eq!(items[1]["cover_url"], "v2b-grid-cover");

    // 审核通过客户：返回价格区间（客户价/基础价），仍无库存字段。
    let member_ids = format!("{},{}", p2.product_id, p1.product_id);
    let (status, member) = get(
        &router,
        &format!("/api/v1/products?ids={member_ids}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "客户 ids 查询失败：{member}");
    let member_items = member["items"].as_array().expect("items");
    assert_eq!(member_items.len(), 2);
    assert_eq!(member_items[0]["price_range_cent"]["min"], 500);
    assert_eq!(member_items[0]["price_range_cent"]["max"], 500);
    assert_eq!(member_items[1]["price_range_cent"]["min"], 1000);
    assert_eq!(member_items[1]["price_range_cent"]["max"], 1000);
    for item in member_items {
        assert!(item.get("stock_available").is_none(), "{item}");
    }

    // ids 模式忽略 category_id/keyword/page/page_size。
    let (status, ignored) = get(
        &router,
        &format!(
            "/api/v1/products?ids={}&keyword=no-such-keyword&category_id=999999&page=9&page_size=1",
            p1.product_id
        ),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ignored}");
    assert_eq!(ignored["items"].as_array().unwrap().len(), 1);
    assert_eq!(ignored["page"]["page"], 1);
    assert_eq!(ignored["page"]["page_size"], 1);

    // 全部下架/不存在：items 空数组（供前端显示占位）。
    let (status, all_off) = get(
        &router,
        &format!(
            "/api/v1/products?ids={},{}",
            p_off.product_id, p_draft.product_id
        ),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{all_off}");
    assert_eq!(all_off["items"], json!([]));
    assert_eq!(all_off["page"]["total"], 0);

    // 非法 ids：空/非数字/非正整数/超过 100 个 → 422 VALIDATION_FAILED + field=ids。
    for (query, label) in [
        ("ids=".to_owned(), "空"),
        ("ids=abc".to_owned(), "非数字"),
        ("ids=0".to_owned(), "非正整数"),
        ("ids=1,,2".to_owned(), "空段"),
    ] {
        let (status, body) = get(
            &router,
            &format!("/api/v1/products?{query}"),
            Some(&customer.token),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "ids {label} 应 422：{body}"
        );
        assert_eq!(body["code"], "VALIDATION_FAILED", "{body}");
        assert_eq!(body["details"][0]["field"], "ids", "{body}");
    }
    let too_many: String = (1..=101)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let (status, body) = get(
        &router,
        &format!("/api/v1/products?ids={too_many}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "ids");

    // 装修公开页：发布含 product_grid 的微页面，仍只回 config/ref_ids（不泄露价格/库存）。
    let slug = format!("v2b-grid-{tag}");
    let (status, page) = post(
        &router,
        "/api/v1/admin/pages",
        Some(&decorator_token),
        None,
        Some(json!({
            "slug": slug,
            "title": "精选专题",
            "components": [{
                "component_type": "product_grid",
                "sort_no": 1,
                "title": "精选商品",
                "config": {"columns": 2},
                "ref_ids": [p1.product_id, p2.product_id],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "建页失败：{page}");
    let page_id = page["page_id"].as_i64().expect("page_id");
    let (status, published) = post(
        &router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        Some(&decorator_token),
        Some(&format!("v2b-pub-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{published}");

    // 匿名 401、员工 403（公开页仅客户会话可读）。
    let (status, _) = get(&router, &format!("/api/v1/pages/{slug}"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(
        &router,
        &format!("/api/v1/pages/{slug}"),
        Some(&decorator_token),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, page_body) = get(
        &router,
        &format!("/api/v1/pages/{slug}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "读取已发布页失败：{page_body}");
    let component = &page_body["components"][0];
    assert_eq!(component["component_type"], "product_grid");
    assert_eq!(component["config"], json!({"columns": 2}));
    assert_eq!(component["ref_ids"], json!([p1.product_id, p2.product_id]));
    // 公开页组件不得携带商品价格/库存字段（价格需再经 /products?ids= 按会话脱敏获取）。
    for forbidden in [
        "products",
        "price_cent",
        "price_range_cent",
        "stock_available",
    ] {
        assert!(
            component.get(forbidden).is_none(),
            "公开页组件不得返回 {forbidden}：{component}"
        );
    }
    // 小程序解析 ref_ids 的批量接口按传入顺序返回商品卡（客户可见价）。
    let ref_ids = component["ref_ids"]
        .as_array()
        .expect("ref_ids")
        .iter()
        .map(|value| value.as_i64().expect("id"))
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let (status, resolved) = get(
        &router,
        &format!("/api/v1/products?ids={ref_ids}"),
        Some(&customer.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "解析 ref_ids 失败：{resolved}");
    let resolved_items = resolved["items"].as_array().expect("items");
    assert_eq!(resolved_items.len(), 2);
    assert_eq!(resolved_items[0]["product_id"], p1.product_id);
    assert_eq!(resolved_items[1]["product_id"], p2.product_id);
    assert!(resolved_items[0]["price_range_cent"].is_object());

    // 编码后的关键词参数同样不影响 ids 模式（验证 query 编码路径）。
    let encoded = encode_query(&format!("{},{}", p1.product_id, p2.product_id));
    let (status, encoded_body) = get(
        &router,
        &format!(
            "/api/v1/products?ids={encoded}&keyword={}",
            encode_query("不存在")
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{encoded_body}");
    assert_eq!(encoded_body["items"].as_array().unwrap().len(), 2);
}
