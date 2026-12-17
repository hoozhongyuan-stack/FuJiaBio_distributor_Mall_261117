//! 导入台账（PostgreSQL）：批次、逐行状态与失败原因。
//!
//! 台账与业务数据分离：业务数据在同一事务内整批落库或整批不落，
//! 台账独立提交，因此失败行始终可下载且不会把半截业务数据写进库（U39）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle, UserId};
use serde_json::Value;
use sqlx::Row;

use b2b_modules::platform::{ImportBatchView, ImportKind, ImportRepository, ImportRowView};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 导入台账仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgImports;

impl ImportRepository for PgImports {
    fn create_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
        kind: ImportKind,
        rows: &'a [Value],
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<(i64, Vec<i64>), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let batch = sqlx::query(
                r#"
                INSERT INTO import_batches
                  (batch_no, kind, status, total_rows, created_by_user_id)
                VALUES ($1, $2, 'pending', $3, $4)
                RETURNING id
                "#,
            )
            .bind(batch_no)
            .bind(kind.as_str())
            .bind(i32::try_from(rows.len()).unwrap_or(i32::MAX))
            .bind(actor_user_id.map(UserId::get))
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let batch_id: i64 = batch.try_get("id").map_err(map_sqlx_error)?;

            let mut row_ids = Vec::with_capacity(rows.len());
            for (index, payload) in rows.iter().enumerate() {
                let row_no = i32::try_from(index + 1).unwrap_or(i32::MAX);
                let row = sqlx::query(
                    r#"
                    INSERT INTO import_rows (batch_id, row_no, payload)
                    VALUES ($1, $2, $3)
                    RETURNING id
                    "#,
                )
                .bind(batch_id)
                .bind(row_no)
                .bind(payload)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                row_ids.push(row.try_get("id").map_err(map_sqlx_error)?);
            }

            Ok((batch_id, row_ids))
        })
    }

    fn mark_row<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        row_id: i64,
        ok: bool,
        reason: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                UPDATE import_rows
                   SET status = CASE WHEN $2 THEN 'ok' ELSE 'failed' END,
                       error_reason = $3
                 WHERE id = $1
                "#,
            )
            .bind(row_id)
            .bind(ok)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn complete_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        succeeded: bool,
        success_rows: i32,
        failed_rows: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                UPDATE import_batches
                   SET status = CASE WHEN $2 THEN 'succeeded' ELSE 'failed' END,
                       success_rows = $3,
                       failed_rows = $4,
                       completed_at = now()
                 WHERE id = $1
                "#,
            )
            .bind(batch_id)
            .bind(succeeded)
            .bind(success_rows)
            .bind(failed_rows)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn find_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ImportBatchView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT id, batch_no, kind, status, total_rows, success_rows, failed_rows
                  FROM import_batches
                 WHERE batch_no = $1
                "#,
            )
            .bind(batch_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref()
                .map(|row| {
                    Ok(ImportBatchView {
                        batch_id: row.try_get("id").map_err(map_sqlx_error)?,
                        batch_no: row.try_get("batch_no").map_err(map_sqlx_error)?,
                        kind: row.try_get("kind").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        total_rows: row.try_get("total_rows").map_err(map_sqlx_error)?,
                        success_rows: row.try_get("success_rows").map_err(map_sqlx_error)?,
                        failed_rows: row.try_get("failed_rows").map_err(map_sqlx_error)?,
                    })
                })
                .transpose()
        })
    }

    fn rows<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        only_failed: bool,
    ) -> BoxFuture<'a, Result<Vec<ImportRowView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT row_no, payload, status, error_reason
                  FROM import_rows
                 WHERE batch_id = $1 AND (NOT $2::boolean OR status = 'failed')
                 ORDER BY row_no
                "#,
            )
            .bind(batch_id)
            .bind(only_failed)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(ImportRowView {
                        row_no: row.try_get("row_no").map_err(map_sqlx_error)?,
                        payload: row.try_get("payload").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                        error_reason: row.try_get("error_reason").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}
