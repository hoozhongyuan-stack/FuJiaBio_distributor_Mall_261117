//! 平台路由（④ 编号接线 + ⑤ 幂等）。
//!
//! `POST /api/v1/platform/document-numbers` 是取号在 HTTP 层的唯一入口：
//! 带 `Idempotency-Key` 时同键同参重放首次结果，同键不同参 409 `IDEMPOTENCY_KEY_REUSED`。

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use b2b_workflows::IssueDocumentNoRequest;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::routes::admin;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 幂等键请求头（与 AGENTS.md R7 的请求级幂等一致）。
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

#[derive(Debug, Deserialize)]
pub struct IssueDocumentNoBody {
    pub prefix: String,
    pub business_date: Option<NaiveDate>,
}

#[derive(Debug, Serialize)]
pub struct IssueDocumentNoResponse {
    pub document_no: String,
    pub replayed: bool,
}

/// `POST /api/v1/platform/document-numbers`
pub async fn issue_document_no(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<IssueDocumentNoBody>,
) -> Result<Json<IssueDocumentNoResponse>, ApiError> {
    admin::require_permission(&view, "order.edit")?;

    let idempotency_key = headers
        .get(IDEMPOTENCY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned);

    let issued = state
        .issue_document_no_workflow()
        .execute(IssueDocumentNoRequest {
            actor: view.session.identity_id,
            prefix: body.prefix,
            business_date: body.business_date,
            idempotency_key,
        })
        .await
        .map_err(ApiError)?;

    Ok(Json(IssueDocumentNoResponse {
        document_no: issued.document_no,
        replayed: issued.replayed,
    }))
}
