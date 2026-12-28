//! 权限组只读列表/详情（B2/S4：只开放配置授权项，不开放成员增删）。
//!
//! 授权项全集由 `PERMISSION_CODES` 下发，前端不硬编码；读写统一要求 `admin.permission`。

use std::sync::Arc;

use b2b_core::AppError;
use b2b_core::ports::UnitOfWork;
use b2b_modules::{
    IdentityFacade, IdentityKind, PERMISSION_CODES, PermissionGroupSummary, SessionView,
};
use serde_json::{Value, json};

/// 权限组只读用例。
#[derive(Clone)]
pub struct PermissionGroupWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
}

impl PermissionGroupWorkflow {
    #[must_use]
    pub fn new(uow: Arc<dyn UnitOfWork>, identity: Arc<IdentityFacade>) -> Self {
        Self { uow, identity }
    }

    pub async fn list(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "admin.permission")?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let groups = self.identity.list_permission_groups(&mut *tx).await?;
            Ok(json!({
                "items": groups.iter().map(group_json).collect::<Vec<_>>(),
                "permission_codes": PERMISSION_CODES,
            }))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        group_id: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "admin.permission")?;
        if group_id <= 0 {
            return Err(AppError::NotFound);
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let group = self
                .identity
                .permission_group_summary(&mut *tx, group_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let mut body = group_json(&group);
            body["permission_codes"] = json!(PERMISSION_CODES);
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }
}

fn ensure_permission(session: &SessionView, permission: &str) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 权限组行 JSON（契约 `PermissionGroup`）。
#[must_use]
pub fn group_json(group: &PermissionGroupSummary) -> Value {
    json!({
        "group_id": group.group_id,
        "name": group.name,
        "permissions": group.permissions,
        "data_scope": {
            "warehouse_ids": group.data.warehouse_ids,
            "all_warehouses": group.data.all_warehouses,
            "salesperson_scope": group.data.salesperson_scope.as_str(),
            "customer_scope": group.data.customer_scope.as_str(),
            "months_limit": group.data.months_limit,
        },
        "can_view_cost": group.can_view_cost,
        "member_count": group.member_count,
        "created_at": group.created_at,
    })
}

async fn finish<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "权限组只读用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
