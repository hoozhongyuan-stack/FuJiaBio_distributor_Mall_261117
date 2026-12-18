//! 送货单路由（M3-03）：建单 / 打印视图 / 版本历史 / 升版次。
//!
//! 只做三件事：取幂等键、调用用例、按结果选状态码。快照字段与版本规则全部由
//! 用例层与模块门面完成，本层不出现表名与 SQL（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{EnsureDeliveryNoteRequest, ReissueDeliveryNoteRequest};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 升版次请求体（契约 `POST /delivery-notes/{note_no}/reissue`）。
#[derive(Debug, Deserialize)]
pub struct ReissueBody {
    pub reason: String,
    /// 触发重建的字段名（如 `receiver_address`），只参与幂等摘要。
    #[serde(default)]
    pub changes: Vec<String>,
}

/// `POST /api/v1/orders/{order_no}/delivery-note`（建单或取当前有效版本，U71）
pub async fn ensure(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "建单必须携带 Idempotency-Key")?;
    let request = EnsureDeliveryNoteRequest {
        order_no,
        idempotency_key,
    };
    let result = state
        .delivery_note_workflow()
        .ensure(Some(&view), &request)
        .await
        .map_err(ApiError)?;

    // 首次建单 201；已有有效版本或幂等重放 200（契约 POST 的两种成功码）。
    let status = if result.created && !result.replayed {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/orders/{order_no}/delivery-note`（打印视图）
pub async fn print_view(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_note_workflow()
        .print_view(Some(&view), &order_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/delivery-notes/{note_no}`（版本历史）
pub async fn history(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(note_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_note_workflow()
        .history(Some(&view), &note_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/delivery-notes/{note_no}/reissue`（作废旧版并升版次，U89）
pub async fn reissue(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(note_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ReissueBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "升版次必须携带 Idempotency-Key")?;
    let request = ReissueDeliveryNoteRequest {
        note_no,
        reason: body.reason,
        changes: body.changes,
        idempotency_key,
    };
    let result = state
        .delivery_note_workflow()
        .reissue(Some(&view), &request)
        .await
        .map_err(ApiError)?;

    // 契约：升版首次 201；同键重放 200（响应体是首次那份）。
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// 契约把 `Idempotency-Key` 标为 required：缺失按 422 明确拒绝，不偷偷当首次请求。
fn require_idempotency_key(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}
