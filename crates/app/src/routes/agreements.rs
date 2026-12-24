//! 协议管理路由（B3/S10）：后台 `/admin/agreements*` 与小程序匿名 `GET /agreements/{code}`。
//!
//! 授权：后台读写统一 `agreement.manage`（迁移不回填，引导账号受控授予；拒绝 403 写
//! `access.denied`，列表入口 `list`、其余 `detail`）；小程序读取端点无鉴权。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use b2b_modules::{AccessEntry, AccessTarget};
use b2b_workflows::CreateAgreementVersionRequest;
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::require_permission_with_entry;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 新建协议版本请求体（契约 `POST /admin/agreements/{code}/versions`）。
#[derive(Debug, Deserialize)]
pub struct CreateAgreementVersionBody {
    pub title: String,
    pub content_html: String,
}

/// `GET /api/v1/admin/agreements`
pub async fn list_agreements(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::List).await?;
    let body = state
        .agreement_admin_workflow()
        .list(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/agreements/{code}`
pub async fn agreement_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(code): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::Detail).await?;
    let body = state
        .agreement_admin_workflow()
        .detail(Some(&view), &code)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/agreements/{code}/versions`
pub async fn list_agreement_versions(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(code): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::List).await?;
    let body = state
        .agreement_admin_workflow()
        .list_versions(Some(&view), &code)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/agreements/{code}/versions/{version_no}`
pub async fn agreement_version_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path((code, version_no)): Path<(String, i32)>,
) -> Result<Json<Value>, ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::Detail).await?;
    let body = state
        .agreement_admin_workflow()
        .version_detail(Some(&view), &code, version_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/agreements/{code}/versions`（201，新建草稿版本）
pub async fn create_agreement_version(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(code): Path<String>,
    Json(body): Json<CreateAgreementVersionBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::Detail).await?;
    let request = CreateAgreementVersionRequest {
        title: body.title,
        content_html: body.content_html,
        request_id: request_id::current(),
    };
    let created = state
        .agreement_admin_workflow()
        .create_version(Some(&view), &code, &request)
        .await
        .map_err(ApiError)?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `POST /api/v1/admin/agreements/{code}/versions/{version_no}/publish`
pub async fn publish_agreement_version(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path((code, version_no)): Path<(String, i32)>,
) -> Result<Json<Value>, ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::Detail).await?;
    let request_id = request_id::current();
    let body = state
        .agreement_admin_workflow()
        .publish(Some(&view), &code, version_no, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/admin/agreements/{code}/versions/{version_no}/offline`
pub async fn offline_agreement_version(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path((code, version_no)): Path<(String, i32)>,
) -> Result<Json<Value>, ApiError> {
    require_agreement_manage(&state, &view, AccessEntry::Detail).await?;
    let request_id = request_id::current();
    let body = state
        .agreement_admin_workflow()
        .offline(Some(&view), &code, version_no, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/agreements/{code}`（小程序匿名读取：仅当前生效版本，无鉴权）
pub async fn public_agreement(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .agreement_admin_workflow()
        .public_get(&code)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

async fn require_agreement_manage(
    state: &AppState,
    view: &b2b_modules::SessionView,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    require_permission_with_entry(
        state,
        view,
        "agreement.manage",
        &AccessTarget::scoped_rows(),
        entry,
    )
    .await
}
