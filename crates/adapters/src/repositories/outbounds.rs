//! 销售出库单仓库（PostgreSQL）。
//!
//! 一次出库在**同一事务**里落三样东西（M3 §3.1 O8）：
//! 1. `outbounds` + `outbound_items`（唯一销售出库单，`ux_outbounds_sale_order` 兜底）；
//! 2. `delivery_tasks`（`status='pending_assign'`，出库即生成配送任务）；
//! 3. `delivery_notes.outbound_id` 回填（尚未建送货单时为 0 行，允许）。
//!
//! 单号由用例层取好后传入：本层不取号（C23 单一取号器），也不碰库存。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, OrderId, SkuId, TransactionHandle};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_modules::{
    CreatedOutboundItem, CreatedSaleOutbound, NewSaleOutbound, NewStockOutbound,
    NewStockOutboundItem, OutboundRepository, SaleOutboundCost, StockOutboundFilter,
    StockOutboundItemRecord, StockOutboundRecord,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 销售出库单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgOutbounds;

impl OutboundRepository for PgOutbounds {
    fn create_sale_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSaleOutbound,
    ) -> BoxFuture<'a, Result<CreatedSaleOutbound, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            let total_cost = input
                .lines
                .iter()
                .fold(Decimal::ZERO, |sum, line| sum + line.amount);

            let head = sqlx::query(
                r#"
                INSERT INTO outbounds
                  (outbound_no, order_id, warehouse_id, kind, status, total_cost, confirmed_by, confirmed_at)
                VALUES ($1, $2, $3, 'sale', 'confirmed', $4, $5, now())
                RETURNING id, confirmed_at
                "#,
            )
            .bind(input.outbound_no.as_str())
            .bind(input.order_id.get())
            .bind(input.warehouse_id.get())
            .bind(total_cost)
            .bind(input.operator_user_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let outbound_id: i64 = head.try_get("id").map_err(map_sqlx_error)?;
            let confirmed_at = head.try_get("confirmed_at").map_err(map_sqlx_error)?;

            let mut items = Vec::with_capacity(input.lines.len());
            for line in &input.lines {
                let row = sqlx::query(
                    r#"
                    INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
                    VALUES ($1, $2, $3, $4, $5)
                    RETURNING id
                    "#,
                )
                .bind(outbound_id)
                .bind(line.sku_id.get())
                .bind(line.qty)
                .bind(line.unit_cost)
                .bind(line.amount)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                let item_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
                items.push(CreatedOutboundItem {
                    outbound_item_id: item_id,
                    sku_id: SkuId::new(line.sku_id.get()),
                    qty: line.qty,
                    unit_cost: line.unit_cost,
                    amount: line.amount,
                });
            }

            // 出库即生成配送任务：待分配，配送员由 M3-05 派单/发布抢单补齐。
            // 配送员收益字段独立快照：仅当订单全部行都配置了 `delivery_fee_rules.amount_cent`
            // 时按「规则 × 数量」写入；未配置/部分配置一律 NULL（不拿成本值顶替）。
            sqlx::query(
                r#"
                INSERT INTO delivery_tasks
                  (task_no, order_id, warehouse_id, status, courier_fee_cent)
                VALUES (
                  $1, $2, $3, 'pending_assign',
                  (SELECT CASE
                            WHEN count(oi.id) > 0
                             AND count(dfr.amount_cent) = count(oi.id)
                            THEN sum(dfr.amount_cent * oi.qty)::bigint
                            ELSE NULL
                          END
                     FROM order_items oi
                     LEFT JOIN delivery_fee_rules dfr ON dfr.sku_unit_id = oi.sku_unit_id
                    WHERE oi.order_id = $2)
                )
                "#,
            )
            .bind(input.task_no.as_str())
            .bind(input.order_id.get())
            .bind(input.warehouse_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 送货单可能尚未创建（打印在 M3-03/04）：0 行不是错误。
            sqlx::query(
                r#"
                UPDATE delivery_notes SET outbound_id = $1 WHERE order_id = $2
                "#,
            )
            .bind(outbound_id)
            .bind(input.order_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(CreatedSaleOutbound {
                outbound_id,
                outbound_no: input.outbound_no.as_str().to_owned(),
                warehouse_id: input.warehouse_id,
                total_cost,
                confirmed_at,
                items,
            })
        })
    }
    fn find_sale_unit_costs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<SaleOutboundCost>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT oi.sku_id, oi.unit_cost
                  FROM outbound_items oi
                  JOIN outbounds o ON o.id = oi.outbound_id
                 WHERE o.order_id = $1 AND o.kind = 'sale'
                 ORDER BY oi.sku_id
                "#,
            )
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(SaleOutboundCost {
                        sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                        unit_cost: row.try_get("unit_cost").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn list_stock_outbounds<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a StockOutboundFilter,
    ) -> BoxFuture<'a, Result<(Vec<StockOutboundRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let where_sql = r#"
             WHERE o.kind IN ('loss','other')
               AND ($1::bigint IS NULL OR o.warehouse_id = $1)
               AND ($2::text IS NULL OR o.kind = $2)
               AND ($3::text IS NULL OR o.status = $3)
               AND ($4::timestamptz IS NULL OR o.created_at >= $4)
               AND ($5::timestamptz IS NULL OR o.created_at < $5)
               AND ($6::bigint[] IS NULL OR o.warehouse_id = ANY($6))
            "#;
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM outbounds o{where_sql}"))
                    .bind(filter.warehouse_id)
                    .bind(filter.kind.as_deref())
                    .bind(filter.status.as_deref())
                    .bind(filter.created_from)
                    .bind(filter.created_to)
                    .bind(filter.scope_warehouse_ids.as_deref())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "SELECT {STOCK_OUTBOUND_COLUMNS} FROM outbounds o{where_sql} \
                 ORDER BY o.id DESC LIMIT $7 OFFSET $8"
            ))
            .bind(filter.warehouse_id)
            .bind(filter.kind.as_deref())
            .bind(filter.status.as_deref())
            .bind(filter.created_from)
            .bind(filter.created_to)
            .bind(filter.scope_warehouse_ids.as_deref())
            .bind(filter.page_size)
            .bind((filter.page - 1).max(0) * filter.page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = rows
                .iter()
                .map(map_stock_outbound)
                .collect::<Result<Vec<_>, _>>()?;
            let ids: Vec<i64> = items.iter().map(|record| record.id).collect();
            let mut grouped = load_stock_outbound_items(tx, &ids).await?;
            for record in &mut items {
                record.items = grouped.remove(&record.id).unwrap_or_default();
            }
            Ok((items, total))
        })
    }

    fn insert_stock_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewStockOutbound<'a>,
        items: &'a [NewStockOutboundItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let head = sqlx::query(
                r#"
                INSERT INTO outbounds
                  (outbound_no, warehouse_id, kind, status, total_cost, reason, source_type, source_id)
                VALUES ($1, $2, $3, 'draft', 0, $4, $5, $6)
                RETURNING id
                "#,
            )
            .bind(input.outbound_no)
            .bind(input.warehouse_id)
            .bind(input.kind)
            .bind(input.reason)
            .bind(input.source_type)
            .bind(input.source_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let outbound_id: i64 = head.try_get("id").map_err(map_sqlx_error)?;

            // 成本在确认时按当前均价回写；草稿先落 0（库层允许 0）。
            for item in items {
                sqlx::query(
                    r#"
                    INSERT INTO outbound_items (outbound_id, sku_id, qty, unit_cost, amount)
                    VALUES ($1, $2, $3, 0, 0)
                    "#,
                )
                .bind(outbound_id)
                .bind(item.sku_id)
                .bind(item.qty)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(outbound_id)
        })
    }

    fn find_stock_outbound_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        outbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockOutboundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_stock_outbound(tx, outbound_no, false).await
        })
    }

    fn lock_stock_outbound_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        outbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockOutboundRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            find_stock_outbound(tx, outbound_no, true).await
        })
    }

    fn set_stock_outbound_item_cost<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        item_id: i64,
        unit_cost: Decimal,
        amount: Decimal,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                UPDATE outbound_items SET unit_cost = $2, amount = $3 WHERE id = $1
                "#,
            )
            .bind(item_id)
            .bind(unit_cost)
            .bind(amount)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn mark_stock_outbound_confirmed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        outbound_id: i64,
        total_cost: Decimal,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                r#"
                UPDATE outbounds
                   SET status = 'confirmed', total_cost = $2, confirmed_by = $3, confirmed_at = $4
                 WHERE id = $1 AND status = 'draft'
                "#,
            )
            .bind(outbound_id)
            .bind(total_cost)
            .bind(confirmed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(updated.rows_affected() == 1)
        })
    }
}

const STOCK_OUTBOUND_COLUMNS: &str = r#"
o.id, o.outbound_no, o.warehouse_id, o.kind, o.status, o.total_cost, o.reason,
o.source_type, o.source_id, o.confirmed_by, o.confirmed_at
"#;

fn map_stock_outbound(row: &sqlx::postgres::PgRow) -> Result<StockOutboundRecord, AppError> {
    Ok(StockOutboundRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        outbound_no: row.try_get("outbound_no").map_err(map_sqlx_error)?,
        warehouse_id: row.try_get("warehouse_id").map_err(map_sqlx_error)?,
        kind: row.try_get("kind").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        total_cost: row.try_get("total_cost").map_err(map_sqlx_error)?,
        reason: row
            .try_get::<Option<String>, _>("reason")
            .map_err(map_sqlx_error)?
            .unwrap_or_default(),
        source_type: row.try_get("source_type").map_err(map_sqlx_error)?,
        source_id: row.try_get("source_id").map_err(map_sqlx_error)?,
        confirmed_by: row.try_get("confirmed_by").map_err(map_sqlx_error)?,
        confirmed_at: row.try_get("confirmed_at").map_err(map_sqlx_error)?,
        items: Vec::new(),
    })
}

async fn load_stock_outbound_items(
    tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
    outbound_ids: &[i64],
) -> Result<std::collections::HashMap<i64, Vec<StockOutboundItemRecord>>, AppError> {
    let mut grouped: std::collections::HashMap<i64, Vec<StockOutboundItemRecord>> =
        std::collections::HashMap::new();
    if outbound_ids.is_empty() {
        return Ok(grouped);
    }
    let rows = sqlx::query(
        r#"
        SELECT id, outbound_id, sku_id, qty, unit_cost, amount
          FROM outbound_items
         WHERE outbound_id = ANY($1)
         ORDER BY outbound_id, id
        "#,
    )
    .bind(outbound_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    for row in &rows {
        let outbound_id: i64 = row.try_get("outbound_id").map_err(map_sqlx_error)?;
        grouped
            .entry(outbound_id)
            .or_default()
            .push(StockOutboundItemRecord {
                id: row.try_get("id").map_err(map_sqlx_error)?,
                sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
                unit_cost: row.try_get("unit_cost").map_err(map_sqlx_error)?,
                amount: row.try_get("amount").map_err(map_sqlx_error)?,
            });
    }
    Ok(grouped)
}

async fn find_stock_outbound(
    tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
    outbound_no: &str,
    lock: bool,
) -> Result<Option<StockOutboundRecord>, AppError> {
    let sql = if lock {
        format!(
            "SELECT {STOCK_OUTBOUND_COLUMNS} FROM outbounds o WHERE o.outbound_no = $1 FOR UPDATE"
        )
    } else {
        format!("SELECT {STOCK_OUTBOUND_COLUMNS} FROM outbounds o WHERE o.outbound_no = $1")
    };
    let row = sqlx::query(&sql)
        .bind(outbound_no)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mut record = map_stock_outbound(&row)?;
    let mut grouped = load_stock_outbound_items(tx, &[record.id]).await?;
    record.items = grouped.remove(&record.id).unwrap_or_default();
    Ok(Some(record))
}
