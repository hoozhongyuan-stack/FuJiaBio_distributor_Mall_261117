//! 「越权拒绝」审计用例（安全复核 M4）。
//!
//! 四类入口的授权判定都在 HTTP 层的 `require_permission` 收口；判定失败时调用本用例
//! 追加一条 `access.denied`（`result='failed'`，带 `request_id`）。
//!
//! 审计写入用独立事务：拒绝响应不能被审计失败吞掉，审计失败也只记日志（不影响 403）。

use std::sync::Arc;

use b2b_core::AppError;
use b2b_core::ports::UnitOfWork;
use b2b_modules::settings_audit::{ConfigAuditDTO, RequiredStaffTag};
use b2b_modules::{AccessEntry, AuditEntry, AuditResult, PlatformFacade};

use crate::actor::AuditActor;

/// 由受控 object_type/路径推导稳定的 `endpoint_template`（仅路径安全字符，以 `/` 开头）。
#[must_use]
pub(crate) fn access_denied_endpoint_template(object_type: &str) -> String {
    let cleaned: String = object_type
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '{' | '}'))
        .take(180)
        .collect();
    let trimmed = cleaned.trim_start_matches('/');
    if trimmed.is_empty() {
        "/permission-denied".to_owned()
    } else {
        format!("/{trimmed}")
    }
}

/// 越权拒绝审计。
#[derive(Clone)]
pub struct AccessDeniedWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
}

impl AccessDeniedWorkflow {
    #[must_use]
    pub fn new(uow: Arc<dyn UnitOfWork>, platform: Arc<PlatformFacade>) -> Self {
        Self { uow, platform }
    }

    /// 记录一次越权拒绝；失败只记日志，不改变对外的 403。
    pub async fn record(
        &self,
        actor: &AuditActor,
        permission: &str,
        entry: AccessEntry,
        request_id: Option<&str>,
    ) {
        self.record_with_object(actor, permission, entry, "permission", None, request_id)
            .await;
    }

    /// 记录一次针对具体业务对象的越权拒绝（带 `object_type` / `object_id`）。
    pub async fn record_with_object(
        &self,
        actor: &AuditActor,
        permission: &str,
        entry: AccessEntry,
        object_type: &str,
        object_id: Option<i64>,
        request_id: Option<&str>,
    ) {
        b2b_core::observability::record_access_denied();
        if let Err(err) = self
            .write(actor, permission, entry, object_type, object_id, request_id)
            .await
        {
            tracing::warn!(
                error = %err,
                permission,
                "越权拒绝审计写入失败（响应仍按 404 返回）"
            );
        }
    }

    async fn write(
        &self,
        actor: &AuditActor,
        permission: &str,
        entry: AccessEntry,
        object_type: &str,
        object_id: Option<i64>,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;

        let dto = ConfigAuditDTO::AccessDenied {
            endpoint_template: access_denied_endpoint_template(object_type),
            required_identity_kind: RequiredStaffTag::Staff,
            permission_code: Some(permission.to_owned()),
            entry: Some(entry.as_str().to_owned()),
        };
        let payload = dto
            .to_audit_json("failed")
            .map_err(|err| AppError::Internal(format!("access.denied dto invalid: {err}")))?;
        let mut audit = AuditEntry::ok("access.denied", object_type, object_id);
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
                    tracing::warn!(error = %rollback_err, "越权审计失败后回滚也失败");
                }
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_entry_literals_are_stable() {
        // 审计里的 entry 与契约的四类入口一致，改字面量要同步前端。
        assert_eq!(
            AccessEntry::ALL.map(AccessEntry::as_str),
            ["list", "detail", "export", "attachment"]
        );
    }
}
