//! 履约路由（M3-02 起）：确认出库。
//!
//! 只做三件事：取幂等键、调用用例、按结果选状态码。库存与单据全部由用例层经门面完成，
//! 本层不出现表名与 SQL（AGENTS.md R1）。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::ConfirmOutboundRequest;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// `POST /api/v1/orders/{order_no}/outbound`（确认出库，O8）
pub async fn confirm_outbound(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "确认出库必须携带 Idempotency-Key",
        )]))
    })?;
    let request_id = request_id::current();
    let request = ConfirmOutboundRequest {
        order_no,
        idempotency_key,
    };
    let result = state
        .confirm_outbound_workflow()
        .execute(Some(&view), &request, request_id.as_deref())
        .await
        .map_err(ApiError)?;

    // 契约：首次与幂等重放都返回 200，重放体是首次那份。
    Ok((StatusCode::OK, Json(result.response)))
}
