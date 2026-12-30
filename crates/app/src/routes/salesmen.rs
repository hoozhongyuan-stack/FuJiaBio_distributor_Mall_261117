//! 业务员档案路由（B3/S3）：`/admin/salesmen` CRUD 与启停。
//!
//! 授权：读写统一 `salesman.manage`，沿用 `salesperson_target` 范围声明；拒绝 403 写 `access.denied`。
//! 数据范围（`salesperson_scope`）由用例层收窄列表与逐行校验；路由只做参数与 HTTP 映射。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use b2b_core::AppError;
use b2b_modules::{AccessEntry, SessionView};
use b2b_workflows::{CreateSalesmanRequest, SalesmanListRequest, UpdateSalesmanRequest};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{
    actor_of, require_permission, require_permission_with_entry, salesperson_target,
};
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 业务员档案列表查询（契约 `GET /admin/salesmen`）。
#[derive(Debug, Deserialize)]
pub struct AdminSalesmenQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 新建业务员档案请求体（契约 `POST /admin/salesmen`）。
#[derive(Debug, Deserialize)]
pub struct CreateSalesmanBody {
    pub name: String,
    pub phone: String,
    #[serde(default)]
    pub region_text: String,
    #[serde(default)]
    pub remark: String,
    pub identity_id: Option<i64>,
}

/// 修改业务员档案请求体（契约 `PUT /admin/salesmen/{id}`）。
#[derive(Debug, Deserialize)]
pub struct UpdateSalesmanBody {
    pub name: String,
    pub phone: String,
    #[serde(default)]
    pub region_text: String,
    #[serde(default)]
    pub remark: String,
}

/// 启停业务员请求体（契约 `PUT /admin/salesmen/{id}/status`）。
#[derive(Debug, Deserialize)]
pub struct SalesmanStatusBody {
    pub status: String,
}

/// `GET /api/v1/admin/salesmen`
pub async fn list_salesmen(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminSalesmenQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission_with_entry(
        &state,
        &view,
        "salesman.manage",
        &salesperson_target(&view),
        AccessEntry::List,
    )
    .await?;
    let request = SalesmanListRequest {
        status: query.status,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    match state
        .salesman_admin_workflow()
        .list(Some(&view), &request)
        .await
    {
        Ok(body) => Ok(Json(body)),
        Err(err) => Err(map_workflow_error(err, &state, &view, None, AccessEntry::List).await),
    }
}

/// `POST /api/v1/admin/salesmen`
pub async fn create_salesman(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateSalesmanBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(&state, &view, "salesman.manage", &salesperson_target(&view)).await?;
    let request = CreateSalesmanRequest {
        name: body.name,
        phone: body.phone,
        region_text: body.region_text,
        remark: body.remark,
        identity_id: body.identity_id,
        request_id: request_id::current(),
    };
    match state
        .salesman_admin_workflow()
        .create(Some(&view), &request)
        .await
    {
        Ok(created) => Ok((StatusCode::CREATED, Json(created))),
        Err(err) => Err(map_workflow_error(err, &state, &view, None, AccessEntry::Detail).await),
    }
}

/// `GET /api/v1/admin/salesmen/{salesman_id}`
pub async fn salesman_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(salesman_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "salesman.manage", &salesperson_target(&view)).await?;
    match state
        .salesman_admin_workflow()
        .detail(Some(&view), salesman_id)
        .await
    {
        Ok(body) => Ok(Json(body)),
        Err(err) => {
            Err(
                map_workflow_error(err, &state, &view, Some(salesman_id), AccessEntry::Detail)
                    .await,
            )
        }
    }
}

/// `PUT /api/v1/admin/salesmen/{salesman_id}`
pub async fn update_salesman(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(salesman_id): Path<i64>,
    Json(body): Json<UpdateSalesmanBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "salesman.manage", &salesperson_target(&view)).await?;
    let request = UpdateSalesmanRequest {
        name: body.name,
        phone: body.phone,
        region_text: body.region_text,
        remark: body.remark,
        request_id: request_id::current(),
    };
    match state
        .salesman_admin_workflow()
        .update(Some(&view), salesman_id, &request)
        .await
    {
        Ok(updated) => Ok(Json(updated)),
        Err(err) => {
            Err(
                map_workflow_error(err, &state, &view, Some(salesman_id), AccessEntry::Detail)
                    .await,
            )
        }
    }
}

/// `PUT /api/v1/admin/salesmen/{salesman_id}/status`
pub async fn set_salesman_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(salesman_id): Path<i64>,
    Json(body): Json<SalesmanStatusBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "salesman.manage", &salesperson_target(&view)).await?;
    let request_id = request_id::current();
    match state
        .salesman_admin_workflow()
        .set_status(
            Some(&view),
            salesman_id,
            &body.status,
            request_id.as_deref(),
        )
        .await
    {
        Ok(updated) => Ok(Json(updated)),
        Err(err) => {
            Err(
                map_workflow_error(err, &state, &view, Some(salesman_id), AccessEntry::Detail)
                    .await,
            )
        }
    }
}

/// 用例层返回 403（数据范围收窄拒绝）时补写 `access.denied`；其余错误原样映射。
async fn map_workflow_error(
    err: AppError,
    state: &AppState,
    view: &SessionView,
    object_id: Option<i64>,
    _entry: AccessEntry,
) -> ApiError {
    if matches!(err, AppError::Forbidden) {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record_with_object(
                &actor_of(view),
                &request_id::current_route_template()
                    .unwrap_or_else(|| "/api/v1/admin/salesmen".to_owned()),
                "salesman.manage",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                "salesperson",
                object_id,
                request_id.as_deref(),
            )
            .await;
    }
    ApiError(err)
}
