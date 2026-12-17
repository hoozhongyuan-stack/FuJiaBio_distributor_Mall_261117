//! identity 模块：账号、多重身份、会话、权限组四维范围。
//!
//! 依据 ADR-003：会话校验 = 进程内缓存（TTL 30s）+ 每请求读 `principal_auth_version`；
//! 权限变更必须同事务 bump `auth_version`，漏 bump 视为缺陷。
//!
//! 身份类型只有四种（与 `migrations/0001_init.sql` 的 `identities.kind` CHECK、
//! `contracts/openapi.yaml` 的 `Session.identities[].kind` 三处必须一致）：
//! 仓库、财务、运营、客服等后台岗位一律归 [`IdentityKind::Staff`]，差别只由
//! `permission_groups` 的四维数据范围表达，不新增身份类型——避免「一类岗位一个枚举」
//! 导致权限判断散落各处。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, IdentityId, SessionId, TransactionHandle, UserId};
use chrono::{DateTime, Utc};

/// 身份类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdentityKind {
    /// 客户（采购方）：小程序自购或业务员代客。
    Customer,
    /// 业务员：归属客户、代客下单、业绩归属。
    Salesperson,
    /// 配送员：抢单/派单、签收、代收交款。
    Courier,
    /// 后台员工：仓库、财务、运营、管理员统一归此类，能力由权限组决定。
    Staff,
}

impl IdentityKind {
    /// 全部取值，供契约/迁移一致性测试遍历。
    pub const ALL: [Self; 4] = [
        Self::Customer,
        Self::Salesperson,
        Self::Courier,
        Self::Staff,
    ];

    /// 落库与对外 JSON 使用的稳定字面量（不得随意改名，前后端与库约束都依赖它）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Salesperson => "salesperson",
            Self::Courier => "courier",
            Self::Staff => "staff",
        }
    }

    /// 由库/契约字面量解析。未收敛的旧类型（如 `warehouse`）一律视为非法，防止回潮。
    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == raw)
    }
}

impl std::fmt::Display for IdentityKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 会话快照：缓存内容的形态，权限判定必须配 `auth_version` 使用。
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub session_id: SessionId,
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub identity_kind: IdentityKind,
    /// 身份编号，如 `KH000001`（客户）、`YW000001`（业务员）。
    pub identity_code: String,
    /// 读取时的授权版本；与 `principal_auth_version.auth_version` 不一致即会话失效（ADR-003）。
    pub auth_version: i64,
    pub expires_at: DateTime<Utc>,
}

/// 会话仓库端口（身份与授权版本的唯一读写出入口）。
pub trait SessionRepository: Send + Sync + std::fmt::Debug {
    /// 按令牌摘要读取有效会话（已过期/已撤销返回 `None`）。
    fn load_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token_hash: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<SessionSnapshot>, AppError>>;

    /// 读取身份当前授权版本。
    fn auth_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 权限/状态变更同事务调用：版本 +1 并返回新值。
    fn bump_auth_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>>;
}

/// identity 门面。其他模块与 HTTP 层只经由本类型访问身份/会话能力。
#[derive(Debug, Clone)]
pub struct IdentityFacade {
    sessions: Arc<dyn SessionRepository>,
}

impl IdentityFacade {
    #[must_use]
    pub fn new(sessions: Arc<dyn SessionRepository>) -> Self {
        Self { sessions }
    }

    /// 按令牌读取会话快照（未命中缓存时回表）。
    pub async fn load_session(
        &self,
        tx: &mut dyn TransactionHandle,
        token: &str,
    ) -> Result<Option<SessionSnapshot>, AppError> {
        // 只把摘要交给仓库，明文令牌不出本层（日志与缓存里都不出现）。
        self.sessions.load_session(tx, token.as_bytes()).await
    }

    /// 读取身份当前授权版本，用于每请求失效校验。
    pub async fn auth_version(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<i64, AppError> {
        self.sessions.auth_version(tx, identity_id).await
    }

    /// 权限变更同事务调用：版本 +1 并广播失效通知。
    pub async fn bump_auth_version(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<i64, AppError> {
        self.sessions.bump_auth_version(tx, identity_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_literals_are_stable_and_closed() {
        assert_eq!(
            IdentityKind::ALL.map(IdentityKind::as_str),
            ["customer", "salesperson", "courier", "staff"]
        );
        assert_eq!(
            IdentityKind::from_literal("courier"),
            Some(IdentityKind::Courier)
        );
        // 旧枚举值必须解析失败：仓库/财务/管理已收敛到 staff + 权限组。
        for legacy in ["warehouse", "finance", "admin", "deliveryman"] {
            assert_eq!(IdentityKind::from_literal(legacy), None);
        }
    }
}
