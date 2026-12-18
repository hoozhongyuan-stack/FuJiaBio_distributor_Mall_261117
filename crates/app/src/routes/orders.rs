//! 订单路由（M2-06 提交 / M2-07 查询与取消）。
//!
//! 幂等三层（契约 `/orders`）：请求级 `Idempotency-Key`（**必填**）+ `orders.quote_id` 唯一
//! + 库存条件更新。同键同参重放首次响应（200），同键不同参 409 `IDEMPOTENCY_KEY_REUSED`。
//!
//! 提交与取消只做编排：价格、券、库存、单号全部由用例层经门面完成，HTTP 层不出现表名与 SQL。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError, QuoteId};
use b2b_workflows::{CancelOrderRequest, OrderListRequest, SubmitOrderRequest};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::{ActingCustomer, AuthedSession};
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 提交订单请求体（契约 `/orders` POST）。
#[derive(Debug, Deserialize)]
pub struct SubmitOrderBody {
    pub quote_id: i64,
    pub payment_method: String,
    pub quote_version: Option<String>,
    pub remark: Option<String>,
    pub expected_slot: Option<String>,
}

/// 客户侧订单列表查询（契约 `GET /orders`）。
#[derive(Debug, Deserialize)]
pub struct OrderListQuery {
    pub customer_status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 取消订单请求体（契约 `POST /orders/{order_no}/cancel`）。
#[derive(Debug, Deserialize)]
pub struct CancelOrderBody {
    pub reason: String,
}

/// `POST /api/v1/orders`
pub async fn create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    headers: HeaderMap,
    Json(body): Json<SubmitOrderBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    // 契约把 Idempotency-Key 标为 required：缺失按 422 明确拒绝，不偷偷当首次请求。
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "提交订单必须携带 Idempotency-Key",
        )]))
    })?;

    let request = SubmitOrderRequest {
        quote_id: QuoteId::new(body.quote_id),
        payment_method: body.payment_method,
        quote_version: body.quote_version,
        remark: body.remark,
        expected_slot: body.expected_slot,
        idempotency_key,
    };

    let result = state
        .submit_order_workflow()
        .execute(Some(&view), acting, &request)
        .await
        .map_err(ApiError)?;

    // 首次创建 201；幂等重放 200（响应体是首次那次的，不再执行任何写入）。
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/orders`（客户侧 5 态列表）
pub async fn list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Query(query): Query<OrderListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = OrderListRequest {
        customer_status: query.customer_status,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .order_workflow()
        .list(Some(&view), acting, &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/orders/{order_no}`（客户本人或后台 `order.view` + 数据范围）
pub async fn detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(order_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .order_workflow()
        .detail(Some(&view), acting, &order_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/orders/{order_no}/cancel`（未支付取消，O5）
pub async fn cancel(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(order_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CancelOrderBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "取消订单必须携带 Idempotency-Key",
        )]))
    })?;
    let request_id = request_id::current();
    let request = CancelOrderRequest {
        order_no,
        reason: body.reason,
        idempotency_key,
    };
    let result = state
        .order_workflow()
        .cancel(Some(&view), acting, &request, request_id.as_deref())
        .await
        .map_err(ApiError)?;

    // 契约：取消成功统一 200（幂等重放也是 200，响应体为首次那次）。
    Ok((StatusCode::OK, Json(result.response)))
}
