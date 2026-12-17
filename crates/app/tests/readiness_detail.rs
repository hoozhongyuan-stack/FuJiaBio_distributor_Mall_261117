//! readiness 细节脱敏（S4）：生产环境不回显数据库错误，也不回显连接串/账号。
//!
//! schema 检查改为按迁移版本判定（`schema_migrations`），不再只看某张表是否存在。

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use b2b_adapters::pg::PgAdapter;
use b2b_app::config::Environment;
use b2b_app::{AppState, build_router};
use b2b_core::ShopTimeZone;
use http_body_util::BodyExt;
use tower::ServiceExt;

/// 指向一个必然连不上的地址：惰性连接不阻塞构造，探针会失败。
fn unreachable_adapter() -> PgAdapter {
    PgAdapter::connect_lazy("postgres://b2b_login:should_not_leak@127.0.0.1:1/b2b", 1)
        .expect("惰性连接不应在构造时失败")
}

async fn ready_body(environment: Environment) -> (StatusCode, serde_json::Value, String) {
    let state = AppState::new(
        Some(Arc::new(unreachable_adapter())),
        Duration::from_millis(300),
        ShopTimeZone::default_cn(),
        environment,
    );

    let response = build_router(state)
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let raw = String::from_utf8_lossy(&bytes).to_string();
    (status, serde_json::from_slice(&bytes).unwrap(), raw)
}

#[tokio::test]
async fn production_ready_hides_database_error_details() {
    let (status, body, raw) = ready_body(Environment::Production).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["status"], "down");
    assert_eq!(body["checks"][0]["detail"], "不可用");

    // 连接串、账号、口令片段、底层驱动文案都不得出现
    for leaked in ["postgres://", "b2b_login", "should_not_leak", "connect"] {
        assert!(
            !raw.contains(leaked),
            "生产 readiness 回显了 {leaked}：{raw}"
        );
    }
}

#[tokio::test]
async fn development_ready_keeps_actionable_detail() {
    let (status, body, _) = ready_body(Environment::Development).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let detail = body["checks"][0]["detail"]
        .as_str()
        .expect("开发环境必须给出可排查的细节");
    assert_ne!(detail, "不可用", "开发环境应保留原始错误文案");
}
