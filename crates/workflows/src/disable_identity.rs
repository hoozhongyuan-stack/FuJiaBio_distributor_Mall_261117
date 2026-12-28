//! 「停用身份」用例（② 会话 + ⑦ 审计 + outbox）。
//!
//! 一次事务完成四件事：
//! 1. 条件更新 `identities.status`（已是目标状态返回 0 行，不重复写）；
//! 2. bump `principal_auth_version`——旧会话下一次请求即因版本失配失效（U03、§13.1）；
//! 3. 追加一条审计（`identity.disable`，操作者与停用前的真实状态）；
//! 4. 写一条 outbox 事件（`identity.disabled`，按「身份 + 新版本」去重）。
//!
//! 安全约束（复核 M5）：
//! - 目标不存在返回 404，与「已经是停用态」（200 + `changed=false`）区分；
//! - 禁止停用自己（403），并审计这次拒绝；
//! - 不允许把最后一个启用中的 `admin.identity` 持有人停掉（409 `LAST_ADMIN`），否则后台锁死。
//!
//! 事务内不发任何外部 IO：通知由 outbox 消费者在事务外处理。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, IdentityId};
use b2b_modules::{
    AuditEntry, AuditResult, IdentityFacade, IdentityStatus, NewOutboxEvent, PlatformFacade,
};
use serde_json::json;

use crate::actor::AuditActor;

/// 停用身份用例。
#[derive(Clone)]
pub struct DisableIdentityWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
    platform: Arc<PlatformFacade>,
}

/// 停用结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisableIdentityOutcome {
    /// 已是最新停用状态时返回 `false`（不重复 bump、不重复审计）。
    pub changed: bool,
    pub auth_version: i64,
}

/// 拒绝停用的原因（都对应可审计的显式规则）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisableRejection {
    /// 操作者试图停用自己。
    SelfDisable,
    /// 目标是最后一个启用中的 `admin.identity` 持有人。
    LastAdmin,
}

impl DisableRejection {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::SelfDisable => "不允许停用自己",
            Self::LastAdmin => "不允许停用最后一个管理员身份",
        }
    }

    fn error(self) -> AppError {
        match self {
            Self::SelfDisable => AppError::Forbidden,
            Self::LastAdmin => AppError::LastAdmin,
        }
    }
}

/// 停用执行中的失败：区分「已写拒绝审计（需提交）」与「需要回滚」。
struct Failure {
    error: AppError,
    audited: bool,
}

impl From<AppError> for Failure {
    fn from(error: AppError) -> Self {
        Self {
            error,
            audited: false,
        }
    }
}

/// 停用前的判定（纯函数，便于单测覆盖两条拒绝路径）。
pub fn ensure_disable_allowed(
    actor_identity_id: IdentityId,
    target_identity_id: IdentityId,
    target_is_admin_holder: bool,
    remaining_active_admins: i64,
) -> Result<(), DisableRejection> {
    if actor_identity_id == target_identity_id {
        return Err(DisableRejection::SelfDisable);
    }
    if target_is_admin_holder && remaining_active_admins <= 0 {
        return Err(DisableRejection::LastAdmin);
    }
    Ok(())
}

impl DisableIdentityWorkflow {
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

    /// 执行停用。
    pub async fn execute(
        &self,
        identity_id: IdentityId,
        actor_identity_id: IdentityId,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<DisableIdentityOutcome, AppError> {
        let mut tx = self.uow.begin().await?;

        let result = self
            .run(&mut *tx, identity_id, actor_identity_id, actor, request_id)
            .await;

        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            // 拒绝路径已经在同一事务里写了审计：提交事务才能让「拒绝过」留痕。
            Err(Failure {
                error,
                audited: true,
            }) => {
                tx.commit().await?;
                Err(error)
            }
            Err(Failure {
                error,
                audited: false,
            }) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "停用身份失败后回滚也失败");
                }
                Err(error)
            }
        }
    }

    async fn run(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        identity_id: IdentityId,
        actor_identity_id: IdentityId,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<DisableIdentityOutcome, Failure> {
        let Some(before) = self.identity.identity_status(tx, identity_id).await? else {
            return Err(AppError::NotFound.into());
        };

        // 已是停用态：幂等成功，且不产生第二条审计/事件。
        if before == IdentityStatus::Disabled {
            let version = self.identity.auth_version(tx, identity_id).await?;
            return Ok(DisableIdentityOutcome {
                changed: false,
                auth_version: version,
            });
        }

        let is_admin_holder = self
            .identity
            .load_permission_group(tx, identity_id)
            .await?
            .is_some_and(|group| {
                group
                    .permissions
                    .iter()
                    .any(|code| code == "admin.identity")
            });
        let remaining = if is_admin_holder {
            self.identity
                .active_permission_holder_count(tx, "admin.identity", identity_id)
                .await?
        } else {
            i64::MAX
        };

        if let Err(denied) =
            ensure_disable_allowed(actor_identity_id, identity_id, is_admin_holder, remaining)
        {
            // 拒绝也要留痕：与业务写入同一事务提交，保证「拒绝过」可追溯。
            let mut audit = AuditEntry::ok(
                "identity.disable.denied",
                "identity",
                Some(identity_id.get()),
            );
            audit.result = AuditResult::Failed;
            audit.actor_user_id = actor.user_id;
            audit.actor_identity = actor.identity.clone();
            audit.before_data = Some(json!({ "status": before.as_str() }));
            audit.after_data = Some(json!({
                "status": before.as_str(),
                "reason": denied.reason(),
            }));
            audit.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(tx, &audit).await?;
            return Err(Failure {
                error: denied.error(),
                audited: true,
            });
        }

        let affected = self
            .identity
            .set_identity_status(tx, identity_id, IdentityStatus::Disabled)
            .await?;
        if affected == 0 {
            // 并发下已被别人停用：不重复 bump、不重复审计。
            let version = self.identity.auth_version(tx, identity_id).await?;
            return Ok(DisableIdentityOutcome {
                changed: false,
                auth_version: version,
            });
        }

        let auth_version = self.identity.bump_auth_version(tx, identity_id).await?;

        let mut audit = AuditEntry::ok("identity.disable", "identity", Some(identity_id.get()));
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        audit.before_data = Some(json!({ "status": before.as_str() }));
        audit.after_data = Some(json!({ "status": IdentityStatus::Disabled.as_str() }));
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await?;

        let dedupe_key = format!("identity.disabled:{}:{auth_version}", identity_id.get());
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "identity.disabled",
                    aggregate_type: "identity",
                    aggregate_id: identity_id.get(),
                    payload: json!({
                        "identity_id": identity_id.get(),
                        "auth_version": auth_version,
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;

        Ok(DisableIdentityOutcome {
            changed: true,
            auth_version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_disable_is_rejected() {
        assert_eq!(
            ensure_disable_allowed(IdentityId::new(7), IdentityId::new(7), false, 5),
            Err(DisableRejection::SelfDisable)
        );
    }

    #[test]
    fn last_admin_is_rejected_but_only_for_admin_holders() {
        assert_eq!(
            ensure_disable_allowed(IdentityId::new(1), IdentityId::new(2), true, 0),
            Err(DisableRejection::LastAdmin)
        );
        // 非管理员目标不受「最后管理员」限制。
        assert_eq!(
            ensure_disable_allowed(IdentityId::new(1), IdentityId::new(2), false, 0),
            Ok(())
        );
        // 还有别的管理员时可以停用。
        assert_eq!(
            ensure_disable_allowed(IdentityId::new(1), IdentityId::new(2), true, 1),
            Ok(())
        );
    }

    #[test]
    fn rejection_maps_to_expected_error_codes() {
        assert_eq!(DisableRejection::SelfDisable.error().code(), "FORBIDDEN");
        assert_eq!(DisableRejection::LastAdmin.error().code(), "LAST_ADMIN");
        assert_eq!(DisableRejection::LastAdmin.error().http_status(), 409);
    }
}
