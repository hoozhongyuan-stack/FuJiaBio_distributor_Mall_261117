//! identity 模块：账号、多重身份、会话、权限组四维范围。
//!
//! 依据 ADR-003：会话校验 = 进程内缓存（TTL 30s）+ 每请求读 `principal_auth_version`；
//! 权限变更必须同事务 bump `auth_version`，漏 bump 视为缺陷。

use b2b_core::AppError;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// 身份类型。同一账号可有多个身份，权限与版本按身份维度独立（ADR-003 D7）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityKind {
    Customer,
    Salesperson,
    Deliveryman,
    Warehouse,
    Finance,
    Admin,
}

/// 会话快照：缓存内容的形态，权限判定必须配 `auth_version` 使用。
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub session_id: Uuid,
    pub user_id: Uuid,
    pub identity_id: Uuid,
    pub identity_kind: IdentityKind,
    /// 身份编号，如 `KH000001`（客户）、`YW000001`（业务员）。
    pub identity_code: String,
    pub auth_version: i64,
    pub expires_at: DateTime<Utc>,
}

/// identity 门面。其他模块与 HTTP 层只经由本类型访问身份/会话能力。
#[derive(Debug, Clone, Default)]
pub struct IdentityFacade;

impl IdentityFacade {
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// 按令牌读取会话快照（未命中缓存时回表）。
    pub async fn load_session(&self, _token: &str) -> Result<SessionSnapshot, AppError> {
        Err(AppError::NotImplemented("identity::load_session"))
    }

    /// 读取身份当前授权版本，用于每请求失效校验。
    pub async fn auth_version(&self, _identity_id: Uuid) -> Result<i64, AppError> {
        Err(AppError::NotImplemented("identity::auth_version"))
    }

    /// 权限变更同事务调用：版本 +1 并广播失效通知。
    pub async fn bump_auth_version(&self, _identity_id: Uuid) -> Result<i64, AppError> {
        Err(AppError::NotImplemented("identity::bump_auth_version"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unimplemented_facade_reports_not_implemented() {
        let err = IdentityFacade::new()
            .load_session("token")
            .await
            .unwrap_err();
        assert_eq!(err.code(), "NOT_IMPLEMENTED");
    }
}
