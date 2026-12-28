//! 退款路由（M4-04）：发起/登记、详情、线下确认、未知态查单、失败重试、后台列表。
//!
//! HTTP 层只做协议转换与幂等键必填校验；退款状态机、资金事务与权限范围都在用例层。
//! 本层不出现 SQL 或表名（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{CreateRefundRequest, RefundAndCloseRequest, RefundListRequest};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 发起/登记退款请求体（契约 `POST /after-sales/{after_sale_no}/refund`）。
#[derive(Debug, Deserialize)]
pub struct CreateRefundBody {
    pub channel: Option<String>,
    pub amount_cent: Option<i64>,
    pub refund_person: Option<String>,
    pub payee: Option<String>,
    pub voucher_file_id: Option<i64>,
    pub offline_paid_date: Option<String>,
    pub remark: Option<String>,
}

/// 「退款并关单」请求体（契约 `POST /orders/{order_no}/refund-and-close`，M4-09 R3）。
#[derive(Debug, Deserialize)]
pub struct RefundAndCloseBody {
    pub refund_person: String,
    pub payee: String,
    pub voucher_file_id: i64,
    pub offline_paid_date: Option<String>,
    pub remark: Option<String>,
}

/// 退款列表查询。
#[derive(Debug, Deserialize)]
pub struct RefundListQuery {
    pub status: Option<String>,
    pub channel: Option<String>,
    pub order_no: Option<String>,
    pub after_sale_no: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

fn require_idempotency(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}

/// `POST /api/v1/after-sales/{after_sale_no}/refund`
pub async fn create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(after_sale_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CreateRefundBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "发起退款必须携带 Idempotency-Key")?;
    let request = CreateRefundRequest {
        after_sale_no,
        channel: body.channel,
        amount_cent: body.amount_cent,
        refund_person: body.refund_person,
        payee: body.payee,
        voucher_file_id: body.voucher_file_id,
        offline_paid_date: body.offline_paid_date,
        remark: body.remark.unwrap_or_default(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .refund_workflow()
        .create(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `GET /api/v1/refunds/{refund_no}`
pub async fn detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(refund_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .refund_workflow()
        .detail(Some(&view), &refund_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/refunds/{refund_no}/confirm`
pub async fn confirm(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(refund_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认退款必须携带 Idempotency-Key")?;
    let request_id = request_id::current();
    let result = state
        .refund_workflow()
        .confirm(
            Some(&view),
            &refund_no,
            &idempotency_key,
            request_id.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/refunds/{refund_no}/query`
pub async fn query(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(refund_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "查询退款必须携带 Idempotency-Key")?;
    let request_id = request_id::current();
    let result = state
        .refund_workflow()
        .query(
            Some(&view),
            &refund_no,
            &idempotency_key,
            request_id.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/refunds/{refund_no}/retry`
pub async fn retry(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(refund_no): Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "重试退款必须携带 Idempotency-Key")?;
    let request_id = request_id::current();
    let result = state
        .refund_workflow()
        .retry(
            Some(&view),
            &refund_no,
            &idempotency_key,
            request_id.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    // 首次 201；同键重放/跨事务窗口（P2-1）返回已有退款单 200。
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/refunds`
pub async fn admin_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<RefundListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = RefundListRequest {
        status: query.status,
        channel: query.channel,
        order_no: query.order_no,
        after_sale_no: query.after_sale_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .refund_workflow()
        .admin_list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/orders/{order_no}/refund-and-close`
///
/// M4-09 R3：未出库订单发生退款后不得出库，本动作补退剩余金额并整单关闭。
pub async fn refund_and_close(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RefundAndCloseBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "退款并关单必须携带 Idempotency-Key")?;
    let request = RefundAndCloseRequest {
        order_no,
        refund_person: body.refund_person,
        payee: body.payee,
        voucher_file_id: body.voucher_file_id,
        offline_paid_date: body.offline_paid_date,
        remark: body.remark.unwrap_or_default(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .refund_workflow()
        .refund_and_close(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}
