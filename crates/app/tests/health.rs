//! 健康检查集成测试：liveness 与 readiness 语义必须分离。

use axum::body::Body;
use axum::http::{Request, StatusCode};
use b2b_app::{AppState, build_router};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn liveness_is_up_without_database() {
    let response = build_router(AppState::without_database())
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "up");
}

#[tokio::test]
async fn readiness_is_503_when_database_is_absent() {
    let response = build_router(AppState::without_database())
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "down");
    assert_eq!(json["checks"][0]["name"], "database");
}
