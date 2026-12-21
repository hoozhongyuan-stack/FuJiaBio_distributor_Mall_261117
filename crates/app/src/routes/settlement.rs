//! 结算与对账路由（M4-06）：提成结算、配送费结算、客户/配送员对账与导出。
//!
//! HTTP 层只做协议转换与幂等键必填校验；授权项、四维范围、锁序与恒等式全部在
//! `SettlementWorkflow` 完成，本层不出现 SQL 或表名（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use b2b_core::AppError;
use b2b_workflows::{
    ConfirmSettlementRequest, CreateSettlementRequest, ListReconciliationRequest,
    ListSettlementItemsRequest, ListSettlementsRequest, PaySettlementRequest,
    VoidSettlementRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SettlementItemsQuery {
    pub subject_id: Option<i64>,
    pub period_start: Option<String>,
    pub period_end: Option<String>,
    pub only_unsettled: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SettlementsQuery {
    pub subject_id: Option<i64>,
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ReconciliationQuery {
    pub subject_id: Option<i64>,
    pub period_start: Option<String>,
    pub period_end: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSettlementBody {
    pub subject_id: i64,
    pub period_start: String,
    pub period_end: String,
}

#[derive(Debug, Deserialize)]
pub struct PaySettlementBody {
    pub amount_cent: Option<i64>,
    /// 付款方式闭集：`bank` / `cash` / `wechat` / `alipay` / `other`（M4-09 G2）。
    pub method: String,
    #[serde(default)]
    pub account: String,
    pub voucher_file_id: Option<i64>,
    #[serde(default)]
    pub note: String,
}

fn require_idempotency(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}

fn items_request(query: SettlementItemsQuery) -> ListSettlementItemsRequest {
    ListSettlementItemsRequest {
        subject_id: query.subject_id,
        period_start: query.period_start,
        period_end: query.period_end,
        only_unsettled: query.only_unsettled.unwrap_or(false),
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    }
}

fn settlements_request(query: SettlementsQuery) -> ListSettlementsRequest {
    ListSettlementsRequest {
        subject_id: query.subject_id,
        status: query.status,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    }
}

fn reconciliation_request(query: ReconciliationQuery) -> ListReconciliationRequest {
    ListReconciliationRequest {
        subject_id: query.subject_id,
        period_start: query.period_start,
        period_end: query.period_end,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    }
}

/// 导出请求：`page_size` 缺省交给用例层取导出上限（不再固定 1000 行静默截断）。
fn export_settlements_request(query: SettlementsQuery) -> ListSettlementsRequest {
    ListSettlementsRequest {
        subject_id: query.subject_id,
        status: query.status,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(0),
    }
}

fn export_reconciliation_request(query: ReconciliationQuery) -> ListReconciliationRequest {
    ListReconciliationRequest {
        subject_id: query.subject_id,
        period_start: query.period_start,
        period_end: query.period_end,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(0),
    }
}

fn csv_response(file_name: &str, csv: String) -> Response {
    let disposition = format!("attachment; filename=\"{file_name}\"");
    let mut response = csv.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

/// `GET /api/v1/admin/commission/items`
pub async fn commission_items(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SettlementItemsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .list_commission_items(Some(&view), &items_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/delivery-fee/items`
pub async fn delivery_fee_items(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SettlementItemsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .list_delivery_fee_items(Some(&view), &items_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/commission/settlements`
pub async fn commission_settlements(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SettlementsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .list_commission_settlements(Some(&view), &settlements_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/delivery-fee/settlements`
pub async fn delivery_fee_settlements(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SettlementsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .list_delivery_fee_settlements(Some(&view), &settlements_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/commission/settlements`
pub async fn create_commission_settlement(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateSettlementBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "生成提成结算单必须携带 Idempotency-Key")?;
    let request = CreateSettlementRequest {
        subject_id: body.subject_id,
        period_start: body.period_start,
        period_end: body.period_end,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .create_commission_settlement(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `POST /api/v1/admin/delivery-fee/settlements`
pub async fn create_delivery_fee_settlement(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateSettlementBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "生成配送费结算单必须携带 Idempotency-Key")?;
    let request = CreateSettlementRequest {
        subject_id: body.subject_id,
        period_start: body.period_start,
        period_end: body.period_end,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .create_delivery_fee_settlement(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/commission/settlements/{settlement_no}`
pub async fn commission_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .commission_detail(Some(&view), &settlement_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/delivery-fee/settlements/{settlement_no}`
pub async fn delivery_fee_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .delivery_fee_detail(Some(&view), &settlement_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/commission/settlements/{settlement_no}/confirm`
pub async fn confirm_commission(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认提成结算必须携带 Idempotency-Key")?;
    let request = ConfirmSettlementRequest {
        settlement_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .confirm_commission(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/delivery-fee/settlements/{settlement_no}/confirm`
pub async fn confirm_delivery_fee(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认配送费结算必须携带 Idempotency-Key")?;
    let request = ConfirmSettlementRequest {
        settlement_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .confirm_delivery_fee(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/commission/settlements/{settlement_no}/pay`
pub async fn pay_commission(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<PaySettlementBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "登记提成结算付款必须携带 Idempotency-Key")?;
    let request = PaySettlementRequest {
        settlement_no,
        amount_cent: body.amount_cent,
        method: body.method,
        account: body.account,
        voucher_file_id: body.voucher_file_id,
        note: body.note,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .pay_commission(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/delivery-fee/settlements/{settlement_no}/pay`
pub async fn pay_delivery_fee(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<PaySettlementBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "登记配送费结算付款必须携带 Idempotency-Key")?;
    let request = PaySettlementRequest {
        settlement_no,
        amount_cent: body.amount_cent,
        method: body.method,
        account: body.account,
        voucher_file_id: body.voucher_file_id,
        note: body.note,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .pay_delivery_fee(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `GET /api/v1/admin/reconciliations/customers`
pub async fn customer_reconciliation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ReconciliationQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .list_customer_reconciliation(Some(&view), &reconciliation_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/reconciliations/couriers`
pub async fn courier_reconciliation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ReconciliationQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .settlement_workflow()
        .list_courier_reconciliation(Some(&view), &reconciliation_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/commission/settlements/export`
pub async fn export_commission_settlements(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SettlementsQuery>,
) -> Result<Response, ApiError> {
    let csv = state
        .settlement_workflow()
        .export_commission_settlements(Some(&view), &export_settlements_request(query))
        .await
        .map_err(ApiError)?;
    Ok(csv_response("commission-settlements.csv", csv))
}

/// `GET /api/v1/admin/delivery-fee/settlements/export`
pub async fn export_delivery_fee_settlements(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SettlementsQuery>,
) -> Result<Response, ApiError> {
    let csv = state
        .settlement_workflow()
        .export_delivery_fee_settlements(Some(&view), &export_settlements_request(query))
        .await
        .map_err(ApiError)?;
    Ok(csv_response("delivery-fee-settlements.csv", csv))
}

/// `GET /api/v1/admin/reconciliations/customers/export`
pub async fn export_customer_reconciliation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ReconciliationQuery>,
) -> Result<Response, ApiError> {
    let csv = state
        .settlement_workflow()
        .export_customer_reconciliation(Some(&view), &export_reconciliation_request(query))
        .await
        .map_err(ApiError)?;
    Ok(csv_response("customer-reconciliation.csv", csv))
}

/// `POST /api/v1/admin/commission/settlements/{settlement_no}/void`
pub async fn void_commission(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "作废提成结算必须携带 Idempotency-Key")?;
    let request = VoidSettlementRequest {
        settlement_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .void_commission(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/delivery-fee/settlements/{settlement_no}/void`
pub async fn void_delivery_fee(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "作废配送费结算必须携带 Idempotency-Key")?;
    let request = VoidSettlementRequest {
        settlement_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .settlement_workflow()
        .void_delivery_fee(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}
