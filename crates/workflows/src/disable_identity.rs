//! 「停用身份」用例（② 会话 + ⑦ 审计 + outbox）。
//!
//! 一次事务完成四件事：
//! 1. 条件更新 `identities.status`（已是目标状态返回 0 行，不重复写）；
//! 2. bump `principal_auth_version`——旧会话下一次请求即因版本失配失效（U03、§13.1）；
//! 3. 追加一条审计（`identity.disable`，操作者与前后状态）；
//! 4. 写一条 outbox 事件（`identity.disabled`，按「身份 + 新版本」去重）。
//!
//! 事务内不发任何外部 IO：通知由 outbox 消费者在事务外处理。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, IdentityId};
use b2b_modules::{AuditEntry, IdentityFacade, IdentityStatus, NewOutboxEvent, PlatformFacade};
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
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<DisableIdentityOutcome, AppError> {
        let mut tx = self.uow.begin().await?;

        let result = self.run(&mut *tx, identity_id, actor, request_id).await;

        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "停用身份失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn run(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        identity_id: IdentityId,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<DisableIdentityOutcome, AppError> {
        let affected = self
            .identity
            .set_identity_status(tx, identity_id, IdentityStatus::Disabled)
            .await?;

        if affected == 0 {
            // 幂等：已经停用就不再产生第二条审计与第二个事件。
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
        audit.before_data = Some(json!({ "status": "active" }));
        audit.after_data = Some(json!({ "status": "disabled" }));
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
