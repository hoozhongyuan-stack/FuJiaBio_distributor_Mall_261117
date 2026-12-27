//! 配送任务路由（M3-05/M3-06）：发布 / 撤销发布 / 派单 / 抢单 / 开始配送 /
//! 转单申请 / 接受 / 拒绝 / 大厅 / 我的 / 后台列表。
//!
//! 只做三件事：取幂等键、调用用例、按结果选状态码。任务状态迁移、配送员可用性、
//! 数据范围与字段白名单全部由用例层与模块门面完成，本层不出现表名与 SQL
//! （AGENTS.md R1/R2）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_workflows::{
    AdminTaskListRequest, AssignTaskRequest, BatchAssignRequest, CreateTransferRequest,
    RecoveryItemInput, RejectAction, RejectTaskRequest, SignItemInput, SignPreviewRequest,
    SignRequest, TaskActionRequest, TaskListRequest, TransferDecisionRequest, UnpublishTaskRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 撤销发布请求体（契约 `POST /delivery-tasks/{task_no}/unpublish`）。
#[derive(Debug, Deserialize)]
pub struct UnpublishBody {
    pub reason: String,
}

/// 派单请求体（契约 `POST /delivery-tasks/{task_no}/assign`）。
#[derive(Debug, Deserialize)]
pub struct AssignBody {
    pub courier_id: i64,
}

/// 转单申请/强制转单请求体（契约 `POST /delivery-tasks/{task_no}/transfer-requests`）。
#[derive(Debug, Deserialize)]
pub struct TransferCreateBody {
    pub to_courier_id: i64,
    pub reason: String,
    #[serde(default)]
    pub force: bool,
    /// 转单申请凭证图片公开 file_id（0031）；`null`/缺省 = 无凭证。
    #[serde(default)]
    pub proof_file_id: Option<i64>,
}

/// 大厅 / 我的配送查询（契约 `GET /delivery-tasks`）。
#[derive(Debug, Deserialize)]
pub struct TaskListQuery {
    pub scope: String,
    pub status: Option<String>,
    #[serde(default)]
    pub abnormal_only: bool,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 后台任务列表查询（契约 `GET /admin/delivery-tasks`）。
#[derive(Debug, Deserialize)]
pub struct AdminTaskListQuery {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub delivery_area_id: Option<i64>,
    #[serde(default)]
    pub cod_only: bool,
    #[serde(default)]
    pub abnormal_only: bool,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 签收试算请求体（契约 `SignPreviewRequest`）：按行拟实收数量，整体可缺省。
#[derive(Debug, Deserialize)]
pub struct SignPreviewBody {
    #[serde(default)]
    pub items: Vec<SignItemBody>,
}

/// 签收请求体（契约 `SignRequest`）。
#[derive(Debug, Deserialize)]
pub struct SignBody {
    pub signer_name: String,
    /// 契约要求 `items` 必填：缺失与空数组都交给用例层按 422 `VALIDATION_FAILED` 拒绝。
    pub items: Option<Vec<SignItemBody>>,
    #[serde(default)]
    pub recovery_items: Vec<RecoveryItemBody>,
    #[serde(default)]
    pub actual_collected_cent: i64,
    pub pay_channel: Option<String>,
    pub proof_file_id: Option<i64>,
}

/// 实收明细（销售单位）。
#[derive(Debug, Deserialize)]
pub struct SignItemBody {
    pub order_item_id: i64,
    pub qty_received: i64,
}

/// 回收抵扣明细。
#[derive(Debug, Deserialize)]
pub struct RecoveryItemBody {
    pub recovery_product_id: i64,
    pub qty: i64,
}

/// 拒收登记请求体（契约 `POST /delivery-tasks/{task_no}/reject`）。
#[derive(Debug, Deserialize)]
pub struct RejectBody {
    pub reason: String,
    /// `retry`（异常重派）或 `return`（整单拒收退回）。
    pub action: String,
}

/// 我的配送费查询（契约 `GET /couriers/me/delivery-fees`）。
#[derive(Debug, Deserialize)]
pub struct DeliveryFeesQuery {
    pub month: Option<String>,
}

/// `POST /api/v1/delivery-tasks/{task_no}/publish`（D2）
pub async fn publish(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "发布抢单必须携带 Idempotency-Key")?;
    let request = TaskActionRequest {
        task_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_task_workflow()
        .publish(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/unpublish`（D3）
pub async fn unpublish(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<UnpublishBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "撤销发布必须携带 Idempotency-Key")?;
    let request = UnpublishTaskRequest {
        task_no,
        reason: body.reason,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_task_workflow()
        .unpublish(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/assign`（D5）
pub async fn assign(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<AssignBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "派单必须携带 Idempotency-Key")?;
    let request = AssignTaskRequest {
        task_no,
        courier_id: body.courier_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_task_workflow()
        .assign(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// 批量派单请求体（`POST /admin/delivery-tasks/batch-assign`）。
#[derive(Debug, Deserialize)]
pub struct BatchAssignBody {
    pub task_nos: Vec<String>,
    pub courier_id: i64,
}

/// `POST /api/v1/admin/delivery-tasks/batch-assign`（S15：逐条结果、部分成功）
pub async fn batch_assign(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<BatchAssignBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "批量派单必须携带 Idempotency-Key")?;
    let request = BatchAssignRequest {
        task_nos: body.task_nos,
        courier_id: body.courier_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_task_workflow()
        .batch_assign(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/grab`（D4）
pub async fn grab(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "抢单必须携带 Idempotency-Key")?;
    let request = TaskActionRequest {
        task_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_task_workflow()
        .grab(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/start`（D6）
pub async fn start(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "开始配送必须携带 Idempotency-Key")?;
    let request = TaskActionRequest {
        task_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_task_workflow()
        .start(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/sign-preview`（签收试算）
///
/// 请求体可整体缺省（契约 `requestBody.required=false`）：无 `Content-Type` 时按
/// 「订单全量签收」试算，与签收页初始状态一致。
pub async fn sign_preview(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    body: Option<Json<SignPreviewBody>>,
) -> Result<Json<Value>, ApiError> {
    let request = SignPreviewRequest {
        task_no,
        items: body
            .map(|Json(body)| body.items)
            .unwrap_or_default()
            .into_iter()
            .map(|item| SignItemInput {
                order_item_id: item.order_item_id,
                qty_received: item.qty_received,
            })
            .collect(),
    };
    let body = state
        .sign_workflow()
        .preview(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/delivery-tasks/{task_no}/sign`（D7）
pub async fn sign(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SignBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "签收必须携带 Idempotency-Key")?;
    let request = SignRequest {
        task_no,
        signer_name: body.signer_name,
        items: body
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| SignItemInput {
                order_item_id: item.order_item_id,
                qty_received: item.qty_received,
            })
            .collect(),
        recovery_items: body
            .recovery_items
            .into_iter()
            .map(|item| RecoveryItemInput {
                recovery_product_id: item.recovery_product_id,
                qty: item.qty,
            })
            .collect(),
        actual_collected_cent: body.actual_collected_cent,
        pay_channel: body.pay_channel,
        proof_file_id: body.proof_file_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .sign_workflow()
        .sign(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/reject`（D10 / O14）
pub async fn reject(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RejectBody>,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "拒收登记必须携带 Idempotency-Key")?;
    let action = match body.action.as_str() {
        "retry" => RejectAction::Retry,
        "return" => RejectAction::Return,
        _ => {
            return Err(ApiError(AppError::Validation(vec![FieldError::new(
                "action",
                "action 只能是 retry 或 return",
            )])));
        }
    };
    let request = RejectTaskRequest {
        task_no,
        reason: body.reason,
        action,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_reject_workflow()
        .reject(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/delivery-tasks/{task_no}/transfer-requests`（T1 / D9）
pub async fn create_transfer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<TransferCreateBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "转单必须携带 Idempotency-Key")?;
    let request = CreateTransferRequest {
        task_no,
        to_courier_id: body.to_courier_id,
        reason: body.reason,
        force: body.force,
        proof_file_id: body.proof_file_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_transfer_workflow()
        .create(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    let status = StatusCode::from_u16(result.status_code).unwrap_or(StatusCode::OK);
    Ok((status, Json(result.response)))
}

/// `POST /api/v1/transfer-requests/{request_id}/accept`（T2）
pub async fn accept_transfer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(request_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = require_idempotency_key(&headers, "接受转单必须携带 Idempotency-Key")?;
    let request = TransferDecisionRequest {
        transfer_request_id: request_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_transfer_workflow()
        .accept(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `POST /api/v1/transfer-requests/{request_id}/reject`（T3/T4）
pub async fn reject_transfer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(request_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key =
        require_idempotency_key(&headers, "拒绝或撤回转单必须携带 Idempotency-Key")?;
    let request = TransferDecisionRequest {
        transfer_request_id: request_id,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .delivery_transfer_workflow()
        .reject(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

/// `GET /api/v1/delivery-tasks/{task_no}`（配送员任务详情，M3-14）
pub async fn detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_task_workflow()
        .detail(Some(&view), &task_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/delivery-tasks/{task_no}/pool-detail`（抢单大厅池内任务详情，领取前脱敏，B-07）
pub async fn pool_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_task_workflow()
        .pool_detail(Some(&view), &task_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/couriers/me/cash-collections`（配送员代收货款待上交，B-06）
pub async fn cash_collections(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_task_workflow()
        .cash_collections(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/couriers/me/delivery-fees?month=YYYY-MM`（M3-14 / B-08）
pub async fn delivery_fees(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<DeliveryFeesQuery>,
) -> Result<Json<Value>, ApiError> {
    let month = query.month.unwrap_or_default();
    let body = state
        .delivery_task_workflow()
        .delivery_fees(Some(&view), &month)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/couriers/me/transfer-requests`（待我确认的转单申请，M3-14）
pub async fn incoming_transfers(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_transfer_workflow()
        .incoming(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/delivery-tasks?scope=pool|mine`
pub async fn list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<TaskListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = TaskListRequest {
        scope: query.scope,
        status: query.status,
        abnormal_only: query.abnormal_only,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .delivery_task_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/delivery-tasks/{task_no}`（后台任务详情 + 交接历史 + 三轴角标）
pub async fn admin_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(task_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .delivery_task_workflow()
        .admin_detail(Some(&view), &task_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/delivery-tasks`
pub async fn admin_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminTaskListQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = AdminTaskListRequest {
        status: query.status,
        courier_id: query.courier_id,
        warehouse_id: query.warehouse_id,
        delivery_area_id: query.delivery_area_id,
        cod_only: query.cod_only,
        abnormal_only: query.abnormal_only,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .delivery_task_workflow()
        .admin_list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// 契约把 `Idempotency-Key` 标为 required：缺失按 422 明确拒绝。
fn require_idempotency_key(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}
