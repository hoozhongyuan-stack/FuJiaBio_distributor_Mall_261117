//! 发票与附件路由（M4-05）：抬头、申请、受理/退回、登记、详情/列表、红冲与私有附件下载。
//!
//! HTTP 层只做协议转换与幂等键必填校验；额度、授权、四维范围与锁序全部在
//! `InvoiceWorkflow` 完成，本层不出现 SQL 或表名（AGENTS.md R1/R2）。

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{
    CreateInvoiceApplicationRequest, CreateInvoiceTitleRequest, IssueInvoiceRequest,
    ListInvoiceRequest, RedFlushInvoiceRequest, ReviewInvoiceApplicationRequest,
    UpdateInvoiceTitleRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 上传请求体上限（略高于用例层的 5 MiB：超限由用例层回统一 422 信封）。
pub const UPLOAD_BODY_LIMIT: usize = 6 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct InvoiceTitleBody {
    pub title_type: String,
    pub title_name: String,
    pub tax_no: Option<String>,
    pub contact_phone: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateInvoiceApplicationBody {
    pub title_id: i64,
    pub amount_cent: i64,
}

#[derive(Debug, Deserialize)]
pub struct InvoiceListQuery {
    pub status: Option<String>,
    pub order_no: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ReviewInvoiceApplicationBody {
    pub decision: String,
    pub reject_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct IssueInvoiceBody {
    pub invoice_no: String,
    pub invoice_type: String,
    pub amount_cent: i64,
    pub issued_date: String,
    pub file_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RedFlushInvoiceBody {
    pub red_invoice_no: String,
    pub amount_cent: i64,
    pub reason: String,
    pub file_id: Option<i64>,
}

fn require_idempotency(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}

/// `GET /api/v1/customers/me/invoice-titles`
pub async fn list_titles(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .invoice_workflow()
        .list_titles(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/customers/me/invoice-titles`
pub async fn create_title(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<InvoiceTitleBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let request = CreateInvoiceTitleRequest {
        title_type: body.title_type,
        title_name: body.title_name,
        tax_no: body.tax_no,
        contact_phone: body.contact_phone,
    };
    let response = state
        .invoice_workflow()
        .create_title(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// `PUT /api/v1/customers/me/invoice-titles/{title_id}`
pub async fn update_title(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(title_id): Path<i64>,
    Json(body): Json<InvoiceTitleBody>,
) -> Result<Json<Value>, ApiError> {
    let request = UpdateInvoiceTitleRequest {
        title_type: body.title_type,
        title_name: body.title_name,
        tax_no: body.tax_no,
        contact_phone: body.contact_phone,
    };
    let response = state
        .invoice_workflow()
        .update_title(Some(&view), title_id, &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(response))
}

/// `DELETE /api/v1/customers/me/invoice-titles/{title_id}`
pub async fn delete_title(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(title_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let response = state
        .invoice_workflow()
        .delete_title(Some(&view), title_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(response))
}

/// `POST /api/v1/orders/{order_no}/invoice-applications`
pub async fn create_application(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CreateInvoiceApplicationBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "申请开票必须携带 Idempotency-Key")?;
    let request = CreateInvoiceApplicationRequest {
        order_no,
        title_id: body.title_id,
        amount_cent: body.amount_cent,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .invoice_workflow()
        .create_application(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/customers/me/invoice-applications`
pub async fn list_my_applications(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<InvoiceListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListInvoiceRequest {
        status: query.status,
        order_no: query.order_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .invoice_workflow()
        .list_my_applications(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/invoice-applications/{application_no}`
pub async fn application_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(application_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .invoice_workflow()
        .application_detail(Some(&view), &application_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/invoice-applications`
pub async fn list_admin_applications(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<InvoiceListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListInvoiceRequest {
        status: query.status,
        order_no: query.order_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .invoice_workflow()
        .list_admin_applications(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/invoice-applications/{application_no}/review`
pub async fn review_application(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(application_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ReviewInvoiceApplicationBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "审核发票申请必须携带 Idempotency-Key")?;
    let request = ReviewInvoiceApplicationRequest {
        application_no,
        decision: body.decision,
        reject_reason: body.reject_reason,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .invoice_workflow()
        .review_application(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/invoice-applications/{application_no}/issue`
pub async fn issue_invoice(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(application_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<IssueInvoiceBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "登记发票必须携带 Idempotency-Key")?;
    let request = IssueInvoiceRequest {
        application_no,
        invoice_no: body.invoice_no,
        invoice_type: body.invoice_type,
        amount_cent: body.amount_cent,
        issued_date: body.issued_date,
        file_id: body.file_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .invoice_workflow()
        .issue_invoice(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/invoices/{invoice_no}`
pub async fn invoice_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(invoice_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .invoice_workflow()
        .invoice_detail(Some(&view), &invoice_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/invoices/{invoice_no}/red-flush`
pub async fn red_flush_invoice(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(invoice_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RedFlushInvoiceBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "登记红字发票必须携带 Idempotency-Key")?;
    let request = RedFlushInvoiceRequest {
        invoice_no,
        red_invoice_no: body.red_invoice_no,
        amount_cent: body.amount_cent,
        reason: body.reason,
        file_id: body.file_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .invoice_workflow()
        .red_flush_invoice(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `GET /api/v1/admin/invoices`
pub async fn list_admin_invoices(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<InvoiceListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListInvoiceRequest {
        status: query.status,
        order_no: query.order_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .invoice_workflow()
        .list_admin_invoices(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/files`（附件上传，C26：类型/大小限制、默认 private、归属上传人）
pub async fn upload_file(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let idempotency_key = parse_idempotency_key(&headers)?;
    let request_id = request_id::current();
    let response = state
        .invoice_workflow()
        .upload_file(
            Some(&view),
            content_type.as_deref(),
            &body,
            idempotency_key.as_deref(),
            request_id.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// `GET /api/v1/files/{file_id}`（私有附件鉴权下载，D-M4-12 / U104 / U153）
pub async fn download_file(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(file_id): Path<i64>,
) -> Result<Response, ApiError> {
    // /files/0 与非正整数等非法 id 不前置特殊 404：统一走用例层「对象不存在」分支，
    // 与非正整数不存在时的 401/403/404 口径保持一致（V2-B-08 安全评审）。
    let file = state
        .invoice_workflow()
        .download_file(Some(&view), file_id)
        .await
        .map_err(ApiError)?;
    let mut response = file.bytes.into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&file.mime) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    let disposition = format!("attachment; filename=\"file-{}\"", file.file_id);
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}
