//! 后台打印路由（M3-04）与基础档案路由（M3-11）。
//!
//! 授权与数据范围：打印队列 `print.execute` + 会话注入的仓库/归属/时间范围（AGENTS.md R12）；
//! 配送员档案 `delivery.manage`、回收商品档案 `catalog.edit`（全店，复用现有授权项）。
//! 权限在用例层先判（未授权不查库），前端传的 `warehouse_id` 只作筛选、不放宽范围。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use b2b_workflows::{
    CreateCourierRequest, CreateRecoveryProductRequest, ListPrintJobsRequest,
    UpdatePrintSettingsRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 打印队列查询（契约 `GET /admin/print-jobs`）。
#[derive(Debug, Deserialize)]
pub struct AdminPrintJobsQuery {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub is_reprint: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// `GET /api/v1/admin/print-jobs`
pub async fn list_print_jobs(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminPrintJobsQuery>,
) -> Result<Json<Value>, ApiError> {
    let request = ListPrintJobsRequest {
        status: query.status,
        warehouse_id: query.warehouse_id,
        is_reprint: query.is_reprint,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .print_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// 打印设置请求体（契约 `PrintSettings`）。
#[derive(Debug, Deserialize)]
pub struct PrintSettingsBody {
    pub shop_name: String,
    pub shop_phone: String,
    pub lines_per_page: i32,
    pub margin_mm: i32,
    #[serde(default)]
    pub footer_note: String,
}

/// `GET /api/v1/admin/print-settings`
pub async fn get_print_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .print_workflow()
        .get_settings(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/print-settings`
pub async fn update_print_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<PrintSettingsBody>,
) -> Result<Json<Value>, ApiError> {
    let request = UpdatePrintSettingsRequest {
        shop_name: body.shop_name,
        shop_phone: body.shop_phone,
        lines_per_page: body.lines_per_page,
        margin_mm: body.margin_mm,
        footer_note: body.footer_note,
        request_id: request_id::current(),
    };
    let updated = state
        .print_workflow()
        .update_settings(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `POST /api/v1/admin/print-settings/test`
pub async fn test_print_settings(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let sample = state
        .print_workflow()
        .test_print(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(sample))
}

/// 配送员档案列表查询（契约 `GET /admin/couriers`）。
#[derive(Debug, Deserialize)]
pub struct AdminCouriersQuery {
    pub status: Option<String>,
}

/// 新建配送员档案请求体（契约 `POST /admin/couriers`）。
#[derive(Debug, Deserialize)]
pub struct CreateCourierBody {
    pub name: String,
    pub phone: String,
    pub identity_id: Option<i64>,
}

/// 启停配送员请求体（契约 `PUT /admin/couriers/{courier_id}/status`）。
#[derive(Debug, Deserialize)]
pub struct CourierStatusBody {
    pub status: String,
}

/// 回收商品档案列表查询（契约 `GET /admin/recovery-products`）。
#[derive(Debug, Deserialize)]
pub struct AdminRecoveryProductsQuery {
    pub status: Option<String>,
}

/// 新建回收商品请求体（契约 `POST /admin/recovery-products`）。
#[derive(Debug, Deserialize)]
pub struct CreateRecoveryProductBody {
    pub name: String,
    pub unit_name: String,
    pub unit_price_cent: i64,
}

/// 启停回收商品请求体（契约 `PUT /admin/recovery-products/{product_id}/status`）。
#[derive(Debug, Deserialize)]
pub struct RecoveryProductStatusBody {
    pub status: String,
}

/// `GET /api/v1/admin/couriers`
pub async fn list_couriers(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminCouriersQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .archive_workflow()
        .list_couriers(Some(&view), query.status.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/couriers`
pub async fn create_courier(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateCourierBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let request = CreateCourierRequest {
        name: body.name,
        phone: body.phone,
        identity_id: body.identity_id,
        request_id: request_id::current(),
    };
    let created = state
        .archive_workflow()
        .create_courier(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PUT /api/v1/admin/couriers/{courier_id}/status`
pub async fn set_courier_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(courier_id): Path<i64>,
    Json(body): Json<CourierStatusBody>,
) -> Result<Json<Value>, ApiError> {
    let request_id = request_id::current();
    let updated = state
        .archive_workflow()
        .set_courier_status(Some(&view), courier_id, &body.status, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

/// `GET /api/v1/admin/recovery-products`
pub async fn list_recovery_products(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminRecoveryProductsQuery>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .archive_workflow()
        .list_recovery_products(Some(&view), query.status.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/recovery-products`
pub async fn create_recovery_product(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CreateRecoveryProductBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let request = CreateRecoveryProductRequest {
        name: body.name,
        unit_name: body.unit_name,
        unit_price_cent: body.unit_price_cent,
        request_id: request_id::current(),
    };
    let created = state
        .archive_workflow()
        .create_recovery_product(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PUT /api/v1/admin/recovery-products/{product_id}/status`
pub async fn set_recovery_product_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(product_id): Path<i64>,
    Json(body): Json<RecoveryProductStatusBody>,
) -> Result<Json<Value>, ApiError> {
    let request_id = request_id::current();
    let updated = state
        .archive_workflow()
        .set_recovery_product_status(Some(&view), product_id, &body.status, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}
