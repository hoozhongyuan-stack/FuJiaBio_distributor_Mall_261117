//! 售后路由（M4-02）：提交、我的列表、详情、撤回、后台列表、审核。
//!
//! HTTP 层只做协议转换与幂等键必填校验；业务规则、授权与四维范围全部在用例层
//! （`AfterSaleWorkflow`）完成，本层不出现 SQL 或表名（AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{
    AfterSaleListRequest, CreateAfterSaleItem, CreateAfterSaleRequest, ReceiveAfterSaleItem,
    ReceiveAfterSaleRequest, ReviewAfterSaleRequest, WithdrawAfterSaleRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::{ActingCustomer, AuthedSession};
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 提交售后请求体（契约 `POST /orders/{order_no}/after-sales`）。
#[derive(Debug, Deserialize)]
pub struct CreateAfterSaleBody {
    pub kind: String,
    pub reason: String,
    pub description: Option<String>,
    pub is_complaint: Option<bool>,
    pub proof_file_ids: Option<Vec<i64>>,
    pub items: Option<Vec<AfterSaleItemBody>>,
}

#[derive(Debug, Deserialize)]
pub struct AfterSaleItemBody {
    pub order_item_id: i64,
    pub qty: i64,
    pub refund_cent: i64,
}

/// 客户侧/后台售后列表查询。
#[derive(Debug, Deserialize)]
pub struct AfterSaleListQuery {
    pub status: Option<String>,
    pub order_no: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 审核售后请求体（契约 `POST /after-sales/{after_sale_no}/review`）。
#[derive(Debug, Deserialize)]
pub struct ReviewAfterSaleBody {
    pub decision: String,
    pub reject_reason: Option<String>,
}

/// 收货登记请求体（契约 `POST /after-sales/{after_sale_no}/receive`）。
#[derive(Debug, Deserialize)]
pub struct ReceiveAfterSaleBody {
    pub warehouse_id: i64,
    pub remark: Option<String>,
    pub items: Option<Vec<ReceiveAfterSaleItemBody>>,
}

#[derive(Debug, Deserialize)]
pub struct ReceiveAfterSaleItemBody {
    pub order_item_id: i64,
    pub received_qty: i64,
    pub restock_qty: i64,
    pub damage_qty: i64,
}

/// `POST /api/v1/orders/{order_no}/after-sales`
pub async fn create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(order_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CreateAfterSaleBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "提交售后必须携带 Idempotency-Key",
        )]))
    })?;
    let request = CreateAfterSaleRequest {
        order_no,
        kind: body.kind,
        reason: body.reason,
        description: body.description.unwrap_or_default(),
        is_complaint: body.is_complaint.unwrap_or(false),
        proof_file_ids: body.proof_file_ids.unwrap_or_default(),
        items: body
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| CreateAfterSaleItem {
                order_item_id: item.order_item_id,
                qty: item.qty,
                refund_cent: item.refund_cent,
            })
            .collect(),
        acting_customer_id: acting,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .after_sale_workflow()
        .create(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/customers/me/after-sales`
pub async fn list_mine(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AfterSaleListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = AfterSaleListRequest {
        status: query.status,
        order_no: query.order_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .after_sale_workflow()
        .list_mine(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/after-sales/{after_sale_no}`
pub async fn detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(after_sale_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .after_sale_workflow()
        .detail(Some(&view), &after_sale_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/after-sales/{after_sale_no}/withdraw`
pub async fn withdraw(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(after_sale_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "撤回售后必须携带 Idempotency-Key",
        )]))
    })?;
    let request = WithdrawAfterSaleRequest {
        after_sale_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .after_sale_workflow()
        .withdraw(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `GET /api/v1/admin/after-sales`
pub async fn list_admin(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AfterSaleListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = AfterSaleListRequest {
        status: query.status,
        order_no: query.order_no,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .after_sale_workflow()
        .admin_list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/after-sales/{after_sale_no}/review`
pub async fn review(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(after_sale_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ReviewAfterSaleBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "审核售后必须携带 Idempotency-Key",
        )]))
    })?;
    let request = ReviewAfterSaleRequest {
        after_sale_no,
        decision: body.decision,
        reject_reason: body.reject_reason,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .after_sale_workflow()
        .review(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/after-sales/{after_sale_no}/receive`
pub async fn receive(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(after_sale_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ReceiveAfterSaleBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "登记售后收货必须携带 Idempotency-Key",
        )]))
    })?;
    let request = ReceiveAfterSaleRequest {
        after_sale_no,
        warehouse_id: body.warehouse_id,
        remark: body.remark.unwrap_or_default(),
        items: body
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| ReceiveAfterSaleItem {
                order_item_id: item.order_item_id,
                received_qty: item.received_qty,
                restock_qty: item.restock_qty,
                damage_qty: item.damage_qty,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .after_sale_workflow()
        .receive(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}
