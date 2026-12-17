//! 每请求会话校验（② 会话）。
//!
//! 流程与 ADR-003 §3 对齐：取令牌 → 回表读会话 + 当前授权版本 + 权限组 →
//! 停用身份返回 403 `IDENTITY_DISABLED`，版本失配/已撤销/已过期返回 401。
//!
//! M0 没有进程内缓存（ADR-003 的 S1 形态），因此「旧会话下一次请求即失效」是
//! 由数据库直接保证的，不依赖任何异步通知。

use std::sync::Arc;

use b2b_core::AppError;
use b2b_core::ports::UnitOfWork;
use b2b_modules::{IdentityFacade, SessionView};

/// 会话校验器。
#[derive(Clone)]
pub struct SessionAuthenticator {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
}

impl SessionAuthenticator {
    #[must_use]
    pub fn new(uow: Arc<dyn UnitOfWork>, identity: Arc<IdentityFacade>) -> Self {
        Self { uow, identity }
    }

    /// 校验令牌并返回会话全貌；失败即中止请求。
    pub async fn authenticate(&self, token: &str) -> Result<SessionView, AppError> {
        if token.is_empty() {
            return Err(AppError::AuthRequired);
        }

        let mut tx = self.uow.begin().await?;
        let view = self.identity.load_session(&mut *tx, token).await?;
        let view = view.ok_or(AppError::AuthRequired)?;

        // 先判身份状态再比对版本：停用身份要明确回 403，不能混成「请重新登录」。
        let checked = view.ensure_usable();
        match checked {
            Ok(()) => {
                tx.commit().await?;
                Ok(view)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "会话校验失败后回滚也失败");
                }
                Err(err)
            }
        }
    }
}
