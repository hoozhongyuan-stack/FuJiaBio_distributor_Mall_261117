//! 订单路由（M2-06）：提交订单。
//!
//! 幂等三层（契约 `/orders`）：请求级 `Idempotency-Key`（**必填**）+ `orders.quote_id` 唯一
//! + 库存条件更新。同键同参重放首次响应（200），同键不同参 409 `IDEMPOTENCY_KEY_REUSED`。
//!
//! 提交只做编排：价格、券、库存、单号全部由用例层经门面完成，HTTP 层不出现表名与 SQL。

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError, QuoteId};
use b2b_workflows::SubmitOrderRequest;
use serde::Deserialize;

use crate::error::ApiError;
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
