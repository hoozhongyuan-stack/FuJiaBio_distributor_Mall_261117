//! 后台管理路由（M0 只落两项最小能力：停用身份、授权变更）。
//!
//! 两者都先做权限判定（`admin.identity` / `admin.permission`），再进用例；
//! 拒绝统一 403 `FORBIDDEN`（PRD §14.2：不能只靠前端隐藏按钮）。

use axum::Json;
use axum::extract::{Path, State};
use b2b_core::{AppError, IdentityId};
use b2b_modules::{AccessEntry, AccessTarget};
use b2b_workflows::AuditActor;
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::request_id;
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 授权变更请求体。
#[derive(Debug, Deserialize)]
pub struct UpdatePermissionsBody {
    pub permissions: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct UpdatePermissionsResponse {
    pub group_id: i64,
    pub permissions: Vec<String>,
    pub affected_identities: usize,
}

#[derive(Debug, Serialize)]
pub struct DisableIdentityResponse {
    pub identity_id: i64,
    pub changed: bool,
    pub auth_version: i64,
}

/// `POST /api/v1/admin/identities/{identity_id}/disable`
pub async fn disable_identity(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(identity_id): Path<i64>,
) -> Result<Json<DisableIdentityResponse>, ApiError> {
    require_permission(&state, &view, "admin.identity").await?;

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let outcome = state
        .disable_identity_workflow()
        .execute(
            IdentityId::new(identity_id),
            view.session.identity_id,
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(DisableIdentityResponse {
        identity_id,
        changed: outcome.changed,
        auth_version: outcome.auth_version,
    }))
}

/// `PUT /api/v1/admin/permission-groups/{group_id}/permissions`
pub async fn update_permissions(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group_id): Path<i64>,
    Json(body): Json<UpdatePermissionsBody>,
) -> Result<Json<UpdatePermissionsResponse>, ApiError> {
    require_permission(&state, &view, "admin.permission").await?;

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let outcome = state
        .update_permissions_workflow()
        .execute(
            group_id,
            body.permissions,
            &view.group.permissions,
            view.group.group_id,
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(UpdatePermissionsResponse {
        group_id: outcome.group_id,
        permissions: outcome.permissions,
        affected_identities: outcome.affected_identities,
    }))
}

/// 授权判定：四类入口里后台管理固定在「详情」入口。
///
/// 数据范围显式声明为「管理类操作」：不读取订单/客户业务行；
/// 需要按客户/仓库读取的入口必须改用带具体范围的 `AccessTarget`（安全复核 M1）。
///
/// 拒绝时落一条 `access.denied` 审计（复核 M4），再返回 403；审计失败不影响拒绝结果。
pub(crate) async fn require_permission(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
) -> Result<(), ApiError> {
    let denied = view
        .group
        .authorize(
            view.session.identity_id,
            AccessEntry::Detail,
            permission,
            &AccessTarget::administrative(),
        )
        .is_err();

    if denied {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                permission,
                AccessEntry::Detail,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    Ok(())
}

fn actor_of(view: &b2b_modules::SessionView) -> AuditActor {
    AuditActor {
        user_id: Some(view.session.user_id),
        identity: Some(format!(
            "{}:{}",
            view.session.identity_kind.as_str(),
            view.session.identity_code
        )),
    }
}
