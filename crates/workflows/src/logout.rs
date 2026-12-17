//! 「退出登录」用例：撤销当前会话。
//!
//! 撤销是幂等的：已撤销的会话再次退出不报错。撤销后该令牌立刻不可用
//! （`load_session` 过滤 `revoked_at IS NULL`）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, SessionId};
use b2b_modules::IdentityFacade;

/// 退出登录用例。
#[derive(Clone)]
pub struct LogoutWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
}

impl LogoutWorkflow {
    #[must_use]
    pub fn new(uow: Arc<dyn UnitOfWork>, identity: Arc<IdentityFacade>) -> Self {
        Self { uow, identity }
    }

    /// 撤销会话；会话已不存在时同样成功。
    pub async fn execute(&self, session_id: SessionId, _request_id: &str) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.identity.revoke_session(&mut *tx, session_id).await;
        match result {
            Ok(_) => {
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
}
