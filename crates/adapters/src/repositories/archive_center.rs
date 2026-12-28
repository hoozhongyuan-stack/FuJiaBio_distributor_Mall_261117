//! 归档中心仓库（PostgreSQL）：归档批次状态机、订单/库存流水冷表复制与校验、冷表分页查询（M5-05）。

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};

use b2b_modules::archive_center::{
    ArchiveBatchFilter, ArchiveBatchRecord, ArchiveOrdersSummary, ArchiveRepository,
    ArchiveStockSummary, ArchivedOrderFilter, ArchivedOrderRow, ArchivedStockFilter,
    ArchivedStockRow, NewArchiveBatch,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 归档中心仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgArchive;

const BATCH_SELECT: &str = "SELECT id, batch_no, archive_type, retention_months, cutoff_at, status, \
    row_count, amount_cent, qty_total, cost_total, error, created_by, started_at, processing_at, \
    finished_at, created_at, updated_at FROM archive_batches";

const BATCH_RETURNING: &str = "id, batch_no, archive_type, retention_months, cutoff_at, status, \
    row_count, amount_cent, qty_total, cost_total, error, created_by, started_at, processing_at, \
    finished_at, created_at, updated_at";

impl ArchiveRepository for PgArchive {
    fn insert_archive_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch: &'a NewArchiveBatch,
    ) -> BoxFuture<'a, Result<ArchiveBatchRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "INSERT INTO archive_batches
                   (batch_no, archive_type, retention_months, cutoff_at, created_by, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $6)
                 RETURNING {BATCH_RETURNING}"
            ))
            .bind(&batch.batch_no)
            .bind(&batch.archive_type)
            .bind(batch.retention_months)
            .bind(batch.cutoff_at)
            .bind(batch.created_by)
            .bind(batch.now)
            .fetch_one(&mut **tx)
            .await
            .map_err(|error| match &error {
                sqlx::Error::Database(db)
                    if db.code().as_deref() == Some("23505")
                        && db
                            .constraint()
                            .is_some_and(|name| name == "ux_archive_batches_active") =>
                {
                    AppError::StateConflict {
                        current_status: "running".to_owned(),
                        allowed_actions: Vec::new(),
                    }
                }
                _ => map_sqlx_error(error),
            })?;
            batch_record(&row)
        })
    }

    fn find_archive_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{BATCH_SELECT} WHERE batch_no = $1"))
                .bind(batch_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(batch_record).transpose()
        })
    }

    fn find_active_archive_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        archive_type: &'a str,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{BATCH_SELECT} WHERE archive_type = $1 AND status IN ('pending', 'running')
                 ORDER BY id DESC LIMIT 1"
            ))
            .bind(archive_type)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(batch_record).transpose()
        })
    }

    fn list_archive_batches<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ArchiveBatchFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ArchiveBatchRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM archive_batches
                  WHERE ($1::text IS NULL OR archive_type = $1)
                    AND ($2::text IS NULL OR status = $2)",
            )
            .bind(filter.archive_type.as_deref())
            .bind(filter.status.as_deref())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "{BATCH_SELECT}
                  WHERE ($1::text IS NULL OR archive_type = $1)
                    AND ($2::text IS NULL OR status = $2)
                  ORDER BY id DESC LIMIT $3 OFFSET $4"
            ))
            .bind(filter.archive_type.as_deref())
            .bind(filter.status.as_deref())
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(batch_record)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn claim_next_pending_archive_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE archive_batches
                    SET status = 'running', started_at = $1, processing_at = $1, updated_at = $1
                  WHERE id = (
                    SELECT id FROM archive_batches
                     WHERE status = 'pending'
                     ORDER BY id
                     LIMIT 1
                     FOR UPDATE SKIP LOCKED
                  )
                 RETURNING {BATCH_RETURNING}"
            ))
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(batch_record).transpose()
        })
    }

    fn copy_archived_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        cutoff_at: DateTime<Utc>,
        archived_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "INSERT INTO archived_orders
                   (order_id, order_no, customer_id, customer_name, salesperson_id, warehouse_id,
                    warehouse_code, warehouse_name, status, payment_method, goods_amount_cent,
                    discount_cent, payable_cent, paid_cent, collected_cent, refunded_cent,
                    placed_at, closed_reason, batch_id, archived_at)
                 SELECT o.id, o.order_no, o.customer_id, COALESCE(c.company_name, ''),
                        o.salesperson_id, o.warehouse_id, COALESCE(w.code, ''),
                        COALESCE(w.name, ''), o.status, o.payment_method,
                        o.goods_amount_cent, o.discount_cent, o.payable_cent, o.paid_cent,
                        o.collected_cent, o.refunded_cent, o.placed_at, o.closed_reason,
                        $1, $3
                   FROM orders o
                   LEFT JOIN customers c ON c.id = o.customer_id
                   LEFT JOIN warehouses w ON w.id = o.warehouse_id
                  WHERE o.placed_at < $2
                 ON CONFLICT (order_id) DO NOTHING",
            )
            .bind(batch_id)
            .bind(cutoff_at)
            .bind(archived_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn verify_archived_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
    ) -> BoxFuture<'a, Result<ArchiveOrdersSummary, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // P2-2：只校验本批 `batch_id` 的冷行与对应热行（按主键关联），不按 cutoff 全量；
            // 冷表不可变、热表后续可变，批次校验只针对本批快照。
            let row = sqlx::query(
                r#"
                WITH cold AS (
                  SELECT * FROM archived_orders WHERE batch_id = $1
                ), src AS (
                  SELECT o.id, o.order_no, o.customer_id, COALESCE(c.company_name, '') AS customer_name,
                         o.salesperson_id, o.warehouse_id, COALESCE(w.code, '') AS warehouse_code,
                         COALESCE(w.name, '') AS warehouse_name, o.status, o.payment_method,
                         o.goods_amount_cent, o.discount_cent, o.payable_cent, o.paid_cent,
                         o.collected_cent, o.refunded_cent, o.placed_at, o.closed_reason
                    FROM orders o
                    JOIN cold a ON a.order_id = o.id
                    LEFT JOIN customers c ON c.id = o.customer_id
                    LEFT JOIN warehouses w ON w.id = o.warehouse_id
                )
                SELECT
                  (SELECT count(*) FROM src)::bigint AS source_count,
                  (SELECT count(*)
                     FROM archived_orders a JOIN src s ON s.id = a.order_id
                    WHERE a.batch_id = $1
                      AND a.order_no = s.order_no
                      AND a.customer_id = s.customer_id
                      AND a.customer_name = s.customer_name
                      AND a.salesperson_id IS NOT DISTINCT FROM s.salesperson_id
                      AND a.warehouse_id = s.warehouse_id
                      AND a.warehouse_code = s.warehouse_code
                      AND a.warehouse_name = s.warehouse_name
                      AND a.status = s.status
                      AND a.payment_method = s.payment_method
                      AND a.goods_amount_cent = s.goods_amount_cent
                      AND a.discount_cent = s.discount_cent
                      AND a.payable_cent = s.payable_cent
                      AND a.paid_cent = s.paid_cent
                      AND a.collected_cent = s.collected_cent
                      AND a.refunded_cent = s.refunded_cent
                      AND a.placed_at = s.placed_at
                      AND a.closed_reason IS NOT DISTINCT FROM s.closed_reason)::bigint AS matched_count,
                  (SELECT count(*) FROM cold)::bigint AS cold_count,
                  (SELECT COALESCE(SUM(s.paid_cent), 0)::bigint FROM src s) AS source_paid_cent,
                  (SELECT COALESCE(SUM(a.paid_cent), 0)::bigint FROM cold a) AS cold_paid_cent
                "#,
            )
            .bind(batch_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(ArchiveOrdersSummary {
                source_count: row.try_get("source_count").map_err(map_sqlx_error)?,
                matched_count: row.try_get("matched_count").map_err(map_sqlx_error)?,
                cold_count: row.try_get("cold_count").map_err(map_sqlx_error)?,
                source_paid_cent: row.try_get("source_paid_cent").map_err(map_sqlx_error)?,
                cold_paid_cent: row.try_get("cold_paid_cent").map_err(map_sqlx_error)?,
            })
        })
    }

    fn complete_archive_orders_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        processing_at: DateTime<Utc>,
        row_count: i64,
        amount_cent: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE archive_batches
                    SET status = 'completed', row_count = $3, amount_cent = $4,
                        qty_total = 0, cost_total = 0, error = NULL,
                        finished_at = $5, updated_at = $5
                  WHERE id = $1 AND status = 'running' AND processing_at = $2
                 RETURNING {BATCH_RETURNING}"
            ))
            .bind(batch_id)
            .bind(processing_at)
            .bind(row_count)
            .bind(amount_cent)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(batch_record).transpose()
        })
    }

    fn copy_archived_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        cutoff_at: DateTime<Utc>,
        archived_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "INSERT INTO archived_stock_movements
                   (movement_id, warehouse_id, warehouse_code, warehouse_name, sku_id, sku_code,
                    product_name, kind, qty_delta, reserved_delta, unit_cost, amount_delta,
                    ref_type, ref_id, ref_no, reason, created_at, batch_id, archived_at)
                 SELECT m.id, m.warehouse_id, COALESCE(w.code, ''), COALESCE(w.name, ''),
                        m.sku_id, COALESCE(s.code, ''), COALESCE(p.name, ''), m.kind,
                        m.qty_delta, m.reserved_delta, m.unit_cost, m.amount_delta,
                        m.ref_type, m.ref_id, m.ref_no, m.reason, m.created_at, $1, $3
                   FROM stock_movements m
                   LEFT JOIN warehouses w ON w.id = m.warehouse_id
                   LEFT JOIN skus s ON s.id = m.sku_id
                   LEFT JOIN products p ON p.id = s.product_id
                  WHERE m.created_at < $2
                 ON CONFLICT (movement_id) DO NOTHING",
            )
            .bind(batch_id)
            .bind(cutoff_at)
            .bind(archived_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn verify_archived_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
    ) -> BoxFuture<'a, Result<ArchiveStockSummary, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // P2-2：只校验本批 `batch_id` 的冷行与对应热行（按主键关联），不按 cutoff 全量。
            let row = sqlx::query(
                r#"
                WITH cold AS (
                  SELECT * FROM archived_stock_movements WHERE batch_id = $1
                ), src AS (
                  SELECT m.id, m.warehouse_id, COALESCE(w.code, '') AS warehouse_code,
                         COALESCE(w.name, '') AS warehouse_name, m.sku_id,
                         COALESCE(s.code, '') AS sku_code, COALESCE(p.name, '') AS product_name,
                         m.kind, m.qty_delta, m.reserved_delta, m.unit_cost, m.amount_delta,
                         m.ref_type, m.ref_id, m.ref_no, m.reason, m.created_at
                    FROM stock_movements m
                    JOIN cold a ON a.movement_id = m.id
                    LEFT JOIN warehouses w ON w.id = m.warehouse_id
                    LEFT JOIN skus s ON s.id = m.sku_id
                    LEFT JOIN products p ON p.id = s.product_id
                )
                SELECT
                  (SELECT count(*) FROM src)::bigint AS source_count,
                  (SELECT count(*)
                     FROM archived_stock_movements a JOIN src s ON s.id = a.movement_id
                    WHERE a.batch_id = $1
                      AND a.warehouse_id = s.warehouse_id
                      AND a.warehouse_code = s.warehouse_code
                      AND a.warehouse_name = s.warehouse_name
                      AND a.sku_id = s.sku_id
                      AND a.sku_code = s.sku_code
                      AND a.product_name = s.product_name
                      AND a.kind = s.kind
                      AND a.qty_delta = s.qty_delta
                      AND a.reserved_delta = s.reserved_delta
                      AND a.unit_cost IS NOT DISTINCT FROM s.unit_cost
                      AND a.amount_delta IS NOT DISTINCT FROM s.amount_delta
                      AND a.ref_type IS NOT DISTINCT FROM s.ref_type
                      AND a.ref_id IS NOT DISTINCT FROM s.ref_id
                      AND a.ref_no IS NOT DISTINCT FROM s.ref_no
                      AND a.reason IS NOT DISTINCT FROM s.reason
                      AND a.created_at = s.created_at)::bigint AS matched_count,
                  (SELECT count(*) FROM cold)::bigint AS cold_count,
                  (SELECT COALESCE(SUM(s.qty_delta), 0)::bigint FROM src s) AS source_qty,
                  (SELECT COALESCE(SUM(a.qty_delta), 0)::bigint FROM cold a) AS cold_qty,
                  (SELECT COALESCE(SUM(s.amount_delta), 0)::numeric(28,8) FROM src s) AS source_amount,
                  (SELECT COALESCE(SUM(a.amount_delta), 0)::numeric(28,8) FROM cold a) AS cold_amount
                "#,
            )
            .bind(batch_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(ArchiveStockSummary {
                source_count: row.try_get("source_count").map_err(map_sqlx_error)?,
                matched_count: row.try_get("matched_count").map_err(map_sqlx_error)?,
                cold_count: row.try_get("cold_count").map_err(map_sqlx_error)?,
                source_qty: row.try_get("source_qty").map_err(map_sqlx_error)?,
                cold_qty: row.try_get("cold_qty").map_err(map_sqlx_error)?,
                source_amount: row
                    .try_get::<Decimal, _>("source_amount")
                    .map_err(map_sqlx_error)?,
                cold_amount: row
                    .try_get::<Decimal, _>("cold_amount")
                    .map_err(map_sqlx_error)?,
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_archive_stock_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        processing_at: DateTime<Utc>,
        row_count: i64,
        qty_total: i64,
        cost_total: Decimal,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE archive_batches
                    SET status = 'completed', row_count = $3, amount_cent = 0,
                        qty_total = $4, cost_total = $5, error = NULL,
                        finished_at = $6, updated_at = $6
                  WHERE id = $1 AND status = 'running' AND processing_at = $2
                 RETURNING {BATCH_RETURNING}"
            ))
            .bind(batch_id)
            .bind(processing_at)
            .bind(row_count)
            .bind(qty_total)
            .bind(cost_total)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(batch_record).transpose()
        })
    }

    fn fail_archive_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        error: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE archive_batches
                    SET status = 'failed', error = $2, processing_at = NULL,
                        finished_at = $3, updated_at = $3
                  WHERE id = $1 AND status IN ('pending', 'running')
                 RETURNING {BATCH_RETURNING}"
            ))
            .bind(batch_id)
            .bind(error)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(batch_record).transpose()
        })
    }

    fn reclaim_stale_running_archive_batches<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        stale_before: DateTime<Utc>,
        error: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<ArchiveBatchRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "UPDATE archive_batches
                    SET status = 'failed', error = $2, processing_at = NULL,
                        finished_at = $3, updated_at = $3
                  WHERE status = 'running' AND processing_at < $1
                 RETURNING {BATCH_RETURNING}"
            ))
            .bind(stale_before)
            .bind(error)
            .bind(now)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(batch_record).collect()
        })
    }

    fn list_archived_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ArchivedOrderFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ArchivedOrderRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM archived_orders
                  WHERE placed_at >= $1 AND placed_at < $2
                    AND ($3::bigint IS NULL OR warehouse_id = $3)",
            )
            .bind(filter.placed_from)
            .bind(filter.placed_before)
            .bind(filter.warehouse_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                "SELECT order_id, order_no, customer_id, customer_name, salesperson_id,
                        warehouse_id, warehouse_code, warehouse_name, status, payment_method,
                        goods_amount_cent, discount_cent, payable_cent, paid_cent, collected_cent,
                        refunded_cent, placed_at, closed_reason, batch_id, archived_at
                   FROM archived_orders
                  WHERE placed_at >= $1 AND placed_at < $2
                    AND ($3::bigint IS NULL OR warehouse_id = $3)
                  ORDER BY placed_at DESC, order_id DESC
                  LIMIT $4 OFFSET $5",
            )
            .bind(filter.placed_from)
            .bind(filter.placed_before)
            .bind(filter.warehouse_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(archived_order_row)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn list_archived_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ArchivedStockFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ArchivedStockRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM archived_stock_movements
                  WHERE created_at >= $1 AND created_at < $2
                    AND ($3::bigint IS NULL OR warehouse_id = $3)
                    AND ($4::bigint IS NULL OR sku_id = $4)",
            )
            .bind(filter.created_from)
            .bind(filter.created_before)
            .bind(filter.warehouse_id)
            .bind(filter.sku_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                "SELECT movement_id, warehouse_id, warehouse_code, warehouse_name, sku_id, sku_code,
                        product_name, kind, qty_delta, reserved_delta, unit_cost, amount_delta,
                        ref_type, ref_id, ref_no, reason, created_at, batch_id, archived_at
                   FROM archived_stock_movements
                  WHERE created_at >= $1 AND created_at < $2
                    AND ($3::bigint IS NULL OR warehouse_id = $3)
                    AND ($4::bigint IS NULL OR sku_id = $4)
                  ORDER BY created_at DESC, movement_id DESC
                  LIMIT $5 OFFSET $6",
            )
            .bind(filter.created_from)
            .bind(filter.created_before)
            .bind(filter.warehouse_id)
            .bind(filter.sku_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(archived_stock_row)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }
}

fn batch_record(row: &sqlx::postgres::PgRow) -> Result<ArchiveBatchRecord, AppError> {
    Ok(ArchiveBatchRecord {
        batch_id: row.try_get("id").map_err(map_sqlx_error)?,
        batch_no: row.try_get("batch_no").map_err(map_sqlx_error)?,
        archive_type: row.try_get("archive_type").map_err(map_sqlx_error)?,
        retention_months: row.try_get("retention_months").map_err(map_sqlx_error)?,
        cutoff_at: row.try_get("cutoff_at").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        row_count: row.try_get("row_count").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        qty_total: row.try_get("qty_total").map_err(map_sqlx_error)?,
        cost_total: row.try_get("cost_total").map_err(map_sqlx_error)?,
        error: row.try_get("error").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        started_at: row.try_get("started_at").map_err(map_sqlx_error)?,
        processing_at: row.try_get("processing_at").map_err(map_sqlx_error)?,
        finished_at: row.try_get("finished_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

fn archived_order_row(row: &sqlx::postgres::PgRow) -> Result<ArchivedOrderRow, AppError> {
    Ok(ArchivedOrderRow {
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_id: row.try_get("customer_id").map_err(map_sqlx_error)?,
        customer_name: row.try_get("customer_name").map_err(map_sqlx_error)?,
        salesperson_id: row.try_get("salesperson_id").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        warehouse_code: row.try_get("warehouse_code").map_err(map_sqlx_error)?,
        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        payment_method: row.try_get("payment_method").map_err(map_sqlx_error)?,
        goods_amount_cent: row.try_get("goods_amount_cent").map_err(map_sqlx_error)?,
        discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
        payable_cent: row.try_get("payable_cent").map_err(map_sqlx_error)?,
        paid_cent: row.try_get("paid_cent").map_err(map_sqlx_error)?,
        collected_cent: row.try_get("collected_cent").map_err(map_sqlx_error)?,
        refunded_cent: row.try_get("refunded_cent").map_err(map_sqlx_error)?,
        placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
        closed_reason: row.try_get("closed_reason").map_err(map_sqlx_error)?,
        batch_id: row.try_get("batch_id").map_err(map_sqlx_error)?,
        archived_at: row.try_get("archived_at").map_err(map_sqlx_error)?,
    })
}

fn archived_stock_row(row: &sqlx::postgres::PgRow) -> Result<ArchivedStockRow, AppError> {
    Ok(ArchivedStockRow {
        movement_id: row.try_get("movement_id").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        warehouse_code: row.try_get("warehouse_code").map_err(map_sqlx_error)?,
        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        sku_code: row.try_get("sku_code").map_err(map_sqlx_error)?,
        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
        kind: row.try_get("kind").map_err(map_sqlx_error)?,
        qty_delta: row.try_get("qty_delta").map_err(map_sqlx_error)?,
        reserved_delta: row.try_get("reserved_delta").map_err(map_sqlx_error)?,
        unit_cost: row.try_get("unit_cost").map_err(map_sqlx_error)?,
        amount_delta: row.try_get("amount_delta").map_err(map_sqlx_error)?,
        ref_type: row.try_get("ref_type").map_err(map_sqlx_error)?,
        ref_id: row.try_get("ref_id").map_err(map_sqlx_error)?,
        ref_no: row.try_get("ref_no").map_err(map_sqlx_error)?,
        reason: row.try_get("reason").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        batch_id: row.try_get("batch_id").map_err(map_sqlx_error)?,
        archived_at: row.try_get("archived_at").map_err(map_sqlx_error)?,
    })
}
