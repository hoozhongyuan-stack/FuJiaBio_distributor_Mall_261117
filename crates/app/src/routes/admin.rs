//! 后台管理路由（M0 只落两项最小能力：停用身份、授权变更）。
//!
//! 两者都先做权限判定（`admin.identity` / `admin.permission`），再进用例；
//! 拒绝统一 403 `FORBIDDEN`（PRD §14.2：不能只靠前端隐藏按钮）。

use axum::Json;
use axum::extract::{Path, Query, State};
use b2b_core::{AppError, IdentityId};
use b2b_modules::{AccessEntry, AccessTarget, CustomerScope, IdentityKind, SalespersonScope};
use b2b_workflows::{AuditActor, AuditLogListRequest};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// 操作日志列表查询（`GET /admin/audit-logs`）。
#[derive(Debug, Deserialize)]
pub struct AuditLogListQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    pub actor_user_id: Option<i64>,
    pub action: Option<String>,
    pub object_type: Option<String>,
    pub object_id: Option<i64>,
    pub result: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// `GET /api/v1/admin/permission-groups`（S4：只读组列表 + 授权项全集）
pub async fn list_permission_groups(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "admin.permission",
        &AccessTarget::administrative(),
    )
    .await?;
    let body = state
        .permission_group_workflow()
        .list(Some(&view))
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/permission-groups/{group_id}`（S4：组详情 + 授权项全集）
pub async fn permission_group_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "admin.permission",
        &AccessTarget::administrative(),
    )
    .await?;
    let body = state
        .permission_group_workflow()
        .detail(Some(&view), group_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/audit-logs`（S18：仅 audit.view；默认 30 天窗口）
pub async fn list_audit_logs(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AuditLogListQuery>,
) -> Result<Json<Value>, ApiError> {
    require_staff_audit_view(&state, &view).await?;
    let request = AuditLogListRequest {
        from: query.from,
        to: query.to,
        actor_user_id: query.actor_user_id,
        action: query.action,
        object_type: query.object_type,
        object_id: query.object_id,
        result: query.result,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .audit_log_workflow()
        .list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/admin/audit-logs/{id}`（S18：详情含掩码后的 before/after）
pub async fn audit_log_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_staff_audit_view(&state, &view).await?;
    let body = state
        .audit_log_workflow()
        .detail(Some(&view), id)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `PUT /api/v1/admin/permission-groups/{group_id}/permissions`
pub async fn update_permissions(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(group_id): Path<i64>,
    Json(body): Json<UpdatePermissionsBody>,
) -> Result<Json<UpdatePermissionsResponse>, ApiError> {
    // B1：委派与常规授权分支路由层统一强制 Staff；非 Staff 即使持 admin.permission 也 403 + access.denied。
    if view.session.identity_kind != IdentityKind::Staff {
        let rid = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(&view),
                "/api/v1/admin/permission-groups/{group_id}/permissions",
                "admin.permission",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                rid.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }

    // 持有 `settings.credentials.manage` 的 Staff 可进入用例做该码的受控委派；
    // 用例内部会严格限制只能改这一码（其余改动仍要求 `admin.permission`）。
    let can_delegate_credentials = view
        .group
        .permissions
        .iter()
        .any(|code| code == "settings.credentials.manage");
    if !can_delegate_credentials {
        require_permission(
            &state,
            &view,
            "admin.permission",
            &AccessTarget::administrative(),
        )
        .await?;
    }

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let outcome = state
        .update_permissions_workflow()
        .execute(
            group_id,
            body.permissions,
            &view.group.permissions,
            view.group.group_id,
            view.session.identity_kind,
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

/// 操作日志读面（S18）：仅 Staff 身份 + 显式 `audit.view` 授权，拒绝同样落 `access.denied`。
async fn require_staff_audit_view(
    state: &AppState,
    view: &b2b_modules::SessionView,
) -> Result<(), ApiError> {
    if view.session.identity_kind != IdentityKind::Staff {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                &request_id::current_route_template()
                    .unwrap_or_else(|| "/api/v1/admin/audit-logs".to_owned()),
                "audit.view",
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
                request_id.as_deref(),
            )
            .await;
        return Err(ApiError(AppError::Forbidden));
    }
    require_permission(state, view, "audit.view", &AccessTarget::administrative()).await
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
    require_permission_with_entry(state, view, permission, target, AccessEntry::Detail).await
}

/// 与 [`require_permission`] 相同，但由调用方显式声明 `access.denied` 的入口类型
/// （列表入口记 `list`，详情/写入口记 `detail`）。
pub(crate) async fn require_permission_with_entry(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
    target: &AccessTarget,
    entry: AccessEntry,
) -> Result<(), ApiError> {
    let denied = view
        .group
        .authorize(view.session.identity_id, entry, permission, target)
        .is_err();

    if denied {
        let request_id = request_id::current();
        state
            .access_denied_workflow()
            .record(
                &actor_of(view),
                &request_id::current_route_template().unwrap_or_else(|| "/api/v1".to_owned()),
                permission,
                b2b_modules::settings_audit::RequiredStaffTag::Staff,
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
            &request_id::current_route_template()
                .unwrap_or_else(|| "/api/v1/customers/{customer_id}".to_owned()),
            permission,
            b2b_modules::settings_audit::RequiredStaffTag::Staff,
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
            &request_id::current_route_template()
                .unwrap_or_else(|| "/api/v1/customers/{customer_id}".to_owned()),
            permission,
            b2b_modules::settings_audit::RequiredStaffTag::Staff,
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

pub(crate) fn actor_of(view: &b2b_modules::SessionView) -> AuditActor {
    AuditActor {
        user_id: Some(view.session.user_id),
        identity: Some(format!(
            "{}:{}",
            view.session.identity_kind.as_str(),
            view.session.identity_code
        )),
    }
}
