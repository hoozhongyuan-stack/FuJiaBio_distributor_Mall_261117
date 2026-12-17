//! 会话提取器：把 `Authorization: Bearer <token>` 换成已校验的会话。
//!
//! 处理函数不做「读 Cookie / 查库 / 比版本」这类事，一律经 [[`SessionAuthenticator`]]；
//! 拒绝语义固定为 401 `AUTH_REQUIRED` / 403 `IDENTITY_DISABLED`（ADR-003、PRD T-11）。

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use b2b_core::AppError;
use b2b_modules::SessionView;

use crate::error::ApiError;
use crate::state::AppState;

/// 已通过校验的会话。
#[derive(Debug, Clone)]
pub struct AuthedSession(pub SessionView);

impl FromRequestParts<AppState> for AuthedSession {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or(ApiError(AppError::AuthRequired))?;

        let view = state
            .session_authenticator()
            .authenticate(token)
            .await
            .map_err(ApiError)?;

        Ok(Self(view))
    }
}
