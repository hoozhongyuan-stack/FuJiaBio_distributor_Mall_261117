//! 财务路由（M3-10）：代收交款列表/确认、纸质回单聚合/明细/交回登记。
//!
//! 只做三件事：取幂等键、调用用例、返回 JSON；权限与数据范围由用例层判定
//! （`collection.confirm` / `receipt.confirm`，财务四维默认全部仓库/业务员）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use b2b_core::{AppError, FieldError};
use b2b_workflows::{
    ConfirmCollectionRequest, ListCashCollectionsRequest, ListPaperReceiptsRequest,
    ReceiveReceiptRequest, RecoveryRecordRequest, SalesReceiptRequest, VarianceRegisterRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 代收交款列表查询（契约 `GET /admin/cash-collections`）。
#[derive(Debug, Deserialize)]
pub struct AdminCashCollectionsQuery {
    pub courier_id: Option<i64>,
    pub status: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 登记交款请求体（契约 `POST /cash-collections/{task_no}/confirm`）。
#[derive(Debug, Deserialize)]
pub struct ConfirmCollectionBody {
    pub amount_cent: i64,
    pub voucher_file_id: Option<i64>,
}

/// 回单聚合列表查询（契约 `GET /admin/paper-receipts`）。
#[derive(Debug, Deserialize)]
pub struct AdminPaperReceiptsQuery {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub note_no: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 兼容回单列表查询（契约 `GET /paper-receipts`）。
#[derive(Debug, Deserialize)]
pub struct LegacyPaperReceiptsQuery {
    pub receipt_status: Option<String>,
    pub courier_id: Option<i64>,
}

/// 回单交回请求体（契约 `POST /paper-receipts/{receipt_id}/receive`）。
#[derive(Debug, Deserialize)]
pub struct ReceiveReceiptBody {
    pub archived_location: Option<String>,
    pub remark: Option<String>,
}

/// `GET /api/v1/admin/cash-collections`
pub async fn list_cash_collections(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminCashCollectionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListCashCollectionsRequest {
        courier_id: query.courier_id,
        status: query.status,
        from: query.from,
        to: query.to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .collection_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/cash-collections/{task_no}/confirm`
pub async fn confirm_collection(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ConfirmCollectionBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "登记交款必须携带 Idempotency-Key",
        )]))
    })?;
    let request = ConfirmCollectionRequest {
        task_no,
        amount_cent: body.amount_cent,
        voucher_file_id: body.voucher_file_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let response = state
        .collection_workflow()
        .confirm(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(response))
}

/// `GET /api/v1/admin/paper-receipts`
pub async fn list_paper_receipts(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminPaperReceiptsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListPaperReceiptsRequest {
        status: query.status,
        courier_id: query.courier_id,
        note_no: query.note_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .receipt_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/paper-receipts`（兼容：按送货单聚合的数组，无分页）
pub async fn list_paper_receipts_legacy(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<LegacyPaperReceiptsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .receipt_workflow()
        .list_array(
            Some(&view),
            query.receipt_status.as_deref(),
            query.courier_id,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/paper-receipts/{note_no}`（某送货单聚合行 + 逐页明细）
pub async fn paper_receipt_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(note_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .receipt_workflow()
        .detail(Some(&view), &note_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// 差异核对登记查询（`GET /admin/finance/variance-register`，只读）。
#[derive(Debug, Deserialize)]
pub struct VarianceRegisterQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub warehouse_id: Option<i64>,
    pub kind: Option<String>,
    pub transfer_no: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 销售收款查询（`GET /admin/finance/sales-receipts`，只读）。
/// `settlement_id` 为对账页抽屉的客户维度定位参数（等价 `customer_id`）。
#[derive(Debug, Deserialize)]
pub struct SalesReceiptQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub customer_id: Option<i64>,
    pub settlement_id: Option<i64>,
    pub order_id: Option<i64>,
    pub method: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 回收记录查询（`GET /admin/finance/recovery-records`，只读）。
#[derive(Debug, Deserialize)]
pub struct RecoveryRecordQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub customer_id: Option<i64>,
    pub order_id: Option<i64>,
    pub recovery_product_id: Option<i64>,
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// `GET /api/v1/admin/finance/variance-register`
pub async fn variance_register(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<VarianceRegisterQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = VarianceRegisterRequest {
        from: query.from,
        to: query.to,
        warehouse_id: query.warehouse_id,
        kind: query.kind,
        transfer_no: query.transfer_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .finance_read_workflow()
        .variance_register(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/finance/sales-receipts`
pub async fn sales_receipts(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SalesReceiptQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = SalesReceiptRequest {
        from: query.from,
        to: query.to,
        customer_id: query.customer_id.or(query.settlement_id),
        order_id: query.order_id,
        method: query.method,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .finance_read_workflow()
        .sales_receipts(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/finance/recovery-records`
pub async fn recovery_records(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<RecoveryRecordQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = RecoveryRecordRequest {
        from: query.from,
        to: query.to,
        customer_id: query.customer_id,
        order_id: query.order_id,
        recovery_product_id: query.recovery_product_id,
        status: query.status,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .finance_read_workflow()
        .recovery_records(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/paper-receipts/batch-confirm`（S15：批量核对回单）
pub async fn batch_confirm_paper_receipts(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<BatchConfirmReceiptsBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "批量核对回单必须携带 Idempotency-Key",
        )]))
    })?;
    let request = b2b_workflows::BatchConfirmReceiptsRequest {
        receipt_ids: body.receipt_ids,
        archived_location: body.archived_location,
        remark: body.remark,
        idempotency_key,
        request_id: request_id::current(),
    };
    let (_, response) = state
        .receipt_workflow()
        .batch_confirm(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(response))
}

/// 批量核对回单请求体。
#[derive(Debug, Deserialize)]
pub struct BatchConfirmReceiptsBody {
    pub receipt_ids: Vec<i64>,
    pub archived_location: Option<String>,
    pub remark: Option<String>,
}

/// `POST /api/v1/paper-receipts/{receipt_id}/receive`
pub async fn receive_paper_receipt(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(receipt_id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<ReceiveReceiptBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "登记回单必须携带 Idempotency-Key",
        )]))
    })?;
    let request = ReceiveReceiptRequest {
        receipt_id,
        archived_location: body.archived_location,
        remark: body.remark,
        idempotency_key,
        request_id: request_id::current(),
    };
    let response = state
        .receipt_workflow()
        .receive(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(response))
}
