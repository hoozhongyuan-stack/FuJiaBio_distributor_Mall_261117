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
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_modules::{
    CreatedOutboundItem, CreatedSaleOutbound, NewSaleOutbound, OutboundRepository, SaleOutboundCost,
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
            sqlx::query(
                r#"
                INSERT INTO delivery_tasks (task_no, order_id, warehouse_id, status)
                VALUES ($1, $2, $3, 'pending_assign')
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
}
