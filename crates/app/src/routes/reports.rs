//! M5-04 经营报表与异步导出路由（`report.view` / `report.manage` / `export.execute`）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, FieldError};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::admin::{customer_target, require_permission};
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ReportQuery {
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub warehouse_id: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RebuildBody {
    pub report_type: String,
    pub date_from: String,
    pub date_to: String,
}

#[derive(Debug, Deserialize)]
pub struct SnapshotBody {
    pub report_type: String,
    pub period_start: String,
    pub period_end: String,
    pub warehouse_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SnapshotQuery {
    pub report_type: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ExportCreateBody {
    pub export_type: String,
    #[serde(default)]
    pub filters: Value,
}

#[derive(Debug, Deserialize)]
pub struct ExportListQuery {
    pub export_type: Option<String>,
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

fn require_key(headers: &HeaderMap, label: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            format!("{label}必须携带 Idempotency-Key"),
        )]))
    })
}

/// `GET /api/v1/admin/reports/daily-orders`
pub async fn daily_orders(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ReportQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "report.view", &customer_target(&view)).await?;
    let body = state
        .report_workflow()
        .list_daily_orders(
            Some(&view),
            query.date_from.as_deref(),
            query.date_to.as_deref(),
            query.warehouse_id,
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(50),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/reports/daily-stock`
pub async fn daily_stock(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ReportQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "report.view", &customer_target(&view)).await?;
    let body = state
        .report_workflow()
        .list_daily_stock(
            Some(&view),
            query.date_from.as_deref(),
            query.date_to.as_deref(),
            query.warehouse_id,
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(50),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/reports/rebuild`
pub async fn rebuild(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<RebuildBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "report.manage", &customer_target(&view)).await?;
    let key = require_key(&headers, "报表重算")?;
    let (payload, _replayed) = state
        .report_workflow()
        .rebuild(
            Some(&view),
            &body.report_type,
            &body.date_from,
            &body.date_to,
            &key,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/reports/snapshots`
pub async fn snapshots_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<SnapshotQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "report.view", &customer_target(&view)).await?;
    let body = state
        .report_workflow()
        .list_snapshots(
            Some(&view),
            query.report_type.as_deref(),
            query.date_from.as_deref(),
            query.date_to.as_deref(),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/reports/snapshots`
pub async fn snapshots_confirm(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<SnapshotBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "report.manage", &customer_target(&view)).await?;
    let key = require_key(&headers, "确认报表快照")?;
    let (payload, _replayed) = state
        .report_workflow()
        .confirm_snapshot(
            Some(&view),
            &body.report_type,
            &body.period_start,
            &body.period_end,
            body.warehouse_id,
            &key,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/export-jobs`
pub async fn export_jobs_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ExportListQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "export.execute", &customer_target(&view)).await?;
    let body = state
        .report_workflow()
        .list_exports(
            Some(&view),
            query.export_type.as_deref(),
            query.status.as_deref(),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/export-jobs`
pub async fn export_jobs_create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<ExportCreateBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(&state, &view, "export.execute", &customer_target(&view)).await?;
    let key = require_key(&headers, "创建导出任务")?;
    let (payload, replayed) = state
        .report_workflow()
        .create_export(Some(&view), &body.export_type, &body.filters, &key)
        .await
        .map_err(ApiError)?;
    let status = if replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(payload)))
}

/// `GET /api/v1/admin/export-jobs/{job_no}`
pub async fn export_jobs_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(job_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "export.execute", &customer_target(&view)).await?;
    let body = state
        .report_workflow()
        .get_export(Some(&view), &job_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/export-jobs/{job_no}/retry`
pub async fn export_jobs_retry(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(job_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "export.execute", &customer_target(&view)).await?;
    let key = require_key(&headers, "重试导出任务")?;
    let (payload, _replayed) = state
        .report_workflow()
        .retry_export(Some(&view), &job_no, &key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}
