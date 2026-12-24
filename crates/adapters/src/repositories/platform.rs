//! platform 仓库（PostgreSQL）：审计、幂等、outbox、限频计数。
//!
//! - 审计：只 INSERT（`audit_logs` 对 `b2b_app` 收回了 UPDATE/DELETE）；
//! - 幂等：`ON CONFLICT (scope, key)` 占位，同键同摘要重放首次响应，同键不同摘要 409；
//! - outbox：`dedupe_key` 唯一 + 租约认领（`FOR UPDATE SKIP LOCKED`），
//!   认领后立即提交，事件处理在事务外进行（事务内不发外部 IO）；
//! - 限频：固定窗口计数，**自己开连接、自己提交**（ADR-002 P1/D3），
//!   不参与调用方的业务事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, OutboxEventId, TransactionHandle};
use serde_json::Value;
use sqlx::postgres::PgPool;
use sqlx::{FromRow, Row};

use b2b_modules::platform::DEFAULT_LEASE_SECONDS;
use b2b_modules::{
    AuditEntry, AuditLogFilter, AuditLogRecord, AuditRepository, IdempotencyOutcome,
    IdempotencyRepository, NewOutboxEvent, OutboxEvent, OutboxRepository, RateLimitOutcome,
    RateLimitRepository, TwoPhaseClaimOutcome,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 审计仓库。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgAudit;

impl AuditRepository for PgAudit {
    fn append<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        entry: &'a AuditEntry,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                INSERT INTO audit_logs
                  (actor_user_id, actor_identity, action, object_type, object_id,
                   before_data, after_data, result, request_id)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                "#,
            )
            .bind(entry.actor_user_id.map(|id| id.get()))
            .bind(entry.actor_identity.as_deref())
            .bind(&entry.action)
            .bind(&entry.object_type)
            .bind(entry.object_id)
            .bind(entry.before_data.as_ref())
            .bind(entry.after_data.as_ref())
            .bind(entry.result.as_str())
            .bind(entry.request_id.as_deref())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn list_audit_logs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AuditLogFilter,
    ) -> BoxFuture<'a, Result<(Vec<AuditLogRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::timestamptz IS NULL OR created_at >= $1)
                  AND ($2::timestamptz IS NULL OR created_at < $2)
                  AND ($3::bigint IS NULL OR actor_user_id = $3)
                  AND ($4::text IS NULL OR action = $4)
                  AND ($5::text IS NULL OR object_type = $5)
                  AND ($6::bigint IS NULL OR object_id = $6)
                  AND ($7::text IS NULL OR result = $7)
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM audit_logs {WHERE_CLAUSE}"))
                    .bind(filter.from)
                    .bind(filter.to)
                    .bind(filter.actor_user_id)
                    .bind(filter.action.as_deref())
                    .bind(filter.object_type.as_deref())
                    .bind(filter.object_id)
                    .bind(filter.result.as_deref())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "SELECT id, actor_user_id, actor_identity, action, object_type, object_id,
                        before_data, after_data, result, request_id, created_at
                   FROM audit_logs {WHERE_CLAUSE}
                  ORDER BY created_at DESC, id DESC
                  LIMIT $8 OFFSET $9"
            ))
            .bind(filter.from)
            .bind(filter.to)
            .bind(filter.actor_user_id)
            .bind(filter.action.as_deref())
            .bind(filter.object_type.as_deref())
            .bind(filter.object_id)
            .bind(filter.result.as_deref())
            .bind(filter.page_size)
            .bind(b2b_core::pagination::page_offset(
                filter.page,
                filter.page_size,
            ))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(audit_log_record)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn find_audit_log<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        id: i64,
    ) -> BoxFuture<'a, Result<Option<AuditLogRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT id, actor_user_id, actor_identity, action, object_type, object_id,
                        before_data, after_data, result, request_id, created_at
                   FROM audit_logs WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| audit_log_record(&row)).transpose()
        })
    }
}

fn audit_log_record(row: &sqlx::postgres::PgRow) -> Result<AuditLogRecord, AppError> {
    Ok(AuditLogRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        actor_user_id: row.try_get("actor_user_id").map_err(map_sqlx_error)?,
        actor_identity: row.try_get("actor_identity").map_err(map_sqlx_error)?,
        action: row.try_get("action").map_err(map_sqlx_error)?,
        object_type: row.try_get("object_type").map_err(map_sqlx_error)?,
        object_id: row.try_get("object_id").map_err(map_sqlx_error)?,
        before_data: row.try_get("before_data").map_err(map_sqlx_error)?,
        after_data: row.try_get("after_data").map_err(map_sqlx_error)?,
        result: row.try_get("result").map_err(map_sqlx_error)?,
        request_id: row.try_get("request_id").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

/// 幂等键仓库。
///
/// 未回填响应的占位使用租约（复用现有 `expires_at` 列，无需新增迁移列）：
/// 租约按作用域显式传入；所有变更都按占位行 `id + request_hash` fencing，
/// 防止旧持有者覆盖/删除后来接管者的新占位。

#[derive(Debug, Default, Clone, Copy)]
pub struct PgIdempotency;

impl IdempotencyRepository for PgIdempotency {
    fn claim<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
    ) -> BoxFuture<'a, Result<IdempotencyOutcome, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 过期行按 (scope, key, actor) 就地清理：过期后同键可重新占位。
            sqlx::query(
                "DELETE FROM idempotency_keys
                  WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                    AND expires_at <= now()",
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 首次占位成功；并发的同键同 actor 请求会在唯一索引上等待先提交者。
            let inserted: Option<i64> = sqlx::query_scalar(
                r#"
                INSERT INTO idempotency_keys (scope, key, actor_identity_id, request_hash, expires_at)
                VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))
                ON CONFLICT (scope, key, actor_identity_id) DO NOTHING
                RETURNING id
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(request_hash)
            .bind(DEFAULT_LEASE_SECONDS as f64)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            if inserted.is_some() {
                return Ok(IdempotencyOutcome::Proceed);
            }

            let existing: Option<(String, Option<i32>, Option<Value>)> = sqlx::query_as(
                "SELECT request_hash, response_code, response_body
                   FROM idempotency_keys
                  WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                    AND expires_at > now()",
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some((stored_hash, response_code, response_body)) = existing else {
                return Err(AppError::Internal("幂等占位冲突但读不到原记录".to_owned()));
            };

            if stored_hash != request_hash {
                return Ok(IdempotencyOutcome::Conflict);
            }

            match (response_code, response_body) {
                (Some(code), Some(body)) => Ok(IdempotencyOutcome::Replay {
                    response_code: code,
                    response_body: body,
                }),
                // 占位与回填在同一事务内完成；读到空响应说明有事务没按约定回填。
                _ => Err(AppError::Internal("幂等占位缺少首次响应".to_owned())),
            }
        })
    }

    fn claim_two_phase<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
        lease_seconds: i64,
    ) -> BoxFuture<'a, Result<TwoPhaseClaimOutcome, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "DELETE FROM idempotency_keys
                  WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                    AND expires_at <= now()",
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let inserted: Option<i64> = sqlx::query_scalar(
                r#"
                INSERT INTO idempotency_keys (scope, key, actor_identity_id, request_hash, expires_at)
                VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))
                ON CONFLICT (scope, key, actor_identity_id) DO NOTHING
                RETURNING id
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(request_hash)
            .bind(lease_seconds.max(1) as f64)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if let Some(claim_id) = inserted {
                return Ok(TwoPhaseClaimOutcome::Proceed { claim_id });
            }
            let existing: Option<(String, Option<i32>, Option<Value>)> = sqlx::query_as(
                "SELECT request_hash, response_code, response_body
                   FROM idempotency_keys
                  WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                    AND expires_at > now()",
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some((stored_hash, response_code, response_body)) = existing else {
                return Err(AppError::Internal("幂等占位冲突但读不到原记录".to_owned()));
            };
            if stored_hash != request_hash {
                return Ok(TwoPhaseClaimOutcome::Conflict);
            }
            match (response_code, response_body) {
                (Some(code), Some(body)) => Ok(TwoPhaseClaimOutcome::Replay {
                    response_code: code,
                    response_body: body,
                }),
                _ => Ok(TwoPhaseClaimOutcome::InFlight),
            }
        })
    }

    fn save_response<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        response_code: i32,
        response_body: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE idempotency_keys
                   SET response_code = $4,
                       response_body = $5,
                       expires_at = now() + interval '7 days'
                 WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                   AND response_code IS NULL AND expires_at > now()
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(response_code)
            .bind(response_body)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();

            if affected == 0 {
                return Err(AppError::Internal(
                    "幂等响应回填失败：占位不存在或已回填".to_owned(),
                ));
            }
            Ok(())
        })
    }

    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 只释放「已占位但未回填响应」的行：已回填的首次结果不能被后续请求删掉。
            let affected = sqlx::query(
                r#"
                DELETE FROM idempotency_keys
                 WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                   AND response_code IS NULL
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn renew<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE idempotency_keys
                   SET expires_at = now() + make_interval(secs => $4)
                 WHERE scope = $1 AND key = $2 AND actor_identity_id = $3
                   AND response_code IS NULL AND expires_at > now()
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(DEFAULT_LEASE_SECONDS as f64)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn save_response_owned<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
        claim_id: i64,
        response_code: i32,
        response_body: &'a Value,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE idempotency_keys
                   SET response_code = $5,
                       response_body = $6,
                       expires_at = now() + interval '7 days'
                 WHERE id = $7
                   AND scope = $1 AND key = $2 AND actor_identity_id = $3
                   AND request_hash = $4
                   AND response_code IS NULL
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(request_hash)
            .bind(response_code)
            .bind(response_body)
            .bind(claim_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn release_owned<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
        claim_id: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                DELETE FROM idempotency_keys
                 WHERE id = $5
                   AND scope = $1 AND key = $2 AND actor_identity_id = $3
                   AND request_hash = $4
                   AND response_code IS NULL
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(request_hash)
            .bind(claim_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn renew_owned<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
        claim_id: i64,
        lease_seconds: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 只要行仍归本次占位（id + request_hash + 未回填）就允许顺延：
            // 即使刚好过期但尚未被接管，也能自助续租；被接管后 id 已变，affected=0。
            let affected = sqlx::query(
                r#"
                UPDATE idempotency_keys
                   SET expires_at = now() + make_interval(secs => $6)
                 WHERE id = $5
                   AND scope = $1 AND key = $2 AND actor_identity_id = $3
                   AND request_hash = $4
                   AND response_code IS NULL
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(actor.get())
            .bind(request_hash)
            .bind(claim_id)
            .bind(lease_seconds.max(1) as f64)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }
}

/// outbox 仓库。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgOutbox;

#[derive(Debug, FromRow)]
struct OutboxRow {
    id: i64,
    event_type: String,
    aggregate_type: String,
    aggregate_id: i64,
    payload: Value,
    attempts: i32,
}

impl OutboxRepository for PgOutbox {
    fn enqueue<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        event: NewOutboxEvent<'a>,
    ) -> BoxFuture<'a, Result<Option<OutboxEventId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: Option<i64> = sqlx::query_scalar(
                r#"
                INSERT INTO outbox_events
                  (event_type, aggregate_type, aggregate_id, payload, dedupe_key)
                VALUES ($1, $2, $3, $4, $5)
                ON CONFLICT (dedupe_key) DO NOTHING
                RETURNING id
                "#,
            )
            .bind(event.event_type)
            .bind(event.aggregate_type)
            .bind(event.aggregate_id)
            .bind(&event.payload)
            .bind(event.dedupe_key)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(id.map(OutboxEventId::new))
        })
    }

    fn claim_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner: &'a str,
        limit: i64,
        lease_seconds: i64,
    ) -> BoxFuture<'a, Result<Vec<OutboxEvent>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query_as::<_, OutboxRow>(
                r#"
                WITH picked AS (
                  SELECT id
                    FROM outbox_events
                   WHERE (status = 'pending' AND available_at <= now())
                      OR (status = 'processing' AND lease_until < now())
                   ORDER BY available_at, id
                   LIMIT $3
                   FOR UPDATE SKIP LOCKED
                )
                UPDATE outbox_events e
                   SET status       = 'processing',
                       lease_owner  = $1,
                       lease_until  = now() + make_interval(secs => $2::double precision),
                       attempts     = e.attempts + 1
                  FROM picked
                 WHERE e.id = picked.id
                RETURNING e.id, e.event_type, e.aggregate_type, e.aggregate_id, e.payload, e.attempts
                "#,
            )
            .bind(owner)
            .bind(lease_seconds as f64)
            .bind(limit)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(rows
                .into_iter()
                .map(|row| OutboxEvent {
                    id: OutboxEventId::new(row.id),
                    event_type: row.event_type,
                    aggregate_type: row.aggregate_type,
                    aggregate_id: row.aggregate_id,
                    payload: row.payload,
                    attempts: row.attempts,
                })
                .collect())
        })
    }

    fn mark_done<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner: &'a str,
        id: OutboxEventId,
        lease_attempts: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 三个条件缺一不可：owner 相同、仍在处理中、认领令牌（attempts）未被刷新。
            let affected = sqlx::query(
                r#"
                UPDATE outbox_events
                   SET status = 'done', processed_at = now(),
                       lease_owner = NULL, lease_until = NULL
                 WHERE id = $1 AND lease_owner = $2 AND status = 'processing'
                   AND attempts = $3
                "#,
            )
            .bind(id.get())
            .bind(owner)
            .bind(lease_attempts)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();

            if affected == 0 {
                return Err(AppError::Internal(
                    "outbox 标记完成失败：租约不属于本消费者、事件不在处理中或认领令牌已过期"
                        .to_owned(),
                ));
            }
            Ok(())
        })
    }

    fn mark_failed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner: &'a str,
        id: OutboxEventId,
        lease_attempts: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 退避 5s × 2^attempts，上限 300s；attempts ≥ 5 后置 failed，等人工介入。
            let affected = sqlx::query(
                r#"
                UPDATE outbox_events
                   SET status = CASE WHEN attempts >= 5 THEN 'failed' ELSE 'pending' END,
                       available_at = now() + make_interval(
                         secs => LEAST(300.0, 5.0 * power(2, attempts))
                       ),
                       lease_owner = NULL,
                       lease_until = NULL
                 WHERE id = $1 AND lease_owner = $2 AND status = 'processing'
                   AND attempts = $3
                "#,
            )
            .bind(id.get())
            .bind(owner)
            .bind(lease_attempts)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();

            if affected == 0 {
                return Err(AppError::Internal(
                    "outbox 标记失败时租约不属于本消费者、事件不在处理中或认领令牌已过期"
                        .to_owned(),
                ));
            }
            Ok(())
        })
    }
}

/// 限频计数仓库：持有连接池，自己提交（ADR-002 D3）。
#[derive(Debug, Clone)]
pub struct PgRateLimits {
    pool: PgPool,
}

impl PgRateLimits {
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl RateLimitRepository for PgRateLimits {
    fn hit_fixed_window<'a>(
        &'a self,
        subject: &'a str,
        action: &'a str,
        window_seconds: u64,
        limit: i32,
    ) -> BoxFuture<'a, Result<RateLimitOutcome, AppError>> {
        Box::pin(async move {
            let window = window_seconds.max(1) as i64;
            let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;

            // 先清理过期窗口（保底清理，避免计数表无限增长；索引在 window_start 上）。
            sqlx::query(
                "DELETE FROM rate_limit_counters WHERE window_start < now() - make_interval(secs => $1)",
            )
            .bind((window * 4) as f64)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            let (hits, retry_after): (i32, i64) = sqlx::query_as(
                r#"
                WITH w AS (
                  SELECT to_timestamp(floor(extract(epoch FROM now()) / $3) * $3) AS window_start
                )
                INSERT INTO rate_limit_counters (subject, action, window_start, hits)
                SELECT $1, $2, w.window_start, 1 FROM w
                ON CONFLICT (subject, action, window_start)
                DO UPDATE SET hits = rate_limit_counters.hits + 1
                RETURNING hits,
                          GREATEST(1, ceil(extract(epoch FROM (
                            window_start + make_interval(secs => $3::double precision) - now()
                          ))))::bigint
                "#,
            )
            .bind(subject)
            .bind(action)
            .bind(window)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            // 限流判定单独提交：行锁只在此刻持有（ADR-002 D3）。
            tx.commit().await.map_err(map_sqlx_error)?;

            Ok(RateLimitOutcome {
                allowed: hits <= limit,
                hits,
                retry_after_seconds: retry_after.max(1) as u64,
            })
        })
    }

    fn peek_fixed_window<'a>(
        &'a self,
        subject: &'a str,
        action: &'a str,
        window_seconds: u64,
    ) -> BoxFuture<'a, Result<Option<RateLimitOutcome>, AppError>> {
        Box::pin(async move {
            let window = window_seconds.max(1) as i64;
            let row: Option<(i32, i64)> = sqlx::query_as(
                r#"
                SELECT hits,
                       GREATEST(1, ceil(extract(epoch FROM (
                         window_start + make_interval(secs => $3::double precision) - now()
                       ))))::bigint
                  FROM rate_limit_counters
                 WHERE subject = $1
                   AND action = $2
                   AND window_start = to_timestamp(floor(extract(epoch FROM now()) / $3) * $3)
                "#,
            )
            .bind(subject)
            .bind(action)
            .bind(window)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?;

            Ok(row.map(|(hits, retry_after)| RateLimitOutcome {
                allowed: true,
                hits,
                retry_after_seconds: retry_after.max(1) as u64,
            }))
        })
    }

    fn clear_window<'a>(
        &'a self,
        subject: &'a str,
        action: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            sqlx::query("DELETE FROM rate_limit_counters WHERE subject = $1 AND action = $2")
                .bind(subject)
                .bind(action)
                .execute(&self.pool)
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }
}
