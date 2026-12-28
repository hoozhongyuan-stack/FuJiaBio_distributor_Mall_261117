//! 打印任务仓库（PostgreSQL，M3-04）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `ux_print_jobs_inflight` 保证同一版本仅一个 `pending`；建任务用
//!   `ON CONFLICT DO NOTHING` 收敛并发（不抛 23505，由门面映射 409）；
//! - `attempt_no` 在同一版本上递增（补打是新任务，不是新版本）；
//! - `pending → printed` 是唯一成功迁移，`pending → failed` 只登记卡纸/失败，
//!   `void` 只随版本作废或订单取消发生（PJ4）；
//! - 已确认出纸的 `printed` 行在任何作废路径下都保留，供 C16 追溯。
//!
//! 回单应交行（`paper_receipts`）不在本仓库写入：该表属回单轴（M3-10），
//! 本层只提供 `note_version_id / page_total / printed_at` 事实供其幂等生成。
//! 本层不取号（C23）、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::{NewPrintJob, PrintJobFilter, PrintJobRecord, PrintJobRepository};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 打印任务仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgPrintJobs;

impl PrintJobRepository for PgPrintJobs {
    fn find_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_id: i64,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{JOB_SELECT} WHERE j.id = $1"))
                .bind(job_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| job_record(&row)).transpose()
        })
    }

    fn create_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPrintJob,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let job_id: Option<i64> = sqlx::query_scalar(
                r#"
                INSERT INTO print_jobs (note_version_id, pages, attempt_no, is_reprint, reprint_reason)
                SELECT $1::bigint, $2::integer,
                       COALESCE(MAX(attempt_no), 0) + 1,
                       $3::boolean, $4::text
                  FROM print_jobs
                 WHERE note_version_id = $1::bigint
                ON CONFLICT DO NOTHING
                RETURNING id
                "#,
            )
            .bind(input.note_version_id)
            .bind(input.pages)
            .bind(input.is_reprint)
            .bind(input.reprint_reason.as_deref())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some(job_id) = job_id else {
                // 同版本已有 pending：唯一索引挡住，交给门面返回 409。
                return Ok(None);
            };
            let row = sqlx::query(&format!("{JOB_SELECT} WHERE j.id = $1"))
                .bind(job_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(job_record(&row)?))
        })
    }

    fn confirm_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_id: i64,
        printed_by: i64,
        printed_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated: Option<i64> = sqlx::query_scalar(
                r#"
                UPDATE print_jobs
                   SET status = 'printed', printed_by = $2, printed_at = $3
                 WHERE id = $1 AND status = 'pending'
                RETURNING id
                "#,
            )
            .bind(job_id)
            .bind(printed_by)
            .bind(printed_at)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(job_id) = updated else {
                return Ok(None);
            };
            let row = sqlx::query(&format!("{JOB_SELECT} WHERE j.id = $1"))
                .bind(job_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(job_record(&row)?))
        })
    }

    fn fail_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_id: i64,
    ) -> BoxFuture<'a, Result<Option<PrintJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated: Option<i64> = sqlx::query_scalar(
                r#"
                UPDATE print_jobs
                   SET status = 'failed'
                 WHERE id = $1 AND status = 'pending'
                RETURNING id
                "#,
            )
            .bind(job_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(job_id) = updated else {
                return Ok(None);
            };
            let row = sqlx::query(&format!("{JOB_SELECT} WHERE j.id = $1"))
                .bind(job_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(job_record(&row)?))
        })
    }

    fn void_jobs_for_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
        version_no: i32,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE print_jobs j
                   SET status = 'void'
                 WHERE j.note_version_id = (
                         SELECT v.id FROM delivery_note_versions v
                           JOIN delivery_notes n ON n.id = v.note_id
                          WHERE n.note_no = $1 AND v.version_no = $2)
                   AND j.status IN ('pending', 'failed')
                "#,
            )
            .bind(note_no)
            .bind(version_no)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn void_jobs_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE print_jobs j
                   SET status = 'void'
                 WHERE j.note_version_id IN (
                         SELECT v.id FROM delivery_note_versions v
                           JOIN delivery_notes n ON n.id = v.note_id
                          WHERE n.order_id = (SELECT id FROM orders WHERE order_no = $1))
                   AND j.status IN ('pending', 'failed')
                "#,
            )
            .bind(order_no)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn list_jobs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a PrintJobFilter,
    ) -> BoxFuture<'a, Result<(Vec<PrintJobRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM ({JOB_FROM} WHERE {JOB_FILTER}) jobs"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.warehouse_id)
            .bind(filter.is_reprint)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_placed_after)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "{JOB_SELECT} WHERE {JOB_FILTER} ORDER BY j.id DESC LIMIT $7 OFFSET $8"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.warehouse_id)
            .bind(filter.is_reprint)
            .bind(filter.scope_warehouse_ids.clone())
            .bind(filter.scope_owner_salesperson)
            .bind(filter.scope_placed_after)
            .bind(filter.page_size)
            .bind(b2b_core::pagination::page_offset(
                filter.page,
                filter.page_size,
            ))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                items.push(job_record(&row)?);
            }
            Ok((items, total))
        })
    }
}

/// 打印任务投影（含版本状态，用于确认前判定版本是否已作废）。
const JOB_SELECT: &str = r#"
SELECT j.id, n.note_no, o.order_no, j.note_version_id, j.status, j.pages, v.page_total,
       j.attempt_no, j.is_reprint, j.reprint_reason, j.created_at, j.printed_at,
       v.status AS version_status
  FROM print_jobs j
  JOIN delivery_note_versions v ON v.id = j.note_version_id
  JOIN delivery_notes n ON n.id = v.note_id
  JOIN orders o ON o.id = n.order_id
  JOIN customers c ON c.id = o.customer_id
"#;

/// 计数用的 FROM/JOIN（与 [`JOB_SELECT`] 同源）。
const JOB_FROM: &str = r#"
SELECT 1
  FROM print_jobs j
  JOIN delivery_note_versions v ON v.id = j.note_version_id
  JOIN delivery_notes n ON n.id = v.note_id
  JOIN orders o ON o.id = n.order_id
  JOIN customers c ON c.id = o.customer_id
"#;

/// 列表与计数的统一筛选（绑定参数顺序固定为 $1..$6）。
const JOB_FILTER: &str = r#"
($1::text IS NULL OR j.status = $1)
AND ($2::bigint IS NULL OR o.warehouse_id = $2)
AND ($3::boolean IS NULL OR j.is_reprint = $3)
AND ($4::bigint[] IS NULL OR o.warehouse_id = ANY($4))
AND ($5::bigint IS NULL OR c.salesperson_id = $5)
AND ($6::timestamptz IS NULL OR o.placed_at >= $6)
"#;

fn job_record(row: &sqlx::postgres::PgRow) -> Result<PrintJobRecord, AppError> {
    Ok(PrintJobRecord {
        job_id: row.try_get("id").map_err(map_sqlx_error)?,
        note_no: row.try_get("note_no").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        note_version_id: row.try_get("note_version_id").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        pages: row.try_get("pages").map_err(map_sqlx_error)?,
        page_total: row.try_get("page_total").map_err(map_sqlx_error)?,
        attempt_no: row.try_get("attempt_no").map_err(map_sqlx_error)?,
        is_reprint: row.try_get("is_reprint").map_err(map_sqlx_error)?,
        reprint_reason: row.try_get("reprint_reason").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        printed_at: row.try_get("printed_at").map_err(map_sqlx_error)?,
        version_status: row.try_get("version_status").map_err(map_sqlx_error)?,
    })
}
