//! M5-03 通知中心与订阅路由（客户本人 / 后台 `notification.manage`）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::admin::{customer_target, require_permission};
use crate::routes::customer::require_customer_profile;
use crate::routes::extract::AuthedSession;
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

use b2b_core::{AppError, FieldError};

/// 客户通知中心查询（契约 `GET /customers/me/notifications`）。
#[derive(Debug, Deserialize)]
pub struct NotificationCenterQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 客户订阅意向更新（契约 `POST /customers/me/subscription-preferences`）。
#[derive(Debug, Deserialize)]
pub struct PreferenceUpdateBody {
    pub node: String,
    pub subscribed: bool,
}

/// 后台模板新增（契约 `POST /admin/notification-templates`）。
#[derive(Debug, Deserialize)]
pub struct TemplateUpsertBody {
    pub node: String,
    pub title: String,
    pub body_template: String,
}

/// 后台模板更新（契约 `PUT /admin/notification-templates/{node}`）。
#[derive(Debug, Deserialize)]
pub struct TemplateUpdateBody {
    pub title: String,
    pub body_template: String,
}

/// 后台通知开关更新（契约 `PUT /admin/notification-settings`）。
#[derive(Debug, Deserialize)]
pub struct SettingsUpdateBody {
    pub inapp_enabled: bool,
    pub subscribe_enabled: bool,
    pub gateway_mode: String,
}

fn require_key(headers: &HeaderMap, label: &str) -> Result<String, ApiError> {
    parse_idempotency_key(headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            format!("{label}必须携带 Idempotency-Key"),
        )]))
    })
}

/// `GET /api/v1/customers/me/notifications`
pub async fn customer_notifications(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<NotificationCenterQuery>,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let body = state
        .notification_workflow()
        .list_center(
            customer_id,
            query.page.unwrap_or(1),
            query.page_size.unwrap_or(20),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/customers/me/notifications/{notification_id}/read`
pub async fn customer_notification_read(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(notification_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let key = require_key(&headers, "标记已读")?;
    let (payload, _replayed) = state
        .notification_workflow()
        .mark_read(Some(&view), customer_id, notification_id, &key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/customers/me/subscription-preferences`
pub async fn customer_preferences(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let body = state
        .notification_workflow()
        .list_preferences(customer_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/customers/me/subscription-preferences`
pub async fn customer_preference_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<PreferenceUpdateBody>,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let key = require_key(&headers, "更新订阅意向")?;
    let (payload, _replayed) = state
        .notification_workflow()
        .update_preference(Some(&view), customer_id, &body.node, body.subscribed, &key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/notification-templates`
pub async fn admin_templates_list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "notification.manage",
        &customer_target(&view),
    )
    .await?;
    let body = state
        .notification_workflow()
        .list_templates()
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/notification-templates`
pub async fn admin_templates_upsert(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<TemplateUpsertBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "notification.manage",
        &customer_target(&view),
    )
    .await?;
    let key = require_key(&headers, "更新通知模板")?;
    let (payload, _replayed) = state
        .notification_workflow()
        .upsert_template(
            Some(&view),
            &body.node,
            &body.title,
            &body.body_template,
            &key,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `PUT /api/v1/admin/notification-templates/{node}`
pub async fn admin_template_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(node): Path<String>,
    headers: HeaderMap,
    Json(body): Json<TemplateUpdateBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "notification.manage",
        &customer_target(&view),
    )
    .await?;
    let key = require_key(&headers, "更新通知模板")?;
    let (payload, _replayed) = state
        .notification_workflow()
        .upsert_template(Some(&view), &node, &body.title, &body.body_template, &key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `GET /api/v1/admin/notification-settings`
pub async fn admin_settings_get(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "notification.manage",
        &customer_target(&view),
    )
    .await?;
    let body = state
        .notification_workflow()
        .get_settings()
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/notification-settings`
pub async fn admin_settings_update(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: HeaderMap,
    Json(body): Json<SettingsUpdateBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "notification.manage",
        &customer_target(&view),
    )
    .await?;
    let key = require_key(&headers, "更新通知开关")?;
    let (payload, _replayed) = state
        .notification_workflow()
        .update_settings(
            Some(&view),
            body.inapp_enabled,
            body.subscribe_enabled,
            &body.gateway_mode,
            &key,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}

/// `POST /api/v1/admin/notifications/{notification_id}/resend`
pub async fn admin_notification_resend(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(notification_id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "notification.manage",
        &customer_target(&view),
    )
    .await?;
    let key = require_key(&headers, "重发通知")?;
    let (payload, _replayed) = state
        .notification_workflow()
        .resend(Some(&view), notification_id, &key)
        .await
        .map_err(ApiError)?;
    Ok(Json(payload))
}
