//! 会话提取器：把 `Authorization: Bearer <token>` 换成已校验的会话。
//!
//! 处理函数不做「读 Cookie / 查库 / 比版本」这类事，一律经 [[`SessionAuthenticator`]]；
//! 拒绝语义固定为 401 `AUTH_REQUIRED` / 403 `IDENTITY_DISABLED`（ADR-003、PRD T-11）。

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use b2b_core::{AppError, CustomerId};
use b2b_modules::SessionView;

use crate::error::ApiError;
use crate::state::AppState;

/// 代客下单/看价的客户头（与 `contracts/openapi.yaml` 的 `ActingCustomerId` 一致）。
pub const ACTING_CUSTOMER_HEADER: &str = "X-Acting-Customer-Id";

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

/// 可选会话：公开接口（分类/商品/分享页）用；不带令牌视为游客，带了坏令牌仍返回 401。
#[derive(Debug, Clone)]
pub struct OptionalSession(pub Option<SessionView>);

impl FromRequestParts<AppState> for OptionalSession {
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
            .filter(|token| !token.is_empty());

        let Some(token) = token else {
            return Ok(Self(None));
        };

        let view = state
            .session_authenticator()
            .authenticate(token)
            .await
            .map_err(ApiError)?;
        Ok(Self(Some(view)))
    }
}

/// 代客客户 id（可选）。
#[derive(Debug, Clone, Copy)]
pub struct ActingCustomer(pub Option<CustomerId>);

impl FromRequestParts<AppState> for ActingCustomer {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let raw = parts
            .headers
            .get(ACTING_CUSTOMER_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty());

        match raw {
            None => Ok(Self(None)),
            Some(value) => value
                .parse::<i64>()
                .map(|id| Self(Some(CustomerId::new(id))))
                .map_err(|_| {
                    ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
                        ACTING_CUSTOMER_HEADER,
                        "代客客户 id 不是合法整数",
                    )]))
                }),
        }
    }
}
