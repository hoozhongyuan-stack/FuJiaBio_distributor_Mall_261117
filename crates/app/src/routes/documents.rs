//! 送货单与打印任务路由（M3-03/M3-04）：建单 / 打印视图 / 版本历史 / 升版次 /
//! 建任务 / 确认出纸 / 登记失败 / 批量。
//!
//! 只做三件事：取幂等键、调用用例、按结果选状态码。快照字段、版本规则与打印轴
//! 状态迁移全部由用例层与模块门面完成，本层不出现表名与 SQL（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{
    BatchPrintRequest, ConfirmPrintJobRequest, CreatePrintJobRequest, EnsureDeliveryNoteRequest,
    FailPrintJobRequest, ReissueDeliveryNoteRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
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

/// 打印视图查询（评审 F：按页展开，缺省第 1 页）。
#[derive(Debug, Deserialize)]
pub struct PrintViewQuery {
    pub page: Option<i32>,
}

/// 建打印任务请求体（契约 `POST /delivery-notes/{note_no}/print-jobs`）。
#[derive(Debug, Deserialize)]
pub struct CreatePrintJobBody {
    #[serde(default = "default_pages")]
    pub pages: i32,
    #[serde(default)]
    pub is_reprint: bool,
    pub reprint_reason: Option<String>,
}

fn default_pages() -> i32 {
    1
}

/// 登记打印失败请求体（契约 `POST /print-jobs/{job_id}/fail`）。
#[derive(Debug, Deserialize)]
pub struct FailPrintJobBody {
    pub reason: String,
}

/// 批量打印请求体（契约 `POST /print-jobs/batch`）。
#[derive(Debug, Deserialize)]
pub struct BatchPrintBody {
    pub order_nos: Vec<String>,
    #[serde(default = "default_skip_printed")]
    pub skip_printed: bool,
}

fn default_skip_printed() -> bool {
    true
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

/// `GET /api/v1/orders/{order_no}/delivery-note?page=N`（打印视图，按页展开）
pub async fn print_view(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    Query(query): Query<PrintViewQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_note_workflow()
        .print_view(Some(&view), &order_no, query.page)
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

/// `POST /api/v1/delivery-notes/{note_no}/print-jobs`（建打印任务/补打，PJ1/PJ5）
pub async fn create_print_job(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(note_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CreatePrintJobBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key =
        require_idempotency_key(&headers, "创建打印任务必须携带 Idempotency-Key")?;
    let request = CreatePrintJobRequest {
        note_no,
        pages: body.pages,
        is_reprint: body.is_reprint,
        reprint_reason: body.reprint_reason,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .print_workflow()
        .create_job(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    // 契约：首次建任务 201；同键重放返回首次那份 200。
    let status = if result.created && !result.replayed {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(result.response)))
}

/// `POST /api/v1/print-jobs/{job_id}/confirm`（人工确认出纸，PJ2）
pub async fn confirm_print_job(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(job_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "确认出纸必须携带 Idempotency-Key")?;
    let request = ConfirmPrintJobRequest {
        job_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .print_workflow()
        .confirm(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/print-jobs/{job_id}/fail`（登记打印失败/卡纸，PJ3）
pub async fn fail_print_job(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(job_id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<FailPrintJobBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency_key(&headers, "登记打印失败必须携带 Idempotency-Key")?;
    let request = FailPrintJobRequest {
        job_id,
        reason: body.reason,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .print_workflow()
        .fail(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/print-jobs/batch`（批量打印，缺口 #4）
pub async fn batch_print_jobs(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<BatchPrintBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "批量打印必须携带 Idempotency-Key")?;
    let request = BatchPrintRequest {
        order_nos: body.order_nos,
        skip_printed: body.skip_printed,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .print_workflow()
        .batch(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}
