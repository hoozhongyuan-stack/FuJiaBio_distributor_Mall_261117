//! M5-01 营销装修（真实数据库，U197–U199）。
//!
//! 运行方式（CI sqlx job 注入）：
//! ```bash
//! B2B_TEST_DATABASE_URL='postgres://b2b_login:ci_login_only@127.0.0.1:5432/b2b_ci' \
//!   cargo test -p b2b-app --test m5_01_marketing_decoration -- --include-ignored --nocapture
//! ```
//! fail-closed：未设置 `B2B_TEST_DATABASE_URL` 时显式失败（不得静默跳过）。

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_core::ShopTimeZone;
use b2b_core::auth::hash_password;
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "M5-01-pass";

struct Fixture {
    pool: PgPool,
    router: Router,
    product_on: i64,
    product_off: i64,
    category_visible: i64,
    category_hidden: i64,
    coupon_active: i64,
    coupon_draft: i64,
    public_file: i64,
    private_file: i64,
    decorator: String,
    viewer: String,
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

async fn put(router: &Router, uri: &str, token: &str, body: Option<Value>) -> (StatusCode, Value) {
    call(router, Method::PUT, uri, token, None, body).await
}

async fn add_staff(pool: &PgPool, tag: &str, suffix: &str, permissions: Vec<String>) -> String {
    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO permission_groups
           (name, all_warehouses, warehouse_ids, salesperson_scope, customer_scope,
            permissions, can_view_cost, months_limit)
         VALUES ($1, true, '{}', 'all', 'all', $2, false, NULL) RETURNING id",
    )
    .bind(format!("M5-01-group-{suffix}-{tag}"))
    .bind(permissions)
    .fetch_one(pool)
    .await
    .expect("种权限组");
    let login_name = format!("m5_01_{suffix}_{tag}");
    let user_id: i64 = sqlx::query_scalar("INSERT INTO users (openid) VALUES ($1) RETURNING id")
        .bind(format!("m5_01_staff_{suffix}_{tag}"))
        .fetch_one(pool)
        .await
        .expect("种员工用户");
    let identity_id: i64 = sqlx::query_scalar(
        "INSERT INTO identities (user_id, kind, code) VALUES ($1, 'staff', $2) RETURNING id",
    )
    .bind(user_id)
    .bind(format!("M5ST01{suffix}{tag}"))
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

async fn seed_file(pool: &PgPool, tag: &str, suffix: &str, visibility: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO files (storage_key, visibility, mime, size_bytes, sha256)
         VALUES ($1, $2, 'image/png', 10, repeat('a', 64)) RETURNING id",
    )
    .bind(format!("m5-01/{visibility}/{tag}/{suffix}"))
    .bind(visibility)
    .fetch_one(pool)
    .await
    .expect("种文件")
}

fn notice_component() -> Value {
    json!({
        "component_type": "notice",
        "sort_no": 1,
        "title": "公告",
        "config": {},
        "ref_ids": [],
    })
}

async fn fixture(tag: &str) -> Fixture {
    let url = match std::env::var("B2B_TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => panic!("m5_01_marketing_decoration 必须设置 B2B_TEST_DATABASE_URL（不得静默跳过）"),
    };
    let pool = PgPool::connect(&url).await.expect("连接测试库");
    let adapter = Arc::new(PgAdapter::connect(&url, 8).await.expect("连接测试库适配器"));

    let category_visible: i64 =
        sqlx::query_scalar("INSERT INTO categories (name) VALUES ($1) RETURNING id")
            .bind(format!("M5-01可见分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种可见分类");
    let category_hidden: i64 =
        sqlx::query_scalar("INSERT INTO categories (name, hidden) VALUES ($1, true) RETURNING id")
            .bind(format!("M5-01隐藏分类{tag}"))
            .fetch_one(&pool)
            .await
            .expect("种隐藏分类");
    let product_on: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5-01 在架商品', $2, 'on') RETURNING id",
    )
    .bind(format!("M501P{tag}"))
    .bind(category_visible)
    .fetch_one(&pool)
    .await
    .expect("种在架商品");
    let product_off: i64 = sqlx::query_scalar(
        "INSERT INTO products (code, name, category_id, status)
         VALUES ($1, 'M5-01 下架商品', $2, 'off') RETURNING id",
    )
    .bind(format!("M501Q{tag}"))
    .bind(category_visible)
    .fetch_one(&pool)
    .await
    .expect("种下架商品");

    let now = Utc::now();
    let coupon_active: i64 = sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'no_threshold', 500, 0, 10, 10, 0, 1, $2, $3, 'active') RETURNING id",
    )
    .bind(format!("M5-01 启用券{tag}"))
    .bind(now - chrono::Duration::hours(1))
    .bind(now + chrono::Duration::days(10))
    .fetch_one(&pool)
    .await
    .expect("种启用券");
    let coupon_draft: i64 = sqlx::query_scalar(
        "INSERT INTO coupons
           (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
            per_user_limit, valid_from, valid_to, status)
         VALUES ($1, 'no_threshold', 500, 0, 10, 10, 0, 1, $2, $3, 'draft') RETURNING id",
    )
    .bind(format!("M5-01 草稿券{tag}"))
    .bind(now - chrono::Duration::hours(1))
    .bind(now + chrono::Duration::days(10))
    .fetch_one(&pool)
    .await
    .expect("种草稿券");

    let public_file = seed_file(&pool, tag, "pub", "public").await;
    let private_file = seed_file(&pool, tag, "priv", "private").await;

    let decorator_login = add_staff(
        &pool,
        tag,
        "decorate",
        vec!["marketing.decorate".to_owned()],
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
    let decorator = staff_login(&router, &decorator_login).await;
    let viewer = staff_login(&router, &viewer_login).await;
    let no_perm = staff_login(&router, &no_perm_login).await;

    Fixture {
        pool,
        router,
        product_on,
        product_off,
        category_visible,
        category_hidden,
        coupon_active,
        coupon_draft,
        public_file,
        private_file,
        decorator,
        viewer,
        no_perm,
    }
}

impl Fixture {
    async fn create_page(&self, slug: &str, title: &str, components: Value) -> Value {
        let (status, body) = post(
            &self.router,
            "/api/v1/admin/pages",
            &self.decorator,
            None,
            Some(json!({ "slug": slug, "title": title, "components": components })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "新建微页面失败：{body}");
        body
    }

    async fn latest_version_id(&self, page: &Value, status: &str) -> i64 {
        page["versions"]
            .as_array()
            .expect("versions")
            .iter()
            .find(|version| version["status"] == status)
            .and_then(|version| version["version_id"].as_i64())
            .unwrap_or_else(|| panic!("找不到状态为 {status} 的版本：{page}"))
    }
}

/// U197：微页面建/草稿/发布/回滚/下线；版本不可变、同页最多一版 published、
/// 发布与回滚幂等、非法迁移 409 平铺、审计只追加。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u197_page_version_publish_rollback_offline() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    let slug = format!("u197-{tag}");

    // 权限：无 marketing.decorate 一律 403（列表/新建/详情）。
    let (status, _) = get(&fx.router, "/api/v1/admin/pages", &fx.viewer).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "viewer 无 decorate 应 403");
    let (status, _) = get(&fx.router, "/api/v1/admin/pages", &fx.no_perm).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "无权限员工应 403");
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.viewer,
        None,
        Some(json!({"slug": format!("deny-{tag}"), "title": "越权页", "components": [notice_component()]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 新建：草稿 v1。
    let page = fx
        .create_page(&slug, "会员日 v1", json!([notice_component()]))
        .await;
    let page_id = page["page_id"].as_i64().expect("page_id");
    assert_eq!(page["status"], "draft");
    assert_eq!(page["latest_version_no"], 1);
    assert!(page["published_version_id"].is_null());
    let v1_id = fx.latest_version_id(&page, "draft").await;

    // 详情与列表可读。
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["slug"], slug);
    let (status, list) = get(
        &fx.router,
        "/api/v1/admin/pages?page=1&page_size=50",
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["page_id"] == page_id)
    );

    // 发布缺幂等键 422。
    let (status, missing_key) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        None,
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "缺幂等键应 422：{missing_key}"
    );

    // 发布 v1（幂等）。
    let publish_key = format!("pub-v1-{tag}");
    let (status, published) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&publish_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布失败：{published}");
    assert_eq!(published["status"], "published");
    assert_eq!(published["published_version_id"], v1_id);
    let v1 = published["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|version| version["version_id"] == v1_id)
        .unwrap()
        .clone();
    assert_eq!(v1["status"], "published");

    // 同键同参重放：不新增版本（仍 1 版），返回首次响应。
    let (status, replayed) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&publish_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "幂等重放应 200：{replayed}");
    assert_eq!(replayed["versions"].as_array().unwrap().len(), 1);
    assert_eq!(replayed["published_version_id"], v1_id);

    // 无草稿再发布（换键）：409 平铺 current_status + allowed_actions。
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("pub-again-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "无草稿发布应 409：{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "published");
    assert_eq!(conflict["allowed_actions"], json!([]));

    // 保存草稿：新增 v2 draft；v1 内容不变（版本不可变）。
    let (status, saved) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "会员日 v2",
            "remark": "第二版",
            "components": [{
                "component_type": "product_grid",
                "sort_no": 1,
                "title": "热卖",
                "config": {"columns": 2},
                "ref_ids": [fx.product_on],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保存草稿失败：{saved}");
    assert_eq!(saved["latest_version_no"], 2);
    assert_eq!(
        saved["status"], "published",
        "存在已发布版本时页面状态保持 published"
    );
    let v1_after = saved["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|version| version["version_id"] == v1_id)
        .unwrap()
        .clone();
    assert_eq!(v1_after["title"], "会员日 v1");
    assert_eq!(v1_after["status"], "published");
    assert_eq!(v1_after["components"][0]["component_type"], "notice");
    let v2_id = fx.latest_version_id(&saved, "draft").await;
    assert_ne!(v2_id, v1_id);

    // 发布 v2：v1 → archived，v2 → published。
    let (status, published_v2) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("pub-v2-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v2 失败：{published_v2}");
    assert_eq!(published_v2["published_version_id"], v2_id);
    let v1_archived = published_v2["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|version| version["version_id"] == v1_id)
        .unwrap()
        .clone();
    assert_eq!(v1_archived["status"], "archived");
    let published_count = published_v2["versions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|version| version["status"] == "published")
        .count();
    assert_eq!(published_count, 1, "同页最多一版 published");

    // 回滚到 v1（archived）：复制生成 v3 published；v2 → archived；v1 保持 archived 内容不变。
    let rollback_key = format!("rb-v1-{tag}");
    let (status, rolled) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&rollback_key),
        Some(json!({"version_id": v1_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回滚失败：{rolled}");
    assert_eq!(rolled["latest_version_no"], 3);
    let v3_id = rolled["published_version_id"]
        .as_i64()
        .expect("published_version_id");
    assert_ne!(v3_id, v1_id);
    let versions = rolled["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 3);
    let v3 = versions
        .iter()
        .find(|version| version["version_id"] == v3_id)
        .unwrap();
    assert_eq!(v3["status"], "published");
    assert_eq!(v3["title"], "会员日 v1", "回滚以历史版本内容生成新版本");
    assert_eq!(v3["components"][0]["component_type"], "notice");
    let v2_archived = versions
        .iter()
        .find(|version| version["version_id"] == v2_id)
        .unwrap();
    assert_eq!(v2_archived["status"], "archived");
    let v1_untouched = versions
        .iter()
        .find(|version| version["version_id"] == v1_id)
        .unwrap();
    assert_eq!(v1_untouched["status"], "archived");
    assert_eq!(v1_untouched["title"], "会员日 v1");

    // 回滚幂等重放：同键同参 200，不新增第 4 版。
    let (status, replayed_rollback) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&rollback_key),
        Some(json!({"version_id": v1_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replayed_rollback["versions"].as_array().unwrap().len(), 3);

    // 回滚到当前 published（非法迁移）：409 平铺。
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&format!("rb-published-{tag}")),
        Some(json!({"version_id": v3_id})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "回滚到 published 应 409：{conflict}"
    );
    assert_eq!(conflict["current_status"], "published");
    assert_eq!(conflict["allowed_actions"], json!([]));

    // 下线：v3 → offline，页面 offline，无 published。
    let (status, offlined) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/offline"),
        &fx.decorator,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "下线失败：{offlined}");
    assert_eq!(offlined["status"], "offline");
    assert!(offlined["published_version_id"].is_null());
    let v3_offline = offlined["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|version| version["version_id"] == v3_id)
        .unwrap()
        .clone();
    assert_eq!(v3_offline["status"], "offline");

    // 再次下线：409 平铺。
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/offline"),
        &fx.decorator,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["current_status"], "offline");
    assert_eq!(conflict["allowed_actions"], json!([]));

    // 下线版本可回滚：生成 v4 published。
    let (status, rolled_again) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&format!("rb-offline-{tag}")),
        Some(json!({"version_id": v3_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "下线版本回滚失败：{rolled_again}");
    assert_eq!(rolled_again["latest_version_no"], 4);
    assert_eq!(rolled_again["status"], "published");
    assert_eq!(rolled_again["versions"].as_array().unwrap().len(), 4);

    // 审计只追加：page.created/published/draft_saved/rolled_back/offlined 均有记录。
    let audits: Vec<(String, i64)> = sqlx::query_as(
        "SELECT action, count(*)::bigint FROM audit_logs
          WHERE object_type = 'page' AND object_id = $1
          GROUP BY action ORDER BY action",
    )
    .bind(page_id)
    .fetch_all(&fx.pool)
    .await
    .expect("读审计");
    for action in [
        "page.created",
        "page.draft_saved",
        "page.offlined",
        "page.published",
        "page.rolled_back",
    ] {
        assert!(
            audits
                .iter()
                .any(|(name, count)| name == action && *count >= 1),
            "缺少审计 {action}：{audits:?}"
        );
    }
    // 幂等作用域落库（发布两次成功 + 回滚两次成功）。
    let publish_keys: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE scope = 'page.publish' AND key LIKE $1",
    )
    .bind(format!("%{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("读发布幂等键");
    assert_eq!(
        publish_keys, 2,
        "pub-v1 与 pub-v2 各 1 行；重放不新增，pub-again 409 回滚不落库"
    );
    let rollback_keys: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE scope = 'page.rollback' AND key LIKE $1",
    )
    .bind(format!("%{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("读回滚幂等键");
    assert_eq!(
        rollback_keys, 2,
        "rb-v1 与 rb-offline 各 1 行；rb-published 失败回滚不落库"
    );
}

/// U198：组件配置校验（类型闭集/引用存在且启用/排序不重复/422 定位字段/草稿不对外）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u198_component_validation_and_draft_isolation() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    let slug = format!("u198-{tag}");

    // 非法组件：类型不在闭集 + 排序重复 + 配置非对象 → 422 按 components[i].xxx 定位。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": slug,
            "title": "非法组件",
            "components": [
                {"component_type": "live_video", "sort_no": 1, "title": "非法", "config": {}, "ref_ids": []},
                {"component_type": "notice", "sort_no": 1, "title": "重复排序", "config": {}, "ref_ids": []},
                {"component_type": "rich_text", "sort_no": 2, "title": "配置非对象", "config": [], "ref_ids": []},
            ],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法组件应 422：{body}"
    );
    let fields: Vec<String> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .map(|detail| detail["field"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(
        fields
            .iter()
            .any(|field| field == "components[0].component_type"),
        "{fields:?}"
    );
    assert!(
        fields.iter().any(|field| field == "components[1].sort_no"),
        "{fields:?}"
    );
    assert!(
        fields.iter().any(|field| field == "components[2].config"),
        "{fields:?}"
    );
    assert!(
        body["details"][0]["index"].is_number(),
        "行级错误应带 index：{body}"
    );

    // 引用校验：商品下架 / 分类隐藏 / 券草稿 → 422 ref_ids。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": slug,
            "title": "引用非法",
            "components": [
                {"component_type": "product_grid", "sort_no": 1, "title": "下架商品", "config": {}, "ref_ids": [fx.product_off]},
                {"component_type": "category_grid", "sort_no": 2, "title": "隐藏分类", "config": {}, "ref_ids": [fx.category_hidden]},
                {"component_type": "coupon_grid", "sort_no": 3, "title": "草稿券", "config": {}, "ref_ids": [fx.coupon_draft]},
            ],
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非法引用应 422：{body}"
    );
    let ref_fields: Vec<String> = body["details"]
        .as_array()
        .expect("details")
        .iter()
        .map(|detail| detail["field"].as_str().unwrap_or_default().to_owned())
        .collect();
    for index in 0..3 {
        assert!(
            ref_fields
                .iter()
                .any(|field| field == &format!("components[{index}].ref_ids")),
            "应定位 components[{index}].ref_ids：{ref_fields:?}"
        );
    }
    // 失败未落库。
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM pages WHERE slug = $1")
        .bind(&slug)
        .fetch_optional(&fx.pool)
        .await
        .expect("查页面");
    assert!(exists.is_none(), "校验失败不得落库");

    // 合法引用：在架商品 + 可见分类 + 启用券。
    let page = fx
        .create_page(
            &slug,
            "合法组件",
            json!([
                {"component_type": "product_grid", "sort_no": 1, "title": "商品", "config": {"columns": 2}, "ref_ids": [fx.product_on]},
                {"component_type": "category_grid", "sort_no": 2, "title": "分类", "config": {}, "ref_ids": [fx.category_visible]},
                {"component_type": "coupon_grid", "sort_no": 3, "title": "券", "config": {}, "ref_ids": [fx.coupon_active]},
            ]),
        )
        .await;
    let page_id = page["page_id"].as_i64().expect("page_id");
    assert_eq!(page["status"], "draft");
    assert!(
        page["published_version_id"].is_null(),
        "草稿不对外（无 published 版本）"
    );

    // slug 重复：422 VALIDATION_FAILED + details[].field=slug（顺序与并发同一口径）。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({"slug": slug, "title": "重复 slug", "components": [notice_component()]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "slug");

    // 保存草稿引用下架商品：422 且不新增版本。
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "坏草稿",
            "components": [
                {"component_type": "product_grid", "sort_no": 1, "title": "下架", "config": {}, "ref_ids": [fx.product_off]},
            ],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["latest_version_no"], 1, "失败保存不得新增版本");

    // 组件数量超限（51 个）422 components。
    let many: Vec<Value> = (1..=51)
        .map(|sort_no| {
            json!({"component_type": "notice", "sort_no": sort_no, "title": "n", "config": {}, "ref_ids": []})
        })
        .collect();
    let (status, body) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({"title": "超限", "components": many})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "components");

    // config 超过 64 KiB → 422 components[0].config。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("u198-bigcfg-{tag}"),
            "title": "超大配置",
            "components": [{
                "component_type": "rich_text",
                "sort_no": 1,
                "title": "大文本",
                "config": {"text": "a".repeat(70_000)},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "components[0].config");

    // ref_ids 超过 100 个 → 422 components[0].ref_ids。
    let too_many: Vec<i64> = vec![fx.product_on; 101];
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("u198-manyrefs-{tag}"),
            "title": "超多引用",
            "components": [{
                "component_type": "product_grid",
                "sort_no": 1,
                "title": "商品",
                "config": {},
                "ref_ids": too_many,
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "components[0].ref_ids");

    // ref_ids 去重后入库（升序）。
    let dedupe_slug = format!("u198-dedupe-{tag}");
    let (status, deduped) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": dedupe_slug,
            "title": "去重引用",
            "components": [
                {"component_type": "product_grid", "sort_no": 1, "title": "商品", "config": {}, "ref_ids": [fx.product_on, fx.product_on]},
                {"component_type": "category_grid", "sort_no": 2, "title": "分类", "config": {}, "ref_ids": [fx.category_visible, fx.category_visible]},
            ],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{deduped}");
    assert_eq!(
        deduped["versions"][0]["components"][0]["ref_ids"],
        json!([fx.product_on])
    );
    assert_eq!(
        deduped["versions"][0]["components"][1]["ref_ids"],
        json!([fx.category_visible])
    );

    // 组件内文件引用只允许公开文件：私有 config.file_id / image ref_ids 422；公开文件 201。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("u198-privcfg-{tag}"),
            "title": "私有图配置",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "私有图",
                "config": {"file_id": fx.private_file},
                "ref_ids": [],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "components[0].config.file_id");

    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("u198-privref-{tag}"),
            "title": "私有图引用",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "私有图",
                "config": {},
                "ref_ids": [fx.private_file],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "components[0].ref_ids");

    let (status, image_ok) = post(
        &fx.router,
        "/api/v1/admin/pages",
        &fx.decorator,
        None,
        Some(json!({
            "slug": format!("u198-pubimg-{tag}"),
            "title": "公开图",
            "components": [{
                "component_type": "image",
                "sort_no": 1,
                "title": "公开图",
                "config": {"file_id": fx.public_file},
                "ref_ids": [fx.public_file],
            }],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{image_ok}");
    assert_eq!(
        image_ok["versions"][0]["components"][0]["config"]["file_id"],
        fx.public_file
    );
    assert_eq!(
        image_ok["versions"][0]["components"][0]["ref_ids"],
        json!([fx.public_file])
    );
}

/// U199：Banner/导航/弹窗配置与上下线（状态机/时间窗/排序/越权 403/停用项过滤）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u199_slots_configuration_and_status_machine() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;

    // 越权 403（同权限组校验：无 marketing.decorate 一律 403）。
    let (status, _) = get(&fx.router, "/api/v1/admin/banners", &fx.viewer).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = post(
        &fx.router,
        "/api/v1/admin/nav-items",
        &fx.no_perm,
        None,
        Some(json!({"title": "越权导航"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 字段校验：url 链接须 http(s)、时间窗倒挂、enabled 且已过期。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({"title": "坏链接", "link_type": "url", "link_ref": "ftp://x"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["details"][0]["field"], "link_ref");

    let start = Utc::now() + chrono::Duration::hours(2);
    let end = Utc::now() + chrono::Duration::hours(1);
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": "时间窗倒挂",
            "start_at": start.to_rfc3339(),
            "end_at": end.to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["details"][0]["field"], "end_at");

    let past = Utc::now() - chrono::Duration::hours(1);
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": "过期上线",
            "status": "enabled",
            "end_at": past.to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["details"][0]["field"], "end_at");

    // P2-3：运营位图片仅允许 visibility=public 的公开文件；私有/不存在 422；读取侧过滤；上线复核。
    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("私有图Banner {tag}"),
            "image_file_id": fx.private_file,
            "sort_no": 0,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "私有图片应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "image_file_id");

    let (status, body) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("缺图Banner {tag}"),
            "image_file_id": 9_000_000_000_i64,
            "sort_no": 0,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "不存在图片应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "image_file_id");

    let (status, public_banner) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("公开图Banner {tag}"),
            "image_file_id": fx.public_file,
            "sort_no": 5,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "公开图片应 201：{public_banner}"
    );
    assert_eq!(public_banner["image_file_id"], fx.public_file);
    let public_banner_id = public_banner["id"].as_i64().expect("public banner id");

    // 读取侧按同一规则过滤：文件转为 private 后，详情 image_file_id 返回 null；上线复核 422。
    sqlx::query("UPDATE files SET visibility = 'private' WHERE id = $1")
        .bind(fx.public_file)
        .execute(&fx.pool)
        .await
        .expect("图片转私有");
    let (status, filtered) = get(
        &fx.router,
        &format!("/api/v1/admin/banners/{public_banner_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{filtered}");
    assert!(
        filtered["image_file_id"].is_null(),
        "非公开图片读取侧应过滤为 null：{filtered}"
    );
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/admin/banners/{public_banner_id}/status"),
        &fx.decorator,
        None,
        Some(json!({"status": "enabled"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "非公开图片上线应 422：{body}"
    );
    assert_eq!(body["details"][0]["field"], "image_file_id");

    sqlx::query("UPDATE files SET visibility = 'public' WHERE id = $1")
        .bind(fx.public_file)
        .execute(&fx.pool)
        .await
        .expect("图片恢复公开");
    let (status, restored) = get(
        &fx.router,
        &format!("/api/v1/admin/banners/{public_banner_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restored}");
    assert_eq!(restored["image_file_id"], fx.public_file);
    let (status, enabled_public) = post(
        &fx.router,
        &format!("/api/v1/admin/banners/{public_banner_id}/status"),
        &fx.decorator,
        None,
        Some(json!({"status": "enabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "公开图片上线失败：{enabled_public}");
    assert_eq!(enabled_public["status"], "enabled");
    assert_eq!(enabled_public["image_file_id"], fx.public_file);

    // 新建：排序与默认 disabled。
    let (status, banner_b) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("Banner B {tag}"),
            "link_type": "page",
            "link_ref": "member-day",
            "sort_no": 2,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "新建 Banner B 失败：{banner_b}"
    );
    assert_eq!(banner_b["status"], "disabled");
    let banner_b_id = banner_b["id"].as_i64().expect("id");

    let (status, banner_a) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("Banner A {tag}"),
            "link_type": "none",
            "sort_no": 1,
            "status": "enabled",
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "新建 Banner A 失败：{banner_a}"
    );
    assert_eq!(banner_a["status"], "enabled");
    let banner_a_id = banner_a["id"].as_i64().expect("id");

    // 列表按 sort_no 升序；status 过滤只返回启用项。
    // 注意共享测试库可能有其他套件遗留数据，按本 tag 标题定位相对顺序。
    let (status, list) = get(
        &fx.router,
        "/api/v1/admin/banners?status=enabled&page=1&page_size=50",
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "列表失败：{list}");
    let enabled_items = list["items"].as_array().expect("items");
    assert!(
        enabled_items.iter().any(|item| item["id"] == banner_a_id),
        "启用过滤应含 Banner A"
    );
    assert!(
        !enabled_items.iter().any(|item| item["id"] == banner_b_id),
        "停用项不返回"
    );

    let (status, all) = get(
        &fx.router,
        "/api/v1/admin/banners?page=1&page_size=50",
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let all_items = all["items"].as_array().expect("items");
    let pos_a = all_items
        .iter()
        .position(|item| item["id"] == banner_a_id)
        .expect("A");
    let pos_b = all_items
        .iter()
        .position(|item| item["id"] == banner_b_id)
        .expect("B");
    assert!(pos_a < pos_b, "sort_no 升序：A(1) 应在 B(2) 之前");

    // 状态机：同状态重复设置 409 平铺。
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/banners/{banner_a_id}/status"),
        &fx.decorator,
        None,
        Some(json!({"status": "enabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "重复上线应 409：{conflict}");
    assert_eq!(conflict["current_status"], "enabled");
    assert_eq!(conflict["allowed_actions"], json!(["disabled"]));

    // 停用 Banner A。
    let (status, disabled) = post(
        &fx.router,
        &format!("/api/v1/admin/banners/{banner_a_id}/status"),
        &fx.decorator,
        None,
        Some(json!({"status": "disabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{disabled}");
    assert_eq!(disabled["status"], "disabled");

    // 编辑内容：status 与当前一致才允许；夹带状态变更 409。
    let (status, conflict) = put(
        &fx.router,
        &format!("/api/v1/admin/banners/{banner_a_id}"),
        &fx.decorator,
        Some(json!({
            "title": "改标题并上线",
            "link_type": "none",
            "status": "enabled",
            "sort_no": 1,
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "编辑夹带状态变更应 409：{conflict}"
    );
    assert_eq!(conflict["current_status"], "disabled");
    assert_eq!(conflict["allowed_actions"], json!(["set_status"]));

    let (status, updated) = put(
        &fx.router,
        &format!("/api/v1/admin/banners/{banner_a_id}"),
        &fx.decorator,
        Some(json!({
            "title": format!("Banner A2 {tag}"),
            "link_type": "url",
            "link_ref": "https://example.com/promo",
            "status": "disabled",
            "sort_no": 1,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["title"], format!("Banner A2 {tag}"));
    assert_eq!(updated["link_type"], "url");

    // 已过期且停用的运营位上线 422 end_at。
    let (status, expired) = post(
        &fx.router,
        "/api/v1/admin/banners",
        &fx.decorator,
        None,
        Some(json!({
            "title": format!("过期停用 {tag}"),
            "sort_no": 9,
            "end_at": past.to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{expired}");
    let expired_id = expired["id"].as_i64().expect("id");
    let (status, body) = post(
        &fx.router,
        &format!("/api/v1/admin/banners/{expired_id}/status"),
        &fx.decorator,
        None,
        Some(json!({"status": "enabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"][0]["field"], "end_at");

    // 导航与弹窗：建/列表/上下线同型。
    let (status, nav) = post(
        &fx.router,
        "/api/v1/admin/nav-items",
        &fx.decorator,
        None,
        Some(json!({"title": format!("首页 {tag}"), "link_type": "page", "link_ref": "home", "sort_no": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{nav}");
    let nav_id = nav["id"].as_i64().expect("nav id");
    let (status, nav_on) = post(
        &fx.router,
        &format!("/api/v1/admin/nav-items/{nav_id}/status"),
        &fx.decorator,
        None,
        Some(json!({"status": "enabled"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{nav_on}");
    assert_eq!(nav_on["status"], "enabled");
    let (status, nav_list) = get(
        &fx.router,
        "/api/v1/admin/nav-items?status=enabled&page=1&page_size=50",
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        nav_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == nav_id)
    );

    let (status, popup) = post(
        &fx.router,
        "/api/v1/admin/popup-ads",
        &fx.decorator,
        None,
        Some(json!({"title": format!("弹窗 {tag}"), "link_type": "coupon", "link_ref": fx.coupon_active.to_string(), "sort_no": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{popup}");
    let popup_id = popup["id"].as_i64().expect("popup id");
    assert_eq!(popup["status"], "disabled");
    let (status, popup_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/popup-ads/{popup_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(popup_detail["title"], format!("弹窗 {tag}"));

    // 审计：banner.created/updated/status_changed、nav_item、popup_ad 均落库。
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT action FROM audit_logs WHERE object_id = ANY($1) ORDER BY action",
    )
    .bind(vec![banner_a_id, banner_b_id, expired_id, nav_id, popup_id])
    .fetch_all(&fx.pool)
    .await
    .expect("读审计");
    for expected in [
        "banner.created",
        "banner.updated",
        "banner.status_changed",
        "nav_item.created",
        "nav_item.status_changed",
        "popup_ad.created",
    ] {
        assert!(
            actions.iter().any(|action| action == expected),
            "缺少审计 {expected}：{actions:?}"
        );
    }
}

/// P2-2：回滚时归档遗留草稿（审计 `decoration.draft_superseded`），之后再发布旧草稿被拒，版本号保持单调。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn u197b_rollback_supersedes_draft_and_publish_stays_monotonic() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    let slug = format!("u197b-{tag}");
    let page = fx
        .create_page(&slug, "回滚页 v1", json!([notice_component()]))
        .await;
    let page_id = page["page_id"].as_i64().expect("page_id");

    let (status, published_v1) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("u197b-pub1-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v1 失败：{published_v1}");
    let v1_id = published_v1["published_version_id"].as_i64().expect("v1");

    // v2：草稿 → 发布（v1 archived，v2 published）。
    let (status, saved) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "回滚页 v2",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let v2_id = fx.latest_version_id(&saved, "draft").await;
    let (status, published_v2) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("u197b-pub2-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v2 失败：{published_v2}");
    assert_eq!(published_v2["published_version_id"], v2_id);

    // 遗留草稿 v3：回滚前未发布。
    let (status, saved_v3) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "回滚前草稿",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "保存 v3 草稿失败：{saved_v3}");
    assert_eq!(saved_v3["latest_version_no"], 3);
    let v3_id = fx.latest_version_id(&saved_v3, "draft").await;

    // 回滚到 v1：生成 v4 published；v2/v3 均 archived，v3 草稿被 superseded。
    let (status, rolled) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/rollback"),
        &fx.decorator,
        Some(&format!("u197b-rb1-{tag}")),
        Some(json!({"version_id": v1_id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "回滚失败：{rolled}");
    assert_eq!(rolled["latest_version_no"], 4);
    assert_eq!(
        rolled["superseded_draft_version_ids"],
        json!([v3_id]),
        "回滚响应显式返回被归档的遗留草稿版本"
    );
    let v4_id = rolled["published_version_id"].as_i64().expect("v4");
    assert_ne!(v4_id, v1_id);
    assert_ne!(v4_id, v2_id);
    assert_ne!(v4_id, v3_id);
    let versions = rolled["versions"].as_array().expect("versions");
    assert_eq!(versions.len(), 4);
    let v3 = versions
        .iter()
        .find(|version| version["version_id"] == v3_id)
        .expect("v3");
    assert_eq!(v3["status"], "archived", "回滚前遗留草稿必须归档：{rolled}");
    assert_eq!(v3["title"], "回滚前草稿");
    let v4 = versions
        .iter()
        .find(|version| version["version_id"] == v4_id)
        .expect("v4");
    assert_eq!(v4["status"], "published");
    assert_eq!(v4["title"], "回滚页 v1", "回滚以 v1 内容生成 v4");
    let published_count = versions
        .iter()
        .filter(|version| version["status"] == "published")
        .count();
    assert_eq!(published_count, 1, "同页最多一版 published");

    // 审计 `decoration.draft_superseded` 落库并含被归档的 v3 版本 id。
    let superseded: Option<Value> = sqlx::query_scalar(
        "SELECT after_data->'superseded_draft_version_ids' FROM audit_logs
          WHERE action = 'decoration.draft_superseded' AND object_type = 'page' AND object_id = $1
          ORDER BY id DESC LIMIT 1",
    )
    .bind(page_id)
    .fetch_optional(&fx.pool)
    .await
    .expect("读草稿归档审计");
    assert_eq!(
        superseded,
        Some(json!([v3_id])),
        "draft_superseded 审计应记录被归档的草稿版本"
    );

    // 回滚后再发布旧草稿：409 平铺（无 draft），版本数与状态不变。
    let (status, conflict) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("u197b-pub-old-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "发布旧草稿应被拒：{conflict}");
    assert_eq!(conflict["code"], "STATE_CONFLICT");
    assert_eq!(conflict["current_status"], "published");
    assert_eq!(conflict["allowed_actions"], json!([]));
    let (status, after_reject) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after_reject["latest_version_no"], 4);
    assert_eq!(after_reject["published_version_id"], v4_id);
    assert_eq!(after_reject["versions"].as_array().unwrap().len(), 4);
    assert_eq!(
        after_reject["versions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|version| version["version_id"] == v3_id)
            .unwrap()["status"],
        "archived"
    );

    // 回滚后重新保存草稿：v5 draft → 发布 v5 published，版本号单调（v4 archived）。
    let (status, saved_v5) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "回滚后新草稿",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved_v5}");
    assert_eq!(saved_v5["latest_version_no"], 5);
    let v5_id = fx.latest_version_id(&saved_v5, "draft").await;
    let (status, published_v5) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("u197b-pub5-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "发布 v5 失败：{published_v5}");
    assert_eq!(published_v5["published_version_id"], v5_id);
    assert_eq!(published_v5["latest_version_no"], 5);
    let versions_v5 = published_v5["versions"].as_array().unwrap();
    assert_eq!(
        versions_v5
            .iter()
            .filter(|version| version["status"] == "published")
            .count(),
        1
    );
    assert_eq!(
        versions_v5
            .iter()
            .find(|version| version["version_id"] == v4_id)
            .unwrap()["status"],
        "archived"
    );
}

/// P2-1：同页两个不同幂等键并发发布 → 恰一 200、一 409，published=1，版本只 +1（无 500）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn p2_1_concurrent_publish_exactly_one_wins() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;
    let slug = format!("p2-1-pub-{tag}");
    let page = fx
        .create_page(&slug, "并发发布 v1", json!([notice_component()]))
        .await;
    let page_id = page["page_id"].as_i64().expect("page_id");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}/publish"),
        &fx.decorator,
        Some(&format!("p2-1-pub-v1-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, saved) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "并发发布 v2",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let v2_id = fx.latest_version_id(&saved, "draft").await;

    let key_a = format!("p2-1-race-a-{tag}");
    let key_b = format!("p2-1-race-b-{tag}");
    let uri = format!("/api/v1/admin/pages/{page_id}/publish");
    let (result_a, result_b) = tokio::join!(
        post(&fx.router, &uri, &fx.decorator, Some(&key_a), None),
        post(&fx.router, &uri, &fx.decorator, Some(&key_b), None),
    );
    let mut statuses = vec![result_a.0, result_b.0];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(
        statuses,
        vec![StatusCode::OK, StatusCode::CONFLICT],
        "并发发布应恰一 200、一 409：a={} b={}",
        result_a.1,
        result_b.1
    );
    let conflict_body = if result_a.0 == StatusCode::CONFLICT {
        &result_a.1
    } else {
        &result_b.1
    };
    assert_eq!(conflict_body["code"], "STATE_CONFLICT");
    assert_eq!(conflict_body["current_status"], "published");
    assert_eq!(conflict_body["allowed_actions"], json!([]));

    let (status, detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["latest_version_no"], 2);
    assert_eq!(detail["published_version_id"], v2_id);
    let versions = detail["versions"].as_array().expect("versions");
    assert_eq!(versions.len(), 2, "并发发布只新增一个版本：{detail}");
    assert_eq!(
        versions
            .iter()
            .filter(|version| version["status"] == "published")
            .count(),
        1
    );
    let published_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'page.published' AND object_type = 'page' AND object_id = $1",
    )
    .bind(page_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读发布审计");
    assert_eq!(published_audits, 2, "首次发布 + 并发胜者各一条");
    let publish_keys: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM idempotency_keys WHERE scope = 'page.publish' AND key LIKE $1",
    )
    .bind(format!("%{tag}"))
    .fetch_one(&fx.pool)
    .await
    .expect("读发布幂等键");
    assert_eq!(publish_keys, 2, "v1 与并发胜者落键；失败者回滚不落库");
}

/// P2-1：并发下线恰一 200、一 409；并发回滚串行执行（无 500、published 恒为 1、版本号单调）。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn p2_1_concurrent_offline_and_rollback_serialized() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;

    // ① 并发下线：一 200、一 409。
    let offline_page = fx
        .create_page(
            &format!("p2-1-off-{tag}"),
            "并发下线页",
            json!([notice_component()]),
        )
        .await;
    let offline_page_id = offline_page["page_id"].as_i64().expect("page_id");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{offline_page_id}/publish"),
        &fx.decorator,
        Some(&format!("p2-1-off-pub-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let offline_uri = format!("/api/v1/admin/pages/{offline_page_id}/offline");
    let (off_a, off_b) = tokio::join!(
        post(&fx.router, &offline_uri, &fx.decorator, None, None),
        post(&fx.router, &offline_uri, &fx.decorator, None, None),
    );
    let mut off_statuses = vec![off_a.0, off_b.0];
    off_statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(
        off_statuses,
        vec![StatusCode::OK, StatusCode::CONFLICT],
        "并发下线应恰一 200、一 409：a={} b={}",
        off_a.1,
        off_b.1
    );
    let off_conflict = if off_a.0 == StatusCode::CONFLICT {
        &off_a.1
    } else {
        &off_b.1
    };
    assert_eq!(off_conflict["code"], "STATE_CONFLICT");
    assert_eq!(off_conflict["current_status"], "offline");
    let (status, off_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{offline_page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(off_detail["status"], "offline");
    assert_eq!(
        off_detail["versions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|version| version["status"] == "published")
            .count(),
        0
    );

    // ② 并发回滚：pages FOR UPDATE 串行化；两个不同键各自生成单调新版本，不靠唯一索引 500 兜底。
    let rollback_page = fx
        .create_page(
            &format!("p2-1-rb-{tag}"),
            "并发回滚 v1",
            json!([notice_component()]),
        )
        .await;
    let rollback_page_id = rollback_page["page_id"].as_i64().expect("page_id");
    let (status, published_v1) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{rollback_page_id}/publish"),
        &fx.decorator,
        Some(&format!("p2-1-rb-v1-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let v1_id = published_v1["published_version_id"].as_i64().expect("v1");
    let (status, saved_v2) = put(
        &fx.router,
        &format!("/api/v1/admin/pages/{rollback_page_id}"),
        &fx.decorator,
        Some(json!({
            "title": "并发回滚 v2",
            "components": [notice_component()],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved_v2}");
    let (status, _) = post(
        &fx.router,
        &format!("/api/v1/admin/pages/{rollback_page_id}/publish"),
        &fx.decorator,
        Some(&format!("p2-1-rb-v2-{tag}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rb_a = format!("p2-1-rb-a-{tag}");
    let rb_b = format!("p2-1-rb-b-{tag}");
    let rb_uri = format!("/api/v1/admin/pages/{rollback_page_id}/rollback");
    let body = json!({"version_id": v1_id});
    let (rb_res_a, rb_res_b) = tokio::join!(
        post(
            &fx.router,
            &rb_uri,
            &fx.decorator,
            Some(&rb_a),
            Some(body.clone())
        ),
        post(
            &fx.router,
            &rb_uri,
            &fx.decorator,
            Some(&rb_b),
            Some(body.clone())
        ),
    );
    for (status, payload) in [&rb_res_a, &rb_res_b] {
        assert!(
            *status == StatusCode::OK || *status == StatusCode::CONFLICT,
            "并发回滚不得 500/其它：{status} {payload}"
        );
    }
    assert!(
        rb_res_a.0 == StatusCode::OK || rb_res_b.0 == StatusCode::OK,
        "并发回滚至少一个成功：a={} b={}",
        rb_res_a.1,
        rb_res_b.1
    );
    let (status, rb_detail) = get(
        &fx.router,
        &format!("/api/v1/admin/pages/{rollback_page_id}"),
        &fx.decorator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rb_detail}");
    let rb_versions = rb_detail["versions"].as_array().expect("versions");
    let expected_len =
        2 + usize::from(rb_res_a.0 == StatusCode::OK) + usize::from(rb_res_b.0 == StatusCode::OK);
    assert_eq!(rb_detail["latest_version_no"], expected_len as i64);
    assert_eq!(
        rb_versions.len(),
        expected_len,
        "串行生成、版本数确定：{rb_detail}"
    );
    assert_eq!(
        rb_versions
            .iter()
            .filter(|version| version["status"] == "published")
            .count(),
        1,
        "并发回滚后 published 恒为 1：{rb_detail}"
    );
    let mut version_nos: Vec<i64> = rb_versions
        .iter()
        .map(|version| version["version_no"].as_i64().unwrap())
        .collect();
    version_nos.sort_unstable();
    assert_eq!(
        version_nos,
        (1..=expected_len as i64).collect::<Vec<_>>(),
        "版本号连续且唯一：{rb_detail}"
    );
    let published_versions: Vec<&Value> = rb_versions
        .iter()
        .filter(|version| version["status"] == "published")
        .collect();
    assert_eq!(published_versions[0]["title"], "并发回滚 v1");
    assert_eq!(published_versions[0]["version_no"], expected_len as i64);
    let rolled_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs
          WHERE action = 'page.rolled_back' AND object_type = 'page' AND object_id = $1",
    )
    .bind(rollback_page_id)
    .fetch_one(&fx.pool)
    .await
    .expect("读回滚审计");
    assert_eq!(
        rolled_audits,
        expected_len as i64 - 2,
        "每次成功回滚一条审计"
    );
}

/// P3：同名 slug 并发唯一冲突统一 422 VALIDATION_FAILED + details[].field=slug（不落 500），只落一行。
#[tokio::test]
#[ignore = "需要真库（B2B_TEST_DATABASE_URL）"]
async fn p3_concurrent_duplicate_slug_returns_422() {
    let tag = run_suffix();
    let fx = fixture(&tag).await;

    // ① 两个并发创建同名 slug：恰一 201、一 409。
    let slug = format!("p3-race-{tag}");
    let uri = "/api/v1/admin/pages";
    let body = |title: &str| {
        json!({
            "slug": slug.clone(),
            "title": title,
            "components": [notice_component()],
        })
    };
    let (res_a, res_b) = tokio::join!(
        post(
            &fx.router,
            uri,
            &fx.decorator,
            None,
            Some(body("并发创建 A"))
        ),
        post(
            &fx.router,
            uri,
            &fx.decorator,
            None,
            Some(body("并发创建 B"))
        ),
    );
    let mut statuses = vec![res_a.0, res_b.0];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(
        statuses,
        vec![StatusCode::CREATED, StatusCode::UNPROCESSABLE_ENTITY],
        "并发同名 slug 应恰一 201、一 422：a={} b={}",
        res_a.1,
        res_b.1
    );
    let conflict_body = if res_a.0 == StatusCode::UNPROCESSABLE_ENTITY {
        &res_a.1
    } else {
        &res_b.1
    };
    assert_eq!(conflict_body["code"], "VALIDATION_FAILED");
    assert_eq!(conflict_body["details"][0]["field"], "slug");

    // ② 命中外键唯一冲突路径（未提交行占位后发起创建）：仍 409，不 500。
    let locked_slug = format!("p3-lock-{tag}");
    let mut tx = fx.pool.begin().await.expect("开占位事务");
    sqlx::query("INSERT INTO pages (slug, title) VALUES ($1, '占位页')")
        .bind(&locked_slug)
        .execute(&mut *tx)
        .await
        .expect("占位插入");
    let router = fx.router.clone();
    let token = fx.decorator.clone();
    let spawn_slug = locked_slug.clone();
    let handle = tokio::spawn(async move {
        post(
            &router,
            "/api/v1/admin/pages",
            &token,
            None,
            Some(json!({
                "slug": spawn_slug,
                "title": "撞唯一约束",
                "components": [notice_component()],
            })),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    tx.commit().await.expect("提交占位事务");
    let (status, body) = handle.await.expect("等待创建响应");
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "唯一冲突应 422：{body}"
    );
    assert_eq!(body["code"], "VALIDATION_FAILED");
    assert_eq!(body["details"][0]["field"], "slug");

    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM pages WHERE slug = ANY($1)")
        .bind(vec![slug, locked_slug])
        .fetch_one(&fx.pool)
        .await
        .expect("查页面行数");
    assert_eq!(rows, 2, "每个 slug 只落一行");
}
