//! 审计操作者：只保留可追溯的最小信息，不含凭据。

use b2b_core::UserId;

/// 操作者。`identity` 形如 `staff:SP000001`，用于审计检索。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditActor {
    pub user_id: Option<UserId>,
    pub identity: Option<String>,
}

impl AuditActor {
    #[must_use]
    pub fn staff(identity_code: &str) -> Self {
        Self {
            user_id: None,
            identity: Some(format!("staff:{identity_code}")),
        }
    }
}
