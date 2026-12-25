//! 手工入库单仓库（PostgreSQL，B3/S13）。
//!
//! 表名与 SQL 只允许出现在本层（AGENTS.md R1/R2）；库存过账由 `PgReservations`
//! 经 `InventoryFacade` 承担，本仓库不触碰 `stock_balances` / `stock_movements`。

use std::collections::HashMap;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use b2b_modules::{
    ManualStockInFilter, ManualStockInItemRecord, ManualStockInOrderRecord,
    ManualStockInRepository, NewManualStockInItem, NewManualStockInOrder,
};
use chrono::{DateTime, Utc};
use sqlx::Row;

use crate::pg::{downcast_tx, map_sqlx_error};

type PgTx = sqlx::Transaction<'static, sqlx::Postgres>;

/// 手工入库单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgManualStockIns;

const ORDER_COLUMNS: &str = r#"
o.id, o.doc_no, o.warehouse_id, o.business_date, o.status, o.total_qty_base, o.total_cost_cent,
o.remark, o.operator_id, o.confirmed_by, o.confirmed_at, o.created_at, o.updated_at, o.version
"#;

const ORDER_WHERE: &str = r#"
 WHERE ($1::bigint IS NULL OR o.warehouse_id = $1)
   AND ($2::text IS NULL OR o.status = $2)
   AND ($3::date IS NULL OR o.business_date >= $3)
   AND ($4::date IS NULL OR o.business_date <= $4)
   AND ($5::bigint[] IS NULL OR o.warehouse_id = ANY($5))
"#;

fn map_order(row: &sqlx::postgres::PgRow) -> Result<ManualStockInOrderRecord, AppError> {
    Ok(ManualStockInOrderRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        doc_no: row.try_get("doc_no").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        business_date: row.try_get("business_date").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        total_qty_base: row.try_get("total_qty_base").map_err(map_sqlx_error)?,
        total_cost_cent: row.try_get("total_cost_cent").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        operator_id: row.try_get("operator_id").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
        version: row.try_get("version").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}

fn map_item(row: &sqlx::postgres::PgRow) -> Result<ManualStockInItemRecord, AppError> {
    Ok(ManualStockInItemRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
        sku_unit_id: row.try_get("sku_unit_id").map_err(map_sqlx_error)?,
        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
        sku_code: row.try_get("sku_code").map_err(map_sqlx_error)?,
        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
        qty_base: row.try_get("qty_base").map_err(map_sqlx_error)?,
        unit_cost_cent: row.try_get("unit_cost_cent").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
    })
}

async fn load_items(
    tx: &mut PgTx,
    order_ids: &[i64],
) -> Result<HashMap<i64, Vec<ManualStockInItemRecord>>, AppError> {
    if order_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        r#"
        SELECT i.id, i.order_id, i.sku_unit_id, su.sku_id, s.code AS sku_code,
               su.unit_name, i.qty_base, i.unit_cost_cent, i.amount_cent
          FROM manual_stock_in_items i
          JOIN sku_units su ON su.id = i.sku_unit_id
          JOIN skus s ON s.id = su.sku_id
         WHERE i.order_id = ANY($1)
         ORDER BY i.order_id, i.id
        "#,
    )
    .bind(order_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    let mut grouped: HashMap<i64, Vec<ManualStockInItemRecord>> = HashMap::new();
    for row in &rows {
        let item = map_item(row)?;
        grouped.entry(item.order_id).or_default().push(item);
    }
    Ok(grouped)
}

async fn find_order(
    tx: &mut PgTx,
    doc_no: &str,
    lock: bool,
) -> Result<Option<ManualStockInOrderRecord>, AppError> {
    let sql = if lock {
        format!(
            "SELECT {ORDER_COLUMNS} FROM manual_stock_in_orders o \
             WHERE o.doc_no = $1 FOR UPDATE OF o"
        )
    } else {
        format!("SELECT {ORDER_COLUMNS} FROM manual_stock_in_orders o WHERE o.doc_no = $1")
    };
    let row = sqlx::query(&sql)
        .bind(doc_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut order = map_order(&row)?;
    let mut grouped = load_items(tx, &[order.id]).await?;
    order.items = grouped.remove(&order.id).unwrap_or_default();
    Ok(Some(order))
}

impl ManualStockInRepository for PgManualStockIns {
    fn insert_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order: &'a NewManualStockInOrder<'a>,
        items: &'a [NewManualStockInItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO manual_stock_in_orders
                  (doc_no, warehouse_id, business_date, status, total_qty_base,
                   total_cost_cent, operator_id, remark)
                VALUES ($1, $2, $3, 'draft', $4, $5, $6, $7)
                RETURNING id
                "#,
            )
            .bind(order.doc_no)
            .bind(order.warehouse_id)
            .bind(order.business_date)
            .bind(order.total_qty_base)
            .bind(order.total_cost_cent)
            .bind(order.operator_id)
            .bind(order.remark)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let order_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;

            for item in items {
                sqlx::query(
                    r#"
                    INSERT INTO manual_stock_in_items
                      (order_id, sku_unit_id, qty_base, unit_cost_cent, amount_cent)
                    VALUES ($1, $2, $3, $4, $5)
                    "#,
                )
                .bind(order_id)
                .bind(item.sku_unit_id)
                .bind(item.qty_base)
                .bind(item.unit_cost_cent)
                .bind(item.amount_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(order_id)
        })
    }

    fn find_order_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        doc_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ManualStockInOrderRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_order(tx, doc_no, false).await
        })
    }

    fn lock_order_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        doc_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ManualStockInOrderRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_order(tx, doc_no, true).await
        })
    }

    fn list_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ManualStockInFilter,
    ) -> BoxFuture<'a, Result<(Vec<ManualStockInOrderRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM manual_stock_in_orders o{ORDER_WHERE}"
            ))
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "SELECT {ORDER_COLUMNS} FROM manual_stock_in_orders o{ORDER_WHERE} \
                 ORDER BY o.business_date DESC, o.id DESC LIMIT $6 OFFSET $7"
            ))
            .bind(filter.warehouse_id)
            .bind(filter.status.as_deref())
            .bind(filter.date_from)
            .bind(filter.date_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut orders = rows.iter().map(map_order).collect::<Result<Vec<_>, _>>()?;
            let order_ids: Vec<i64> = orders.iter().map(|order| order.id).collect();
            let mut grouped = load_items(tx, &order_ids).await?;
            for order in &mut orders {
                order.items = grouped.remove(&order.id).unwrap_or_default();
            }
            Ok((orders, total))
        })
    }

    fn mark_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
        confirmed_by: i64,
        confirmed_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE manual_stock_in_orders
                   SET status = 'confirmed', confirmed_by = $2, confirmed_at = $3,
                       updated_at = now(), version = version + 1
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(order_id)
            .bind(confirmed_by)
            .bind(confirmed_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }
}
