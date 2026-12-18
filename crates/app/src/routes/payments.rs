//! 支付路由（M2-09）：发起支付、查支付单、主动查单。
//!
//! 入账只在用例层的资金事务里发生（`begin_funds`）；HTTP 层不碰金额与状态。
//! 发起支付必须带 `Idempotency-Key`（契约 `/orders/{order_no}/payments`）。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::{ActingCustomer, AuthedSession};
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// `POST /api/v1/orders/{order_no}/payments`
pub async fn create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(order_no): Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "发起支付必须携带 Idempotency-Key",
        )]))
    })?;

    let result = state
        .payment_workflow()
        .create(Some(&view), acting, &order_no, &idempotency_key)
        .await
        .map_err(ApiError)?;

    // 契约固定 200：首次与幂等重放都是同一份 `PaymentPrepay`。
    Ok((StatusCode::OK, Json(result.response)))
}

/// `GET /api/v1/payments/{payment_no}`
pub async fn get(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(payment_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .payment_workflow()
        .get(Some(&view), acting, &payment_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/payments/{payment_no}/sync`
pub async fn sync(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(payment_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let request_id = request_id::current();
    let body = state
        .payment_workflow()
        .sync(Some(&view), acting, &payment_no, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}
