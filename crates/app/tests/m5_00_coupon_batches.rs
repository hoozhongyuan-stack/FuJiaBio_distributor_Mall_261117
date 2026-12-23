//! M5-00 定向发放批次（真实数据库，U191–U196）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:local_login@127.0.0.1:5432/b2b_dev' \
//!   cargo test -p b2b-app --test m5_00_coupon_batches -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::{hash_password, session_token_hash};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::task::JoinSet;
use tower::ServiceExt;

const PASSWORD: &str = "M5-00-pass";

struct Fixture {
    tag: String,
    db_url: String,
    pool: PgPool,
    router: Router,
    level_a: i64,
    level_b: i64,
    group_a: String,
    customer_a: i64,
    customer_b: i64,
    customer_c: i64,
    customer_d: i64,
    customer_e: i64,
    token_a: String,
    token_b: String,
    token_c: String,
    warehouse_id: i64,
    unit_id: i64,
    address_a: i64,
    address_b: i64,
    editor: String,
    editor2: String,
    viewer: String,
    no_perm: String,
}

/// 支付开关夹具守卫（P3-3）：首个夹具保存原值并置 true，最后一个夹具释放时恢复原值。
struct ShopSettingsState {
    active: usize,
    original: Option<(bool, bool)>,
}

fn shop_state() -> &'static Mutex<ShopSettingsState> {
    static STATE: OnceLock<Mutex<ShopSettingsState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(ShopSettingsState {
            active: 0,
            original: None,
        })
    })
}

fn shop_setup_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn restore_shop_settings_blocking(url: &str, cod: bool, online: bool) {
    let url = url.to_owned();
    let _ = std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        rt.block_on(async move {
            if let Ok(pool) = PgPool::connect(&url).await {
                let _ = sqlx::query(
                    "UPDATE shop_settings SET cod_enabled = $1, online_pay_enabled = $2 WHERE id = 1",
                )
                .bind(cod)
                .bind(online)
                .execute(&pool)
                .await;
                pool.close().await;
            }
        });
    })
    .join();
}

async fn enable_shop_payment(pool: &PgPool) {
    let _setup = shop_setup_lock().lock().await;
    {
        let mut state = shop_state().lock().expect("支付开关守卫锁");
        if state.active > 0 {
            state.active += 1;
            return;
        }
    }
    let original: (bool, bool) =
        sqlx::query_as("SELECT cod_enabled, online_pay_enabled FROM shop_settings WHERE id = 1")
            .fetch_one(pool)
            .await
            .expect("读取店铺支付开关原值");
    sqlx::query(
        "UPDATE shop_settings SET cod_enabled = true, online_pay_enabled = true WHERE id = 1",
    )
    .execute(pool)
    .await
    .expect("开通支付方式");
    let mut state = shop_state().lock().expect("支付开关守卫锁");
    state.original = Some(original);
    state.active += 1;
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let url = self.db_url.clone();
        let _ = std::thread::spawn(move || {
            // 与 enable_shop_payment 同一把锁，且覆盖到原值回写完成：避免「计数归零 → 另一用例
            // 重新开通 → 旧 Drop 晚到回写把 online 关掉」的竞态。
            let _setup = shop_setup_lock().blocking_lock();
            let restore = {
                let mut state = shop_state().lock().expect("支付开关守卫锁");
                state.active = state.active.saturating_sub(1);
                if state.active == 0 {
                    state.original.take()
                } else {
                    None
                }
            };
            if let Some((cod, online)) = restore {
                restore_shop_settings_blocking(&url, cod, online);
            }
        })
        .join();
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
    send(router, request).await
}

async fn get(router: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    call(router, Method::GET, uri, token, None, None).await
}

async fn post(
    router: &Router,
    uri: &str,
    token: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(router, Method::POST, uri, token, key, body).await
}

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("M5-00-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_00_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_00_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST11{suffix}{tag}"))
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

async fn seed_customer(
    pool: &PgPool,
    tag: &str,
    suffix: &str,
    status: &str,
    level_id: Option<i64>,
    group_name: &str,
) -> (i64, String) {
    let token = format!("m5-00-{tag}-{suffix}");
    let user_id: i64 =
        sqlx::query_scalar("INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id")
            .bind(format!("m5_00_customer_{tag}_{suffix}"))
            .bind(format!("136{tag}{suffix}"))
            .fetch_one(pool)
            .await
            .expect("种客户用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'customer', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5KH{suffix}{tag}"))
    .fetch_one(pool)
    .await
    .expect("种客户身份");
    let customer_id: i64 = sqlx::query_scalar(
        "INSERT INTO customers
           (identity_id, level_id, company_name, phone, status, group_name,
            cod_enabled, online_pay_enabled, approved_at)
         VALUES ($1, $2, $3, $4, $5, $6, true, true,
                 CASE WHEN $5 = 'approved' THEN now() ELSE NULL END)
         RETURNING id",
    )
    .bind(identity_id)
    .bind(level_id)
    .bind(format!("M5 定向客户{suffix}{tag}"))
    .bind(format!("136{tag}{suffix}"))
    .bind(status)
    .bind(group_name)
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

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_00_coupon_batches 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    // 开通店铺在线支付/COD，供定向券真实下单核销；原值由 Fixture::drop 在最后释放时恢复。
    enable_shop_payment(&pool).await;

    // 真实下单用最小目录：仓库 + 分类/商品/规格/单位（1 盒 = 1 基础单位，单价 10.00 元）+ 库存。
    let warehouse_id: i64 = sqlx::query_scalar(
        "INSERT INTO warehouses (code, name, is_default) VALUES ($1, 'M5 定向仓', false) RETURNING id",
    )
    .bind(format!("M5W{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种仓库");
    let category_id: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M5分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种分类");
    let product_id: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5 定向测试品', $2, 'on') RETURNING id",
    )
    .bind(format!("M5P{tag}"))
    .bind(category_id)
    .fetch_one(&pool)
    .await
    .expect("种商品");
    let sku_id: i64 = sqlx::query_scalar(
        "INSERT INTO skus (product_id, code, spec_text, base_unit, weight_kg, status)
         VALUES ($1, $2, '500ml', '瓶', 0.5, 'on') RETURNING id",
    )
    .bind(product_id)
    .bind(format!("M5S{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种规格");
    let unit_id: i64 = sqlx::query_scalar(
        "INSERT INTO sku_units (sku_id, unit_name, factor_to_base, base_price_cent, sellable)
         VALUES ($1, '盒', 1, 1000, true) RETURNING id",
    )
    .bind(sku_id)
    .fetch_one(&pool)
    .await
    .expect("种单位");
    sqlx::query(
        "INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value)
         VALUES ($1, $2, 1000, 0, 1000)",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种库存");
    sqlx::query(
        "INSERT INTO stock_movements
           (warehouse_id, sku_id, kind, qty_delta, amount_delta, ref_type)
         VALUES ($1, $2, 'opening', 1000, 1000, 'opening_import_row_seed')",
    )
    .bind(warehouse_id)
    .bind(sku_id)
    .execute(&pool)
    .await
    .expect("种期初流水");

    let level_a: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5等级A{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种等级 A");
    let level_b: i64 = sqlx::query_scalar(
        "INSERT INTO customer_levels (name, discount_bps) VALUES ($1, 1000) RETURNING id",
    )
    .bind(format!("M5等级B{tag}"))
    .fetch_one(&pool)
    .await
    .expect("种等级 B");
    let group_a = format!("M5分组A{tag}");
    let group_b = format!("M5分组B{tag}");

    let (customer_a, token_a) =
        seed_customer(&pool, tag, "a", "approved", Some(level_a), &group_a).await;
    let (customer_b, token_b) =
        seed_customer(&pool, tag, "b", "approved", Some(level_a), &group_a).await;
    let (customer_c, token_c) =
        seed_customer(&pool, tag, "c", "approved", Some(level_b), &group_b).await;
    let (customer_d, _) = seed_customer(&pool, tag, "d", "pending", Some(level_a), &group_a).await;
    let (customer_e, _) = seed_customer(&pool, tag, "e", "approved", Some(level_b), &group_b).await;
    let address_a: i64 = sqlx::query_scalar(
        "INSERT INTO customer_addresses
           (customer_id, receiver, phone, province, city, district, detail, is_default)
         VALUES ($1, '甲收货人', $2, '上海市', '上海市', '浦东新区', 'M5 路 1 号', true)
         RETURNING id",
    )
    .bind(customer_a)
    .bind(format!("136{tag}a"))
    .fetch_one(&pool)
    .await
    .expect("种地址 A");
    let address_b: i64 = sqlx::query_scalar(
        "INSERT INTO customer_addresses
           (customer_id, receiver, phone, province, city, district, detail, is_default)
         VALUES ($1, '乙收货人', $2, '上海市', '上海市', '浦东新区', 'M5 路 2 号', true)
         RETURNING id",
    )
    .bind(customer_b)
    .bind(format!("136{tag}b"))
    .fetch_one(&pool)
    .await
    .expect("种地址 B");

    let editor_login = add_staff(
        &pool,
        tag,
        "editor",
        vec![
            "marketing.view".to_owned(),
            "marketing.edit".to_owned(),
            "order.view".to_owned(),
        ],
    )
    .await;
    let editor2_login = add_staff(
        &pool,
        tag,
        "editor2",
        vec!["marketing.view".to_owned(), "marketing.edit".to_owned()],
    )
    .await;
    let viewer_login = add_staff(&pool, tag, "viewer", vec!["marketing.view".to_owned()]).await;
    let no_perm_login = add_staff(&pool, tag, "none", vec!["order.view".to_owned()]).await;

    let state = b2b_app::AppState::new(
        Some(Arc::clone(&adapter)),
        Duration::from_millis(500),
        ShopTimeZone::default_cn(),
        b2b_app::config::Environment::Development,
    );
    let router = b2b_app::build_router(state);
    let editor = staff_login(&router, &editor_login).await;
    let editor2 = staff_login(&router, &editor2_login).await;
    let viewer = staff_login(&router, &viewer_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;

    Fixture {
        tag: tag.to_owned(),
        db_url: url.clone(),
        pool,
        router,
        level_a,
        level_b,
        group_a,
        customer_a,
        customer_b,
        customer_c,
        customer_d,
        customer_e,
        token_a,
        token_b,
        token_c,
        warehouse_id,
        unit_id,
        address_a,
        address_b,
        editor,
        editor2,
        viewer,
        no_perm,
    }
}

impl Fixture {
    async fn create_coupon(
        &self,
        suffix: &str,
        total_qty: i64,
        per_user_limit: i64,
        level_ids: Vec<i64>,
    ) -> Value {
        let now = Utc::now();
        let (status, created) = post(
            &self.router,
            "/api/v1/admin/coupons",
            &self.editor,
            None,
            Some(json!({
                "name": format!("M5定向券{}{suffix}", self.tag),
                "kind": "no_threshold",
                "face_cent": 1000,
                "threshold_cent": 0,
                "total_qty": total_qty,
                "per_user_limit": per_user_limit,
                "valid_from": (now - chrono::Duration::hours(1)).to_rfc3339(),
                "valid_to": (now + chrono::Duration::days(10)).to_rfc3339(),
                "level_ids": level_ids,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "建券配置失败：{created}");
        created
    }

    async fn activate_coupon(&self, coupon_id: i64) -> Value {
        let (status, updated) = call(
            &self.router,
            Method::PUT,
            &format!("/api/v1/admin/coupons/{coupon_id}/status"),
            &self.editor,
            None,
            Some(json!({"status": "active"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "启用券失败：{updated}");
        updated
    }

    async fn active_coupon(
        &self,
        suffix: &str,
        total_qty: i64,
        per_user_limit: i64,
        level_ids: Vec<i64>,
    ) -> i64 {
        let created = self
            .create_coupon(suffix, total_qty, per_user_limit, level_ids)
            .await;
        let coupon_id = created["coupon_id"].as_i64().expect("coupon_id");
        self.activate_coupon(coupon_id).await;
        coupon_id
    }

    async fn seed_existing_instance(&self, coupon_id: i64, customer_id: i64) {
        let expires_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT valid_to FROM coupons WHERE id = $1")
                .bind(coupon_id)
                .fetch_one(&self.pool)
                .await
                .expect("读券有效期");
        sqlx::query(
            "INSERT INTO coupon_instances
               (coupon_id, customer_id, status, source, claimed_at, expires_at)
             VALUES ($1, $2, 'available', 'self', now(), $3)",
        )
        .bind(coupon_id)
        .bind(customer_id)
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .expect("种既有券实例");
        sqlx::query(
            "UPDATE coupons SET issued_qty = issued_qty + 1, remaining_qty = remaining_qty - 1
              WHERE id = $1",
        )
        .bind(coupon_id)
        .execute(&self.pool)
        .await
        .expect("扣减既有实例余量");
    }

    async fn coupon_row(&self, coupon_id: i64) -> (i32, i32, i32) {
        sqlx::query_as("SELECT total_qty, issued_qty, remaining_qty FROM coupons WHERE id = $1")
            .bind(coupon_id)
            .fetch_one(&self.pool)
            .await
            .expect("读券余量")
    }

    async fn batch_row(
        &self,
        batch_no: &str,
    ) -> (
        i64,
        String,
        String,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        i32,
        Option<DateTime<Utc>>,
    ) {
        sqlx::query_as(
            "SELECT coupon_id, target_type, target_ref, target_count, deducted_qty,
                    success_count, fail_count, restored_qty, voided_instances,
                    occupied_skipped, used_untouched, withdrawn_at
               FROM coupon_batches WHERE batch_no = $1",
        )
        .bind(batch_no)
        .fetch_one(&self.pool)
        .await
        .expect("读批次")
    }

    /// 真实下单核销：带定向券报价（应付 0）→ 提交订单（online 券后零元当场核销）。
    async fn consume_coupon_with_zero_order(
        &self,
        token: &str,
        address_id: i64,
        coupon_instance_id: i64,
        key: &str,
    ) -> i64 {
        let (status, quote) = post(
            &self.router,
            "/api/v1/quotes",
            token,
            None,
            Some(json!({
                "warehouse_id": self.warehouse_id,
                "address_id": address_id,
                "items": [{"sku_unit_id": self.unit_id, "qty": 1}],
                "coupon_instance_ids": [coupon_instance_id],
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "带定向券报价失败：{quote}");
        assert_eq!(quote["discount_cent"], 1000);
        assert_eq!(quote["payable_cent"], 0);
        let quote_id = quote["quote_id"].as_i64().expect("quote_id");
        let quote_version = quote["quote_version"].as_str().expect("quote_version");
        let (status, order) = post(
            &self.router,
            "/api/v1/orders",
            token,
            Some(key),
            Some(json!({
                "quote_id": quote_id,
                "payment_method": "online",
                "quote_version": quote_version,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "券后零元下单失败：{order}");
        assert_eq!(order["status"], "pending_print");
        assert_eq!(order["payable_cent"], 0);
        assert_eq!(order["coupons"].as_array().map(Vec::len), Some(1));
        sqlx::query_scalar("SELECT id FROM orders WHERE quote_id = $1")
            .bind(quote_id)
            .fetch_one(&self.pool)
            .await
            .expect("读订单 id")
    }

    async fn instance_count_for_batch(&self, batch_no: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM coupon_instances
              WHERE batch_id = (SELECT id FROM coupon_batches WHERE batch_no = $1)",
        )
        .bind(batch_no)
        .fetch_one(&self.pool)
        .await
        .expect("读批次实例数")
    }
}

// ---------------------------------------------------------------------------
// U191：发券建批校验（权限/参数/券状态/余量）与幂等键必填
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u191_issue_batch_validation_permissions_and_state() {
    let tag = format!("m500a{}", run_suffix());
    let fx = fixture(&tag).await;

    // 权限：viewer / 无权限不能发放；无权限也不能查列表/详情。
    for token in [&fx.viewer, &fx.no_perm] {
        let (status, body) = post(
            &fx.router,
            "/api/v1/admin/coupon-batches",
            token,
            Some(&format!("u191-perm-{tag}")),
            Some(json!({
                "coupon_id": 1,
                "target_type": "customers",
                "customer_ids": [fx.customer_a],
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "无 marketing.edit 发放必须 403：{body}"
        );
    }
    let (status, _) = get(&fx.router, "/api/v1/admin/coupon-batches", &fx.no_perm).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 marketing.view 列表必须 403"
    );
    let (status, _) = get(
        &fx.router,
        "/api/v1/admin/coupon-batches/FF-NOT-EXIST",
        &fx.no_perm,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "无 marketing.view 详情必须 403"
    );

    let coupon_id = fx.active_coupon("valid", 5, 1, vec![fx.level_a]).await;
    let (before_total, before_issued, before_remaining) = fx.coupon_row(coupon_id).await;

    // 缺幂等键 → 422。
    let (status, missing) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺幂等键应 422：{missing}"
    );

    // 参数校验：空名单 / 不存在客户 / level 非法 / level 不存在 / group 空 / target_type 非法。
    let bad_bodies = [
        (
            json!({"coupon_id": coupon_id, "target_type": "customers", "customer_ids": []}),
            "customer_ids",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "customers", "customer_ids": [999999999]}),
            "customer_ids",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "customers", "customer_ids": [fx.customer_a], "target_ref": "x"}),
            "target_ref",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "level", "target_ref": "abc"}),
            "target_ref",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "level", "target_ref": "999999999"}),
            "target_ref",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "group", "target_ref": "   "}),
            "target_ref",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "group", "target_ref": format!("M5不存在分组{tag}")}),
            "target_ref",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "level", "target_ref": fx.level_a.to_string(), "customer_ids": [fx.customer_a]}),
            "customer_ids",
        ),
        (
            json!({"coupon_id": coupon_id, "target_type": "unknown"}),
            "target_type",
        ),
    ];
    for (index, (body, field)) in bad_bodies.iter().enumerate() {
        let (status, error) = post(
            &fx.router,
            "/api/v1/admin/coupon-batches",
            &fx.editor,
            Some(&format!("u191-bad-{index}-{tag}")),
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "非法参数 {index} 应 422：{error}"
        );
        assert_eq!(error["code"], "VALIDATION_FAILED");
        assert!(
            error["details"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["field"] == *field)),
            "错误应定位 field={field}：{error}"
        );
    }

    // 不存在的券 → 404。
    let (status, not_found) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u191-404-{tag}")),
        Some(json!({
            "coupon_id": 999999999,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在券应 404：{not_found}");

    // 草稿券 → 409 顶层 current_status=draft + allowed_actions。
    let draft = fx.create_coupon("draft", 5, 1, vec![fx.level_a]).await;
    let draft_id = draft["coupon_id"].as_i64().expect("draft id");
    let (status, conflict) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u191-draft-{tag}")),
        Some(json!({
            "coupon_id": draft_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "草稿券发放应 409：{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "draft");
    assert_eq!(conflict["allowed_actions"], json!(["active", "ended"]));

    // 已过期 active 券 → 422（coupon_id 定位）。
    let expired_id = fx.active_coupon("expired", 5, 1, vec![fx.level_a]).await;
    sqlx::query(
        "UPDATE coupons
            SET valid_from = now() - interval '2 days', valid_to = now() - interval '1 day'
          WHERE id = $1",
    )
    .bind(expired_id)
    .execute(&fx.pool)
    .await
    .expect("置券过期");
    let (status, expired) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u191-expired-{tag}")),
        Some(json!({
            "coupon_id": expired_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "过期券应 422：{expired}"
    );
    assert!(
        expired["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "coupon_id")),
        "过期错误应定位 coupon_id：{expired}"
    );

    // 余量不足 → 422（目标 3 人，余量 1）。
    let tiny_id = fx.active_coupon("tiny", 1, 1, vec![fx.level_a]).await;
    let (status, insufficient) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u191-stock-{tag}")),
        Some(json!({
            "coupon_id": tiny_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a, fx.customer_b, fx.customer_c],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "余量不足应 422：{insufficient}"
    );
    assert!(
        insufficient["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "coupon_id")),
        "余量不足应定位 coupon_id：{insufficient}"
    );

    // 失败请求均不落批次、不扣余量。
    assert_eq!(
        fx.coupon_row(coupon_id).await,
        (before_total, before_issued, before_remaining)
    );
    let batch_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_batches WHERE coupon_id = ANY($1)")
            .bind(vec![coupon_id, draft_id, expired_id, tiny_id])
            .fetch_one(&fx.pool)
            .await
            .expect("读批次总数");
    assert_eq!(batch_count, 0, "非法请求不得落批次");
    assert_eq!(fx.coupon_row(tiny_id).await.2, 1, "余量不足不得扣减");
}

// ---------------------------------------------------------------------------
// U192：客户名单发放、失败计数与并发余量不超发
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u192_customer_list_issue_counts_failures_and_concurrency() {
    let tag = format!("m500b{}", run_suffix());
    let fx = fixture(&tag).await;

    let coupon_id = fx
        .active_coupon("list", 10, 1, vec![fx.level_a, fx.level_b])
        .await;
    // A 已自领过该券（计入每人限领，应失败）。
    fx.seed_existing_instance(coupon_id, fx.customer_a).await;
    let valid_to: DateTime<Utc> = sqlx::query_scalar("SELECT valid_to FROM coupons WHERE id = $1")
        .bind(coupon_id)
        .fetch_one(&fx.pool)
        .await
        .expect("读券有效期");

    // 目标 [A, B, D(pending)]：A 达限领失败、D 非 approved 失败、B 成功。
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u192-issue-{tag}")),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_d, fx.customer_a, fx.customer_b, fx.customer_a],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "客户名单发放失败：{batch}");
    let batch_no = batch["batch_no"].as_str().expect("批次号").to_owned();
    assert!(batch_no.starts_with("FF"), "批次号前缀 FF：{batch_no}");
    assert_eq!(batch["status"], "issued");
    assert_eq!(batch["target_type"], "customers");
    assert_eq!(batch["target_ref"], "");
    assert_eq!(batch["target_count"], 3, "重复客户去重后 3 人");
    assert_eq!(batch["deducted_qty"], 3);
    assert_eq!(batch["success_count"], 1);
    assert_eq!(batch["fail_count"], 2);
    assert_eq!(batch["restored_qty"], 0);
    assert_eq!(batch["voided_instances"], 0);
    assert_eq!(batch["occupied_skipped"], 0);
    assert_eq!(batch["used_untouched"], 0);
    assert!(batch["issued_by"].is_i64());
    assert!(batch["withdrawn_at"].is_null());

    // 恒等式与库表一致。
    let row = fx.batch_row(&batch_no).await;
    assert_eq!(row.0, coupon_id);
    assert_eq!(row.3, 3);
    assert_eq!(row.4, 3);
    assert_eq!(row.5, 1);
    assert_eq!(row.6, 2);
    assert!(row.11.is_none());
    // Q08 ①：按 target_count 整批预扣余量（成功 1 + 失败 2 共扣 3），issued 只计实际发出的券。
    let (total, issued, remaining) = fx.coupon_row(coupon_id).await;
    assert_eq!(total, 10);
    assert_eq!(issued, 2, "原有 A 1 张 + 本次 B 1 张");
    assert_eq!(remaining, 6, "10 - 1(A 自领) - 3(整批预扣 target_count)");
    assert!(issued + remaining <= total);

    // 实例：B 为 directed/available/batch_id/expires_at=valid_to；A/D 不新增。
    let batch_id: i64 = sqlx::query_scalar("SELECT id FROM coupon_batches WHERE batch_no = $1")
        .bind(&batch_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读批次 id");
    let b_instances: Vec<(String, String, Option<i64>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT status, source, batch_id, expires_at FROM coupon_instances
          WHERE coupon_id = $1 AND customer_id = $2",
    )
    .bind(coupon_id)
    .bind(fx.customer_b)
    .fetch_all(&fx.pool)
    .await
    .expect("读 B 实例");
    assert_eq!(b_instances.len(), 1);
    assert_eq!(b_instances[0].0, "available");
    assert_eq!(b_instances[0].1, "directed");
    assert_eq!(b_instances[0].2, Some(batch_id));
    assert_eq!(b_instances[0].3, valid_to);
    let d_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2",
    )
    .bind(coupon_id)
    .bind(fx.customer_d)
    .fetch_one(&fx.pool)
    .await
    .expect("读 D 实例");
    assert_eq!(d_count, 0, "pending 客户失败不生成实例");
    let a_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2",
    )
    .bind(coupon_id)
    .bind(fx.customer_a)
    .fetch_one(&fx.pool)
    .await
    .expect("读 A 实例");
    assert_eq!(a_count, 1, "达限领客户不新增实例");
    assert_eq!(fx.instance_count_for_batch(&batch_no).await, 1);

    // 审计只追加：一条 coupon_batch.issued。
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'coupon_batch.issued' AND object_type = 'coupon_batch' AND object_id = $1",
    )
    .bind(batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读审计");
    assert_eq!(audit_count, 1);

    // 并发两批争同一余量（2 张）：恰一成功、另一 422，不超发。
    let race_coupon = fx
        .active_coupon("race", 2, 1, vec![fx.level_a, fx.level_b])
        .await;
    let body = json!({
        "coupon_id": race_coupon,
        "target_type": "customers",
        "customer_ids": [fx.customer_b, fx.customer_c],
    });
    let mut set = JoinSet::new();
    for index in 0..2 {
        let router = fx.router.clone();
        let token = fx.editor.clone();
        let key = format!("u192-race-{index}-{tag}");
        let payload = body.clone();
        set.spawn(async move {
            post(
                &router,
                "/api/v1/admin/coupon-batches",
                &token,
                Some(&key),
                Some(payload),
            )
            .await
        });
    }
    let mut created = 0;
    let mut rejected = 0;
    while let Some(joined) = set.join_next().await {
        let (status, response) = joined.expect("并发任务");
        if status == StatusCode::CREATED {
            created += 1;
            assert_eq!(response["success_count"], 2);
        } else if status == StatusCode::UNPROCESSABLE_ENTITY {
            rejected += 1;
        } else {
            panic!("并发发放意外状态 {status}: {response}");
        }
    }
    assert_eq!((created, rejected), (1, 1), "并发批次恰一成功");
    assert_eq!(fx.coupon_row(race_coupon).await, (2, 2, 0));
    let race_instances: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_instances WHERE coupon_id = $1")
            .bind(race_coupon)
            .fetch_one(&fx.pool)
            .await
            .expect("读并发实例");
    assert_eq!(race_instances, 2, "并发不超发");
}

// ---------------------------------------------------------------------------
// U193：按等级 / 分组目标发放（仅命中 approved）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u193_level_and_group_targets_only_hit_approved_customers() {
    let tag = format!("m500c{}", run_suffix());
    let fx = fixture(&tag).await;

    // 等级 A：approved A/B + pending D → 只命中 A、B。
    let level_coupon = fx
        .active_coupon("level", 10, 1, vec![fx.level_a, fx.level_b])
        .await;
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u193-level-{tag}")),
        Some(json!({
            "coupon_id": level_coupon,
            "target_type": "level",
            "target_ref": fx.level_a.to_string(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "按等级发放失败：{batch}");
    let batch_no = batch["batch_no"].as_str().expect("批次号").to_owned();
    assert_eq!(batch["target_type"], "level");
    assert_eq!(batch["target_ref"], fx.level_a.to_string());
    assert_eq!(batch["target_count"], 2);
    assert_eq!(batch["success_count"], 2);
    assert_eq!(batch["fail_count"], 0);
    assert_eq!(fx.instance_count_for_batch(&batch_no).await, 2);
    let holders: Vec<i64> = sqlx::query_scalar(
        "SELECT customer_id FROM coupon_instances
          WHERE batch_id = (SELECT id FROM coupon_batches WHERE batch_no = $1)
          ORDER BY customer_id",
    )
    .bind(&batch_no)
    .fetch_all(&fx.pool)
    .await
    .expect("读等级实例");
    let mut expected = vec![fx.customer_a, fx.customer_b];
    expected.sort_unstable();
    assert_eq!(holders, expected, "pending 客户不得命中");

    // 分组 A：approved A/B + pending D → 只命中 A、B。
    let group_coupon = fx
        .active_coupon("group", 10, 1, vec![fx.level_a, fx.level_b])
        .await;
    let (status, group_batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u193-group-{tag}")),
        Some(json!({
            "coupon_id": group_coupon,
            "target_type": "group",
            "target_ref": format!("  {}  ", fx.group_a),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "按分组发放失败：{group_batch}");
    assert_eq!(group_batch["target_type"], "group");
    assert_eq!(
        group_batch["target_ref"], fx.group_a,
        "target_ref 需 trim 后落库"
    );
    assert_eq!(group_batch["target_count"], 2);
    assert_eq!(group_batch["success_count"], 2);
    assert_eq!(group_batch["fail_count"], 0);
    // 分组 B：approved C/E → 2 人。
    let group_b_coupon = fx
        .active_coupon("groupb", 10, 1, vec![fx.level_a, fx.level_b])
        .await;
    let (status, batch_b) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u193-groupb-{tag}")),
        Some(json!({
            "coupon_id": group_b_coupon,
            "target_type": "group",
            "target_ref": format!("M5分组B{tag}"),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "分组 B 发放失败：{batch_b}");
    assert_eq!(batch_b["target_count"], 2);
    assert_eq!(batch_b["success_count"], 2);
}

// ---------------------------------------------------------------------------
// U194：撤回（available 作废 / occupied 跳过 / used 不动；整批预扣后只回补失败名额）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u194_withdraw_counts_and_refunds_failed_slots() {
    let tag = format!("m500d{}", run_suffix());
    let fx = fixture(&tag).await;

    let coupon_id = fx
        .active_coupon("withdraw", 10, 1, vec![fx.level_a, fx.level_b])
        .await;
    // A 已持有 → 发放失败名额 1；B/C/E 成功 3 张。
    fx.seed_existing_instance(coupon_id, fx.customer_a).await;
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u194-issue-{tag}")),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a, fx.customer_b, fx.customer_c, fx.customer_e],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "发放失败：{batch}");
    let batch_no = batch["batch_no"].as_str().expect("批次号").to_owned();
    assert_eq!(batch["target_count"], 4);
    assert_eq!(batch["success_count"], 3);
    assert_eq!(batch["fail_count"], 1);
    let batch_id: i64 = sqlx::query_scalar("SELECT id FROM coupon_batches WHERE batch_no = $1")
        .bind(&batch_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读批次 id");
    // B 被订单占用、C 已核销、E 仍可用。
    sqlx::query(
        "UPDATE coupon_instances SET status = 'occupied' WHERE batch_id = $1 AND customer_id = $2",
    )
    .bind(batch_id)
    .bind(fx.customer_b)
    .execute(&fx.pool)
    .await
    .expect("置 B occupied");
    sqlx::query(
        "UPDATE coupon_instances SET status = 'used', used_at = now()
          WHERE batch_id = $1 AND customer_id = $2",
    )
    .bind(batch_id)
    .bind(fx.customer_c)
    .execute(&fx.pool)
    .await
    .expect("置 C used");

    // Q08 ①：发放按 target_count=4 整批预扣（余量 9 - 4 = 5，issued 只加成功 3 → 1+3=4）。
    let (total_before, issued_before, remaining_before) = fx.coupon_row(coupon_id).await;
    assert_eq!((total_before, issued_before, remaining_before), (10, 4, 5));

    // 无理由 → 422；viewer → 403；不存在批次 → 404。
    let (status, no_reason) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor,
        Some(&format!("u194-empty-{tag}")),
        Some(json!({"reason": "   "})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "空原因应 422：{no_reason}"
    );
    assert!(
        no_reason["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "reason")),
        "应定位 reason：{no_reason}"
    );
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.viewer,
        Some(&format!("u194-viewer-{tag}")),
        Some(json!({"reason": "越权撤回"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "仅 view 撤回必须 403");
    let (status, _) = post(
        &fx.router,
        "/api/v1/coupon-batches/FF-NOT-EXIST/withdraw",
        &fx.editor,
        Some(&format!("u194-404-{tag}")),
        Some(json!({"reason": "不存在"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在批次应 404");
    // 失败请求不改批次与券余量。
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 4, 5));

    // 正常撤回。
    let withdraw_key = format!("u194-withdraw-{tag}");
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor,
        Some(&withdraw_key),
        Some(json!({"reason": "活动调整，撤回未用券"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{withdrawn}");
    assert_eq!(withdrawn["status"], "withdrawn");
    assert_eq!(
        withdrawn["restored_qty"], 1,
        "只回补发放失败名额（整批预扣 target_count=4，成功 3 失败 1）"
    );
    assert_eq!(
        withdrawn["deducted_qty"], 4,
        "deducted_qty 与整批预扣量一致（= target_count）"
    );
    assert_eq!(withdrawn["fail_count"], 1);
    assert_eq!(withdrawn["voided_instances"], 1, "available→void 1 张");
    assert_eq!(withdrawn["occupied_skipped"], 1);
    assert_eq!(withdrawn["used_untouched"], 1);
    assert!(withdrawn["withdrawn_at"].is_string());

    let row = fx.batch_row(&batch_no).await;
    assert_eq!(row.7, 1, "restored_qty=fail_count=1");
    assert_eq!(row.8, 1);
    assert_eq!(row.9, 1);
    assert_eq!(row.10, 1);
    assert!(row.11.is_some());
    // 撤回只回补失败名额 1：余量 5 + 1 = 6，issued 不变（4）；恒等保持。
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 4, 6));
    // 实例状态：E→void 且有 void_reason；B occupied、C used 不动。
    let statuses: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT customer_id, status, void_reason FROM coupon_instances
          WHERE batch_id = $1 ORDER BY customer_id",
    )
    .bind(batch_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读撤回后实例");
    let find = |id: i64| {
        statuses
            .iter()
            .find(|(cid, _, _)| *cid == id)
            .expect("实例")
    };
    assert_eq!(find(fx.customer_e).1, "void");
    assert_eq!(
        find(fx.customer_e).2.as_deref(),
        Some("活动调整，撤回未用券")
    );
    assert_eq!(find(fx.customer_b).1, "occupied");
    assert_eq!(find(fx.customer_c).1, "used");
    // 审计只追加。
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'coupon_batch.withdrawn' AND object_type = 'coupon_batch' AND object_id = $1",
    )
    .bind(batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读撤回审计");
    assert_eq!(audit_count, 1);
    let audit_reason: Option<String> = sqlx::query_scalar(
        "SELECT after_data->>'reason' FROM audit_logs
          WHERE action = 'coupon_batch.withdrawn' AND object_id = $1",
    )
    .bind(batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读审计原因");
    assert_eq!(audit_reason.as_deref(), Some("活动调整，撤回未用券"));

    // 同键同参重放 200 返回首次结果；同键异参 409。
    let (status, replay) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor,
        Some(&withdraw_key),
        Some(json!({"reason": "活动调整，撤回未用券"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回幂等重放应 200：{replay}");
    assert_eq!(replay["batch_no"], batch_no.as_str());
    assert_eq!(replay["restored_qty"], 1);
    let (status, reused) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor,
        Some(&withdraw_key),
        Some(json!({"reason": "换了原因"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{reused}");
    assert_eq!(reused["code"], "IDEMPOTENCY_KEY_REUSED");

    // 重复撤回（新键）→ 409 顶层 withdrawn + 空 allowed_actions；不得二次回补余量。
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor,
        Some(&format!("u194-again-{tag}")),
        Some(json!({"reason": "重复撤回"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复撤回应 409：{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "withdrawn");
    assert_eq!(conflict["allowed_actions"], json!([]));
    assert_eq!(
        fx.coupon_row(coupon_id).await,
        (10, 4, 6),
        "重复撤回不得二次回补"
    );
    assert_eq!(fx.batch_row(&batch_no).await.7, 1);
}

// ---------------------------------------------------------------------------
// U195 / U196：权限、幂等跨用户、列表详情与客户侧定向券可见
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u195_u196_permissions_idempotency_and_directed_coupon_visibility() {
    let tag = format!("m500e{}", run_suffix());
    let fx = fixture(&tag).await;

    let coupon_id = fx.active_coupon("idem", 10, 1, vec![fx.level_a]).await;
    let body = json!({
        "coupon_id": coupon_id,
        "target_type": "customers",
        "customer_ids": [fx.customer_b],
    });
    let key = format!("u195-key-{tag}");
    let (status, first) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "首次发放失败：{first}");
    let first_no = first["batch_no"].as_str().expect("批次号").to_owned();
    // 同用户同键同参重放 200 同批次。
    let (status, replay) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "同键同参应重放 200：{replay}");
    assert_eq!(replay["batch_no"], first_no.as_str());
    // 同用户同键异参 409。
    let (status, reused) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&key),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_c],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "同键异参应 409：{reused}");
    assert_eq!(reused["code"], "IDEMPOTENCY_KEY_REUSED");

    // 另一 identity 复用同键同参 → 各自成功（新批次，不重放他人响应）。
    let (status, second) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor2,
        Some(&key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "跨用户同键应各自成功：{second}"
    );
    let second_no = second["batch_no"].as_str().expect("批次号").to_owned();
    assert_ne!(first_no, second_no, "跨用户同键不得重放他人批次");
    // 第二批 B 已达每人限领 → success=0/fail=1，仍按 target_count=1 整批预扣余量（issued 不变）。
    assert_eq!(second["success_count"], 0);
    assert_eq!(second["fail_count"], 1);
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 1, 8));

    // viewer 可查列表/详情；列表过滤与分页。
    let (status, list) = get(
        &fx.router,
        &format!(
            "/api/v1/admin/coupon-batches?coupon_id={coupon_id}&status=issued&page=1&page_size=1"
        ),
        &fx.viewer,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "viewer 列表失败：{list}");
    assert_eq!(list["page"]["total"], 2);
    assert_eq!(list["page"]["page_size"], 1);
    assert_eq!(list["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        list["items"][0]["batch_no"],
        second_no.as_str(),
        "倒序首个应为第二批"
    );
    let (status, empty_withdrawn) = get(
        &fx.router,
        &format!("/api/v1/admin/coupon-batches?coupon_id={coupon_id}&status=withdrawn"),
        &fx.viewer,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(empty_withdrawn["page"]["total"], 0);
    let (status, bad_filter) = get(
        &fx.router,
        "/api/v1/admin/coupon-batches?status=bad",
        &fx.viewer,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法 status 过滤应 422：{bad_filter}"
    );

    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/coupon-batches/{first_no}"),
        &fx.viewer,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "详情失败：{detail}");
    assert_eq!(detail["batch_no"], first_no.as_str());
    assert_eq!(detail["success_count"], 1);
    assert_eq!(detail["target_count"], 1);
    let (status, missing) = get(
        &fx.router,
        "/api/v1/admin/coupon-batches/FF-NOT-EXIST",
        &fx.viewer,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "不存在批次详情应 404：{missing}"
    );

    // U196：定向券在客户「我的券」可见且 source=directed；他人不可见；已达限领再自领 422。
    let (status, mine) = get(
        &fx.router,
        "/api/v1/customers/me/coupons?status=available",
        &fx.token_b,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "我的券失败：{mine}");
    let directed = mine["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["coupon_id"].as_i64() == Some(coupon_id))
        .expect("应包含定向券");
    assert_eq!(directed["source"], "directed");
    assert_eq!(directed["status"], "available");
    assert_eq!(directed["face_cent"], 1000);
    let (status, other_mine) = get(&fx.router, "/api/v1/customers/me/coupons", &fx.token_c).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !other_mine["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["coupon_id"].as_i64() == Some(coupon_id)),
        "未持有客户不得看到定向券"
    );
    let (status, claim) = post(
        &fx.router,
        &format!("/api/v1/coupons/{coupon_id}/claim"),
        &fx.token_b,
        Some(&format!("u196-claim-{tag}")),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "定向券已占每人限领，自领应 422：{claim}"
    );
    assert_eq!(claim["code"], "COUPON_UNAVAILABLE");

    // U196 真实占用/核销：B 用定向券报价（应付 0）→ 提交订单 → 实例 used 且归属订单。
    let instance_id: i64 = sqlx::query_scalar(
        "SELECT id FROM coupon_instances
          WHERE coupon_id = $1 AND customer_id = $2 AND status = 'available'",
    )
    .bind(coupon_id)
    .bind(fx.customer_b)
    .fetch_one(&fx.pool)
    .await
    .expect("读 B 定向券实例");
    let order_id = fx
        .consume_coupon_with_zero_order(
            &fx.token_b,
            fx.address_b,
            instance_id,
            &format!("u196-order-{tag}"),
        )
        .await;
    let (instance_status, used_order_id): (String, Option<i64>) =
        sqlx::query_as("SELECT status, used_order_id FROM coupon_instances WHERE id = $1")
            .bind(instance_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读定向券核销状态");
    assert_eq!(instance_status, "used", "定向券真实下单后当场核销");
    assert_eq!(used_order_id, Some(order_id));
    let order_coupon_amount: i64 =
        sqlx::query_scalar("SELECT discount_cent FROM order_coupons WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单券");
    assert_eq!(order_coupon_amount, 1000);
}

// ---------------------------------------------------------------------------
// 复评 B1：定向发放校验券的适用等级（不产生死券；整批预扣 target_count，撤回回补失败名额）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn b1_level_mismatch_fails_without_dead_coupon_and_directed_coupon_consumes_order() {
    let tag = format!("m500b1{}", run_suffix());
    let fx = fixture(&tag).await;

    // 券只适用等级 A；目标 [A(等级 A), C(等级 B)] → A 成功、B 级客户失败。
    let coupon_id = fx.active_coupon("b1", 10, 1, vec![fx.level_a]).await;
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("b1-issue-{tag}")),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a, fx.customer_c],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "等级过滤发放失败：{batch}");
    let batch_no = batch["batch_no"].as_str().expect("批次号").to_owned();
    assert_eq!(batch["target_count"], 2);
    assert_eq!(batch["success_count"], 1, "只有 A 等级匹配");
    assert_eq!(batch["fail_count"], 1, "等级 B 客户不匹配计入失败");
    assert_eq!(batch["deducted_qty"], 2, "deducted_qty = target_count 快照");

    // 等级 B 客户无实例、无死券；A 有 directed 实例；整批按 target_count=2 预扣（剩余 8、已发 1）。
    let batch_id: i64 = sqlx::query_scalar("SELECT id FROM coupon_batches WHERE batch_no = $1")
        .bind(&batch_no)
        .fetch_one(&fx.pool)
        .await
        .expect("读批次 id");
    let mismatch_instances: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2",
    )
    .bind(coupon_id)
    .bind(fx.customer_c)
    .fetch_one(&fx.pool)
    .await
    .expect("读等级不符客户实例");
    assert_eq!(mismatch_instances, 0, "等级不符不得生成死券");
    assert_eq!(fx.instance_count_for_batch(&batch_no).await, 1);
    let a_instance: i64 = sqlx::query_scalar(
        "SELECT id FROM coupon_instances
          WHERE coupon_id = $1 AND customer_id = $2 AND batch_id = $3
            AND status = 'available' AND source = 'directed'",
    )
    .bind(coupon_id)
    .bind(fx.customer_a)
    .bind(batch_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读 A 定向实例");
    assert_eq!(
        fx.coupon_row(coupon_id).await,
        (10, 1, 8),
        "整批预扣 target_count=2（A 成功 + B 级失败），issued 只加成功 1；失败名额在撤回时回补"
    );
    // 等级不符客户的「我的券」看不到该券（无死券）。
    let (status, mismatch_mine) =
        get(&fx.router, "/api/v1/customers/me/coupons", &fx.token_c).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !mismatch_mine["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["coupon_id"].as_i64() == Some(coupon_id)),
        "等级不符客户不得出现死券：{mismatch_mine}"
    );

    // A 用该定向券真实下单核销成功：报价应付 0 → 提交订单 → 实例 used 绑定订单。
    let order_id = fx
        .consume_coupon_with_zero_order(
            &fx.token_a,
            fx.address_a,
            a_instance,
            &format!("b1-order-{tag}"),
        )
        .await;
    let (instance_status, used_order_id): (String, Option<i64>) =
        sqlx::query_as("SELECT status, used_order_id FROM coupon_instances WHERE id = $1")
            .bind(a_instance)
            .fetch_one(&fx.pool)
            .await
            .expect("读 A 核销状态");
    assert_eq!(instance_status, "used");
    assert_eq!(used_order_id, Some(order_id));
    let order_coupon_amount: i64 =
        sqlx::query_scalar("SELECT discount_cent FROM order_coupons WHERE order_id = $1")
            .bind(order_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读订单券");
    assert_eq!(order_coupon_amount, 1000);
}

// ---------------------------------------------------------------------------
// 复评 P3-1：撤回作废的 void 实例不再计入每人限领，同批客户可重发
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p3_void_instance_excluded_from_user_limit_and_reissue_succeeds() {
    let tag = format!("m500re{}", run_suffix());
    let fx = fixture(&tag).await;

    let coupon_id = fx.active_coupon("reissue", 10, 1, vec![fx.level_a]).await;
    // 首批目标 [B(成功), D(pending 失败)]：整批预扣 2，成功 1 / 失败 1。
    let first_body = json!({
        "coupon_id": coupon_id,
        "target_type": "customers",
        "customer_ids": [fx.customer_b, fx.customer_d],
    });
    let body = json!({
        "coupon_id": coupon_id,
        "target_type": "customers",
        "customer_ids": [fx.customer_b],
    });
    let (status, first) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("reissue-1-{tag}")),
        Some(first_body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "首次发放失败：{first}");
    let first_no = first["batch_no"].as_str().expect("批次号").to_owned();
    assert_eq!(
        (first["success_count"].clone(), first["fail_count"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 1, 8));

    // 撤回：B 的 available 实例作废，失败名额 1 回补（余量 8 → 9），issued 不变。
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{first_no}/withdraw"),
        &fx.editor,
        Some(&format!("reissue-wd-{tag}")),
        Some(json!({"reason": "重新发放"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{withdrawn}");
    assert_eq!(withdrawn["voided_instances"], 1);
    assert_eq!(withdrawn["restored_qty"], 1, "回补失败名额 1");
    assert_eq!(withdrawn["fail_count"], 1);
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 1, 9));
    let void_reason: Option<String> = sqlx::query_scalar(
        "SELECT void_reason FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2",
    )
    .bind(coupon_id)
    .bind(fx.customer_b)
    .fetch_one(&fx.pool)
    .await
    .expect("读 void 原因");
    assert_eq!(void_reason.as_deref(), Some("重新发放"));

    // 再发同一客户：void 不计入 per_user_limit → 再次成功，按回补后的余量重发（9→8）。
    let (status, second) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("reissue-2-{tag}")),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "撤回后重发失败：{second}");
    assert_eq!(second["success_count"], 1, "void 不再计入每人限领");
    assert_eq!(second["fail_count"], 0);
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 2, 8));
    let instances: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT status, batch_id FROM coupon_instances
          WHERE coupon_id = $1 AND customer_id = $2 ORDER BY id",
    )
    .bind(coupon_id)
    .bind(fx.customer_b)
    .fetch_all(&fx.pool)
    .await
    .expect("读重发后实例");
    assert_eq!(instances.len(), 2);
    assert_eq!(instances[0].0, "void");
    assert_eq!(instances[1].0, "available");
    let second_batch_id: i64 =
        sqlx::query_scalar("SELECT id FROM coupon_batches WHERE batch_no = $1")
            .bind(second["batch_no"].as_str().expect("批次号"))
            .fetch_one(&fx.pool)
            .await
            .expect("读第二批 id");
    assert_eq!(instances[1].1, Some(second_batch_id));
}

// ---------------------------------------------------------------------------
// P3-1：等级边界（客户未设等级计失败；券未配置适用等级 422）与全部等级不符 0 成功批次
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn p3_unset_customer_level_and_unconfigured_coupon_levels() {
    let tag = format!("m500lv{}", run_suffix());
    let fx = fixture(&tag).await;

    // 客户 F：approved 但未设等级（level_id IS NULL）。
    let (customer_f, _token_f) =
        seed_customer(&fx.pool, &tag, "f", "approved", None, &fx.group_a).await;

    let coupon_id = fx.active_coupon("lvedge", 10, 1, vec![fx.level_a]).await;
    let (status, batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("p3-unset-{tag}")),
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a, customer_f],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "未设等级客户发放失败：{batch}");
    assert_eq!(batch["target_count"], 2);
    assert_eq!(batch["success_count"], 1, "仅 A 级客户成功");
    assert_eq!(batch["fail_count"], 1, "未设等级客户计失败");
    let f_instances: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2",
    )
    .bind(coupon_id)
    .bind(customer_f)
    .fetch_one(&fx.pool)
    .await
    .expect("读 F 实例");
    assert_eq!(f_instances, 0, "未设等级客户不得生成死券");
    // 整批预扣 2，issued 只加成功 1。
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 1, 8));

    // 券未配置适用等级：预览与发放均 422（coupon_id），不落批次、不动余量。
    let no_level_coupon = fx.active_coupon("nolevel", 10, 1, vec![fx.level_a]).await;
    sqlx::query("DELETE FROM coupon_levels WHERE coupon_id = $1")
        .bind(no_level_coupon)
        .execute(&fx.pool)
        .await
        .expect("删除券适用等级");
    let body = json!({
        "coupon_id": no_level_coupon,
        "target_type": "customers",
        "customer_ids": [fx.customer_a],
    });
    let (status, preview) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "券未配置适用等级预览应 422：{preview}"
    );
    assert_eq!(preview["code"], "VALIDATION_FAILED");
    assert!(
        preview["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "coupon_id")),
        "应定位 coupon_id：{preview}"
    );
    let (status, issue) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("p3-nolevel-{tag}")),
        Some(body),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "券未配置适用等级发放应 422：{issue}"
    );
    assert_eq!(issue["code"], "VALIDATION_FAILED");
    assert!(
        issue["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "coupon_id")),
        "应定位 coupon_id：{issue}"
    );
    assert_eq!(fx.coupon_row(no_level_coupon).await, (10, 0, 10));
    let no_level_batches: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_batches WHERE coupon_id = $1")
            .bind(no_level_coupon)
            .fetch_one(&fx.pool)
            .await
            .expect("读批次计数");
    assert_eq!(no_level_batches, 0, "422 不得落批次");

    // 全部目标等级不符 → 0 成功批次；整批预扣 1，撤回回补失败名额 1。
    let mismatch_coupon = fx.active_coupon("allmis", 10, 1, vec![fx.level_a]).await;
    let (status, zero_batch) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("p3-allmis-{tag}")),
        Some(json!({
            "coupon_id": mismatch_coupon,
            "target_type": "customers",
            "customer_ids": [fx.customer_c],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "全部不符仍建批：{zero_batch}");
    let zero_no = zero_batch["batch_no"].as_str().expect("批次号").to_owned();
    assert_eq!(zero_batch["success_count"], 0);
    assert_eq!(zero_batch["fail_count"], 1);
    assert_eq!(fx.instance_count_for_batch(&zero_no).await, 0);
    assert_eq!(fx.coupon_row(mismatch_coupon).await, (10, 0, 9));
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{zero_no}/withdraw"),
        &fx.editor,
        Some(&format!("p3-allmis-wd-{tag}")),
        Some(json!({"reason": "无人命中撤回"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{withdrawn}");
    assert_eq!(withdrawn["restored_qty"], 1);
    assert_eq!(withdrawn["voided_instances"], 0);
    assert_eq!(fx.coupon_row(mismatch_coupon).await, (10, 0, 10));
}

// ---------------------------------------------------------------------------
// U211：定向发放只读预览（命中/跳过分类/预计发券量/余量是否足够；不写库不占名额）
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "需要真库：由 CI sqlx job 的 M5-00 步骤注入 B2B_TEST_DATABASE_URL 并 --include-ignored 执行"]
async fn u211_preview_is_read_only_and_reports_hits_skips_and_quota() {
    let tag = format!("m500pv{}", run_suffix());
    let fx = fixture(&tag).await;

    let coupon_id = fx.active_coupon("preview", 10, 1, vec![fx.level_a]).await;
    // B 已持有该券（self），计入每人限领（不含 void）。
    fx.seed_existing_instance(coupon_id, fx.customer_b).await;
    let body = json!({
        "coupon_id": coupon_id,
        "target_type": "customers",
        "customer_ids": [fx.customer_a, fx.customer_b, fx.customer_c, fx.customer_d, fx.customer_a],
    });

    // 权限：只读 view / 无营销权限均 403（与发放同口径 marketing.edit）。
    for token in [&fx.viewer, &fx.no_perm] {
        let (status, denied) = post(
            &fx.router,
            "/api/v1/admin/coupon-batches/preview",
            token,
            None,
            Some(body.clone()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "无 marketing.edit 预览应 403：{denied}"
        );
    }

    let row_before = fx.coupon_row(coupon_id).await;
    assert_eq!(row_before, (10, 1, 9));
    let instances_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_instances WHERE coupon_id = $1")
            .bind(coupon_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读预览前实例数");
    let audit_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'coupon_batch.issued' AND object_type = 'coupon_batch'
            AND (after_data->>'coupon_id')::bigint = $1",
    )
    .bind(coupon_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读预览前审计数");

    // 快照：预览不得消耗取号序列（FF）与幂等键；临时共享锁屏蔽并发发放对序列的扰动。
    let mut seq_tx = fx.pool.begin().await.expect("开启取号快照事务");
    sqlx::query("LOCK TABLE document_sequence IN SHARE MODE")
        .execute(&mut *seq_tx)
        .await
        .expect("锁取号表");
    let seq_before: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(last_serial), 0)::bigint FROM document_sequence WHERE prefix = 'FF'",
    )
    .fetch_one(&mut *seq_tx)
    .await
    .expect("读预览前 FF 取号序列");
    let idem_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE scope LIKE 'coupon_batch.%'",
    )
    .fetch_one(&mut *seq_tx)
    .await
    .expect("读预览前幂等键数");
    let preview_key = format!("u211-preview-idem-{tag}");
    let (status, preview) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        Some(&preview_key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "预览失败：{preview}");
    let seq_after: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(last_serial), 0)::bigint FROM document_sequence WHERE prefix = 'FF'",
    )
    .fetch_one(&mut *seq_tx)
    .await
    .expect("读预览后 FF 取号序列");
    assert_eq!(seq_after, seq_before, "预览不得消耗取号序列（FF）");
    let idem_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE scope LIKE 'coupon_batch.%'",
    )
    .fetch_one(&mut *seq_tx)
    .await
    .expect("读预览后幂等键数");
    assert_eq!(idem_after, idem_before, "预览不得写入幂等键");
    seq_tx.rollback().await.expect("释放取号快照锁");
    let preview_key_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE key = $1")
            .bind(&preview_key)
            .fetch_one(&fx.pool)
            .await
            .expect("读预览幂等键记录");
    assert_eq!(
        preview_key_rows, 0,
        "预览即使携带 Idempotency-Key 也不得落幂等记录"
    );
    assert_eq!(preview["coupon_id"], coupon_id);
    assert_eq!(preview["target_type"], "customers");
    assert_eq!(preview["target_count"], 4, "去重后 4 人（命中人数）");
    assert_eq!(preview["expected_issue_count"], 1, "仅 A 预计发放");
    assert_eq!(preview["skip_status_count"], 1, "D pending");
    assert_eq!(preview["skip_level_count"], 1, "C 等级 B 不适用");
    assert_eq!(preview["skip_limit_count"], 1, "B 已持有");
    assert_eq!(preview["skip_total_count"], 3);
    assert_eq!(preview["remaining_qty"], 9);
    assert_eq!(preview["required_qty"], 4, "整批预扣按 target_count");
    assert_eq!(preview["sufficient"], true);
    assert_eq!(preview["shortage_qty"], 0);

    // 只读：不写库、不占名额、不落批次/实例/审计，券余量不变。
    assert_eq!(fx.coupon_row(coupon_id).await, row_before);
    let instances_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_instances WHERE coupon_id = $1")
            .bind(coupon_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读预览后实例数");
    assert_eq!(instances_after, instances_before);
    let batch_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_batches WHERE coupon_id = $1")
            .bind(coupon_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读预览后批次数");
    assert_eq!(batch_count, 0, "预览不得落批次");
    let audit_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'coupon_batch.issued' AND object_type = 'coupon_batch'
            AND (after_data->>'coupon_id')::bigint = $1",
    )
    .bind(coupon_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读预览后审计数");
    assert_eq!(
        audit_after, audit_before,
        "预览不得写业务审计（403 安全审计另计）"
    );

    // 实际发放后再预览：A 也达每人限领 → 预计 0、跳过 4。
    let (status, issued) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches",
        &fx.editor,
        Some(&format!("u211-issue-{tag}")),
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "发放失败：{issued}");
    let batch_no = issued["batch_no"].as_str().expect("批次号").to_owned();
    assert_eq!(issued["success_count"], 1);
    assert_eq!(issued["fail_count"], 3);
    assert_eq!(
        fx.coupon_row(coupon_id).await,
        (10, 2, 5),
        "9 - 4 整批预扣，issued 1+1"
    );
    let (status, after_issue) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after_issue["target_count"], 4);
    assert_eq!(after_issue["expected_issue_count"], 0);
    assert_eq!(after_issue["skip_limit_count"], 2);
    assert_eq!(after_issue["skip_level_count"], 1);
    assert_eq!(after_issue["skip_status_count"], 1);
    assert_eq!(after_issue["skip_total_count"], 4);
    assert_eq!(after_issue["remaining_qty"], 5);
    assert_eq!(after_issue["required_qty"], 4);
    assert_eq!(after_issue["sufficient"], true);

    // 撤回后：失败名额 3 回补、A 的 void 不计限领 → 预计再发 1，余量 8。
    let (status, withdrawn) = post(
        &fx.router,
        &format!("/api/v1/coupon-batches/{batch_no}/withdraw"),
        &fx.editor,
        Some(&format!("u211-wd-{tag}")),
        Some(json!({"reason": "预览后撤回"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "撤回失败：{withdrawn}");
    assert_eq!(withdrawn["restored_qty"], 3);
    assert_eq!(fx.coupon_row(coupon_id).await, (10, 2, 8));
    let (status, after_withdraw) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        after_withdraw["expected_issue_count"], 1,
        "A 的 void 不计限领"
    );
    assert_eq!(after_withdraw["skip_limit_count"], 1, "仅 B 达限领");
    assert_eq!(after_withdraw["skip_level_count"], 1);
    assert_eq!(after_withdraw["skip_status_count"], 1);
    assert_eq!(after_withdraw["remaining_qty"], 8);
    assert_eq!(after_withdraw["sufficient"], true);

    // 余量不足：券总量 2、目标 4 人 → required 4 > remaining 2，sufficient=false、缺口 2。
    let tight_coupon = fx
        .active_coupon("tight", 2, 1, vec![fx.level_a, fx.level_b])
        .await;
    let (status, tight) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": tight_coupon,
            "target_type": "customers",
            "customer_ids": [fx.customer_a, fx.customer_b, fx.customer_c, fx.customer_d],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "余量不足预览应 200：{tight}");
    assert_eq!(tight["target_count"], 4);
    assert_eq!(
        tight["expected_issue_count"], 3,
        "A/B/C 通过，D pending 跳过"
    );
    assert_eq!(tight["skip_status_count"], 1);
    assert_eq!(tight["skip_level_count"], 0);
    assert_eq!(tight["skip_limit_count"], 0);
    assert_eq!(tight["remaining_qty"], 2);
    assert_eq!(tight["required_qty"], 4);
    assert_eq!(tight["sufficient"], false);
    assert_eq!(tight["shortage_qty"], 2);
    assert_eq!(fx.coupon_row(tight_coupon).await, (2, 0, 2), "预览不占名额");

    // 等级目标：只命中 approved 且等级匹配（A/B），待审 D 不计入。
    let (status, level_preview) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": tight_coupon,
            "target_type": "level",
            "target_ref": fx.level_a.to_string(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "等级预览失败：{level_preview}");
    assert_eq!(level_preview["target_type"], "level");
    assert_eq!(level_preview["target_count"], 2);
    assert_eq!(level_preview["expected_issue_count"], 2);
    assert_eq!(level_preview["skip_status_count"], 0);
    assert_eq!(level_preview["remaining_qty"], 2);
    assert_eq!(level_preview["sufficient"], true);

    // 错误口径：不存在券 404；草稿券 409 顶层状态；过期券 422；不存在客户 422。
    let (status, missing) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": 999999999,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "不存在券应 404：{missing}");

    let draft = fx.create_coupon("pvdraft", 5, 1, vec![fx.level_a]).await;
    let draft_id = draft["coupon_id"].as_i64().expect("draft id");
    let (status, conflict) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": draft_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "草稿券预览应 409：{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "draft");
    assert_eq!(conflict["allowed_actions"], json!(["active", "ended"]));

    let expired_id = fx.active_coupon("pvexp", 5, 1, vec![fx.level_a]).await;
    sqlx::query(
        "UPDATE coupons SET valid_from = now() - interval '2 days', valid_to = now() - interval '1 day'
          WHERE id = $1",
    )
    .bind(expired_id)
    .execute(&fx.pool)
    .await
    .expect("置券过期");
    let (status, expired) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": expired_id,
            "target_type": "customers",
            "customer_ids": [fx.customer_a],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "过期券预览应 422：{expired}"
    );
    assert!(
        expired["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "coupon_id")),
        "应定位 coupon_id：{expired}"
    );
    let (status, bad_customer) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [999999999],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        bad_customer["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "customer_ids")),
        "应定位 customer_ids：{bad_customer}"
    );
    let (status, empty_target) = post(
        &fx.router,
        "/api/v1/admin/coupon-batches/preview",
        &fx.editor,
        None,
        Some(json!({
            "coupon_id": coupon_id,
            "target_type": "customers",
            "customer_ids": [],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        empty_target["details"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["field"] == "customer_ids")),
        "空目标应定位 customer_ids：{empty_target}"
    );

    // 所有预览均未新增批次/实例/审计。
    let final_batches: i64 =
        sqlx::query_scalar("SELECT count(*) FROM coupon_batches WHERE coupon_id = $1")
            .bind(coupon_id)
            .fetch_one(&fx.pool)
            .await
            .expect("读最终批次");
    assert_eq!(final_batches, 1, "仅实际发放产生 1 个批次");
    let final_audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'coupon_batch.issued' AND object_type = 'coupon_batch'
            AND (after_data->>'coupon_id')::bigint = $1",
    )
    .bind(coupon_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读最终审计");
    assert_eq!(final_audit, 1, "仅实际发放写 1 条审计");
}
