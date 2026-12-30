//! 手工入库单路由（B3/S13）：`/admin/manual-stock-ins*`。
//!
//! 授权（S13 不新增授权项）：建单/确认复用 `stock.operate`，列表/详情复用 `purchase.view`；
//! 路由 + 工作流双层 `IdentityKind::Staff` 守卫（非 Staff 即使组持有对应码也 403，
//! 路由层独立事务写 `access.denied`）。写操作 `Idempotency-Key` 必填。
//! 成本字段由用例层按 `cost_visible()` 双条件裁剪，本层不做业务判断。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use b2b_modules::{AccessEntry, AccessTarget, IdentityKind, SessionView};
use b2b_workflows::{
    ConfirmManualStockInRequest, CreateManualStockInItem, CreateManualStockInRequest,
    ListManualStockInsRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{actor_of, require_permission_with_entry};
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 手工入库单列表查询（契约 `GET /admin/manual-stock-ins`）。
#[derive(Debug, Deserialize)]
pub struct ManualStockInsQuery {
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 新建手工入库明细请求体（成本单价缺失时由用例层返回字段级 422）。
#[derive(Debug, Deserialize)]
pub struct CreateManualStockInItemBody {
    pub sku_unit_id: Option<i64>,
    pub qty_base: Option<i64>,
    pub unit_cost_cent: Option<i64>,
}

/// 新建手工入库单请求体（契约 `POST /admin/manual-stock-ins`）。
#[derive(Debug, Deserialize)]
pub struct CreateManualStockInBody {
    pub warehouse_id: Option<i64>,
    pub business_date: Option<String>,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub items: Vec<CreateManualStockInItemBody>,
}

/// `GET /api/v1/admin/manual-stock-ins`
pub async fn list_manual_stock_ins(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ManualStockInsQuery>,
) -> Result<Json<Value>, ApiError> {
    require_manual_stock_permission(&state, &view, "purchase.view", AccessEntry::List).await?;
    let request = ListManualStockInsRequest {
        warehouse_id: query.warehouse_id,
        status: query.status,
        date_from: query.date_from,
        date_to: query.date_to,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .manual_stock_in_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/manual-stock-ins`（201 建单 / 200 幂等重放）
pub async fn create_manual_stock_in(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<CreateManualStockInBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_manual_stock_permission(&state, &view, "stock.operate", AccessEntry::Detail).await?;
    let idempotency_key = require_idempotency(&headers, "新建手工入库单必须携带 Idempotency-Key")?;
    let request = CreateManualStockInRequest {
        warehouse_id: body.warehouse_id,
        business_date: body.business_date,
        remark: body.remark,
        items: body
            .items
            .into_iter()
            .map(|item| CreateManualStockInItem {
                sku_unit_id: item.sku_unit_id,
                qty_base: item.qty_base,
                unit_cost_cent: item.unit_cost_cent,
            })
            .collect(),
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .manual_stock_in_workflow()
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

/// `GET /api/v1/admin/manual-stock-ins/{doc_no}`
pub async fn manual_stock_in_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(doc_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_manual_stock_permission(&state, &view, "purchase.view", AccessEntry::Detail).await?;
    let body = state
        .manual_stock_in_workflow()
        .detail(Some(&view), &doc_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/manual-stock-ins/{doc_no}/confirm`
pub async fn confirm_manual_stock_in(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(doc_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_manual_stock_permission(&state, &view, "stock.operate", AccessEntry::Detail).await?;
    let idempotency_key = require_idempotency(&headers, "确认手工入库必须携带 Idempotency-Key")?;
    let request = ConfirmManualStockInRequest {
        doc_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .manual_stock_in_workflow()
        .confirm(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}

fn require_idempotency(headers: &HeaderMap, message: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            message,
        )]))
    })
}

async fn require_manual_stock_permission(
    state: &AppState,
    view: &SessionView,
    permission: &str,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    // 身份边界：手工入库只允许 Staff 身份（非 Staff 即使组意外持有对应授权码也拒绝），
    // 拒绝走独立事务写 access.denied 留痕。
    if view.session.identity_kind != IdentityKind::Staff {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                &request_id::current_route_template()
                    .unwrap_or_else(|| "/api/v1/admin/manual-stock-ins".to_owned()),
                permission,
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    require_permission_with_entry(state, view, permission, &AccessTarget::scoped_rows(), entry)
        .await
}
