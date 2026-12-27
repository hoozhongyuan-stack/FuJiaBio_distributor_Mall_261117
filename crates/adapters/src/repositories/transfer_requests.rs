//! 转单申请仓库（PostgreSQL，M3-06）。
//!
//! 只做参数转 SQL 与行转领域类型：
//! - 申请插入用 `INSERT ... SELECT ... WHERE NOT EXISTS (pending)`，并发兜底靠
//!   `ux_transfer_pending`（唯一冲突按「已有待确认申请」返回 `None`，由用例层翻 409）；
//! - 所有状态迁移都是条件更新（T2–T5），0 行由用例层翻译成 409；
//! - 锁序：任务 → 配送员/身份 → 转单申请；接受转单由用例层先锁任务再锁申请，
//!   避免与强制转单的「任务 → 申请」方向成环（AGENTS.md R3）。
//! - 本层不取号、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::{IncomingTransferRecord, TransferRequestRecord, TransferRequestRepository};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 转单申请仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgTransferRequests;

impl TransferRequestRepository for PgTransferRequests {
    fn find_pending_for_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{TRANSFER_SELECT} WHERE t.task_no = $1 AND r.status = 'pending'"
            ))
            .bind(task_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| transfer_record(&row)).transpose()
        })
    }

    fn list_for_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TransferRequestRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "{TRANSFER_SELECT} WHERE t.task_no = $1 ORDER BY r.created_at ASC, r.id ASC"
            ))
            .bind(task_no)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(transfer_record).collect()
        })
    }

    fn find_request<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{TRANSFER_SELECT} WHERE r.id = $1"))
                .bind(request_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| transfer_record(&row)).transpose()
        })
    }

    fn lock_request<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM transfer_requests WHERE id = $1 FOR UPDATE")
                    .bind(request_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{TRANSFER_SELECT} WHERE r.id = $1"))
                .bind(request_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(transfer_record(&row)?))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        _task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
        initiated_by: &'a str,
        reason: &'a str,
        proof_file_id: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inserted: Result<Option<i64>, sqlx::Error> = sqlx::query_scalar(
                r#"
                INSERT INTO transfer_requests
                  (task_id, from_courier_id, to_courier_id, initiated_by, status, reason,
                   proof_file_id, created_at)
                SELECT $1, $2, $3, $4, 'pending', $5, $7, $6
                 WHERE NOT EXISTS (
                   SELECT 1 FROM transfer_requests
                    WHERE task_id = $1 AND status = 'pending')
                RETURNING id
                "#,
            )
            .bind(task_id)
            .bind(from_courier_id)
            .bind(to_courier_id)
            .bind(initiated_by)
            .bind(reason)
            .bind(now)
            .bind(proof_file_id)
            .fetch_optional(&mut **tx)
            .await;

            match inserted {
                Ok(Some(id)) => {
                    let row = sqlx::query(&format!("{TRANSFER_SELECT} WHERE r.id = $1"))
                        .bind(id)
                        .fetch_one(&mut **tx)
                        .await
                        .map_err(map_sqlx_error)?;
                    Ok(Some(transfer_record(&row)?))
                }
                Ok(None) => Ok(None),
                // `ux_transfer_pending` 兜底：并发插入同任务第二条 pending 视为「已有待确认」。
                Err(err) if is_pending_conflict(&err) => Ok(None),
                // 0031：`ux_transfer_request_proof_file` 兜底：同一凭证被多条转单申请复用 → 409。
                Err(err) if is_proof_conflict(&err) => Err(AppError::StateConflict {
                    current_status: "proof_file_in_use".to_string(),
                    allowed_actions: vec!["upload_new_proof".to_string()],
                }),
                Err(err) => Err(map_sqlx_error(err)),
            }
        })
    }

    fn mark_decided<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
        from_status: &'a str,
        to_status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE transfer_requests
                   SET status = $3, decided_at = $4
                 WHERE id = $1 AND status = $2
                "#,
            )
            .bind(request_id)
            .bind(from_status)
            .bind(to_status)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn expire_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE transfer_requests SET status = 'expired', decided_at = $2
                  WHERE task_id = $1 AND status = 'pending'",
            )
            .bind(task_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn list_pending_incoming<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IncomingTransferRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT r.id AS request_id, t.task_no, r.from_courier_id, fc.name AS from_courier_name,
                       r.reason, r.status, r.created_at,
                       c.company_name AS customer_company, c.store_short_name AS store_short_name,
                       o.receiver_address AS receiver_address,
                       COALESCE((SELECT sum(oi.qty) FROM order_items oi WHERE oi.order_id = o.id), 0)::bigint
                         AS box_count,
                       CASE WHEN o.payment_method = 'cod'
                            THEN GREATEST(o.payable_cent - o.paid_cent, 0) ELSE 0 END AS receivable_cent
                  FROM transfer_requests r
                  JOIN delivery_tasks t ON t.id = r.task_id
                  JOIN orders o ON o.id = t.order_id
                  JOIN customers c ON c.id = o.customer_id
                  JOIN couriers fc ON fc.id = r.from_courier_id
                 WHERE r.to_courier_id = $1
                   AND r.status = 'pending'
                 ORDER BY r.created_at ASC, r.id ASC
                "#,
            )
            .bind(courier_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(IncomingTransferRecord {
                        request_id: row.try_get("request_id").map_err(map_sqlx_error)?,
                        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
                        from_courier_id: row.try_get("from_courier_id").map_err(map_sqlx_error)?,
                        from_courier_name: row
                            .try_get("from_courier_name")
                            .map_err(map_sqlx_error)?,
                        reason: row.try_get("reason").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
                        customer_company: row
                            .try_get("customer_company")
                            .map_err(map_sqlx_error)?,
                        store_short_name: row
                            .try_get("store_short_name")
                            .map_err(map_sqlx_error)?,
                        receiver_address: row
                            .try_get("receiver_address")
                            .map_err(map_sqlx_error)?,
                        box_count: row.try_get("box_count").map_err(map_sqlx_error)?,
                        receivable_cent: row.try_get("receivable_cent").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}

/// 申请投影（含任务号；不含客户/金额字段）。
const TRANSFER_SELECT: &str = r#"
SELECT r.id, r.task_id, t.task_no, r.from_courier_id, r.to_courier_id, r.initiated_by,
       r.status, r.reason, r.proof_file_id, r.created_at, r.decided_at
  FROM transfer_requests r
  JOIN delivery_tasks t ON t.id = r.task_id
"#;

fn is_pending_conflict(err: &sqlx::Error) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db)
            if db.code().as_deref() == Some("23505")
                && db.constraint() == Some("ux_transfer_pending")
    )
}

/// 0031：同一凭证被多条转单申请复用时触发 `ux_transfer_request_proof_file` 唯一冲突。
/// 该冲突不属于「同任务已有 pending」，而是显式的「凭证已被占用」——用例层需翻译为 409 而非 500。
fn is_proof_conflict(err: &sqlx::Error) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db)
            if db.code().as_deref() == Some("23505")
                && db.constraint() == Some("ux_transfer_request_proof_file")
    )
}

fn transfer_record(row: &sqlx::postgres::PgRow) -> Result<TransferRequestRecord, AppError> {
    Ok(TransferRequestRecord {
        request_id: row.try_get("id").map_err(map_sqlx_error)?,
        task_id: row.try_get("task_id").map_err(map_sqlx_error)?,
        task_no: row.try_get("task_no").map_err(map_sqlx_error)?,
        from_courier_id: row.try_get("from_courier_id").map_err(map_sqlx_error)?,
        to_courier_id: row.try_get("to_courier_id").map_err(map_sqlx_error)?,
        initiated_by: row.try_get("initiated_by").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        reason: row.try_get("reason").map_err(map_sqlx_error)?,
        proof_file_id: row.try_get("proof_file_id").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        decided_at: row.try_get("decided_at").map_err(map_sqlx_error)?,
    })
}
