//! 「退出登录」用例：撤销当前会话，并落一条 `auth.logout` 审计（M4）。
//!
//! 撤销是幂等的：已撤销的会话再次退出不报错。撤销后该令牌立刻不可用
//! （`load_session` 过滤 `revoked_at IS NULL`）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, SessionId};
use b2b_modules::{AuditEntry, IdentityFacade, PlatformFacade};
use serde_json::json;

use crate::actor::AuditActor;

/// 退出登录用例。
#[derive(Clone)]
pub struct LogoutWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
    platform: Arc<PlatformFacade>,
}

impl LogoutWorkflow {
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

    /// 撤销会话并审计；会话已不存在时同样成功。
    pub async fn execute(
        &self,
        session_id: SessionId,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.run(&mut *tx, session_id, actor, request_id).await;
        match result {
            Ok(()) => {
                tx.commit().await?;
                Ok(())
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "退出登录失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn run(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session_id: SessionId,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let revoked = self.identity.revoke_session(tx, session_id).await?;

        let mut audit = AuditEntry::ok("auth.logout", "session", Some(session_id.get()));
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        // 重复退出也要可查：`revoked=false` 说明本次没有再撤销一次。
        audit.after_data = Some(json!({ "revoked": revoked }));
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await?;
        Ok(())
    }
}
