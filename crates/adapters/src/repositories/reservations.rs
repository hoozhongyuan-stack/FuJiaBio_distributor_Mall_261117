//! 预留仓库（PostgreSQL）：整单锁定与释放（M2-04）。
//!
//! 规则（docs/M2-方案与验收用例.md §3.4、§3.7）：
//! - 热行走**条件更新** `on_hand - reserved >= qty`，0 行即该行不足，禁止「先查后写」；
//! - 同 `sku_id` 的多行先合并，再按 `sku_id` **升序**逐行加锁（确定性锁序，R3）；
//! - 任一行不足则整单失败：返回 `STOCK_INSUFFICIENT` + 每行缺口，已改的行由调用方事务回滚；
//! - 释放只处理 `status='active'` 的预留，`reserved -= qty` 并追加 `kind='release'` 流水；
//! - `stock_movements` 只追加（库层已收回 UPDATE/DELETE 权限）。
//!
//! `consume`（锁定转消耗）属 M3 出库，这里保持 `NOT_IMPLEMENTED`，不给半成品实现。

use std::collections::BTreeMap;

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FieldError, OrderId, TransactionHandle, WarehouseId};
use sqlx::Row;

use b2b_modules::{ReservationLine, ReservationRepository};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 预留仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgReservations;

impl ReservationRepository for PgReservations {
    fn reserve<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            if lines.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "lines",
                    "整单锁定至少需要一行商品",
                )]));
            }

            // 同一 sku 的不同单位先折算成基础数量并合并，保证一个 sku 只加锁一次。
            let mut merged: BTreeMap<i64, i64> = BTreeMap::new();
            for line in lines {
                let qty = line.qty.get();
                if qty <= 0 {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "qty",
                        "锁定数量必须大于零",
                    )]));
                }
                let entry = merged.entry(line.sku_id.get()).or_default();
                *entry = entry
                    .checked_add(qty)
                    .ok_or_else(|| AppError::Internal("整单锁定数量溢出".to_owned()))?;
            }

            let tx = downcast_tx(tx)?;
            let mut gaps: Vec<FieldError> = Vec::new();

            // BTreeMap 的遍历顺序即 sku_id 升序：所有事务按同一顺序拿行锁（R3）。
            for (sku_id, qty) in &merged {
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET reserved = reserved + $3,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1
                       AND sku_id = $2
                       AND on_hand - reserved >= $3
                    RETURNING reserved
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(sku_id)
                .bind(qty)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                if updated.is_none() {
                    // 不足的行也要给出「缺多少」：余额行不存在按可用 0 计算。
                    let available: Option<i64> = sqlx::query_scalar(
                        r#"
                        SELECT on_hand - reserved FROM stock_balances
                         WHERE warehouse_id = $1 AND sku_id = $2
                        "#,
                    )
                    .bind(warehouse_id.get())
                    .bind(sku_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    let gap = qty - available.unwrap_or(0).max(0);
                    gaps.push(FieldError::new(
                        "sku_id",
                        format!("缺 {gap} 件（基础单位）"),
                    ));
                    continue;
                }

                sqlx::query(
                    r#"
                    INSERT INTO reservations (order_id, warehouse_id, sku_id, qty, status)
                    VALUES ($1, $2, $3, $4, 'active')
                    "#,
                )
                .bind(order_id.get())
                .bind(warehouse_id.get())
                .bind(sku_id)
                .bind(qty)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
                    VALUES ($1, $2, 'reserve', 0, $3, 'order', $4)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(sku_id)
                .bind(qty)
                .bind(order_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            if gaps.is_empty() {
                Ok(())
            } else {
                // 整单失败：不拆仓、不自动减量（U06/U50），由调用方回滚已改的行。
                Err(AppError::StockInsufficient(gaps))
            }
        })
    }

    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 按 sku_id 升序锁定本单的 active 预留，与 reserve 的加锁顺序一致。
            let rows = sqlx::query(
                r#"
                SELECT id, warehouse_id, sku_id, qty
                  FROM reservations
                 WHERE order_id = $1 AND status = 'active'
                 ORDER BY sku_id
                 FOR UPDATE
                "#,
            )
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for row in &rows {
                let reservation_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
                let warehouse_id: i64 = row.try_get("warehouse_id").map_err(map_sqlx_error)?;
                let sku_id: i64 = row.try_get("sku_id").map_err(map_sqlx_error)?;
                let qty: i64 = row.try_get("qty").map_err(map_sqlx_error)?;

                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET reserved = reserved - $3,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2 AND reserved >= $3
                    RETURNING reserved
                    "#,
                )
                .bind(warehouse_id)
                .bind(sku_id)
                .bind(qty)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.is_none() {
                    // 余额与预留不一致属于账实不符，必须显式失败，不能悄悄放过。
                    return Err(AppError::Internal(format!(
                        "释放预留时余额不足：warehouse={warehouse_id} sku={sku_id} qty={qty}"
                    )));
                }

                let closed = sqlx::query(
                    r#"
                    UPDATE reservations
                       SET status = 'released', closed_at = now()
                     WHERE id = $1 AND status = 'active'
                    "#,
                )
                .bind(reservation_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if closed.rows_affected() != 1 {
                    // 同一行的状态在本次事务内被改走：说明有别的释放/消耗路径绕过了锁序。
                    return Err(AppError::Internal(format!(
                        "释放预留时状态已变更：reservation={reservation_id}"
                    )));
                }

                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
                    VALUES ($1, $2, 'release', 0, $3, 'order', $4)
                    "#,
                )
                .bind(warehouse_id)
                .bind(sku_id)
                .bind(-qty)
                .bind(order_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            Ok(())
        })
    }

    fn consume<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("inventory::consume")) })
    }
}
