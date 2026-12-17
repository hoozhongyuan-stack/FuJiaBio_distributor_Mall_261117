//! 请求上下文：把 `request_id` 带到错误响应体里。
//!
//! `IntoResponse` 拿不到请求，所以用中间件把 `request_id` 放进 task-local，
//! 错误渲染时读取。中间件必须位于 `SetRequestIdLayer` 之内侧（后者生成/透传 id）。
//!
//! 没有上下文时（例如单元测试直接构造响应）返回 `unknown`，保证 `request_id` 字段恒在。

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/// 与 `contracts/openapi.yaml`、Nginx、前端日志一致的请求编号头。
pub const HEADER: &str = "x-request-id";

tokio::task_local! {
    static REQUEST_ID: String;
}

/// 当前请求的 `request_id`；不在请求上下文中时返回 `None`。
#[must_use]
pub fn current() -> Option<String> {
    REQUEST_ID.try_with(Clone::clone).ok()
}

/// 渲染错误体时使用的 `request_id`。
#[must_use]
pub fn current_or_unknown() -> String {
    current().unwrap_or_else(|| "unknown".to_owned())
}

/// 中间件：绑定 `request_id` 到当前任务，并保证响应头带同一个 id。
pub async fn attach_with(header: HeaderName, request: Request, next: Next) -> Response {
    let request_id = request
        .headers()
        .get(&header)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
        .or_else(|| {
            request
                .extensions()
                .get::<tower_http::request_id::RequestId>()
                .and_then(|id| id.header_value().to_str().ok())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "unknown".to_owned());

    let echoed = request_id.clone();

    REQUEST_ID
        .scope(request_id, async move {
            let mut response = next.run(request).await;
            // 错误响应与成功响应都回填，便于前端把 `request_id` 与日志对上。
            if let Ok(value) = HeaderValue::from_str(&echoed) {
                response.headers_mut().entry(header).or_insert(value);
            }
            response
        })
        .await
}
