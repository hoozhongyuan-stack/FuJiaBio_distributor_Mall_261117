//! 「授权变更」用例（③ 权限组四维 + ② 会话失效 + ⑦ 审计 + outbox）。
//!
//! 授权项变更必须在**同一事务**里 bump 组内每个身份的 `auth_version`（ADR-003 D2），
//! 漏 bump 视为缺陷：旧会话会继续拿着变更前的权限跑。审计与 outbox 也走同一事务，
//! 保证「改了权限但没留痕」不可能发生。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, FieldError};
use b2b_modules::settings_audit::{ConfigAuditDTO, PermissionChangeKind, RequiredStaffTag};
use b2b_modules::{
    AuditEntry, AuditResult, IdentityFacade, IdentityKind, NewOutboxEvent, PERMISSION_CODES,
    PlatformFacade,
};
use serde_json::json;

use crate::actor::AuditActor;

/// 操作日志授权项（仅 Staff 管理组，受控引导授予，限制转授）。
pub const AUDIT_VIEW_PERMISSION: &str = "audit.view";

/// 业务员档案授权项（B3/S3：仅 Staff 管理组，受控引导授予，限制转授）。
pub const SALESMAN_MANAGE_PERMISSION: &str = "salesman.manage";

/// 后台设置与凭据授权项（B3/S6、S7：仅 Staff 管理组，受控引导授予，限制转授）。
pub const SETTINGS_MANAGE_PERMISSION: &str = "settings.manage";

/// 配置中心凭据读写授权项（敏感码；不入引导授予集，仅带外授权或已持码者委派）。
pub const SETTINGS_CREDENTIALS_MANAGE_PERMISSION: &str = "settings.credentials.manage";

/// 协议管理授权项（B3/S10：仅 Staff 管理组，受控引导授予，限制转授）。
pub const AGREEMENT_MANAGE_PERMISSION: &str = "agreement.manage";

/// 素材与素材分组写授权项（B3/S9：仅 Staff 管理组，受控引导授予，限制转授）。
pub const MATERIAL_MANAGE_PERMISSION: &str = "material.manage";

/// 可引导授予码：迁移不回填，允许同时持有 `admin.identity` + `admin.permission`
/// 的引导账号向**任意非本组 Staff 管理组**授予（自身无需先持有该码）。
///
/// 当前包含：`audit.view`（S18）、`salesman.manage`（S3）、`settings.manage`（S6/S7）、
/// `agreement.manage`（S10）、`material.manage`（S9）。
/// 普通持有者不得转授；目标组含非 Staff 身份时拒绝（防止业务员被配上后 `scope=all` 管全员）。
/// 新增引导码只改本集合，不再逐条写 `if`。
pub const BOOTSTRAP_GRANTABLE_PERMISSIONS: &[&str] = &[
    AUDIT_VIEW_PERMISSION,
    SALESMAN_MANAGE_PERMISSION,
    SETTINGS_MANAGE_PERMISSION,
    AGREEMENT_MANAGE_PERMISSION,
    MATERIAL_MANAGE_PERMISSION,
];

/// 敏感授权项：即使满足「子集」也必须额外留痕，且禁止通过改自己所在组获得（H1）。
pub const SENSITIVE_PERMISSIONS: &[&str] = &[
    "admin.identity",
    "admin.permission",
    "audit.view",
    "salesman.manage",
    "settings.manage",
    "settings.credentials.manage",
    "agreement.manage",
    "material.manage",
    "cost.view",
    "export.execute",
];

/// 委派校验失败原因（对外的统一错误码仍是 403）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationError {
    /// 不允许修改自己所在的权限组（避免自我提权/自我降权）。
    OwnGroup,
    /// 请求授予的授权项超出操作者当前有效授权。
    Missing(Vec<String>),
    /// 引导授予码仅允许授予 Staff 管理组（组内含非 Staff 身份时拒绝）。
    BootstrapPermissionNonStaffGroup,
}

/// 委派校验：授予集合必须 ⊆ 操作者当前有效授权，且不得修改自己所在组（H1）。
///
/// [`BOOTSTRAP_GRANTABLE_PERMISSIONS`] 例外：迁移不回填，允许同时持有
/// `admin.identity` + `admin.permission` 的引导账号向**任意非本组 Staff 管理组**授予
/// （即使引导账号自身尚未持有该码）；当前包含 `audit.view`、`salesman.manage`、
/// `settings.manage`、`agreement.manage`、`material.manage`。注意这不是「仅首次」语义：当前没有一次性标记，
/// 可重复分发；口径见 `docs/walkthrough/执行批次.md`。其余持有者不得转授（限制转授）。
/// 单独抽成纯函数，便于单测覆盖提权路径。
pub fn ensure_delegatable(
    actor_group_id: Option<i64>,
    target_group_id: i64,
    requested: &[String],
    actor_permissions: &[String],
) -> Result<(), DelegationError> {
    if actor_group_id == Some(target_group_id) {
        return Err(DelegationError::OwnGroup);
    }

    let is_bootstrap = actor_permissions
        .iter()
        .any(|code| code == "admin.identity")
        && actor_permissions
            .iter()
            .any(|code| code == "admin.permission");
    let missing: Vec<String> = requested
        .iter()
        .filter(|code| {
            if BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&code.as_str()) {
                !is_bootstrap
            } else {
                !actor_permissions.contains(*code)
            }
        })
        .cloned()
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(DelegationError::Missing(missing))
    }
}

/// 授权变更用例。
#[derive(Clone)]
pub struct UpdatePermissionsWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
    platform: Arc<PlatformFacade>,
}

/// 授权变更结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePermissionsOutcome {
    pub group_id: i64,
    pub permissions: Vec<String>,
    /// 被 bump 的身份数（= 组内成员数）。
    pub affected_identities: usize,
}

impl UpdatePermissionsWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        identity: Arc<IdentityFacade>,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            identity,
            platform,
        }
    }

    /// 执行授权变更。
    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        group_id: i64,
        permissions: Vec<String>,
        actor_permissions: &[String],
        actor_group_id: Option<i64>,
        actor_identity_kind: IdentityKind,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<UpdatePermissionsOutcome, AppError> {
        // B1：授权变更入口（含凭据委派分支）强制 Staff 身份，移除经 admin.permission 的非 Staff 回退。
        if actor_identity_kind != IdentityKind::Staff {
            self.audit_non_staff_actor_denied(group_id, actor, request_id)
                .await;
            return Err(AppError::Forbidden);
        }

        let permissions = normalize_permissions(permissions)?;

        let actor_has_admin_permission = actor_permissions
            .iter()
            .any(|code| code == "admin.permission");

        // 只读短事务探测目标组当前授权与成员构成，立即回滚不占写锁。
        let (before_group, has_non_staff) = {
            let mut probe = self.uow.begin().await?;
            let probed = async {
                let group = self.identity.group_by_id(&mut *probe, group_id).await?;
                let has_non_staff = if group.is_some() {
                    self.identity
                        .group_has_non_staff_identity(&mut *probe, group_id)
                        .await?
                } else {
                    false
                };
                Ok::<_, AppError>((group, has_non_staff))
            }
            .await;
            if let Err(rollback_err) = probe.rollback().await {
                tracing::warn!(error = %rollback_err, "授权变更前置探测回滚也失败");
            }
            probed?
        };
        let before_permissions: Vec<String> = before_group
            .as_ref()
            .map(|group| group.permissions.clone())
            .unwrap_or_default();
        let had_credentials = before_permissions
            .iter()
            .any(|code| code == SETTINGS_CREDENTIALS_MANAGE_PERMISSION);
        let wants_credentials = permissions
            .iter()
            .any(|code| code == SETTINGS_CREDENTIALS_MANAGE_PERMISSION);

        // 凭据码成员关系变化（授予/撤销，含全量提交省略导致的撤销）或仅持码者进入时走委派分支；
        // 其余请求严格走基线流程不变。
        if had_credentials != wants_credentials || !actor_has_admin_permission {
            return self
                .execute_credentials_delegation(
                    group_id,
                    permissions,
                    before_permissions,
                    before_group.is_some(),
                    has_non_staff,
                    actor_permissions,
                    actor_group_id,
                    actor,
                    request_id,
                )
                .await;
        }

        // H1：先做委派校验；拒绝也要留审计（提权尝试必须可追溯）。
        if let Err(denied) =
            ensure_delegatable(actor_group_id, group_id, &permissions, actor_permissions)
        {
            self.audit_denied(
                group_id,
                &before_permissions,
                &permissions,
                &denied,
                actor,
                request_id,
            )
            .await?;
            tracing::warn!(
                target_group = group_id,
                actor_group = ?actor_group_id,
                reason = ?denied,
                "拒绝授权变更：超出操作者可委派范围"
            );
            return Err(AppError::Forbidden);
        }

        // 引导授予码（audit.view / salesman.manage / settings.manage / agreement.manage / material.manage）
        // 禁止授予非 Staff 管理组
        // （含非 Staff 身份即拒绝并留痕，防止业务员被配上后 scope=all 管全员）。
        if permissions
            .iter()
            .any(|code| BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&code.as_str()))
        {
            let mut probe = self.uow.begin().await?;
            match self
                .identity
                .group_has_non_staff_identity(&mut *probe, group_id)
                .await
            {
                Ok(true) => {
                    if let Err(rollback_err) = probe.rollback().await {
                        tracing::warn!(error = %rollback_err, "引导授予码非 Staff 组探测回滚也失败");
                    }
                    let denied = DelegationError::BootstrapPermissionNonStaffGroup;
                    self.audit_denied(
                        group_id,
                        &before_permissions,
                        &permissions,
                        &denied,
                        actor,
                        request_id,
                    )
                    .await?;
                    tracing::warn!(
                        target_group = group_id,
                        reason = ?denied,
                        "拒绝授予引导授予码：目标权限组含非 Staff 身份"
                    );
                    return Err(AppError::Forbidden);
                }
                Ok(false) => probe.commit().await?,
                Err(err) => {
                    if let Err(rollback_err) = probe.rollback().await {
                        tracing::warn!(error = %rollback_err, "引导授予码非 Staff 组探测失败后回滚也失败");
                    }
                    return Err(err);
                }
            }
        }

        let mut tx = self.uow.begin().await?;
        let result = self
            .run(&mut *tx, group_id, permissions, actor, request_id)
            .await;

        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "授权变更失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 非 Staff 操作者进入授权变更的拒绝审计（端点 Staff 守卫失败 → `access.denied`）。
    async fn audit_non_staff_actor_denied(
        &self,
        group_id: i64,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) {
        let endpoint_template = format!("/api/v1/admin/permission-groups/{group_id}/permissions");
        let dto = ConfigAuditDTO::AccessDenied {
            endpoint_template,
            required_identity_kind: RequiredStaffTag::Staff,
            permission_code: Some("admin.permission".to_owned()),
            entry: Some("detail".to_owned()),
        };
        let res = async {
            let payload = dto
                .to_audit_json("failed")
                .map_err(|err| AppError::Internal(format!("access.denied dto invalid: {err}")))?;
            let mut tx = self.uow.begin().await?;
            let mut audit = AuditEntry::ok("access.denied", "permission_group", Some(group_id));
            audit.result = AuditResult::Failed;
            audit.actor_user_id = actor.user_id;
            audit.actor_identity = actor.identity.clone();
            audit.before_data = None;
            audit.after_data = Some(payload);
            audit.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &audit).await?;
            tx.commit().await
        }
        .await;
        if let Err(err) = res {
            tracing::warn!(error = %err, "非 Staff 授权变更拒绝审计失败（仍返回 403）");
        }
    }

    /// 拒绝提权的审计：统一 `permission.change` + `result=failed` + `*_delegation_denied` 版本化 DTO。
    async fn audit_denied(
        &self,
        group_id: i64,
        before_permissions: &[String],
        requested: &[String],
        denied: &DelegationError,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let is_grant = requested
            .iter()
            .any(|code| !before_permissions.iter().any(|b| b == code));
        let permission_code = requested
            .iter()
            .find(|code| !before_permissions.iter().any(|b| b == *code))
            .or_else(|| requested.first())
            .cloned()
            .unwrap_or_else(|| SETTINGS_CREDENTIALS_MANAGE_PERMISSION.to_owned());
        let reason_code = match denied {
            DelegationError::OwnGroup => "own_group",
            DelegationError::Missing(_) => "delegator_missing_permission",
            DelegationError::BootstrapPermissionNonStaffGroup => "non_staff_target",
        };
        let dto = ConfigAuditDTO::PermissionChange {
            change: if is_grant {
                PermissionChangeKind::GrantDelegationDenied
            } else {
                PermissionChangeKind::RevokeDelegationDenied
            },
            group_id,
            permission_code,
            before_permissions: before_permissions.to_vec(),
            after_permissions: before_permissions.to_vec(),
            change_ticket: None,
            target_identity_ids: None,
            customer_owner_group_id: None,
            reason_code: Some(reason_code.to_owned()),
            expires_at: None,
            revoked_by: None,
        };
        let payload = dto
            .to_audit_json("failed")
            .map_err(|err| AppError::Internal(format!("permission audit dto invalid: {err}")))?;
        let mut tx = self.uow.begin().await?;
        let mut audit = AuditEntry::ok("permission.change", "permission_group", Some(group_id));
        audit.result = AuditResult::Failed;
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        audit.before_data = None;
        audit.after_data = Some(payload);
        audit.request_id = request_id.map(str::to_owned);
        let result = self.platform.append_audit(&mut *tx, &audit).await;
        match result {
            Ok(()) => {
                tx.commit().await?;
                Ok(())
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "提权拒绝审计回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// `settings.credentials.manage` 委派变更分支（授予/撤销或仅持码者进入时）。
    ///
    /// 前置：不能改本人所在组；操作者必须持有 `settings.credentials.manage`；目标组必须纯 Staff；
    /// 非 `admin.permission` 持码者不得改动除 `settings.credentials.manage` 外的任何授权项。
    #[allow(clippy::too_many_arguments)]
    async fn execute_credentials_delegation(
        &self,
        group_id: i64,
        permissions: Vec<String>,
        before_permissions: Vec<String>,
        target_exists: bool,
        has_non_staff: bool,
        actor_permissions: &[String],
        actor_group_id: Option<i64>,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<UpdatePermissionsOutcome, AppError> {
        if !target_exists {
            return Err(AppError::NotFound);
        }
        let is_grant = permissions
            .iter()
            .any(|code| code == SETTINGS_CREDENTIALS_MANAGE_PERMISSION);
        let actor_has_admin_permission = actor_permissions
            .iter()
            .any(|code| code == "admin.permission");
        let actor_has_credentials = actor_permissions
            .iter()
            .any(|code| code == SETTINGS_CREDENTIALS_MANAGE_PERMISSION);

        let other_permissions_unchanged = {
            let mut others: Vec<&str> = permissions
                .iter()
                .map(String::as_str)
                .filter(|code| *code != SETTINGS_CREDENTIALS_MANAGE_PERMISSION)
                .collect();
            others.sort_unstable();
            others.dedup();
            let mut before_others: Vec<&str> = before_permissions
                .iter()
                .map(String::as_str)
                .filter(|code| *code != SETTINGS_CREDENTIALS_MANAGE_PERMISSION)
                .collect();
            before_others.sort_unstable();
            before_others.dedup();
            others == before_others
        };

        // B1：全量替换目标数组整体执行 ensure_delegatable（子集/双码/禁改本组）；非持 admin.permission 者还须非目标码逐字不变。
        let delegatable_check =
            ensure_delegatable(actor_group_id, group_id, &permissions, actor_permissions);
        let reason_code = if matches!(delegatable_check, Err(DelegationError::OwnGroup))
            || actor_group_id == Some(group_id)
        {
            Some("own_group".to_owned())
        } else if !actor_has_credentials {
            Some("delegator_missing_permission".to_owned())
        } else if delegatable_check.is_err()
            || (!actor_has_admin_permission && !other_permissions_unchanged)
        {
            Some("permission_outside_delegation_scope".to_owned())
        } else if has_non_staff {
            Some("non_staff_target".to_owned())
        } else {
            None
        };

        if let Some(reason_code) = reason_code {
            self.audit_credentials_delegation_denied(
                group_id,
                &before_permissions,
                is_grant,
                reason_code,
                actor,
                request_id,
            )
            .await?;
            tracing::warn!(
                target_group = group_id,
                "拒绝 settings.credentials.manage 委派"
            );
            return Err(AppError::Forbidden);
        }

        let mut tx = self.uow.begin().await?;
        let result = self
            .run_credentials_delegation(
                &mut *tx,
                group_id,
                permissions,
                is_grant,
                actor,
                request_id,
            )
            .await;
        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "凭据授权委派失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn audit_credentials_delegation_denied(
        &self,
        group_id: i64,
        before_permissions: &[String],
        is_grant: bool,
        reason_code: String,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let dto = ConfigAuditDTO::PermissionChange {
            change: if is_grant {
                PermissionChangeKind::GrantDelegationDenied
            } else {
                PermissionChangeKind::RevokeDelegationDenied
            },
            group_id,
            permission_code: SETTINGS_CREDENTIALS_MANAGE_PERMISSION.to_owned(),
            before_permissions: before_permissions.to_vec(),
            after_permissions: before_permissions.to_vec(),
            change_ticket: None,
            target_identity_ids: None,
            customer_owner_group_id: None,
            reason_code: Some(reason_code),
            expires_at: None,
            revoked_by: None,
        };
        let payload = dto
            .to_audit_json("failed")
            .map_err(|err| AppError::Internal(format!("permission audit dto invalid: {err}")))?;

        let mut tx = self.uow.begin().await?;
        let mut audit = AuditEntry::ok("permission.change", "permission_group", Some(group_id));
        audit.result = AuditResult::Failed;
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        audit.after_data = Some(payload);
        audit.request_id = request_id.map(str::to_owned);
        let result = self.platform.append_audit(&mut *tx, &audit).await;
        match result {
            Ok(()) => {
                tx.commit().await?;
                Ok(())
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "凭据委派拒绝审计回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn run_credentials_delegation(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        group_id: i64,
        permissions: Vec<String>,
        is_grant: bool,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<UpdatePermissionsOutcome, AppError> {
        let before = self
            .identity
            .group_by_id(tx, group_id)
            .await?
            .ok_or(AppError::NotFound)?;

        let affected = self
            .identity
            .replace_group_permissions(tx, group_id, &permissions)
            .await?;
        if affected == 0 {
            return Err(AppError::NotFound);
        }

        let members = self.identity.identities_in_group(tx, group_id).await?;
        for member in &members {
            self.identity.bump_auth_version(tx, *member).await?;
        }

        let dto = ConfigAuditDTO::PermissionChange {
            change: if is_grant {
                PermissionChangeKind::GrantDelegation
            } else {
                PermissionChangeKind::RevokeDelegation
            },
            group_id,
            permission_code: SETTINGS_CREDENTIALS_MANAGE_PERMISSION.to_owned(),
            before_permissions: before.permissions.clone(),
            after_permissions: permissions.clone(),
            change_ticket: None,
            target_identity_ids: Some(members.iter().map(|member| member.get()).collect()),
            customer_owner_group_id: None,
            reason_code: None,
            expires_at: None,
            revoked_by: None,
        };
        let payload = dto
            .to_audit_json("ok")
            .map_err(|err| AppError::Internal(format!("permission audit dto invalid: {err}")))?;

        let mut audit = AuditEntry::ok("permission.change", "permission_group", Some(group_id));
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        audit.before_data = None;
        audit.after_data = Some(payload);
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await?;

        let digest = b2b_core::auth::request_digest(
            &permissions.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let dedupe_key = format!("permission.changed:{group_id}:{digest}");
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "permission.changed",
                    aggregate_type: "permission_group",
                    aggregate_id: group_id,
                    payload: json!({
                        "group_id": group_id,
                        "permissions": permissions,
                        "affected_identities": members.len(),
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;

        Ok(UpdatePermissionsOutcome {
            group_id,
            permissions,
            affected_identities: members.len(),
        })
    }

    async fn run(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        group_id: i64,
        permissions: Vec<String>,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<UpdatePermissionsOutcome, AppError> {
        let before = self
            .identity
            .group_by_id(tx, group_id)
            .await?
            .ok_or(AppError::NotFound)?;

        let affected = self
            .identity
            .replace_group_permissions(tx, group_id, &permissions)
            .await?;
        if affected == 0 {
            return Err(AppError::NotFound);
        }

        let members = self.identity.identities_in_group(tx, group_id).await?;
        for member in &members {
            self.identity.bump_auth_version(tx, *member).await?;
        }

        let is_grant = permissions
            .iter()
            .any(|code| !before.permissions.iter().any(|b| b == code));
        let changed_codes: Vec<&String> = permissions
            .iter()
            .filter(|code| !before.permissions.contains(code))
            .chain(
                before
                    .permissions
                    .iter()
                    .filter(|code| !permissions.contains(code)),
            )
            .collect();
        let touches_bootstrap = changed_codes
            .iter()
            .any(|code| BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&code.as_str()));
        let change = match (touches_bootstrap, is_grant) {
            (true, true) => PermissionChangeKind::GrantBootstrap,
            (true, false) => PermissionChangeKind::RevokeBootstrap,
            (false, true) => PermissionChangeKind::GrantDelegation,
            (false, false) => PermissionChangeKind::RevokeDelegation,
        };
        let permission_code = changed_codes
            .first()
            .map(|code| (*code).clone())
            .or_else(|| permissions.first().cloned())
            .unwrap_or_else(|| SETTINGS_MANAGE_PERMISSION.to_owned());
        let dto = ConfigAuditDTO::PermissionChange {
            change,
            group_id,
            permission_code,
            before_permissions: before.permissions.clone(),
            after_permissions: permissions.clone(),
            change_ticket: None,
            target_identity_ids: Some(members.iter().map(|member| member.get()).collect()),
            customer_owner_group_id: None,
            reason_code: None,
            expires_at: None,
            revoked_by: None,
        };
        let payload = dto
            .to_audit_json("ok")
            .map_err(|err| AppError::Internal(format!("permission audit dto invalid: {err}")))?;

        let mut audit = AuditEntry::ok("permission.change", "permission_group", Some(group_id));
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        audit.before_data = None;
        audit.after_data = Some(payload);
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await?;

        // 授权状态指纹做去重键：同一状态重复提交不会产生第二个事件。
        let digest = b2b_core::auth::request_digest(
            &permissions.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let dedupe_key = format!("permission.changed:{group_id}:{digest}");
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "permission.changed",
                    aggregate_type: "permission_group",
                    aggregate_id: group_id,
                    payload: json!({
                        "group_id": group_id,
                        "permissions": permissions,
                        "affected_identities": members.len(),
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;

        Ok(UpdatePermissionsOutcome {
            group_id,
            permissions,
            affected_identities: members.len(),
        })
    }
}

/// 校验并规范化授权项：去重、排序（保证审计与去重键稳定），未知编码直接 422。
fn normalize_permissions(permissions: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut unknown: Vec<FieldError> = Vec::new();
    for code in &permissions {
        if !PERMISSION_CODES.contains(&code.as_str()) {
            unknown.push(FieldError::new(
                "permissions",
                format!("未知授权项：{code}"),
            ));
        }
    }
    if !unknown.is_empty() {
        return Err(AppError::Validation(unknown));
    }

    let mut permissions = permissions;
    permissions.sort();
    permissions.dedup();
    Ok(permissions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_permission_codes_are_rejected() {
        let err = normalize_permissions(vec!["order.view".to_owned(), "root.all".to_owned()])
            .unwrap_err();

        match err {
            AppError::Validation(fields) => assert_eq!(fields[0].field, "permissions"),
            other => panic!("应为 422：{other:?}"),
        }
    }

    #[test]
    fn permissions_are_sorted_and_deduped() {
        let normalized = normalize_permissions(vec![
            "order.view".to_owned(),
            "export.execute".to_owned(),
            "order.view".to_owned(),
        ])
        .unwrap();

        assert_eq!(normalized, vec!["export.execute", "order.view"]);
    }

    #[test]
    fn cannot_modify_own_group() {
        let actor = vec!["admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(7), 7, &["order.view".to_owned()], &actor),
            Err(DelegationError::OwnGroup)
        );
    }

    #[test]
    fn cannot_grant_permissions_outside_actor_scope() {
        let actor = vec!["admin.permission".to_owned(), "order.view".to_owned()];
        assert_eq!(
            ensure_delegatable(
                Some(1),
                2,
                &["order.view".to_owned(), "cost.view".to_owned()],
                &actor
            ),
            Err(DelegationError::Missing(vec!["cost.view".to_owned()]))
        );
    }

    #[test]
    fn sensitive_permissions_are_known_and_blocked_when_not_held() {
        for code in SENSITIVE_PERMISSIONS {
            assert!(
                PERMISSION_CODES.contains(code),
                "敏感授权项必须在已知授权项集合内：{code}"
            );
        }
        for sensitive in SENSITIVE_PERMISSIONS {
            if *sensitive == "admin.permission" {
                // 授予方本身持有 admin.permission 才可能走到委派；持有即可转授（仍需留痕）。
                assert!(
                    ensure_delegatable(
                        Some(1),
                        2,
                        &["admin.permission".to_owned()],
                        &["admin.permission".to_owned()]
                    )
                    .is_ok()
                );
                continue;
            }
            assert!(
                ensure_delegatable(
                    Some(1),
                    2,
                    &[(*sensitive).to_owned()],
                    &["admin.permission".to_owned()]
                )
                .is_err(),
                "未持有的敏感授权项不得授予：{sensitive}"
            );
        }
    }

    #[test]
    fn subset_delegation_is_allowed() {
        let actor = vec!["admin.permission".to_owned(), "order.view".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["order.view".to_owned()], &actor),
            Ok(())
        );
    }

    #[test]
    fn audit_view_bootstrap_can_grant_to_non_own_group_without_holding_it() {
        let bootstrap = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["audit.view".to_owned()], &bootstrap),
            Ok(())
        );
    }

    #[test]
    fn audit_view_cannot_be_redelegated_by_plain_holder() {
        let holder = vec!["admin.permission".to_owned(), "audit.view".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["audit.view".to_owned()], &holder),
            Err(DelegationError::Missing(vec!["audit.view".to_owned()]))
        );
        let own = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(2), 2, &["audit.view".to_owned()], &own),
            Err(DelegationError::OwnGroup)
        );
    }

    #[test]
    fn bootstrap_grantable_codes_are_known_and_cover_audit_and_salesman() {
        for code in BOOTSTRAP_GRANTABLE_PERMISSIONS {
            assert!(
                PERMISSION_CODES.contains(code),
                "引导授予码必须在已知授权项集合内：{code}"
            );
        }
        assert!(BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&AUDIT_VIEW_PERMISSION));
        assert!(BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&SALESMAN_MANAGE_PERMISSION));
        assert!(BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&SETTINGS_MANAGE_PERMISSION));
        assert!(BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&AGREEMENT_MANAGE_PERMISSION));
        assert!(BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&MATERIAL_MANAGE_PERMISSION));
    }

    #[test]
    fn material_manage_bootstrap_can_grant_but_plain_holder_cannot_redelegate() {
        let bootstrap = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["material.manage".to_owned()], &bootstrap),
            Ok(())
        );
        let holder = vec!["admin.permission".to_owned(), "material.manage".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["material.manage".to_owned()], &holder),
            Err(DelegationError::Missing(vec!["material.manage".to_owned()]))
        );
        let own = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(2), 2, &["material.manage".to_owned()], &own),
            Err(DelegationError::OwnGroup)
        );
        let non_bootstrap = vec!["admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["material.manage".to_owned()], &non_bootstrap),
            Err(DelegationError::Missing(vec!["material.manage".to_owned()]))
        );
    }

    #[test]
    fn manual_stock_in_reuses_stock_operate_and_purchase_view_without_new_codes() {
        // B3/S13：手工入库不新增授权项，执行复用 stock.operate、查询复用 purchase.view。
        for code in ["stock.operate", "purchase.view"] {
            assert!(
                PERMISSION_CODES.contains(&code),
                "S13 复用授权项必须在 PERMISSION_CODES 内：{code}"
            );
            assert!(
                !BOOTSTRAP_GRANTABLE_PERMISSIONS.contains(&code),
                "S13 不新增引导授予码：{code}"
            );
            assert!(
                !SENSITIVE_PERMISSIONS.contains(&code),
                "S13 不新增敏感授权项：{code}"
            );
        }
        // 非引导授予码：引导账号（仅 admin.identity + admin.permission）不得越权转授。
        let bootstrap = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["stock.operate".to_owned()], &bootstrap),
            Err(DelegationError::Missing(vec!["stock.operate".to_owned()]))
        );
        // 同时持有两个复用码的引导账号可经真实 PUT 委派给其他组。
        let holder = vec![
            "admin.identity".to_owned(),
            "admin.permission".to_owned(),
            "stock.operate".to_owned(),
            "purchase.view".to_owned(),
        ];
        assert_eq!(
            ensure_delegatable(
                Some(1),
                2,
                &["stock.operate".to_owned(), "purchase.view".to_owned()],
                &holder
            ),
            Ok(())
        );
    }

    #[test]
    fn agreement_manage_bootstrap_can_grant_but_plain_holder_cannot_redelegate() {
        let bootstrap = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["agreement.manage".to_owned()], &bootstrap),
            Ok(())
        );
        let holder = vec!["admin.permission".to_owned(), "agreement.manage".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["agreement.manage".to_owned()], &holder),
            Err(DelegationError::Missing(vec![
                "agreement.manage".to_owned()
            ]))
        );
        let own = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(2), 2, &["agreement.manage".to_owned()], &own),
            Err(DelegationError::OwnGroup)
        );
    }

    #[test]
    fn settings_manage_bootstrap_can_grant_but_plain_holder_cannot_redelegate() {
        let bootstrap = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["settings.manage".to_owned()], &bootstrap),
            Ok(())
        );
        let holder = vec!["admin.permission".to_owned(), "settings.manage".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["settings.manage".to_owned()], &holder),
            Err(DelegationError::Missing(vec!["settings.manage".to_owned()]))
        );
        let own = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(2), 2, &["settings.manage".to_owned()], &own),
            Err(DelegationError::OwnGroup)
        );
    }

    #[test]
    fn salesman_manage_bootstrap_can_grant_but_plain_holder_cannot_redelegate() {
        let bootstrap = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["salesman.manage".to_owned()], &bootstrap),
            Ok(())
        );
        let holder = vec!["admin.permission".to_owned(), "salesman.manage".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["salesman.manage".to_owned()], &holder),
            Err(DelegationError::Missing(vec!["salesman.manage".to_owned()]))
        );
        let own = vec!["admin.identity".to_owned(), "admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(2), 2, &["salesman.manage".to_owned()], &own),
            Err(DelegationError::OwnGroup)
        );
        let non_bootstrap = vec!["admin.permission".to_owned()];
        assert_eq!(
            ensure_delegatable(Some(1), 2, &["salesman.manage".to_owned()], &non_bootstrap),
            Err(DelegationError::Missing(vec!["salesman.manage".to_owned()]))
        );
    }
}
