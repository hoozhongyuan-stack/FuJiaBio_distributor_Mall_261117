//! 「越权拒绝」审计用例（安全复核 M4）。
//!
//! 授权判定或端点身份守卫失败时调用本用例追加一条 `access.denied`
//! （`result='failed'`，带 `request_id`、真实路由模板 `endpoint_template` 与 `required_identity_kind`）。
//!
//! 审计写入用独立事务：拒绝响应不能被审计失败吞掉，审计失败也只记日志（不影响 403/404）。

use std::sync::Arc;

use b2b_core::AppError;
use b2b_core::ports::UnitOfWork;
use b2b_modules::settings_audit::{ConfigAuditDTO, RequiredStaffTag};
use b2b_modules::{AuditEntry, AuditResult, PlatformFacade};

use crate::actor::AuditActor;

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

    /// 记录一次越权拒绝；`endpoint_template` 必须传真实路由模板（含 `{param}` 占位）。
    pub async fn record(
        &self,
        actor: &AuditActor,
        endpoint_template: &str,
        permission: &str,
        required_identity_kind: RequiredStaffTag,
        request_id: Option<&str>,
    ) {
        self.record_with_object(
            actor,
            endpoint_template,
            permission,
            required_identity_kind,
            "permission",
            None,
            request_id,
        )
        .await;
    }

    /// 记录一次针对具体业务对象的越权拒绝（带 `object_type` / `object_id`）。
    #[allow(clippy::too_many_arguments)]
    pub async fn record_with_object(
        &self,
        actor: &AuditActor,
        endpoint_template: &str,
        permission: &str,
        required_identity_kind: RequiredStaffTag,
        object_type: &str,
        object_id: Option<i64>,
        request_id: Option<&str>,
    ) {
        b2b_core::observability::record_access_denied();
        if let Err(err) = self
            .write(
                actor,
                endpoint_template,
                permission,
                required_identity_kind,
                object_type,
                object_id,
                request_id,
            )
            .await
        {
            tracing::warn!(
                error = %err,
                permission,
                "越权拒绝审计写入失败（不改变对外拒绝响应）"
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn write(
        &self,
        actor: &AuditActor,
        endpoint_template: &str,
        permission: &str,
        required_identity_kind: RequiredStaffTag,
        object_type: &str,
        object_id: Option<i64>,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;

        let dto = ConfigAuditDTO::AccessDenied {
            endpoint_template: endpoint_template.to_owned(),
            required_identity_kind,
            permission_code: Some(permission.to_owned()),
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
    #[test]
    fn access_entry_literals_are_stable() {
        // 授权判定入口字面量与契约一致；不再写入 access.denied DTO（N3 去 entry 字段）。
        assert_eq!(
            b2b_modules::AccessEntry::ALL.map(b2b_modules::AccessEntry::as_str),
            ["list", "detail", "export", "attachment"]
        );
    }
}
