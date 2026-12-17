//! 期初库存与库存查询（PostgreSQL）。
//!
//! 期初过账的硬约束（C29 / U39）：
//! - 只追加 `kind = 'opening'` 流水，`ref_type = 'opening_import_row'` + 部分唯一索引兜底重复过账；
//! - `stock_balances.on_hand` 与 `cost_value` 在同一语句内增加，保证「库存金额等于导入金额」；
//! - 重复提交同一导入行直接返回成功且库存不再变化（幂等，不报 500）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, SkuId, TransactionHandle, WarehouseId};
use sqlx::Row;

use b2b_modules::{OpeningStockLine, OpeningStockRepository, StockBalanceView, StockMovementView};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 期初库存仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgOpeningStock;

impl OpeningStockRepository for PgOpeningStock {
    fn post_opening_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        line: &'a OpeningStockLine,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            let already: bool = sqlx::query_scalar(
                r#"
                SELECT EXISTS (
                  SELECT 1 FROM stock_movements
                   WHERE ref_type = 'opening_import_row' AND ref_id = $1
                )
                "#,
            )
            .bind(line.import_row_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if already {
                // 同一导入行只过账一次：重复提交不再改库存，也不报错。
                return Ok(());
            }

            sqlx::query(
                r#"
                INSERT INTO stock_balances (warehouse_id, sku_id, on_hand, reserved, cost_value, version, updated_at)
                VALUES ($1, $2, $3, 0, ($4::numeric / 100), 1, now())
                ON CONFLICT (warehouse_id, sku_id) DO UPDATE SET
                  on_hand = stock_balances.on_hand + EXCLUDED.on_hand,
                  cost_value = stock_balances.cost_value + EXCLUDED.cost_value,
                  version = stock_balances.version + 1,
                  updated_at = now()
                "#,
            )
            .bind(line.warehouse_id.get())
            .bind(line.sku_id.get())
            .bind(line.qty_base)
            .bind(line.amount_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            sqlx::query(
                r#"
                INSERT INTO stock_movements
                  (warehouse_id, sku_id, kind, qty_delta, reserved_delta, unit_cost, amount_delta,
                   ref_type, ref_id, ref_no, created_at)
                VALUES ($1, $2, 'opening', $3, 0,
                        (($4::numeric / 100) / $3),
                        ($4::numeric / 100),
                        'opening_import_row', $5, $6, now())
                "#,
            )
            .bind(line.warehouse_id.get())
            .bind(line.sku_id.get())
            .bind(line.qty_base)
            .bind(line.amount_cent)
            .bind(line.import_row_id)
            .bind(&line.batch_no)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(())
        })
    }

    fn balances_for_sku<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StockBalanceView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT sb.warehouse_id, w.name AS warehouse_name, sb.sku_id,
                       sb.on_hand, sb.reserved,
                       ROUND(sb.cost_value * 100)::bigint AS cost_value_cent
                  FROM stock_balances sb
                  JOIN warehouses w ON w.id = sb.warehouse_id
                  JOIN skus s ON s.id = sb.sku_id
                 WHERE s.code = $1
                 ORDER BY sb.warehouse_id
                "#,
            )
            .bind(sku_code)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(StockBalanceView {
                        warehouse_id: WarehouseId::new(
                            row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                        ),
                        warehouse_name: row.try_get("warehouse_name").map_err(map_sqlx_error)?,
                        sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                        on_hand: row.try_get("on_hand").map_err(map_sqlx_error)?,
                        reserved: row.try_get("reserved").map_err(map_sqlx_error)?,
                        cost_value_cent: row.try_get("cost_value_cent").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn movements_for_sku<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<StockMovementView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT m.id, m.warehouse_id, m.kind, m.qty_delta,
                       COALESCE(ROUND(m.amount_delta * 100)::bigint, 0) AS amount_cent,
                       m.ref_type, m.ref_no
                  FROM stock_movements m
                  JOIN skus s ON s.id = m.sku_id
                 WHERE s.code = $1
                 ORDER BY m.id DESC
                 LIMIT $2
                "#,
            )
            .bind(sku_code)
            .bind(limit)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(StockMovementView {
                        movement_id: row.try_get("id").map_err(map_sqlx_error)?,
                        warehouse_id: WarehouseId::new(
                            row.try_get("warehouse_id").map_err(map_sqlx_error)?,
                        ),
                        kind: row.try_get("kind").map_err(map_sqlx_error)?,
                        qty_delta: row.try_get("qty_delta").map_err(map_sqlx_error)?,
                        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                        ref_type: row.try_get("ref_type").map_err(map_sqlx_error)?,
                        ref_no: row.try_get("ref_no").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn available_for_skus<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_ids: &'a [SkuId],
    ) -> BoxFuture<'a, Result<Vec<(SkuId, i64)>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids: Vec<i64> = sku_ids.iter().map(|id| id.get()).collect();
            let rows = sqlx::query(
                r#"
                SELECT sku_id, SUM(on_hand - reserved)::bigint AS available
                  FROM stock_balances
                 WHERE sku_id = ANY($1)
                 GROUP BY sku_id
                "#,
            )
            .bind(&ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok((
                        SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
                        row.try_get("available").map_err(map_sqlx_error)?,
                    ))
                })
                .collect()
        })
    }

    fn warehouse_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<WarehouseId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: Option<i64> = sqlx::query_scalar("SELECT id FROM warehouses WHERE code = $1")
                .bind(code)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(id.map(WarehouseId::new))
        })
    }
}
