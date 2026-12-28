//! 批量端点公共支撑：失败分类、整批审计、幂等占位续租与释放。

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

/// 是否为应整批上抛的瞬时/服务端错误。
///
/// 包括 5xx、连接池耗尽，以及 55P03/57014 映射出的 DB 瞬时超时与限频；
/// 这些错误不能作为业务 4xx 缓存在 `failed[]` 里 7 天。
#[must_use]
pub fn is_server_failure(err: &AppError) -> bool {
    err.http_status() >= 500
        || matches!(
            err,
            AppError::DbLockTimeout | AppError::DbStatementTimeout | AppError::RateLimited { .. }
        )
}

/// 租约丢失（被新占位接管/已过期未续上）时的受控退出错误，避免落到泛化 500。
#[must_use]
pub fn lease_lost_error() -> AppError {
    AppError::StateConflict {
        current_status: "processing".to_owned(),
        allowed_actions: vec!["retry".to_owned()],
    }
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

/// 释放批量幂等占位：**先拿到连接，再完整提交删除**，不再用比取连接更短的 1 秒超时
/// 截断释放（截断会留下空占位，同键重试只能 409 processing）。若确实取不到连接或
/// 进程中断，占位由短租约过期后由后续同键请求接管，而不是空占 7 天。
pub async fn release_batch_placeholder(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    actor: IdentityId,
    scope: &str,
    key: &str,
    request_hash: &str,
    claim_id: i64,
) {
    let mut tx = match uow.begin_batch().await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, scope, "释放批量幂等占位时取连接失败");
            return;
        }
    };
    match platform
        .release_idempotency_owned(&mut *tx, actor, scope, key, request_hash, claim_id)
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
}

/// 批量幂等占位续租结果。
pub enum RenewOutcome {
    /// 续租成功（`affected > 0` 且提交成功）。
    Renewed,
    /// `affected == 0`：占位已被接管/不存在，是真丢租约。
    LeaseLost,
    /// 取连接/SQL/commit 临时故障：占位未必丢失，不能谎报 `processing`。
    Transient(AppError),
}

/// 是否为 sqlx 连接/连接池层的临时故障摘要（非业务错误，可重试）。
fn is_transient_internal(err: &AppError) -> bool {
    let AppError::Internal(detail) = err else {
        return false;
    };
    let kind = detail.rsplit("kind=").next().unwrap_or(detail);
    matches!(
        kind,
        "pool_timed_out" | "pool_closed" | "io" | "tls" | "protocol" | "worker_crashed"
    )
}

/// 把续租临时故障归一为可重试错误：
/// - DB 锁/语句超时原样上抛（503 `DB_LOCK_TIMEOUT` / `DB_STATEMENT_TIMEOUT`）；
/// - 限频保留 429 `RATE_LIMITED`；
/// - 连接/连接池临时故障按契约现有的 503 可重试码 `DB_LOCK_TIMEOUT` 返回；
/// - 其余非瞬时错误原样上抛，不伪装成数据库锁超时，绝不返回 409 `processing`。
fn transient_renew_error(err: AppError) -> AppError {
    match err {
        AppError::DbLockTimeout | AppError::DbStatementTimeout | AppError::RateLimited { .. } => {
            err
        }
        other if is_transient_internal(&other) => {
            tracing::warn!(
                error = %other,
                "续租批量幂等占位遇到连接/连接池临时故障，按 503 可重试返回"
            );
            AppError::DbLockTimeout
        }
        other => {
            tracing::warn!(error = %other, "续租批量幂等占位遇到非瞬时错误，原样返回");
            other
        }
    }
}

/// 续租批量幂等占位：短事务内按 `claim_id + request_hash` fencing 顺延租约。
#[allow(clippy::too_many_arguments)]
pub async fn renew_batch_placeholder(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    actor: IdentityId,
    scope: &str,
    key: &str,
    request_hash: &str,
    claim_id: i64,
    lease_seconds: i64,
) -> RenewOutcome {
    let mut tx = match uow.begin_batch().await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, scope, "续租批量幂等占位时取连接失败");
            return RenewOutcome::Transient(transient_renew_error(err));
        }
    };
    match platform
        .renew_idempotency_owned(
            &mut *tx,
            actor,
            scope,
            key,
            request_hash,
            claim_id,
            lease_seconds,
        )
        .await
    {
        Ok(affected) => {
            if let Err(err) = tx.commit().await {
                tracing::warn!(error = %err, scope, "续租批量幂等占位提交失败");
                return RenewOutcome::Transient(transient_renew_error(err));
            }
            if affected > 0 {
                RenewOutcome::Renewed
            } else {
                RenewOutcome::LeaseLost
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, scope, "续租批量幂等占位失败");
            let _ = tx.rollback().await;
            RenewOutcome::Transient(transient_renew_error(err))
        }
    }
}

/// 批量循环内的续租处理：真丢租约返回 409 `processing`；
/// 临时故障先释放自己的 owned 占位，再返回 503 可重试错误。
#[allow(clippy::too_many_arguments)]
pub async fn renew_batch_placeholder_or_fail(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    actor: IdentityId,
    scope: &str,
    key: &str,
    request_hash: &str,
    claim_id: i64,
    lease_seconds: i64,
) -> Result<(), AppError> {
    match renew_batch_placeholder(
        uow,
        platform,
        actor,
        scope,
        key,
        request_hash,
        claim_id,
        lease_seconds,
    )
    .await
    {
        RenewOutcome::Renewed => Ok(()),
        RenewOutcome::LeaseLost => Err(lease_lost_error()),
        RenewOutcome::Transient(err) => {
            release_batch_placeholder(uow, platform, actor, scope, key, request_hash, claim_id)
                .await;
            Err(err)
        }
    }
}
