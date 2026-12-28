//! 履约路由（M3-02 起）：确认出库。
//!
//! 只做三件事：取幂等键、调用用例、按结果选状态码。库存与单据全部由用例层经门面完成，
//! 本层不出现表名与 SQL（AGENTS.md R1）。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{AcceptReturnItemInput, AcceptReturnRequest, ConfirmOutboundRequest};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 退货验收请求体（契约 `POST /return-inbounds/{inbound_no}/accept`）。
#[derive(Debug, Deserialize)]
pub struct AcceptReturnBody {
    /// 契约要求必填：空数组交给用例层按 422 `VALIDATION_FAILED` 拒绝。
    pub items: Option<Vec<AcceptReturnItemBody>>,
    pub remark: Option<String>,
}

/// 逐行实收/可回库/破损（销售单位）。
#[derive(Debug, Deserialize)]
pub struct AcceptReturnItemBody {
    pub order_item_id: i64,
    pub qty_received: i64,
    pub qty_restock: i64,
    pub qty_damaged: i64,
}

/// `POST /api/v1/orders/{order_no}/outbound`（确认出库，O8）
pub async fn confirm_outbound(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "确认出库必须携带 Idempotency-Key",
        )]))
    })?;
    let request_id = request_id::current();
    let request = ConfirmOutboundRequest {
        order_no,
        idempotency_key,
    };
    let result = state
        .confirm_outbound_workflow()
        .execute(Some(&view), &request, request_id.as_deref())
        .await
        .map_err(ApiError)?;

    // 契约：首次与幂等重放都返回 200，重放体是首次那份。
    Ok((StatusCode::OK, Json(result.response)))
}

/// `GET /api/v1/return-inbounds/{inbound_no}`（退货入库单查询，M3-09）
pub async fn get_return_inbound(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(inbound_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .return_accept_workflow()
        .get(Some(&view), &inbound_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/return-inbounds/{inbound_no}/accept`（三类来源统一验收，M3-08/M3-09）
pub async fn accept_return(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(inbound_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<AcceptReturnBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "退货验收必须携带 Idempotency-Key",
        )]))
    })?;
    let request = AcceptReturnRequest {
        inbound_no,
        items: body
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| AcceptReturnItemInput {
                order_item_id: item.order_item_id,
                qty_received: item.qty_received,
                qty_restock: item.qty_restock,
                qty_damaged: item.qty_damaged,
            })
            .collect(),
        remark: body.remark,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .return_accept_workflow()
        .accept(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}
