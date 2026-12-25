//! `/api/v1` 基路径冒烟测试（B5）。
//!
//! 固定「业务接口在 /api/v1 之下、健康检查在根路径」这一约定；
//! 契约 servers、Nginx location、Vite proxy 三处与之对齐。

use axum::body::Body;
use axum::http::{Request, StatusCode};
use b2b_app::{AppState, build_router};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn get(uri: &str) -> (StatusCode, serde_json::Value) {
    let response = build_router(AppState::without_database())
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn api_v1_serves_business_routes() {
    let (status, body) = get("/api/v1/auth/me").await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "AUTH_REQUIRED");
    assert!(
        body["request_id"].is_string(),
        "错误体必须带 request_id：{body}"
    );
}

#[tokio::test]
async fn health_stays_at_root_path() {
    let (status, body) = get("/health/live").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "up");
}

#[tokio::test]
async fn business_routes_are_not_served_without_the_v1_prefix() {
    // 旧路径必须 404，避免前端悄悄依赖未版本化地址。
    let (status, body) = get("/auth/me").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "NOT_FOUND");
}

#[tokio::test]
async fn base_path_is_documented_in_contract() {
    let contract = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contracts/openapi.yaml"
    ));
    assert!(
        contract.contains("url: https://{host}/api/v1"),
        "契约 servers 必须使用 /api/v1"
    );
    assert_eq!(b2b_app::router::API_PREFIX, "/api/v1");
}

/// B6 下线收口（路由级）：三个旧同步导出路径必须 404；P1-1 保留的两个同步导出路由仍在。
#[tokio::test]
async fn b6_removed_sync_export_routes_are_404_and_retained_routes_exist() {
    for uri in [
        "/api/v1/admin/orders/export",
        "/api/v1/admin/reconciliations/customers/export",
        "/api/v1/admin/reconciliations/suppliers/export",
    ] {
        let (status, body) = get(uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri} 必须 404：{body}");
        assert_eq!(body["code"], "NOT_FOUND");
    }
    for uri in [
        "/api/v1/admin/commission/settlements/export",
        "/api/v1/admin/delivery-fee/settlements/export",
    ] {
        // 保留路由仍在：未带会话应 401（AUTH_REQUIRED），而不是路由缺失的 404。
        let (status, body) = get(uri).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{uri} 路由必须保留：{body}"
        );
        assert_eq!(body["code"], "AUTH_REQUIRED");
    }
}
