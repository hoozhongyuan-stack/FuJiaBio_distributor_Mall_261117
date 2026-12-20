//! 采购与供应商路由（M4-07）：供应商档案、采购单 / 入库 / 退货、供应商付款、期间对账与往来对账。
//!
//! HTTP 层只做协议转换与幂等键必填校验；授权项、数据范围、锁序与恒等式全部在
//! `PurchaseWorkflow` 完成，本层不出现 SQL 或表名（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use b2b_core::AppError;
use b2b_workflows::{
    ClosePurchaseOrderRequest, ConfirmPurchaseDocRequest, ConfirmSupplierSettlementRequest,
    CreatePurchaseOrderItem, CreatePurchaseOrderRequest, CreatePurchaseReceiptItem,
    CreatePurchaseReceiptRequest, CreatePurchaseReturnItem, CreatePurchaseReturnRequest,
    CreateSupplierPaymentRequest, CreateSupplierRequest, CreateSupplierSettlementRequest,
    ListPurchaseDocsRequest, ListSupplierLedgerRequest, ListSupplierPaymentsRequest,
    ListSupplierReconciliationRequest, ListSupplierSettlementsRequest, ListSuppliersRequest,
    PurchaseOrderActionRequest, SetSupplierStatusRequest, UpdateSupplierRequest,
    VoidSupplierSettlementRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct SuppliersQuery {
    pub status: Option<String>,
    pub keyword: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SupplierLedgerQuery {
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct PurchaseDocsQuery {
    pub supplier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    /// 上级单据：入库单列表按 `po_id`、退货单列表按 `receipt_id`。
    pub parent_id: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SupplierPaymentsQuery {
    pub supplier_id: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SupplierSettlementsQuery {
    pub supplier_id: Option<i64>,
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SupplierReconciliationQuery {
    pub supplier_id: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSupplierBody {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub contact_name: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSupplierBody {
    pub name: String,
    #[serde(default)]
    pub contact_name: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct SetSupplierStatusBody {
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct CreatePurchaseOrderItemBody {
    pub sku_code: String,
    pub unit_name: String,
    pub qty_ordered: i64,
    pub unit_price_cent: i64,
}

#[derive(Debug, Deserialize)]
pub struct CreatePurchaseOrderBody {
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: Option<String>,
    #[serde(default)]
    pub remark: String,
    pub items: Vec<CreatePurchaseOrderItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct ClosePurchaseOrderBody {
    pub reason: String,
}

#[derive(Debug, Deserialize)]
pub struct CreatePurchaseReceiptItemBody {
    pub po_item_id: i64,
    pub qty_base: i64,
}

#[derive(Debug, Deserialize)]
pub struct CreatePurchaseReceiptBody {
    pub po_no: String,
    pub business_date: Option<String>,
    #[serde(default)]
    pub remark: String,
    pub items: Vec<CreatePurchaseReceiptItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct CreatePurchaseReturnItemBody {
    pub receipt_item_id: i64,
    pub qty_base: i64,
}

#[derive(Debug, Deserialize)]
pub struct CreatePurchaseReturnBody {
    pub receipt_no: String,
    pub business_date: Option<String>,
    pub reason: String,
    pub evidence_file_id: Option<i64>,
    pub items: Vec<CreatePurchaseReturnItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSupplierPaymentBody {
    pub supplier_id: i64,
    pub kind: String,
    pub amount_cent: i64,
    pub business_date: Option<String>,
    pub method: String,
    pub voucher_file_id: Option<i64>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateSupplierSettlementBody {
    pub supplier_id: i64,
    pub period_start: String,
    pub period_end: String,
    pub expected_closing_cent: Option<i64>,
}

fn require_idempotency(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}

fn docs_request(query: PurchaseDocsQuery) -> ListPurchaseDocsRequest {
    ListPurchaseDocsRequest {
        supplier_id: query.supplier_id,
        warehouse_id: query.warehouse_id,
        status: query.status,
        parent_id: query.parent_id,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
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

// ---------------------------------------------------------------- 供应商

/// `GET /api/v1/admin/suppliers`
pub async fn list_suppliers(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SuppliersQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListSuppliersRequest {
        status: query.status,
        keyword: query.keyword,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .purchase_workflow()
        .list_suppliers(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/suppliers`
pub async fn create_supplier(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateSupplierBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let request = CreateSupplierRequest {
        code: body.code,
        name: body.name,
        contact_name: body.contact_name,
        phone: body.phone,
        address: body.address,
        note: body.note,
    };
    let created = state
        .purchase_workflow()
        .create_supplier(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PUT /api/v1/admin/suppliers/{supplier_id}`
pub async fn update_supplier(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(supplier_id): Path<i64>,
    Json(body): Json<UpdateSupplierBody>,
) -> Result<Json<Value>, ApiError> {
    let request = UpdateSupplierRequest {
        supplier_id,
        name: body.name,
        contact_name: body.contact_name,
        phone: body.phone,
        address: body.address,
        note: body.note,
    };
    let updated = state
        .purchase_workflow()
        .update_supplier(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `PUT /api/v1/admin/suppliers/{supplier_id}/status`
pub async fn set_supplier_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(supplier_id): Path<i64>,
    Json(body): Json<SetSupplierStatusBody>,
) -> Result<Json<Value>, ApiError> {
    let request = SetSupplierStatusRequest {
        supplier_id,
        status: body.status,
    };
    let updated = state
        .purchase_workflow()
        .set_supplier_status(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `GET /api/v1/admin/suppliers/{supplier_id}/ledger`
pub async fn supplier_ledger(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(supplier_id): Path<i64>,
    Query(query): Query<SupplierLedgerQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListSupplierLedgerRequest {
        supplier_id,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .purchase_workflow()
        .supplier_ledger(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

// ---------------------------------------------------------------- 采购单

/// `GET /api/v1/admin/purchase-orders`
pub async fn list_purchase_orders(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<PurchaseDocsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .purchase_workflow()
        .list_purchase_orders(Some(&view), &docs_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/purchase-orders`
pub async fn create_purchase_order(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreatePurchaseOrderBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "新建采购单必须携带 Idempotency-Key")?;
    let request = CreatePurchaseOrderRequest {
        supplier_id: body.supplier_id,
        warehouse_id: body.warehouse_id,
        business_date: body.business_date,
        remark: body.remark,
        items: body
            .items
            .into_iter()
            .map(|item| CreatePurchaseOrderItem {
                sku_code: item.sku_code,
                unit_name: item.unit_name,
                qty_ordered: item.qty_ordered,
                unit_price_cent: item.unit_price_cent,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .create_purchase_order(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/purchase-orders/{po_no}`
pub async fn purchase_order_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(po_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .purchase_workflow()
        .purchase_order_detail(Some(&view), &po_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/purchase-orders/{po_no}/submit`
pub async fn submit_purchase_order(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(po_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "提交采购单必须携带 Idempotency-Key")?;
    let request = PurchaseOrderActionRequest {
        po_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .submit_purchase_order(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/purchase-orders/{po_no}/close`
pub async fn close_purchase_order(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(po_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ClosePurchaseOrderBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "关闭采购单必须携带 Idempotency-Key")?;
    let request = ClosePurchaseOrderRequest {
        po_no,
        reason: body.reason,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .close_purchase_order(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/purchase-orders/{po_no}/cancel`
pub async fn cancel_purchase_order(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(po_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "取消采购单必须携带 Idempotency-Key")?;
    let request = PurchaseOrderActionRequest {
        po_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .cancel_purchase_order(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 入库单

/// `GET /api/v1/admin/purchase-receipts`
pub async fn list_purchase_receipts(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<PurchaseDocsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .purchase_workflow()
        .list_purchase_receipts(Some(&view), &docs_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/purchase-receipts`
pub async fn create_purchase_receipt(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreatePurchaseReceiptBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "新建入库单必须携带 Idempotency-Key")?;
    let request = CreatePurchaseReceiptRequest {
        po_no: body.po_no,
        business_date: body.business_date,
        remark: body.remark,
        items: body
            .items
            .into_iter()
            .map(|item| CreatePurchaseReceiptItem {
                po_item_id: item.po_item_id,
                qty_base: item.qty_base,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .create_purchase_receipt(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/purchase-receipts/{receipt_no}`
pub async fn purchase_receipt_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(receipt_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .purchase_workflow()
        .purchase_receipt_detail(Some(&view), &receipt_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/purchase-receipts/{receipt_no}/confirm`
pub async fn confirm_purchase_receipt(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(receipt_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认入库必须携带 Idempotency-Key")?;
    let request = ConfirmPurchaseDocRequest {
        doc_no: receipt_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .confirm_purchase_receipt(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 退货单

/// `GET /api/v1/admin/purchase-returns`
pub async fn list_purchase_returns(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<PurchaseDocsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .purchase_workflow()
        .list_purchase_returns(Some(&view), &docs_request(query))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/purchase-returns`
pub async fn create_purchase_return(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreatePurchaseReturnBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "新建退货单必须携带 Idempotency-Key")?;
    let request = CreatePurchaseReturnRequest {
        receipt_no: body.receipt_no,
        business_date: body.business_date,
        reason: body.reason,
        evidence_file_id: body.evidence_file_id,
        items: body
            .items
            .into_iter()
            .map(|item| CreatePurchaseReturnItem {
                receipt_item_id: item.receipt_item_id,
                qty_base: item.qty_base,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .create_purchase_return(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/purchase-returns/{return_no}`
pub async fn purchase_return_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(return_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .purchase_workflow()
        .purchase_return_detail(Some(&view), &return_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/purchase-returns/{return_no}/confirm`
pub async fn confirm_purchase_return(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(return_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认退货必须携带 Idempotency-Key")?;
    let request = ConfirmPurchaseDocRequest {
        doc_no: return_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .confirm_purchase_return(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 付款 / 收回退款

/// `GET /api/v1/admin/supplier-payments`
pub async fn list_supplier_payments(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SupplierPaymentsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListSupplierPaymentsRequest {
        supplier_id: query.supplier_id,
        kind: query.kind,
        status: query.status,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .purchase_workflow()
        .list_supplier_payments(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/supplier-payments`
pub async fn create_supplier_payment(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateSupplierPaymentBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "登记供应商付款必须携带 Idempotency-Key")?;
    let request = CreateSupplierPaymentRequest {
        supplier_id: body.supplier_id,
        kind: body.kind,
        amount_cent: body.amount_cent,
        business_date: body.business_date,
        method: body.method,
        voucher_file_id: body.voucher_file_id,
        note: body.note,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .create_supplier_payment(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `POST /api/v1/admin/supplier-payments/{payment_no}/confirm`
pub async fn confirm_supplier_payment(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(payment_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认供应商付款必须携带 Idempotency-Key")?;
    let request = ConfirmPurchaseDocRequest {
        doc_no: payment_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .confirm_supplier_payment(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 期间对账单

/// `GET /api/v1/admin/supplier-settlements`
pub async fn list_supplier_settlements(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SupplierSettlementsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListSupplierSettlementsRequest {
        supplier_id: query.supplier_id,
        status: query.status,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .purchase_workflow()
        .list_supplier_settlements(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/supplier-settlements`
pub async fn create_supplier_settlement(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateSupplierSettlementBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "生成供应商对账单必须携带 Idempotency-Key")?;
    let request = CreateSupplierSettlementRequest {
        supplier_id: body.supplier_id,
        period_start: body.period_start,
        period_end: body.period_end,
        expected_closing_cent: body.expected_closing_cent,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .create_supplier_settlement(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `POST /api/v1/admin/supplier-settlements/{settlement_id}/confirm`
pub async fn confirm_supplier_settlement(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "确认供应商对账单必须携带 Idempotency-Key")?;
    let request = ConfirmSupplierSettlementRequest {
        settlement_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .confirm_supplier_settlement(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/supplier-settlements/{settlement_id}/void`
pub async fn void_supplier_settlement(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(settlement_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "作废供应商对账单必须携带 Idempotency-Key")?;
    let request = VoidSupplierSettlementRequest {
        settlement_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .purchase_workflow()
        .void_supplier_settlement(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 往来对账

/// `GET /api/v1/admin/reconciliations/suppliers`
pub async fn supplier_reconciliation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SupplierReconciliationQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListSupplierReconciliationRequest {
        supplier_id: query.supplier_id,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .purchase_workflow()
        .list_supplier_reconciliation(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/reconciliations/suppliers/export`
pub async fn export_supplier_reconciliation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SupplierReconciliationQuery>,
) -> Result<Response, ApiError> {
    let request = ListSupplierReconciliationRequest {
        supplier_id: query.supplier_id,
        page: query.page.unwrap_or(1),
        // 缺省交给用例层取导出上限（不静默截断）。
        page_size: query.page_size.unwrap_or(0),
    };
    let csv = state
        .purchase_workflow()
        .export_supplier_reconciliation(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(csv_response("supplier-reconciliation.csv", csv))
}
