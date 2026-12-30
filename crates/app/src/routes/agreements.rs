//! 协议管理路由（B3/S10）：后台 `/admin/agreements*` 与小程序匿名 `GET /agreements/{code}`。
//!
//! 授权：后台读写统一 `agreement.manage`，并做 `IdentityKind::Staff` 身份边界（路由 + 工作流
//! 双层守卫；非 Staff 即使组持有该码也 403 并写 `access.denied`）；列表入口 `list`、其余
//! `detail`。小程序读取端点无鉴权。
//! 公开读：`Cache-Control: no-cache` + `ETag`（清洗后正文的 SHA-256），支持 `If-None-Match` 304。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use b2b_core::AppError;
use b2b_modules::{AccessEntry, AccessTarget, IdentityKind};
use b2b_workflows::{CreateAgreementVersionRequest, is_valid_agreement_code};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{actor_of, require_permission_with_entry};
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
    ensure_valid_code(&code)?;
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
    ensure_valid_code(&code)?;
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
    ensure_valid_code(&code)?;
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
    ensure_valid_code(&code)?;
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
    ensure_valid_code(&code)?;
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
    ensure_valid_code(&code)?;
    let request_id = request_id::current();
    let body = state
        .agreement_admin_workflow()
        .offline(Some(&view), &code, version_no, request_id.as_deref())
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/agreements/{code}`（小程序匿名读取：仅当前生效版本，无鉴权）
///
/// 响应头：`Cache-Control: no-cache`、`ETag`（公开表示的版本元数据 + 清洗后正文的 SHA-256）；
/// 请求带匹配的 `If-None-Match` 时返回 304（空 body，仍带上述头）。
pub async fn public_agreement(
    State(state): State<AppState>,
    Path(code): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    ensure_valid_code(&code)?;
    let result = state
        .agreement_admin_workflow()
        .public_get(&code)
        .await
        .map_err(ApiError)?;
    let etag = format!("\"{}\"", result.etag_hash);
    let mut response_headers = HeaderMap::new();
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    let etag_value = HeaderValue::from_str(&etag)
        .map_err(|_| ApiError(AppError::Internal("ETag 生成失败".to_owned())))?;
    response_headers.insert(header::ETAG, etag_value);

    if if_none_match_matches(&headers, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, response_headers).into_response());
    }
    Ok((StatusCode::OK, response_headers, Json(result.body)).into_response())
}

fn ensure_valid_code(code: &str) -> Result<(), ApiError> {
    if is_valid_agreement_code(code) {
        Ok(())
    } else {
        Err(ApiError(AppError::NotFound))
    }
}

/// `If-None-Match` 弱比较：支持 `*`、`"etag"`、`W/"etag"` 与逗号分隔列表。
fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let target = etag.trim();
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|candidate| {
            if candidate == "*" {
                return true;
            }
            let normalized = candidate.strip_prefix("W/").unwrap_or(candidate);
            normalized == target
        })
}

async fn require_agreement_manage(
    state: &AppState,
    view: &b2b_modules::SessionView,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    // 身份边界：协议后台只允许 Staff 身份（即使非 Staff 所在组意外持有 agreement.manage
    // 也拒绝），拒绝走独立事务写 access.denied 留痕。
    if view.session.identity_kind != IdentityKind::Staff {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                &request_id::current_route_template()
                    .unwrap_or_else(|| "/api/v1/admin/agreements".to_owned()),
                "agreement.manage",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    require_permission_with_entry(
        state,
        view,
        "agreement.manage",
        &AccessTarget::scoped_rows(),
        entry,
    )
    .await
}
