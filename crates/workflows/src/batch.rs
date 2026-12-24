//! 批量端点公共支撑：失败分类、整批审计与幂等占位释放。

use std::time::Duration;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, IdentityId};
use b2b_modules::{AuditEntry, PlatformFacade, SessionView};
use serde_json::{Value, json};

/// 批量失败原因：仅业务 4xx 进入 `failed[]`；5xx 由调用方整批上抛。
///
/// `Validation` 给出准确字段说明（含行号），避免只回显泛化的「参数校验失败」。
#[must_use]
pub fn batch_failure_reason(err: &AppError) -> String {
    if err.http_status() >= 500 {
        return "服务器内部错误".to_owned();
    }
    if let Some(fields) = err.field_errors() {
        let parts: Vec<String> = fields
            .iter()
            .map(|field| {
                let name = match field.index {
                    Some(index) => format!("items[{index}].{}", field.field),
                    None => field.field.clone(),
                };
                format!("{name}: {}", field.reason)
            })
            .collect();
        if !parts.is_empty() {
            return parts.join("；");
        }
    }
    err.to_string()
}

/// 是否为应整批上抛的服务端错误（5xx，含连接池超时收敛出的 Internal）。
#[must_use]
pub fn is_server_failure(err: &AppError) -> bool {
    err.http_status() >= 500
}

/// 整批 `*.batch_*` 审计：记录操作者（entry 字段）、key 摘要、成功/失败计数与失败项 ID/code。
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn batch_audit_entry(
    session: &SessionView,
    request_id: Option<&str>,
    action: &str,
    object_type: &str,
    idempotency_key: &str,
    total: usize,
    succeeded_count: usize,
    failed_count: usize,
    failed_items: Vec<Value>,
) -> AuditEntry {
    let mut entry = AuditEntry::ok(action, object_type, None);
    entry.actor_user_id = Some(session.session.user_id);
    entry.actor_identity = Some(format!(
        "{}:{}",
        session.session.identity_kind.as_str(),
        session.session.identity_code
    ));
    entry.after_data = Some(json!({
        "idempotency_key_sha256": b2b_core::auth::sha256_hex(idempotency_key.as_bytes()),
        "total": total,
        "succeeded_count": succeeded_count,
        "failed_count": failed_count,
        "failed_items": failed_items,
    }));
    entry.request_id = request_id.map(str::to_owned);
    entry
}

/// 批量 5xx/池超时快速失败时释放幂等占位；释放本身限时 1 秒，不拖住失败响应。
pub async fn release_batch_placeholder(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    actor: IdentityId,
    scope: &str,
    key: &str,
) {
    let fut = async {
        let mut tx = match uow.begin().await {
            Ok(tx) => tx,
            Err(err) => {
                tracing::warn!(error = %err, scope, "释放批量幂等占位时取连接失败");
                return;
            }
        };
        match platform
            .release_idempotency(&mut *tx, actor, scope, key)
            .await
        {
            Ok(_) => {
                if let Err(err) = tx.commit().await {
                    tracing::warn!(error = %err, scope, "释放批量幂等占位提交失败");
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, scope, "释放批量幂等占位失败");
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(error = %rollback_err, scope, "释放批量幂等占位回滚也失败");
                }
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(1), fut)
        .await
        .is_err()
    {
        tracing::warn!(scope, "释放批量幂等占位超时");
    }
}
