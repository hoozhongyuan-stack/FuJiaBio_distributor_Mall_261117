//! 报表/导出仓库（PostgreSQL）：日订单/日库存重建与查询、快照追加、导出任务认领与状态机（M5-04）。

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FieldError, TransactionHandle};

use b2b_modules::report::{
    DailyOrderRow, DailyStockRow, ExportJobFilter, ExportJobRecord, NewExportJob,
    NewReportSnapshot, ReportFilter, ReportRepository, ReportSnapshotRecord, SnapshotFilter,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 报表/导出仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgReports;

const EXPORT_SELECT: &str = "SELECT id, job_no, export_type, filters, cost_visible, status, file_id, \
    row_count, error, attempts, created_by, started_at, finished_at, created_at, updated_at \
    FROM export_jobs";

impl ReportRepository for PgReports {
    fn rebuild_daily_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        date_from: NaiveDate,
        date_to: NaiveDate,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("DELETE FROM report_daily_orders WHERE business_date BETWEEN $1 AND $2")
                .bind(date_from)
                .bind(date_to)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let affected = sqlx::query(
                r#"
                WITH order_days AS (
                  SELECT (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date AS business_date,
                         o.warehouse_id,
                         count(*)::bigint AS order_count,
                         COALESCE(SUM(o.goods_amount_cent), 0)::bigint AS gross_amount_cent,
                         COALESCE(SUM(o.discount_cent), 0)::bigint AS discount_cent,
                         COALESCE(SUM(o.paid_cent + o.collected_cent - o.refunded_cent), 0)::bigint AS net_received_cent,
                         COALESCE(SUM(o.refunded_cent), 0)::bigint AS refund_cent
                    FROM orders o
                   WHERE o.status <> 'cancelled'
                     AND (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date BETWEEN $1 AND $2
                   GROUP BY 1, 2
                ),
                sale_out AS (
                  SELECT (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date AS business_date,
                         o.warehouse_id,
                         COALESCE(SUM(ob.total_cost), 0)::numeric(28,8) AS cost
                    FROM outbounds ob
                    JOIN orders o ON o.id = ob.order_id
                   WHERE ob.kind = 'sale' AND ob.status = 'confirmed'
                     AND (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date BETWEEN $1 AND $2
                   GROUP BY 1, 2
                ),
                restock AS (
                  SELECT (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date AS business_date,
                         o.warehouse_id,
                         COALESCE(SUM(asi.restock_value), 0)::numeric(28,8) AS cost
                    FROM after_sale_items asi
                    JOIN after_sales a ON a.id = asi.after_sale_id
                    JOIN orders o ON o.id = a.order_id
                   WHERE a.status IN ('refunded', 'closed') AND asi.restock_qty > 0
                     AND (o.placed_at AT TIME ZONE 'Asia/Shanghai')::date BETWEEN $1 AND $2
                   GROUP BY 1, 2
                ),
                computed AS (
                  SELECT od.business_date, od.warehouse_id, od.order_count,
                         od.gross_amount_cent, od.discount_cent, od.net_received_cent, od.refund_cent,
                         GREATEST(COALESCE(so.cost, 0) - COALESCE(rs.cost, 0), 0)::numeric(28,8) AS sale_cost,
                         (od.net_received_cent::numeric / 100
                           - GREATEST(COALESCE(so.cost, 0) - COALESCE(rs.cost, 0), 0))::numeric(28,8) AS gross_profit
                    FROM order_days od
                    LEFT JOIN sale_out so
                      ON so.business_date = od.business_date AND so.warehouse_id = od.warehouse_id
                    LEFT JOIN restock rs
                      ON rs.business_date = od.business_date AND rs.warehouse_id = od.warehouse_id
                )
                INSERT INTO report_daily_orders
                  (business_date, warehouse_id, order_count, gross_amount_cent, discount_cent,
                   net_received_cent, refund_cent, sale_cost, gross_profit, rebuilt_at)
                SELECT business_date, warehouse_id, order_count, gross_amount_cent, discount_cent,
                       net_received_cent, refund_cent, sale_cost, gross_profit, $3
                  FROM computed
                ON CONFLICT (business_date, warehouse_id) DO UPDATE SET
                  order_count = EXCLUDED.order_count,
                  gross_amount_cent = EXCLUDED.gross_amount_cent,
                  discount_cent = EXCLUDED.discount_cent,
                  net_received_cent = EXCLUDED.net_received_cent,
                  refund_cent = EXCLUDED.refund_cent,
                  sale_cost = EXCLUDED.sale_cost,
                  gross_profit = EXCLUDED.gross_profit,
                  rebuilt_at = EXCLUDED.rebuilt_at
                "#,
            )
            .bind(date_from)
            .bind(date_to)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn rebuild_daily_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        date_from: NaiveDate,
        date_to: NaiveDate,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("DELETE FROM report_daily_stock WHERE business_date BETWEEN $1 AND $2")
                .bind(date_from)
                .bind(date_to)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let affected = sqlx::query(
                r#"
                WITH mv AS (
                  SELECT (m.created_at AT TIME ZONE 'Asia/Shanghai')::date AS business_date,
                         m.warehouse_id,
                         GREATEST(m.qty_delta, 0)::bigint AS in_qty,
                         GREATEST(-m.qty_delta, 0)::bigint AS out_qty,
                         m.qty_delta::bigint AS net_qty,
                         COALESCE(m.amount_delta, COALESCE(m.unit_cost, 0) * m.qty_delta)
                           ::numeric(28,8) AS value_delta
                    FROM stock_movements m
                   WHERE m.qty_delta <> 0
                ),
                daily AS (
                  SELECT business_date, warehouse_id,
                         SUM(in_qty)::bigint AS in_qty,
                         SUM(out_qty)::bigint AS out_qty,
                         SUM(net_qty)::bigint AS net_qty,
                         SUM(value_delta)::numeric(28,8) AS value_delta
                    FROM mv
                   GROUP BY 1, 2
                ),
                cum AS (
                  SELECT business_date, warehouse_id, in_qty, out_qty, net_qty,
                         SUM(net_qty) OVER (
                           PARTITION BY warehouse_id ORDER BY business_date
                         )::bigint AS closing_qty,
                         SUM(value_delta) OVER (
                           PARTITION BY warehouse_id ORDER BY business_date
                         )::numeric(28,8) AS closing_cost_value
                    FROM daily
                )
                INSERT INTO report_daily_stock
                  (business_date, warehouse_id, in_qty, out_qty, net_qty, closing_qty,
                   closing_cost_value, rebuilt_at)
                SELECT business_date, warehouse_id, in_qty, out_qty, net_qty, closing_qty,
                       GREATEST(closing_cost_value, 0)::numeric(28,8), $3
                  FROM cum
                 WHERE business_date BETWEEN $1 AND $2
                ON CONFLICT (business_date, warehouse_id) DO UPDATE SET
                  in_qty = EXCLUDED.in_qty,
                  out_qty = EXCLUDED.out_qty,
                  net_qty = EXCLUDED.net_qty,
                  closing_qty = EXCLUDED.closing_qty,
                  closing_cost_value = EXCLUDED.closing_cost_value,
                  rebuilt_at = EXCLUDED.rebuilt_at
                "#,
            )
            .bind(date_from)
            .bind(date_to)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn list_daily_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ReportFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<DailyOrderRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM report_daily_orders r
                  WHERE ($1::date IS NULL OR r.business_date >= $1)
                    AND ($2::date IS NULL OR r.business_date <= $2)
                    AND ($3::bigint IS NULL OR r.warehouse_id = $3)",
            )
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.warehouse_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                r#"
                SELECT r.business_date, r.warehouse_id, w.code AS warehouse_code, w.name AS warehouse_name,
                       r.order_count, r.gross_amount_cent, r.discount_cent, r.net_received_cent,
                       r.refund_cent, r.sale_cost, r.gross_profit, r.rebuilt_at
                  FROM report_daily_orders r
                  JOIN warehouses w ON w.id = r.warehouse_id
                 WHERE ($1::date IS NULL OR r.business_date >= $1)
                   AND ($2::date IS NULL OR r.business_date <= $2)
                   AND ($3::bigint IS NULL OR r.warehouse_id = $3)
                 ORDER BY r.business_date DESC, r.warehouse_id ASC
                 LIMIT $4 OFFSET $5
                "#,
            )
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.warehouse_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows.iter().map(order_row).collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn list_daily_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ReportFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<DailyStockRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM report_daily_stock r
                  WHERE ($1::date IS NULL OR r.business_date >= $1)
                    AND ($2::date IS NULL OR r.business_date <= $2)
                    AND ($3::bigint IS NULL OR r.warehouse_id = $3)",
            )
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.warehouse_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                r#"
                SELECT r.business_date, r.warehouse_id, w.code AS warehouse_code, w.name AS warehouse_name,
                       r.in_qty, r.out_qty, r.net_qty, r.closing_qty, r.closing_cost_value, r.rebuilt_at
                  FROM report_daily_stock r
                  JOIN warehouses w ON w.id = r.warehouse_id
                 WHERE ($1::date IS NULL OR r.business_date >= $1)
                   AND ($2::date IS NULL OR r.business_date <= $2)
                   AND ($3::bigint IS NULL OR r.warehouse_id = $3)
                 ORDER BY r.business_date DESC, r.warehouse_id ASC
                 LIMIT $4 OFFSET $5
                "#,
            )
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.warehouse_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows.iter().map(stock_row).collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn has_snapshot_overlap<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        report_type: &'a str,
        period_start: NaiveDate,
        period_end: NaiveDate,
        warehouse_id: Option<i64>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // R3：按报表类型串行化「重叠检查 + 快照确认/区间重建」（事务级咨询锁，到提交释放；
            // 防止不同但重叠期间并发确认绕过唯一索引造成已确认期间被叠加）。
            lock_report_snapshots(tx, report_type).await?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                   SELECT 1 FROM report_snapshots
                    WHERE report_type = $1 AND period_start <= $3 AND period_end >= $2
                      AND warehouse_id IS NOT DISTINCT FROM $4
                 )",
            )
            .bind(report_type)
            .bind(period_start)
            .bind(period_end)
            .bind(warehouse_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn has_any_snapshot_overlap<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        report_type: &'a str,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            lock_report_snapshots(tx, report_type).await?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                   SELECT 1 FROM report_snapshots
                    WHERE report_type = $1 AND period_start <= $3 AND period_end >= $2
                 )",
            )
            .bind(report_type)
            .bind(period_start)
            .bind(period_end)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn insert_snapshot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        snapshot: &'a NewReportSnapshot,
    ) -> BoxFuture<'a, Result<ReportSnapshotRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result = sqlx::query(
                r#"
                INSERT INTO report_snapshots
                  (report_type, period_start, period_end, warehouse_id, row_count,
                   total_net_received_cent, total_sale_cost, total_gross_profit, payload,
                   confirmed_by, created_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                RETURNING id, report_type, period_start, period_end, warehouse_id, row_count,
                          total_net_received_cent, total_sale_cost, total_gross_profit,
                          payload, confirmed_by, created_at
                "#,
            )
            .bind(&snapshot.report_type)
            .bind(snapshot.period_start)
            .bind(snapshot.period_end)
            .bind(snapshot.warehouse_id)
            .bind(snapshot.row_count)
            .bind(snapshot.total_net_received_cent)
            .bind(snapshot.total_sale_cost)
            .bind(snapshot.total_gross_profit)
            .bind(&snapshot.payload)
            .bind(snapshot.confirmed_by)
            .bind(snapshot.now)
            .fetch_one(&mut **tx)
            .await;
            match result {
                Ok(row) => snapshot_record(&row),
                Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
                    // 并发确认同一期间：唯一索引冲突统一映射 409 平铺。
                    Err(AppError::StateConflict {
                        current_status: "confirmed".to_owned(),
                        allowed_actions: Vec::new(),
                    })
                }
                Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23503") => {
                    // 快照的仓库外键（report_snapshots.warehouse_id）不存在：统一 422 字段定位，不落 500。
                    Err(AppError::Validation(vec![FieldError::new(
                        "warehouse_id",
                        "仓库不存在",
                    )]))
                }
                Err(err) => Err(map_sqlx_error(err)),
            }
        })
    }

    fn list_snapshots<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SnapshotFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ReportSnapshotRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM report_snapshots
                  WHERE ($1::text IS NULL OR report_type = $1)
                    AND ($2::date IS NULL OR period_end >= $2)
                    AND ($3::date IS NULL OR period_start <= $3)",
            )
            .bind(filter.report_type.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                "SELECT id, report_type, period_start, period_end, warehouse_id, row_count,
                        total_net_received_cent, total_sale_cost, total_gross_profit,
                        payload, confirmed_by, created_at
                   FROM report_snapshots
                  WHERE ($1::text IS NULL OR report_type = $1)
                    AND ($2::date IS NULL OR period_end >= $2)
                    AND ($3::date IS NULL OR period_start <= $3)
                  ORDER BY id DESC LIMIT $4 OFFSET $5",
            )
            .bind(filter.report_type.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(snapshot_record)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn insert_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job: &'a NewExportJob,
    ) -> BoxFuture<'a, Result<ExportJobRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "INSERT INTO export_jobs
                   (job_no, export_type, filters, cost_visible, created_by, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $6)
                 RETURNING id, job_no, export_type, filters, cost_visible, status, file_id,
                           row_count, error, attempts, created_by, started_at, finished_at,
                           created_at, updated_at",
            )
            .bind(&job.job_no)
            .bind(&job.export_type)
            .bind(&job.filters)
            .bind(job.cost_visible)
            .bind(job.created_by)
            .bind(job.now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            export_job(&row)
        })
    }

    fn find_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{EXPORT_SELECT} WHERE job_no = $1"))
                .bind(job_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(export_job).transpose()
        })
    }

    fn claim_next_pending_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        now: DateTime<Utc>,
        max_attempts: i32,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "UPDATE export_jobs
                    SET status = 'running', attempts = attempts + 1, started_at = $1,
                        processing_at = $1, updated_at = $1
                  WHERE id = (
                    SELECT id FROM export_jobs
                     WHERE status = 'pending' AND attempts < $2
                     ORDER BY id
                     LIMIT 1
                     FOR UPDATE SKIP LOCKED
                  )
                 RETURNING id, job_no, export_type, filters, cost_visible, status, file_id,
                           row_count, error, attempts, created_by, started_at, finished_at,
                           created_at, updated_at",
            )
            .bind(now)
            .bind(max_attempts)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(export_job).transpose()
        })
    }

    fn reclaim_next_stale_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        stale_before: DateTime<Utc>,
        max_attempts: i32,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let fail_error = format!("处理超时且达到最大尝试次数（上限 {max_attempts} 次）");
            let row = sqlx::query(
                "UPDATE export_jobs
                    SET status = CASE WHEN attempts >= $2 THEN 'failed' ELSE 'pending' END,
                        error = CASE WHEN attempts >= $2 THEN $4 ELSE NULL END,
                        finished_at = CASE WHEN attempts >= $2 THEN $3 ELSE NULL END,
                        processing_at = NULL,
                        updated_at = $3
                  WHERE id = (
                    SELECT id FROM export_jobs
                     WHERE status = 'running'
                       AND COALESCE(processing_at, updated_at) < $1
                     ORDER BY id
                     LIMIT 1
                     FOR UPDATE SKIP LOCKED
                  )
                 RETURNING id, job_no, export_type, filters, cost_visible, status, file_id,
                           row_count, error, attempts, created_by, started_at, finished_at,
                           created_at, updated_at",
            )
            .bind(stale_before)
            .bind(max_attempts)
            .bind(now)
            .bind(&fail_error)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(export_job).transpose()
        })
    }

    fn complete_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_no: &'a str,
        file_id: i64,
        row_count: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "UPDATE export_jobs
                    SET status = 'succeeded', file_id = $2, row_count = $3, error = NULL,
                        finished_at = $4, processing_at = NULL, updated_at = $4
                  WHERE job_no = $1 AND status = 'running'
                 RETURNING id, job_no, export_type, filters, cost_visible, status, file_id,
                           row_count, error, attempts, created_by, started_at, finished_at,
                           created_at, updated_at",
            )
            .bind(job_no)
            .bind(file_id)
            .bind(row_count)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(export_job).transpose()
        })
    }

    fn fail_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_no: &'a str,
        error: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "UPDATE export_jobs
                    SET status = 'failed', error = $2, finished_at = $3, processing_at = NULL,
                        updated_at = $3
                  WHERE job_no = $1 AND status IN ('pending', 'running')
                 RETURNING id, job_no, export_type, filters, cost_visible, status, file_id,
                           row_count, error, attempts, created_by, started_at, finished_at,
                           created_at, updated_at",
            )
            .bind(job_no)
            .bind(error)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(export_job).transpose()
        })
    }

    fn requeue_failed_export_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        job_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "UPDATE export_jobs
                    SET status = 'pending', error = NULL, finished_at = NULL, processing_at = NULL,
                        updated_at = $2
                  WHERE job_no = $1 AND status = 'failed'
                 RETURNING id, job_no, export_type, filters, cost_visible, status, file_id,
                           row_count, error, attempts, created_by, started_at, finished_at,
                           created_at, updated_at",
            )
            .bind(job_no)
            .bind(now)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(export_job).transpose()
        })
    }

    fn list_export_jobs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ExportJobFilter,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ExportJobRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM export_jobs
                  WHERE ($1::text IS NULL OR export_type = $1)
                    AND ($2::text IS NULL OR status = $2)
                    AND ($3::bigint IS NULL OR created_by = $3)",
            )
            .bind(filter.export_type.as_deref())
            .bind(filter.status.as_deref())
            .bind(filter.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "{EXPORT_SELECT}
                  WHERE ($1::text IS NULL OR export_type = $1)
                    AND ($2::text IS NULL OR status = $2)
                    AND ($3::bigint IS NULL OR created_by = $3)
                  ORDER BY id DESC LIMIT $4 OFFSET $5"
            ))
            .bind(filter.export_type.as_deref())
            .bind(filter.status.as_deref())
            .bind(filter.created_by)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows.iter().map(export_job).collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }
}

async fn lock_report_snapshots(
    conn: &mut sqlx::PgConnection,
    report_type: &str,
) -> Result<(), AppError> {
    sqlx::query("SELECT pg_advisory_xact_lock(1295331380, hashtext($1))")
        .bind(report_type)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

fn order_row(row: &sqlx::postgres::PgRow) -> Result<DailyOrderRow, AppError> {
    Ok(DailyOrderRow {
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        warehouse_code: row.try_get("warehouse_code").map_err(map_sqlx_error)?,
        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
        order_count: row.try_get("order_count").map_err(map_sqlx_error)?,
        gross_amount_cent: row.try_get("gross_amount_cent").map_err(map_sqlx_error)?,
        discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
        net_received_cent: row.try_get("net_received_cent").map_err(map_sqlx_error)?,
        refund_cent: row.try_get("refund_cent").map_err(map_sqlx_error)?,
        sale_cost: row
            .try_get::<Decimal, _>("sale_cost")
            .map_err(map_sqlx_error)?,
        gross_profit: row
            .try_get::<Decimal, _>("gross_profit")
            .map_err(map_sqlx_error)?,
        rebuilt_at: row.try_get("rebuilt_at").map_err(map_sqlx_error)?,
    })
}

fn stock_row(row: &sqlx::postgres::PgRow) -> Result<DailyStockRow, AppError> {
    Ok(DailyStockRow {
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        warehouse_code: row.try_get("warehouse_code").map_err(map_sqlx_error)?,
        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
        in_qty: row.try_get("in_qty").map_err(map_sqlx_error)?,
        out_qty: row.try_get("out_qty").map_err(map_sqlx_error)?,
        net_qty: row.try_get("net_qty").map_err(map_sqlx_error)?,
        closing_qty: row.try_get("closing_qty").map_err(map_sqlx_error)?,
        closing_cost_value: row
            .try_get::<Decimal, _>("closing_cost_value")
            .map_err(map_sqlx_error)?,
        rebuilt_at: row.try_get("rebuilt_at").map_err(map_sqlx_error)?,
    })
}

fn snapshot_record(row: &sqlx::postgres::PgRow) -> Result<ReportSnapshotRecord, AppError> {
    Ok(ReportSnapshotRecord {
        snapshot_id: row.try_get("id").map_err(map_sqlx_error)?,
        report_type: row.try_get("report_type").map_err(map_sqlx_error)?,
        period_start: row.try_get("period_start").map_err(map_sqlx_error)?,
        period_end: row.try_get("period_end").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        row_count: row.try_get("row_count").map_err(map_sqlx_error)?,
        total_net_received_cent: row
            .try_get("total_net_received_cent")
            .map_err(map_sqlx_error)?,
        total_sale_cost: row
            .try_get::<Decimal, _>("total_sale_cost")
            .map_err(map_sqlx_error)?,
        total_gross_profit: row
            .try_get::<Decimal, _>("total_gross_profit")
            .map_err(map_sqlx_error)?,
        payload: row.try_get("payload").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

fn export_job(row: &sqlx::postgres::PgRow) -> Result<ExportJobRecord, AppError> {
    Ok(ExportJobRecord {
        job_id: row.try_get("id").map_err(map_sqlx_error)?,
        job_no: row.try_get("job_no").map_err(map_sqlx_error)?,
        export_type: row.try_get("export_type").map_err(map_sqlx_error)?,
        filters: row.try_get("filters").map_err(map_sqlx_error)?,
        cost_visible: row.try_get("cost_visible").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        file_id: row.try_get("file_id").map_err(map_sqlx_error)?,
        row_count: row.try_get("row_count").map_err(map_sqlx_error)?,
        error: row.try_get("error").map_err(map_sqlx_error)?,
        attempts: row.try_get("attempts").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        started_at: row.try_get("started_at").map_err(map_sqlx_error)?,
        finished_at: row.try_get("finished_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}
