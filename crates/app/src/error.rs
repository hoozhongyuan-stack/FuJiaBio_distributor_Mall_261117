//! HTTP 错误渲染：把 [`AppError`] 转成统一响应体。
//!
//! 响应形态：`{"code": "...", "message": "...", "details": {...}}`，
//! 前端按 `code` 分支；409 额外带 `details.current_status` 与 `details.allowed_actions`。

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use b2b_core::AppError;
use serde::Serialize;
use tracing::error;

/// HTTP 层错误包装（因孤儿规则不能直接为 `AppError` 实现 `IntoResponse`）。
#[derive(Debug)]
pub struct ApiError(pub AppError);

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<serde_json::Value>,
}

impl From<AppError> for ApiError {
    fn from(err: AppError) -> Self {
        Self(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let message = match &self.0 {
            // 内部错误细节只进日志，不回给客户端。
            AppError::Internal(detail) => {
                error!(error = %detail, "未处理的服务端错误");
                "服务器内部错误".to_owned()
            }
            other => other.to_string(),
        };

        let body = ErrorBody {
            code: self.0.code(),
            message,
            details: self.0.details(),
        };

        (status, Json(body)).into_response()
    }
}
