//! 库存作业仓库（PostgreSQL）：盘点 / 缺货工单 / 调拨 / 差异核销 / 损耗指标。
//!
//! 表名与 SQL 只允许出现在本层（AGENTS.md R1/R2）；库存过账由 `PgReservations` 承担，
//! 报损 / 其他出库单由 `PgOutbounds` 承担，本仓库不触碰 `stock_balances` /
//! `stock_movements` / `outbounds` / `outbound_items`。
//!
//! 锁序（AGENTS.md R3 / M4-08）：单据头（`FOR UPDATE`）→ 明细（`id` 升序）→
//! 预留行（`order_id`、`id` 升序）→ 库存行（`sku_id` 升序）→ 流水。

use std::collections::HashMap;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_modules::{
    CountEntry, InTransitFilter, InTransitRow, LossSummaryFilter, LossSummaryRow,
    NewShortageTicket, NewStockCount, NewStockCountItem, NewStockDocLog, NewTransfer,
    NewTransferItem, NewTransferVariance, ShortageTicketFilter, StockCountFilter,
    StockCountItemRecord, StockCountRecord, StockOpsRepository, StockShortageTicketRecord,
    TransferFilter, TransferItemRecord, TransferRecord, TransferVarianceRecord,
};

use crate::pg::{downcast_tx, map_sqlx_error};

type PgTx = sqlx::Transaction<'static, sqlx::Postgres>;

/// 在途超期天数（U176：超 15 天标记 `overdue`）。
const OVERDUE_DAYS: i32 = 15;

/// 库存作业仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgStockOps;

const COUNT_COLUMNS: &str = r#"
c.id, c.count_no, c.warehouse_id, c.scope, c.scope_ref, c.status, c.remark, c.operator_id,
c.snapshot_at, c.started_at, c.confirmed_at
"#;

const COUNT_ITEM_COLUMNS: &str = r#"
id, count_id, sku_id, book_qty, reserved_qty_snapshot, counted_qty, unit_cost, reason,
disposition, disposition_warehouse_id, disposition_ref
"#;

const TICKET_COLUMNS: &str = r#"
id, count_id, count_item_id, order_id, order_item_id, warehouse_id, sku_id, shortage_qty,
status, handler_id, result, resolved_at, created_at
"#;

const TRANSFER_COLUMNS: &str = r#"
t.id, t.transfer_no, t.from_warehouse_id, t.to_warehouse_id, t.business_date, t.status,
t.operator_id, t.remark, t.source_transfer_id, s.transfer_no AS source_transfer_no,
t.out_confirmed_at, t.received_at, t.variance_closed_at
"#;

const TRANSFER_ITEM_COLUMNS: &str = r#"
id, transfer_id, sku_id, qty, unit_cost, amount, qty_received, qty_variance, received_amount
"#;

fn map_count_item(row: &sqlx::postgres::PgRow) -> Result<StockCountItemRecord, AppError> {
    Ok(StockCountItemRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        book_qty: row.try_get("book_qty").map_err(map_sqlx_error)?,
        reserved_qty_snapshot: row
            .try_get("reserved_qty_snapshot")
            .map_err(map_sqlx_error)?,
        counted_qty: row.try_get("counted_qty").map_err(map_sqlx_error)?,
        unit_cost: row.try_get("unit_cost").map_err(map_sqlx_error)?,
        reason: row.try_get("reason").map_err(map_sqlx_error)?,
        disposition: row.try_get("disposition").map_err(map_sqlx_error)?,
        disposition_warehouse_id: row
            .try_get("disposition_warehouse_id")
            .map_err(map_sqlx_error)?,
        disposition_ref: row.try_get("disposition_ref").map_err(map_sqlx_error)?,
    })
}

fn map_count(row: &sqlx::postgres::PgRow) -> Result<StockCountRecord, AppError> {
    Ok(StockCountRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        count_no: row.try_get("count_no").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        scope: row.try_get("scope").map_err(map_sqlx_error)?,
        scope_ref: row.try_get("scope_ref").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        operator_id: row.try_get("operator_id").map_err(map_sqlx_error)?,
        snapshot_at: row.try_get("snapshot_at").map_err(map_sqlx_error)?,
        started_at: row.try_get("started_at").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}

fn map_ticket(row: &sqlx::postgres::PgRow) -> Result<StockShortageTicketRecord, AppError> {
    Ok(StockShortageTicketRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        count_id: row.try_get("count_id").map_err(map_sqlx_error)?,
        count_item_id: row.try_get("count_item_id").map_err(map_sqlx_error)?,
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        shortage_qty: row.try_get("shortage_qty").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        handler_id: row.try_get("handler_id").map_err(map_sqlx_error)?,
        result: row.try_get("result").map_err(map_sqlx_error)?,
        resolved_at: row.try_get("resolved_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

fn map_transfer_item(row: &sqlx::postgres::PgRow) -> Result<TransferItemRecord, AppError> {
    Ok(TransferItemRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        qty: row.try_get("qty").map_err(map_sqlx_error)?,
        unit_cost: row.try_get("unit_cost").map_err(map_sqlx_error)?,
        amount: row.try_get("amount").map_err(map_sqlx_error)?,
        qty_received: row.try_get("qty_received").map_err(map_sqlx_error)?,
        qty_variance: row.try_get("qty_variance").map_err(map_sqlx_error)?,
        received_amount: row.try_get("received_amount").map_err(map_sqlx_error)?,
    })
}

fn map_transfer(row: &sqlx::postgres::PgRow) -> Result<TransferRecord, AppError> {
    Ok(TransferRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        transfer_no: row.try_get("transfer_no").map_err(map_sqlx_error)?,
        from_warehouse_id: row.try_get("from_warehouse_id").map_err(map_sqlx_error)?,
        to_warehouse_id: row.try_get("to_warehouse_id").map_err(map_sqlx_error)?,
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        operator_id: row.try_get("operator_id").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        source_transfer_no: row.try_get("source_transfer_no").map_err(map_sqlx_error)?,
        out_confirmed_at: row.try_get("out_confirmed_at").map_err(map_sqlx_error)?,
        received_at: row.try_get("received_at").map_err(map_sqlx_error)?,
        variance_closed_at: row.try_get("variance_closed_at").map_err(map_sqlx_error)?,
        items: Vec::new(),
        variances: Vec::new(),
    })
}

async fn load_count_items(
    tx: &mut PgTx,
    count_ids: &[i64],
) -> Result<HashMap<i64, Vec<StockCountItemRecord>>, AppError> {
    let mut grouped: HashMap<i64, Vec<StockCountItemRecord>> = HashMap::new();
    if count_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(&format!(
        "SELECT {COUNT_ITEM_COLUMNS} FROM stock_count_items WHERE count_id = ANY($1) ORDER BY count_id, id"
    ))
    .bind(count_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let count_id: i64 = row.try_get("count_id").map_err(map_sqlx_error)?;
        grouped
            .entry(count_id)
            .or_default()
            .push(map_count_item(row)?);
    }
    Ok(grouped)
}

async fn load_transfer_items(
    tx: &mut PgTx,
    transfer_ids: &[i64],
) -> Result<HashMap<i64, Vec<TransferItemRecord>>, AppError> {
    let mut grouped: HashMap<i64, Vec<TransferItemRecord>> = HashMap::new();
    if transfer_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(&format!(
        "SELECT {TRANSFER_ITEM_COLUMNS} FROM transfer_items WHERE transfer_id = ANY($1) ORDER BY transfer_id, id"
    ))
    .bind(transfer_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let transfer_id: i64 = row.try_get("transfer_id").map_err(map_sqlx_error)?;
        grouped
            .entry(transfer_id)
            .or_default()
            .push(map_transfer_item(row)?);
    }
    Ok(grouped)
}

async fn load_transfer_variances(
    tx: &mut PgTx,
    transfer_ids: &[i64],
) -> Result<HashMap<i64, Vec<TransferVarianceRecord>>, AppError> {
    let mut grouped: HashMap<i64, Vec<TransferVarianceRecord>> = HashMap::new();
    if transfer_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        r#"
        SELECT v.transfer_id, v.id, v.kind, i.sku_id, v.qty, v.amount, v.reason,
               o.outbound_no, rt.transfer_no AS reverse_transfer_no, v.created_at
          FROM transfer_variances v
          JOIN transfer_items i ON i.id = v.transfer_item_id
          LEFT JOIN outbounds o
                 ON o.source_type = 'transfer_variance' AND o.source_id = v.id
          LEFT JOIN transfers rt ON rt.id = v.reverse_transfer_id
         WHERE v.transfer_id = ANY($1)
         ORDER BY v.transfer_id, v.id
        "#,
    )
    .bind(transfer_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let transfer_id: i64 = row.try_get("transfer_id").map_err(map_sqlx_error)?;
        grouped
            .entry(transfer_id)
            .or_default()
            .push(TransferVarianceRecord {
                id: row.try_get("id").map_err(map_sqlx_error)?,
                kind: row.try_get("kind").map_err(map_sqlx_error)?,
                sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
                amount: row.try_get("amount").map_err(map_sqlx_error)?,
                reason: row.try_get("reason").map_err(map_sqlx_error)?,
                outbound_no: row.try_get("outbound_no").map_err(map_sqlx_error)?,
                reverse_transfer_no: row.try_get("reverse_transfer_no").map_err(map_sqlx_error)?,
                created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
            });
    }
    Ok(grouped)
}

async fn find_count(
    tx: &mut PgTx,
    count_no: &str,
    lock: bool,
) -> Result<Option<StockCountRecord>, AppError> {
    let sql = if lock {
        format!("SELECT {COUNT_COLUMNS} FROM stock_counts c WHERE c.count_no = $1 FOR UPDATE")
    } else {
        format!("SELECT {COUNT_COLUMNS} FROM stock_counts c WHERE c.count_no = $1")
    };
    let row = sqlx::query(&sql)
        .bind(count_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut record = map_count(&row)?;
    let mut grouped = load_count_items(tx, &[record.id]).await?;
    record.items = grouped.remove(&record.id).unwrap_or_default();
    Ok(Some(record))
}

async fn find_transfer(
    tx: &mut PgTx,
    transfer_no: &str,
    lock: bool,
) -> Result<Option<TransferRecord>, AppError> {
    let lock_clause = if lock { " FOR UPDATE OF t" } else { "" };
    let sql = format!(
        "SELECT {TRANSFER_COLUMNS} FROM transfers t \
         LEFT JOIN transfers s ON s.id = t.source_transfer_id \
         WHERE t.transfer_no = $1{lock_clause}"
    );
    let row = sqlx::query(&sql)
        .bind(transfer_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut record = map_transfer(&row)?;
    let mut items = load_transfer_items(tx, &[record.id]).await?;
    record.items = items.remove(&record.id).unwrap_or_default();
    let mut variances = load_transfer_variances(tx, &[record.id]).await?;
    record.variances = variances.remove(&record.id).unwrap_or_default();
    Ok(Some(record))
}

async fn find_ticket(
    tx: &mut PgTx,
    ticket_id: i64,
    lock: bool,
) -> Result<Option<StockShortageTicketRecord>, AppError> {
    let sql = if lock {
        format!("SELECT {TICKET_COLUMNS} FROM stock_shortage_tickets WHERE id = $1 FOR UPDATE")
    } else {
        format!("SELECT {TICKET_COLUMNS} FROM stock_shortage_tickets WHERE id = $1")
    };
    let row = sqlx::query(&sql)
        .bind(ticket_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    row.as_ref().map(map_ticket).transpose()
}

impl StockOpsRepository for PgStockOps {
    // ------------------------------------------------------------ 盘点
    fn list_stock_counts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a StockCountFilter,
    ) -> BoxFuture<'a, Result<(Vec<StockCountRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE ($1::bigint IS NULL OR c.warehouse_id = $1)
               AND ($2::text IS NULL OR c.status = $2)
               AND ($3::timestamptz IS NULL OR c.created_at >= $3)
               AND ($4::timestamptz IS NULL OR c.created_at < $4)
               AND ($5::bigint[] IS NULL OR c.warehouse_id = ANY($5))
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM stock_counts c{where_sql}"))
                    .bind(filter.warehouse_id)
                    .bind(filter.status.as_deref())
                    .bind(filter.created_from)
                    .bind(filter.created_to)
                    .bind(filter.scope_warehouse_ids.as_deref())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {COUNT_COLUMNS} FROM stock_counts c{where_sql} \
                 ORDER BY c.id DESC LIMIT $6 OFFSET $7"
            ))
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.created_from)
            .bind(filter.created_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = rows.iter().map(map_count).collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<i64> = items.iter().map(|record| record.id).collect();
            let mut grouped = load_count_items(tx, &ids).await?;
            for record in &mut items {
                record.items = grouped.remove(&record.id).unwrap_or_default();
            }
            Ok((items, total))
        })
    }

    fn insert_stock_count<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewStockCount<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO stock_counts
                  (count_no, warehouse_id, scope, scope_ref, status, remark, operator_id)
                VALUES ($1, $2, $3, $4, 'draft', $5, $6)
                RETURNING id
                "#,
            )
            .bind(input.count_no)
            .bind(input.warehouse_id)
            .bind(input.scope)
            .bind(input.scope_ref)
            .bind(input.remark)
            .bind(input.operator_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }

    fn find_stock_count_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockCountRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_count(tx, count_no, false).await
        })
    }

    fn lock_stock_count_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockCountRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_count(tx, count_no, true).await
        })
    }

    fn lock_stock_count_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_id: i64,
    ) -> BoxFuture<'a, Result<Vec<StockCountItemRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "SELECT {COUNT_ITEM_COLUMNS} FROM stock_count_items \
                 WHERE count_id = $1 ORDER BY id FOR UPDATE"
            ))
            .bind(count_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_count_item).collect()
        })
    }

    fn replace_count_snapshot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_id: i64,
        items: &'a [NewStockCountItem],
        snapshot_at: DateTime<Utc>,
        started_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE stock_counts
                   SET status = 'counting', snapshot_at = $2, started_at = $3,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('draft','counting','pending_disposition')
                "#,
            )
            .bind(count_id)
            .bind(snapshot_at)
            .bind(started_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Ok(false);
            }

            // 重取快照：整体替换明细（已录实盘与处置一并清空）。
            sqlx::query("DELETE FROM stock_count_items WHERE count_id = $1")
                .bind(count_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            for item in items {
                sqlx::query(
                    r#"
                    INSERT INTO stock_count_items
                      (count_id, sku_id, book_qty, reserved_qty_snapshot)
                    VALUES ($1, $2, $3, $4)
                    "#,
                )
                .bind(count_id)
                .bind(item.sku_id)
                .bind(item.book_qty)
                .bind(item.reserved_qty_snapshot)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(true)
        })
    }

    fn record_count_entries<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_id: i64,
        entries: &'a [CountEntry],
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let mut missing: Vec<i64> = Vec::new();
            for entry in entries {
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_count_items
                       SET counted_qty = $3,
                           reason = $4,
                           unit_cost = COALESCE($5::numeric, unit_cost),
                           disposition = COALESCE($6::text, disposition),
                           disposition_warehouse_id = CASE
                             WHEN $6::text IS NULL THEN disposition_warehouse_id
                             WHEN $6::text = 'transfer' THEN $7::bigint
                             ELSE NULL END,
                           updated_at = now()
                     WHERE count_id = $1 AND sku_id = $2
                    "#,
                )
                .bind(count_id)
                .bind(entry.sku_id)
                .bind(entry.counted_qty)
                .bind(&entry.reason)
                .bind(entry.unit_cost)
                .bind(entry.disposition.as_deref())
                .bind(entry.disposition_warehouse_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() == 0 {
                    missing.push(entry.sku_id);
                }
            }
            Ok(missing)
        })
    }

    fn set_count_item_disposition_ref<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        item_id: i64,
        disposition_ref: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE stock_count_items SET disposition_ref = $2, updated_at = now() WHERE id = $1",
            )
            .bind(item_id)
            .bind(disposition_ref)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn mark_stock_count_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE stock_counts
                   SET status = $3, updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = $2
                "#,
            )
            .bind(count_id)
            .bind(from_status)
            .bind(to_status)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn mark_stock_count_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        count_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE stock_counts
                   SET status = 'confirmed', confirmed_at = $2, updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('counting','pending_disposition')
                "#,
            )
            .bind(count_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    // ------------------------------------------------------------ 缺货工单
    fn list_shortage_tickets<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ShortageTicketFilter,
    ) -> BoxFuture<'a, Result<(Vec<StockShortageTicketRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE ($1::text IS NULL OR status = $1)
               AND ($2::bigint IS NULL OR warehouse_id = $2)
               AND ($3::bigint IS NULL OR order_id = $3)
               AND ($4::bigint[] IS NULL OR warehouse_id = ANY($4))
            "#;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM stock_shortage_tickets{where_sql}"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.warehouse_id)
            .bind(filter.order_id)
            .bind(filter.scope_warehouse_ids.as_deref())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {TICKET_COLUMNS} FROM stock_shortage_tickets{where_sql} \
                 ORDER BY id DESC LIMIT $5 OFFSET $6"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.warehouse_id)
            .bind(filter.order_id)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows.iter().map(map_ticket).collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn insert_shortage_ticket<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewShortageTicket,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO stock_shortage_tickets
                  (count_id, count_item_id, order_id, order_item_id, warehouse_id, sku_id, shortage_qty)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                RETURNING id
                "#,
            )
            .bind(input.count_id)
            .bind(input.count_item_id)
            .bind(input.order_id)
            .bind(input.order_item_id)
            .bind(input.warehouse_id)
            .bind(input.sku_id)
            .bind(input.shortage_qty)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }

    fn find_shortage_ticket<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        ticket_id: i64,
    ) -> BoxFuture<'a, Result<Option<StockShortageTicketRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_ticket(tx, ticket_id, false).await
        })
    }

    fn lock_shortage_ticket<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        ticket_id: i64,
    ) -> BoxFuture<'a, Result<Option<StockShortageTicketRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_ticket(tx, ticket_id, true).await
        })
    }

    fn mark_shortage_ticket_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        ticket_id: i64,
        from_status: &'a str,
        to_status: &'a str,
        handler_id: Option<i64>,
        result: Option<&'a str>,
        resolved_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE stock_shortage_tickets
                   SET status = $3,
                       handler_id = COALESCE($4, handler_id),
                       result = COALESCE($5, result),
                       resolved_at = COALESCE($6, resolved_at),
                       updated_at = now(),
                       version = version + 1
                 WHERE id = $1 AND status = $2
                "#,
            )
            .bind(ticket_id)
            .bind(from_status)
            .bind(to_status)
            .bind(handler_id)
            .bind(result)
            .bind(resolved_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    // ------------------------------------------------------------ 调拨
    fn list_transfers<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a TransferFilter,
    ) -> BoxFuture<'a, Result<(Vec<TransferRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE ($1::bigint IS NULL OR t.from_warehouse_id = $1)
               AND ($2::bigint IS NULL OR t.to_warehouse_id = $2)
               AND ($3::text IS NULL OR t.status = $3)
               AND ($4::date IS NULL OR t.business_date >= $4)
               AND ($5::date IS NULL OR t.business_date <= $5)
               AND ($6::bigint[] IS NULL
                    OR t.from_warehouse_id = ANY($6) OR t.to_warehouse_id = ANY($6))
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM transfers t{where_sql}"))
                    .bind(filter.from_warehouse_id)
                    .bind(filter.to_warehouse_id)
                    .bind(filter.status.as_deref())
                    .bind(filter.date_from)
                    .bind(filter.date_to)
                    .bind(filter.scope_warehouse_ids.as_deref())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {TRANSFER_COLUMNS} FROM transfers t \
                 LEFT JOIN transfers s ON s.id = t.source_transfer_id{where_sql} \
                 ORDER BY t.id DESC LIMIT $7 OFFSET $8"
            ))
            .bind(filter.from_warehouse_id)
            .bind(filter.to_warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(map_transfer)
                .collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<i64> = items.iter().map(|record| record.id).collect();
            let mut grouped_items = load_transfer_items(tx, &ids).await?;
            let mut grouped_variances = load_transfer_variances(tx, &ids).await?;
            for record in &mut items {
                record.items = grouped_items.remove(&record.id).unwrap_or_default();
                record.variances = grouped_variances.remove(&record.id).unwrap_or_default();
            }
            Ok((items, total))
        })
    }

    fn insert_transfer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewTransfer<'a>,
        items: &'a [NewTransferItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let head = sqlx::query(
                r#"
                INSERT INTO transfers
                  (transfer_no, from_warehouse_id, to_warehouse_id, business_date, status,
                   remark, operator_id, source_transfer_id, out_confirmed_at, received_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                RETURNING id
                "#,
            )
            .bind(input.transfer_no)
            .bind(input.from_warehouse_id)
            .bind(input.to_warehouse_id)
            .bind(input.business_date)
            .bind(input.status)
            .bind(input.remark)
            .bind(input.operator_id)
            .bind(input.source_transfer_id)
            .bind(input.out_confirmed_at)
            .bind(input.received_at)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let transfer_id: i64 = head.try_get("id").map_err(map_sqlx_error)?;

            for (index, item) in items.iter().enumerate() {
                sqlx::query(
                    r#"
                    INSERT INTO transfer_items (transfer_id, line_no, sku_id, qty)
                    VALUES ($1, $2, $3, $4)
                    "#,
                )
                .bind(transfer_id)
                .bind(i32::try_from(index + 1).unwrap_or(i32::MAX))
                .bind(item.sku_id)
                .bind(item.qty)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(transfer_id)
        })
    }

    fn find_transfer_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        transfer_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_transfer(tx, transfer_no, false).await
        })
    }

    fn lock_transfer_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        transfer_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_transfer(tx, transfer_no, true).await
        })
    }

    fn lock_transfer_items<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        transfer_id: i64,
    ) -> BoxFuture<'a, Result<Vec<TransferItemRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "SELECT {TRANSFER_ITEM_COLUMNS} FROM transfer_items \
                 WHERE transfer_id = $1 ORDER BY id FOR UPDATE"
            ))
            .bind(transfer_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_transfer_item).collect()
        })
    }

    fn mark_transfer_out_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        transfer_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE transfers
                   SET status = 'in_transit', out_confirmed_at = $2,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(transfer_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn set_transfer_item_cost<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        item_id: i64,
        unit_cost: Decimal,
        amount: Decimal,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("UPDATE transfer_items SET unit_cost = $2, amount = $3 WHERE id = $1")
                .bind(item_id)
                .bind(unit_cost)
                .bind(amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn receive_transfer_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        item_id: i64,
        qty: i64,
        received_amount: Decimal,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 同一明细只允许一次接收（`qty_received = 0` 守卫），剩余在途只能经差异核销关闭。
            let updated = sqlx::query(
                r#"
                UPDATE transfer_items
                   SET qty_received = qty_received + $2,
                       received_amount = received_amount + $3
                 WHERE id = $1 AND qty_received = 0 AND qty - qty_variance >= $2
                "#,
            )
            .bind(item_id)
            .bind(qty)
            .bind(received_amount)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn add_transfer_item_variance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        item_id: i64,
        qty: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE transfer_items
                   SET qty_variance = qty_variance + $2
                 WHERE id = $1 AND qty - qty_received - qty_variance >= $2
                "#,
            )
            .bind(item_id)
            .bind(qty)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn mark_transfer_received<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        transfer_id: i64,
        status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE transfers
                   SET status = $2, received_at = COALESCE(received_at, $3),
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('in_transit','partially_received')
                "#,
            )
            .bind(transfer_id)
            .bind(status)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn mark_transfer_variance_closed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        transfer_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE transfers
                   SET status = 'closed', variance_closed_at = $2,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status IN ('in_transit','partially_received')
                "#,
            )
            .bind(transfer_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }

    fn insert_transfer_variance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewTransferVariance<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO transfer_variances
                  (transfer_id, transfer_item_id, kind, qty, amount, reason,
                   reverse_transfer_id, created_by)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                RETURNING id
                "#,
            )
            .bind(input.transfer_id)
            .bind(input.transfer_item_id)
            .bind(input.kind)
            .bind(input.qty)
            .bind(input.amount)
            .bind(input.reason)
            .bind(input.reverse_transfer_id)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.try_get("id").map_err(map_sqlx_error)
        })
    }

    fn list_in_transit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a InTransitFilter,
    ) -> BoxFuture<'a, Result<(Vec<InTransitRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let base = r#"
                SELECT t.transfer_no, t.from_warehouse_id, t.to_warehouse_id, i.sku_id,
                       (i.qty - i.qty_received - i.qty_variance)::bigint AS in_transit_base,
                       GREATEST(0, FLOOR(EXTRACT(EPOCH FROM ($1::timestamptz - t.out_confirmed_at))
                                        / 86400))::int AS days_in_transit
                  FROM transfers t
                  JOIN transfer_items i ON i.transfer_id = t.id
                 WHERE t.status IN ('in_transit','partially_received')
                   AND (i.qty - i.qty_received - i.qty_variance) > 0
                   AND ($2::bigint IS NULL
                        OR t.from_warehouse_id = $2 OR t.to_warehouse_id = $2)
                   AND ($3::bigint[] IS NULL
                        OR t.from_warehouse_id = ANY($3) OR t.to_warehouse_id = ANY($3))
                "#;
            let where_sql = format!(" WHERE (NOT $4 OR s.days_in_transit > {OVERDUE_DAYS})");
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM ({base}) s{where_sql}"))
                    .bind(filter.now)
                    .bind(filter.warehouse_id)
                    .bind(filter.scope_warehouse_ids.as_deref())
                    .bind(filter.overdue_only)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT * FROM ({base}) s{where_sql} \
                 ORDER BY s.days_in_transit DESC, s.transfer_no, s.sku_id LIMIT $5 OFFSET $6"
            ))
            .bind(filter.now)
            .bind(filter.warehouse_id)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.overdue_only)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    let days: i32 = row.try_get("days_in_transit").map_err(map_sqlx_error)?;
                    Ok(InTransitRow {
                        transfer_no: row.try_get("transfer_no").map_err(map_sqlx_error)?,
                        from_warehouse_id: row
                            .try_get("from_warehouse_id")
                            .map_err(map_sqlx_error)?,
                        to_warehouse_id: row.try_get("to_warehouse_id").map_err(map_sqlx_error)?,
                        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                        in_transit_base: row.try_get("in_transit_base").map_err(map_sqlx_error)?,
                        days_in_transit: days,
                        overdue: days > OVERDUE_DAYS,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    // ------------------------------------------------------------ 损耗指标
    fn list_loss_summary<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a LossSummaryFilter,
    ) -> BoxFuture<'a, Result<(Vec<LossSummaryRow>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 月度按店铺时区归集（`confirmed_at` 换算到店铺本地墙钟后再取月首）。
            let base = r#"
                SELECT o.warehouse_id,
                       date_trunc('month',
                                  (o.confirmed_at AT TIME ZONE 'UTC')
                                  + make_interval(mins => $1))::date AS month,
                       count(DISTINCT o.id)::bigint AS doc_count,
                       sum(i.qty)::bigint AS loss_qty_base,
                       sum(i.amount) AS loss_value
                  FROM outbounds o
                  JOIN outbound_items i ON i.outbound_id = o.id
                 WHERE o.kind = 'loss' AND o.status = 'confirmed'
                   AND ($2::bigint IS NULL OR o.warehouse_id = $2)
                   AND ($3::bigint[] IS NULL OR o.warehouse_id = ANY($3))
                 GROUP BY 1, 2
            "#;
            let where_sql = " WHERE ($4::date IS NULL OR s.month = $4)";
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM ({base}) s{where_sql}"))
                    .bind(filter.tz_offset_minutes)
                    .bind(filter.warehouse_id)
                    .bind(filter.scope_warehouse_ids.as_deref())
                    .bind(filter.month)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT * FROM ({base}) s{where_sql} \
                 ORDER BY s.month DESC, s.warehouse_id LIMIT $5 OFFSET $6"
            ))
            .bind(filter.tz_offset_minutes)
            .bind(filter.warehouse_id)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.month)
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(|row| {
                    Ok(LossSummaryRow {
                        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                        month: row
                            .try_get::<NaiveDate, _>("month")
                            .map_err(map_sqlx_error)?,
                        doc_count: row.try_get("doc_count").map_err(map_sqlx_error)?,
                        loss_qty_base: row.try_get("loss_qty_base").map_err(map_sqlx_error)?,
                        loss_value: row.try_get("loss_value").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    // ------------------------------------------------------------ 状态流水
    fn insert_doc_status_log<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewStockDocLog<'a>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                INSERT INTO doc_status_logs
                  (doc_type, doc_id, from_status, to_status, event, operator_id, reason, request_id)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                "#,
            )
            .bind(input.doc_type)
            .bind(input.doc_id)
            .bind(input.from_status)
            .bind(input.to_status)
            .bind(input.event)
            .bind(input.operator_id)
            .bind(input.reason)
            .bind(input.request_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }
}
