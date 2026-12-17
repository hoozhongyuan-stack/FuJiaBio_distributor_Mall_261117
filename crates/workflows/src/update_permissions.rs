//! 「授权变更」用例（③ 权限组四维 + ② 会话失效 + ⑦ 审计 + outbox）。
//!
//! 授权项变更必须在**同一事务**里 bump 组内每个身份的 `auth_version`（ADR-003 D2），
//! 漏 bump 视为缺陷：旧会话会继续拿着变更前的权限跑。审计与 outbox 也走同一事务，
//! 保证「改了权限但没留痕」不可能发生。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, FieldError};
use b2b_modules::{
    AuditEntry, IdentityFacade, NewOutboxEvent, PERMISSION_CODES, PermissionGroupView,
    PlatformFacade,
};
use serde_json::json;

use crate::actor::AuditActor;

/// 授权变更用例。
#[derive(Clone)]
pub struct UpdatePermissionsWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
    platform: Arc<PlatformFacade>,
}

/// 授权变更结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePermissionsOutcome {
    pub group_id: i64,
    pub permissions: Vec<String>,
    /// 被 bump 的身份数（= 组内成员数）。
    pub affected_identities: usize,
}

impl UpdatePermissionsWorkflow {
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

    /// 执行授权变更。
    pub async fn execute(
        &self,
        group_id: i64,
        permissions: Vec<String>,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<UpdatePermissionsOutcome, AppError> {
        let permissions = normalize_permissions(permissions)?;

        let mut tx = self.uow.begin().await?;
        let result = self
            .run(&mut *tx, group_id, permissions, actor, request_id)
            .await;

        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "授权变更失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn run(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        group_id: i64,
        permissions: Vec<String>,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<UpdatePermissionsOutcome, AppError> {
        let before = self
            .identity
            .group_by_id(tx, group_id)
            .await?
            .ok_or(AppError::NotFound)?;

        let affected = self
            .identity
            .replace_group_permissions(tx, group_id, &permissions)
            .await?;
        if affected == 0 {
            return Err(AppError::NotFound);
        }

        let members = self.identity.identities_in_group(tx, group_id).await?;
        for member in &members {
            self.identity.bump_auth_version(tx, *member).await?;
        }

        let mut audit = AuditEntry::ok("permission.change", "permission_group", Some(group_id));
        audit.actor_user_id = actor.user_id;
        audit.actor_identity = actor.identity.clone();
        audit.before_data = Some(group_snapshot(&before));
        audit.after_data = Some(json!({
            "name": before.name,
            "permissions": permissions,
            "data_scope": data_scope_snapshot(&before),
            "can_view_cost": before.can_view_cost,
        }));
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await?;

        // 授权状态指纹做去重键：同一状态重复提交不会产生第二个事件。
        let digest = b2b_core::auth::request_digest(
            &permissions.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let dedupe_key = format!("permission.changed:{group_id}:{digest}");
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "permission.changed",
                    aggregate_type: "permission_group",
                    aggregate_id: group_id,
                    payload: json!({
                        "group_id": group_id,
                        "permissions": permissions,
                        "affected_identities": members.len(),
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;

        Ok(UpdatePermissionsOutcome {
            group_id,
            permissions,
            affected_identities: members.len(),
        })
    }
}

fn group_snapshot(group: &PermissionGroupView) -> serde_json::Value {
    json!({
        "name": group.name,
        "permissions": group.permissions,
        "data_scope": data_scope_snapshot(group),
        "can_view_cost": group.can_view_cost,
    })
}

fn data_scope_snapshot(group: &PermissionGroupView) -> serde_json::Value {
    json!({
        "warehouse_ids": group.data.warehouse_ids,
        "all_warehouses": group.data.all_warehouses,
        "salesperson_scope": group.data.salesperson_scope.as_str(),
        "customer_scope": group.data.customer_scope.as_str(),
        "months_limit": group.data.months_limit,
    })
}

/// 校验并规范化授权项：去重、排序（保证审计与去重键稳定），未知编码直接 422。
fn normalize_permissions(permissions: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut unknown: Vec<FieldError> = Vec::new();
    for code in &permissions {
        if !PERMISSION_CODES.contains(&code.as_str()) {
            unknown.push(FieldError::new(
                "permissions",
                format!("未知授权项：{code}"),
            ));
        }
    }
    if !unknown.is_empty() {
        return Err(AppError::Validation(unknown));
    }

    let mut permissions = permissions;
    permissions.sort();
    permissions.dedup();
    Ok(permissions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_permission_codes_are_rejected() {
        let err = normalize_permissions(vec!["order.view".to_owned(), "root.all".to_owned()])
            .unwrap_err();

        match err {
            AppError::Validation(fields) => assert_eq!(fields[0].field, "permissions"),
            other => panic!("应为 422：{other:?}"),
        }
    }

    #[test]
    fn permissions_are_sorted_and_deduped() {
        let normalized = normalize_permissions(vec![
            "order.view".to_owned(),
            "export.execute".to_owned(),
            "order.view".to_owned(),
        ])
        .unwrap();

        assert_eq!(normalized, vec!["export.execute", "order.view"]);
    }
}
