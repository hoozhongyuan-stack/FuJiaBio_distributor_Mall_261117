//! M5-05 归档中心路由（`archive.manage` 批次 / `archive.view` 冷表查询，独立授权项）。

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
pub struct ArchiveCreateBody {
    pub archive_type: String,
}

#[derive(Debug, Deserialize)]
pub struct ArchiveBatchQuery {
    pub archive_type: Option<String>,
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ArchivedOrderQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub warehouse_id: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ArchivedStockQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub warehouse_id: Option<i64>,
    pub sku_id: Option<i64>,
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

/// `POST /api/v1/admin/archive-batches`
pub async fn create_batch(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<ArchiveCreateBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_permission(&state, &view, "archive.manage", &customer_target(&view)).await?;
    let key = require_key(&headers, "创建归档批次")?;
    let (payload, replayed) = state
        .archive_center_workflow()
        .create_batch(Some(&view), &body.archive_type, &key)
        .await
        .map_err(ApiError)?;
    let status = if replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(payload)))
}

/// `GET /api/v1/admin/archive-batches`
pub async fn list_batches(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ArchiveBatchQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "archive.manage", &customer_target(&view)).await?;
    let payload = state
        .archive_center_workflow()
        .list_batches(
            Some(&view),
            query.archive_type.as_deref(),
            query.status.as_deref(),
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/archive-batches/{batch_no}`
pub async fn get_batch(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(batch_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "archive.manage", &customer_target(&view)).await?;
    let payload = state
        .archive_center_workflow()
        .get_batch(Some(&view), &batch_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `POST /api/v1/admin/archive-batches/{batch_no}/cancel`
pub async fn cancel_batch(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(batch_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "archive.manage", &customer_target(&view)).await?;
    let key = require_key(&headers, "取消归档批次")?;
    let (payload, _replayed) = state
        .archive_center_workflow()
        .cancel_batch(Some(&view), &batch_no, &key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/archive-orders`
pub async fn archived_orders(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ArchivedOrderQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "archive.view", &customer_target(&view)).await?;
    let payload = state
        .archive_center_workflow()
        .list_archived_orders(
            Some(&view),
            query.from.as_deref(),
            query.to.as_deref(),
            query.warehouse_id,
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/archive-stock`
pub async fn archived_stock(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<ArchivedStockQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "archive.view", &customer_target(&view)).await?;
    let payload = state
        .archive_center_workflow()
        .list_archived_stock(
            Some(&view),
            query.from.as_deref(),
            query.to.as_deref(),
            query.warehouse_id,
            query.sku_id,
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}
