//! 路由装配：健康检查 + request_id 透传 + 结构化访问日志。
//!
//! 未匹配的路径也返回统一错误信封（`code=NOT_FOUND` + `request_id`），
//! 避免出现 axum 默认的纯文本 404 破坏前端错误处理。

use axum::Router;
use axum::extract::Request;
use axum::http::HeaderName;
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use b2b_core::AppError;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::health;
use crate::state::AppState;

/// 构造完整路由。
pub fn build_router(state: AppState) -> Router {
    let request_id_header = HeaderName::from_static(request_id::HEADER);
    let correlate = request_id_header.clone();

    Router::new()
        .route("/health/live", get(health::live))
        .route("/health/ready", get(health::ready))
        .fallback(not_found)
        .layer(TraceLayer::new_for_http())
        .layer(axum::middleware::from_fn(
            move |request: Request, next: Next| {
                let header = correlate.clone();
                async move { attach_and_propagate(header, request, next).await }
            },
        ))
        .layer(PropagateRequestIdLayer::new(request_id_header.clone()))
        .layer(SetRequestIdLayer::new(request_id_header, MakeRequestUuid))
        .with_state(state)
}

/// 绑定请求上下文并确保响应带 `x-request-id`（错误体里的 id 与响应头一致）。
async fn attach_and_propagate(header: HeaderName, request: Request, next: Next) -> Response {
    request_id::attach_with(header, request, next).await
}

async fn not_found() -> ApiError {
    ApiError(AppError::NotFound)
}
