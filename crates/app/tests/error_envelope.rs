//! 错误信封集成测试（B4）：经过完整中间件栈后，错误体必须带 `request_id`，
//! 且与响应头 `x-request-id` 一致。

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use b2b_app::{AppState, build_router};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn unknown_route_returns_envelope_with_matching_request_id() {
    let response = build_router(AppState::without_database())
        .oneshot(
            Request::builder()
                .uri("/no-such-endpoint")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let header_id = response
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .expect("响应必须带 x-request-id")
        .to_owned();

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(json["code"], "NOT_FOUND");
    assert_eq!(
        json["request_id"], header_id,
        "错误体里的 request_id 必须与响应头一致，才能和日志对上"
    );
    assert!(json["message"].is_string());
}

#[tokio::test]
async fn provided_request_id_is_reused() {
    let response = build_router(AppState::without_database())
        .oneshot(
            Request::builder()
                .uri("/no-such-endpoint")
                .header(header::HeaderName::from_static("x-request-id"), "trace-abc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(json["request_id"], "trace-abc", "上游传入的 id 必须透传");
}
