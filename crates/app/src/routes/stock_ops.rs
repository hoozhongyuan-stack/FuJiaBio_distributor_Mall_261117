//! 库存作业路由（M4-08）：盘点 / 缺货工单 / 调拨 / 报损与其他出库 / 损耗指标。
//!
//! HTTP 层只做协议转换与幂等键必填校验；授权项、数据范围、锁序与过账全部在
//! `StockOpsWorkflow` 完成，本层不出现 SQL 或表名（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::AppError;
use b2b_workflows::{
    CloseVarianceRequest, CreateStockCountRequest, CreateStockOutboundItem,
    CreateStockOutboundRequest, CreateStockTransferItem, CreateStockTransferRequest,
    ListInTransitRequest, ListShortageTicketsRequest, ListStockCountsRequest,
    ListStockOutboundsRequest, ListTransfersRequest, LossSummaryRequest, ReceiveTransferItem,
    ReceiveTransferRequest, RecordCountItem, RecordCountRequest, ShortageTicketActionRequest,
    StockCountActionRequest, StockOutboundActionRequest, TransferActionRequest, VarianceItem,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct StockCountsQuery {
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ShortageTicketsQuery {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub order_id: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct TransfersQuery {
    pub from_warehouse_id: Option<i64>,
    pub to_warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct InTransitQuery {
    pub warehouse_id: Option<i64>,
    pub overdue_only: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct StockOutboundsQuery {
    pub warehouse_id: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct LossSummaryQuery {
    pub warehouse_id: Option<i64>,
    pub month: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateStockCountBody {
    pub warehouse_id: i64,
    pub scope: String,
    pub category_id: Option<i64>,
    #[serde(default)]
    pub sku_ids: Vec<i64>,
    #[serde(default)]
    pub remark: String,
}

#[derive(Debug, Deserialize)]
pub struct RecordCountItemBody {
    pub sku_id: i64,
    pub counted_qty: i64,
    #[serde(default)]
    pub reason: String,
    pub unit_cost: Option<String>,
    pub disposition: Option<String>,
    pub disposition_warehouse_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RecordCountBody {
    pub items: Vec<RecordCountItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct ShortageTicketActionBody {
    pub action: String,
    pub resolution: Option<String>,
    pub to_warehouse_id: Option<i64>,
    #[serde(default)]
    pub result: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateTransferItemBody {
    pub sku_id: i64,
    pub qty: i64,
}

#[derive(Debug, Deserialize)]
pub struct CreateTransferBody {
    pub from_warehouse_id: i64,
    pub to_warehouse_id: i64,
    pub business_date: Option<String>,
    #[serde(default)]
    pub remark: String,
    pub items: Vec<CreateTransferItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct ReceiveTransferItemBody {
    pub sku_id: i64,
    pub qty: i64,
}

#[derive(Debug, Deserialize, Default)]
pub struct ReceiveTransferBody {
    #[serde(default)]
    pub items: Vec<ReceiveTransferItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct VarianceItemBody {
    pub sku_id: i64,
    pub qty: i64,
}

#[derive(Debug, Deserialize)]
pub struct CloseVarianceBody {
    pub kind: String,
    #[serde(default)]
    pub reason: String,
    pub items: Vec<VarianceItemBody>,
}

#[derive(Debug, Deserialize)]
pub struct CreateStockOutboundItemBody {
    pub sku_id: i64,
    pub qty: i64,
}

#[derive(Debug, Deserialize)]
pub struct CreateStockOutboundBody {
    pub warehouse_id: i64,
    pub kind: String,
    #[serde(default)]
    pub reason: String,
    pub items: Vec<CreateStockOutboundItemBody>,
}

fn require_idempotency(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}

// ---------------------------------------------------------------- 盘点

/// `GET /api/v1/admin/stock-counts`
pub async fn list_stock_counts(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<StockCountsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListStockCountsRequest {
        warehouse_id: query.warehouse_id,
        status: query.status,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .stock_ops_workflow()
        .list_stock_counts(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/stock-counts`
pub async fn create_stock_count(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateStockCountBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "新建盘点单必须携带 Idempotency-Key")?;
    let request = CreateStockCountRequest {
        warehouse_id: body.warehouse_id,
        scope: body.scope,
        category_id: body.category_id,
        sku_ids: body.sku_ids,
        remark: body.remark,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .create_stock_count(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/stock-counts/{count_no}`
pub async fn stock_count_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(count_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .stock_ops_workflow()
        .stock_count_detail(Some(&view), &count_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/stock-counts/{count_no}/start`
pub async fn start_stock_count(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(count_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "开始盘点必须携带 Idempotency-Key")?;
    let request = StockCountActionRequest {
        count_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .start_stock_count(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/stock-counts/{count_no}/count`
pub async fn record_count(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(count_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RecordCountBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "录入实盘必须携带 Idempotency-Key")?;
    let request = RecordCountRequest {
        count_no,
        items: body
            .items
            .into_iter()
            .map(|item| RecordCountItem {
                sku_id: item.sku_id,
                counted_qty: item.counted_qty,
                reason: item.reason,
                unit_cost: item.unit_cost,
                disposition: item.disposition,
                disposition_warehouse_id: item.disposition_warehouse_id,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .record_count(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/stock-counts/{count_no}/confirm`
pub async fn confirm_stock_count(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(count_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认盘点必须携带 Idempotency-Key")?;
    let request = StockCountActionRequest {
        count_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .confirm_stock_count(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 缺货工单

/// `GET /api/v1/admin/stock-shortage-tickets`
pub async fn list_shortage_tickets(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ShortageTicketsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListShortageTicketsRequest {
        status: query.status,
        warehouse_id: query.warehouse_id,
        order_id: query.order_id,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .stock_ops_workflow()
        .list_shortage_tickets(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/stock-shortage-tickets/{ticket_id}/action`
pub async fn shortage_ticket_action(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(ticket_id): Path<i64>,
    headers: HeaderMap,
    Json(body): Json<ShortageTicketActionBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "处理缺货工单必须携带 Idempotency-Key")?;
    let request = ShortageTicketActionRequest {
        ticket_id,
        action: body.action,
        resolution: body.resolution,
        to_warehouse_id: body.to_warehouse_id,
        result: body.result,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .shortage_ticket_action(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 调拨

/// `GET /api/v1/admin/transfers`
pub async fn list_transfers(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<TransfersQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListTransfersRequest {
        from_warehouse_id: query.from_warehouse_id,
        to_warehouse_id: query.to_warehouse_id,
        status: query.status,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .stock_ops_workflow()
        .list_transfers(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/transfers`
pub async fn create_transfer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateTransferBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency(&headers, "新建调拨单必须携带 Idempotency-Key")?;
    let request = CreateStockTransferRequest {
        from_warehouse_id: body.from_warehouse_id,
        to_warehouse_id: body.to_warehouse_id,
        business_date: body.business_date,
        remark: body.remark,
        items: body
            .items
            .into_iter()
            .map(|item| CreateStockTransferItem {
                sku_id: item.sku_id,
                qty: item.qty,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .create_transfer(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/transfers/in-transit`
pub async fn list_in_transit(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<InTransitQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListInTransitRequest {
        warehouse_id: query.warehouse_id,
        overdue_only: query.overdue_only.unwrap_or(false),
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .stock_ops_workflow()
        .list_in_transit(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/transfers/{transfer_no}`
pub async fn transfer_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(transfer_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .stock_ops_workflow()
        .transfer_detail(Some(&view), &transfer_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/transfers/{transfer_no}/confirm-out`
pub async fn confirm_transfer_out(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(transfer_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "确认调出必须携带 Idempotency-Key")?;
    let request = TransferActionRequest {
        transfer_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .confirm_transfer_out(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/transfers/{transfer_no}/receive`
pub async fn receive_transfer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(transfer_no): Path<String>,
    headers: HeaderMap,
    body: Option<Json<ReceiveTransferBody>>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "接收调拨必须携带 Idempotency-Key")?;
    let items = body
        .map(|Json(payload)| payload.items)
        .unwrap_or_default()
        .into_iter()
        .map(|item| ReceiveTransferItem {
            sku_id: item.sku_id,
            qty: item.qty,
        })
        .collect();
    let request = ReceiveTransferRequest {
        transfer_no,
        items,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .receive_transfer(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/admin/transfers/{transfer_no}/variances`
pub async fn close_transfer_variance(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(transfer_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CloseVarianceBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency(&headers, "核销调拨差异必须携带 Idempotency-Key")?;
    let request = CloseVarianceRequest {
        transfer_no,
        kind: body.kind,
        reason: body.reason,
        items: body
            .items
            .into_iter()
            .map(|item| VarianceItem {
                sku_id: item.sku_id,
                qty: item.qty,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .close_transfer_variance(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 报损 / 其他出库

/// `GET /api/v1/admin/stock-outbounds`
pub async fn list_stock_outbounds(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<StockOutboundsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListStockOutboundsRequest {
        warehouse_id: query.warehouse_id,
        kind: query.kind,
        status: query.status,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .stock_ops_workflow()
        .list_stock_outbounds(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/stock-outbounds`
pub async fn create_stock_outbound(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateStockOutboundBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "新建报损/其他出库必须携带 Idempotency-Key")?;
    let request = CreateStockOutboundRequest {
        warehouse_id: body.warehouse_id,
        kind: body.kind,
        reason: body.reason,
        items: body
            .items
            .into_iter()
            .map(|item| CreateStockOutboundItem {
                sku_id: item.sku_id,
                qty: item.qty,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .create_stock_outbound(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/admin/stock-outbounds/{outbound_no}`
pub async fn stock_outbound_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(outbound_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .stock_ops_workflow()
        .stock_outbound_detail(Some(&view), &outbound_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/stock-outbounds/{outbound_no}/confirm`
pub async fn confirm_stock_outbound(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(outbound_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency(&headers, "确认报损/其他出库必须携带 Idempotency-Key")?;
    let request = StockOutboundActionRequest {
        outbound_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .stock_ops_workflow()
        .confirm_stock_outbound(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

// ---------------------------------------------------------------- 损耗指标

/// `GET /api/v1/admin/loss-summary`
pub async fn loss_summary(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<LossSummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = LossSummaryRequest {
        warehouse_id: query.warehouse_id,
        month: query.month,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .stock_ops_workflow()
        .loss_summary(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}
