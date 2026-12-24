//! 后台管理路由（M0 只落两项最小能力：停用身份、授权变更）。
//!
//! 两者都先做权限判定（`admin.identity` / `admin.permission`），再进用例；
//! 拒绝统一 403 `FORBIDDEN`（PRD §14.2：不能只靠前端隐藏按钮）。

use axum::Json;
use axum::extract::{Path, State};
use b2b_core::{AppError, IdentityId};
use b2b_modules::{AccessEntry, AccessTarget, CustomerScope, SalespersonScope};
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
    require_permission(
        &state,
        &view,
        "admin.identity",
        &AccessTarget::administrative(),
    )
    .await?;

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
    require_permission(
        &state,
        &view,
        "admin.permission",
        &AccessTarget::administrative(),
    )
    .await?;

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
/// `target` 必须由调用方显式给出（安全复核 M1）：读客户/库存等业务行的入口要传
/// 具体范围（[`customer_target`] / [`salesperson_target`] / [`AccessTarget::scoped_rows`]），
/// 只有身份停用、权限组维护这类不读业务行的入口才可用 [`AccessTarget::administrative`]。
/// 业务路由里出现 `administrative()` 会被架构测试拦下。
///
/// 拒绝时落一条 `access.denied` 审计（复核 M4），再返回 403；审计失败不影响拒绝结果。
pub(crate) async fn require_permission(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
    target: &AccessTarget,
) -> Result<(), ApiError> {
    let denied = view
        .group
        .authorize(
            view.session.identity_id,
            AccessEntry::Detail,
            permission,
            target,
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

/// 客户类业务行入口：`own` 范围收敛为本人，`all` 交给用例层按范围过滤。
pub(crate) fn customer_target(view: &b2b_modules::SessionView) -> AccessTarget {
    match view.group.data.customer_scope {
        CustomerScope::Own => AccessTarget::for_customer_owner(view.session.identity_id),
        CustomerScope::All => AccessTarget::scoped_rows(),
    }
}

/// 记录一条针对客户对象的范围拒绝审计（`access.denied`，带 `object_id`），返回 404。
///
/// 越权与不存在的对外口径统一为 404，避免用 403/404 二值探测客户是否存在。
pub(crate) async fn deny_customer_scope(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
    customer_id: i64,
) -> ApiError {
    let request_id = request_id::current();
    state
        .access_denied_workflow()
        .record_with_object(
            &actor_of(view),
            permission,
            AccessEntry::Detail,
            "customers",
            Some(customer_id),
            request_id.as_deref(),
        )
        .await;
    ApiError(AppError::NotFound)
}

/// 记录一条针对客户对象的策略拒绝审计（`access.denied`，带 `object_id`），返回 403。
///
/// 用于资源归属校验通过、但操作目标违反范围策略的场景（如 own 业务员把客户转给他人）。
pub(crate) async fn deny_customer_policy(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
    customer_id: i64,
) -> ApiError {
    let request_id = request_id::current();
    state
        .access_denied_workflow()
        .record_with_object(
            &actor_of(view),
            permission,
            AccessEntry::Detail,
            "customers",
            Some(customer_id),
            request_id.as_deref(),
        )
        .await;
    ApiError(AppError::Forbidden)
}

/// 业务员类业务行入口：`self`/`assigned` 收敛为本人，`all` 交给用例层按范围过滤。
pub(crate) fn salesperson_target(view: &b2b_modules::SessionView) -> AccessTarget {
    match view.group.data.salesperson_scope {
        SalespersonScope::All => AccessTarget::scoped_rows(),
        SalespersonScope::SelfOnly | SalespersonScope::Assigned => {
            AccessTarget::for_salesperson(view.session.identity_id)
        }
    }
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
