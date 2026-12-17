//! 会话仓库（PostgreSQL）。
//!
//! M0 不做会话校验（M1 落地：令牌摘要查会话 + 每请求比对 `principal_auth_version`），
//! 端口形状先固定，避免后续把「读版本」写成门面内部 SQL。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, TransactionHandle};

use b2b_modules::{SessionRepository, SessionSnapshot};

/// 会话仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSessions;

impl SessionRepository for PgSessions {
    fn load_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _token_hash: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<SessionSnapshot>, AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("identity::load_session")) })
    }

    fn auth_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("identity::auth_version")) })
    }

    fn bump_auth_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("identity::bump_auth_version")) })
    }
}
