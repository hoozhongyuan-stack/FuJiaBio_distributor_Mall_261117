//! 路由装配：健康检查（根路径）+ 业务接口（`/api/v1`）+ request_id + 结构化访问日志。
//!
//! 基路径 `/api/v1` 与 `contracts/openapi.yaml` 的 `servers[0].url`、Nginx 的
//! `location /api/v1/`、Vite 的 proxy 三处一致；健康检查故意留在根路径，
//! 便于编排系统与运维直接探测，不受接口版本影响。
//!
//! 未匹配的路径也返回统一错误信封（`code=NOT_FOUND` + `request_id`），
//! 避免出现 axum 默认的纯文本 404 破坏前端错误处理。

use axum::Router;
use axum::extract::Request;
use axum::http::HeaderName;
use axum::middleware::Next;
use axum::routing::{delete, get, post, put};
use b2b_core::AppError;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::{admin, auth, health, platform};
use crate::state::AppState;

/// 业务接口基路径（改这里要同步契约、Nginx、Vite 与冒烟测试）。
pub const API_PREFIX: &str = "/api/v1";

/// 构造完整路由。
pub fn build_router(state: AppState) -> Router {
    let request_id_header = HeaderName::from_static(request_id::HEADER);
    let correlate = request_id_header.clone();

    let api = Router::new()
        .route("/auth/staff/login", post(auth::staff_login))
        .route("/auth/session", delete(auth::logout))
        .route("/auth/me", get(auth::me))
        .route(
            "/admin/identities/{identity_id}/disable",
            post(admin::disable_identity),
        )
        .route(
            "/admin/permission-groups/{group_id}/permissions",
            put(admin::update_permissions),
        )
        .route(
            "/platform/document-numbers",
            post(platform::issue_document_no),
        );

    Router::new()
        .route("/health/live", get(health::live))
        .route("/health/ready", get(health::ready))
        .nest(API_PREFIX, api)
        .fallback(not_found)
        .layer(TraceLayer::new_for_http())
        .layer(axum::middleware::from_fn(
            move |request: Request, next: Next| {
                let header = correlate.clone();
                async move { request_id::attach_with(header, request, next).await }
            },
        ))
        .layer(PropagateRequestIdLayer::new(request_id_header.clone()))
        .layer(SetRequestIdLayer::new(request_id_header, MakeRequestUuid))
        .with_state(state)
}

async fn not_found() -> ApiError {
    ApiError(AppError::NotFound)
}
