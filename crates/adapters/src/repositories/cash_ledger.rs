//! 资金台账仓库（PostgreSQL）：`cash_ledger_entries` / `cash_ledger_coverage`。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use b2b_modules::{CashLedgerRepository, LedgerCoverage, NewCashLedgerEntry};
use sqlx::Row;

use crate::pg::{downcast_tx, map_sqlx_error};

/// 资金台账仓库。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCashLedger;

impl CashLedgerRepository for PgCashLedger {
    fn append<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        entry: &'a NewCashLedgerEntry<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO cash_ledger_entries
                   (subject_type, courier_id, customer_id, salesperson_id, order_id, task_id,
                    warehouse_id, business_date, occurred_at, kind, direction, amount_cent,
                    source_type, source_id, source_no, event_key, note, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
                 RETURNING id",
            )
            .bind(entry.subject_type)
            .bind(entry.courier_id)
            .bind(entry.customer_id)
            .bind(entry.salesperson_id)
            .bind(entry.order_id)
            .bind(entry.task_id)
            .bind(entry.warehouse_id)
            .bind(entry.business_date)
            .bind(entry.occurred_at)
            .bind(entry.kind)
            .bind(entry.direction)
            .bind(entry.amount_cent)
            .bind(entry.source_type)
            .bind(entry.source_id)
            .bind(entry.source_no)
            .bind(entry.event_key)
            .bind(entry.note)
            .bind(entry.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn coverage<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Option<LedgerCoverage>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT covered_from, backfilled_at, note FROM cash_ledger_coverage WHERE id = 1",
            )
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(LedgerCoverage {
                    covered_from: row.try_get("covered_from").map_err(map_sqlx_error)?,
                    backfilled_at: row.try_get("backfilled_at").map_err(map_sqlx_error)?,
                    note: row.try_get("note").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }
}
