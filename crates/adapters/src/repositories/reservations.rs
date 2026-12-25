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
use b2b_core::{AppError, FieldError, OrderId, SkuId, TransactionHandle, WarehouseId};
use rust_decimal::Decimal;
use sqlx::Row;

use b2b_modules::{
    ActiveReservation, AfterSaleRestockLine, BalanceSnapshot, ConsumedOutboundLine, CountPostLine,
    CountPostResult, MAX_STOCK_ON_HAND_PER_WAREHOUSE_SKU, ManualStockInLine, OutboundCostLine,
    OutboundCostPlan, PurchaseInLine, PurchaseReturnOutCost, PurchaseReturnOutLine,
    ReservationLine, ReservationRepository, ReservationTake, ReturnRestockLine,
    StockOutboundPostCost, StockOutboundPostLine, TransferInLine, TransferOutCost, TransferOutLine,
};

use crate::cost::{COST_SCALE, allocate};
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

    fn plan_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<OutboundCostPlan, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 锁序（R3）：预留行 → 库存行，均按 sku_id 升序。
            let rows = sqlx::query(
                r#"
                SELECT warehouse_id, sku_id, qty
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

            if rows.is_empty() {
                // 待出库却没有锁定：账实异常，不能当「0 件出库」放过。
                return Err(AppError::Internal(format!(
                    "订单没有可消耗的锁定：order={}",
                    order_id.get()
                )));
            }

            let mut warehouse_id: Option<i64> = None;
            let mut planned: Vec<OutboundCostLine> = Vec::with_capacity(rows.len());
            let mut gaps: Vec<FieldError> = Vec::new();

            for row in &rows {
                let row_warehouse: i64 = row.try_get("warehouse_id").map_err(map_sqlx_error)?;
                let sku_id: i64 = row.try_get("sku_id").map_err(map_sqlx_error)?;
                let qty: i64 = row.try_get("qty").map_err(map_sqlx_error)?;
                match warehouse_id {
                    None => warehouse_id = Some(row_warehouse),
                    Some(existing) if existing != row_warehouse => {
                        // 一张订单只能一个仓出库（V1 不支持跨仓履约）。
                        return Err(AppError::Internal(format!(
                            "同一订单的锁定跨仓：{existing} / {row_warehouse}"
                        )));
                    }
                    Some(_) => {}
                }

                let balance = sqlx::query(
                    r#"
                    SELECT on_hand, cost_value FROM stock_balances
                     WHERE warehouse_id = $1 AND sku_id = $2
                     FOR UPDATE
                    "#,
                )
                .bind(row_warehouse)
                .bind(sku_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let Some(balance) = balance else {
                    gaps.push(FieldError::new(
                        "sku_id",
                        format!("缺 {qty} 件（基础单位）"),
                    ));
                    continue;
                };
                let on_hand: i64 = balance.try_get("on_hand").map_err(map_sqlx_error)?;
                let cost_value: Decimal = balance.try_get("cost_value").map_err(map_sqlx_error)?;

                // 成本只在出库时定价：移动加权平均，出清一次结平（U125）。
                let Some(allocation) = allocate(qty, on_hand, cost_value) else {
                    gaps.push(FieldError::new(
                        "sku_id",
                        format!("缺 {} 件（基础单位）", qty - on_hand.max(0)),
                    ));
                    continue;
                };

                planned.push(OutboundCostLine {
                    sku_id: SkuId::new(sku_id),
                    qty,
                    unit_cost: allocation.unit_cost,
                    amount: allocation.amount,
                });
            }

            if !gaps.is_empty() {
                return Err(AppError::StockInsufficient(gaps));
            }

            Ok(OutboundCostPlan {
                warehouse_id: WarehouseId::new(warehouse_id.unwrap_or_default()),
                lines: planned,
            })
        })
    }

    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &'a [ConsumedOutboundLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            for line in lines {
                // 条件更新：库存、锁定与金额三者都必须够扣，0 行即账实异常（不静默放过）。
                // `on_hand = $3` 判断出清：此时金额一次结平，保证 CHECK 不变式；
                // 锁定与在手量同步扣减，维持 `reserved <= on_hand`。
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand - $3,
                           reserved = reserved - $3,
                           cost_value = CASE WHEN on_hand = $3 THEN 0 ELSE cost_value - $4 END,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                       AND on_hand >= $3 AND reserved >= $3 AND cost_value >= $4
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty)
                .bind(line.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "出库扣减失败（余额或成本不足）：order={} warehouse={} sku={} qty={}",
                        order_id.get(),
                        warehouse_id.get(),
                        line.sku_id.get(),
                        line.qty
                    )));
                }

                let closed = sqlx::query(
                    r#"
                    UPDATE reservations
                       SET status = 'consumed', closed_at = now()
                     WHERE order_id = $1 AND sku_id = $2 AND status = 'active'
                    "#,
                )
                .bind(order_id.get())
                .bind(line.sku_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if closed.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "出库时锁定状态异常：order={} warehouse={} sku={}",
                        order_id.get(),
                        warehouse_id.get(),
                        line.sku_id.get()
                    )));
                }

                // 两条流水：consume 解除锁定（ref=订单），sale_out 出库结转（ref=出库明细）。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
                    VALUES ($1, $2, 'consume', 0, $3, 'order', $4)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(-line.qty)
                .bind(order_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                // `ux_movements_outbound_item` 兜底：同一出库明细只能结转一次。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta, ref_type, ref_id)
                    VALUES ($1, $2, 'sale_out', $3, $4, $5, 'outbound_item', $6)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(-line.qty)
                .bind(line.unit_cost)
                .bind(-line.amount)
                .bind(line.outbound_item_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            Ok(())
        })
    }

    fn restock_return<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        inbound_id: i64,
        movement_kind: &'a str,
        lines: &'a [ReturnRestockLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 按 sku_id 升序逐行回补（确定性锁序，AGENTS.md R3）。
            for line in lines {
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand + $3,
                           cost_value = cost_value + $4,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(line.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "退货回补失败（库存行不存在）：inbound={} warehouse={} sku={}",
                        inbound_id,
                        warehouse_id.get(),
                        line.sku_id.get()
                    )));
                }

                // `ux_movements_return_in (ref_id, sku_id)` 兜底：同一入库单同一 SKU 只回补一次。
                // 拒收退回使用专用 kind，与取消/少货来源不混用（M3 §3.6 / 0007）。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id)
                    VALUES ($1, $2, $7, $3, $4, $5, 'return_inbound', $6)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(line.unit_cost)
                .bind(line.amount)
                .bind(inbound_id)
                .bind(movement_kind)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            Ok(())
        })
    }

    fn restock_after_sale<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [AfterSaleRestockLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3/M4-03）：库存行按 sku_id 非降序逐行回补；
            // 金额按原销售出库成本累加，移动加权均价由 (cost_value/on_hand) 自然重算。
            for line in lines {
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand + $3,
                           cost_value = cost_value + $4,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(line.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "售后回库失败（库存行不存在）：after_sale_item={} warehouse={} sku={}",
                        line.after_sale_item_id,
                        warehouse_id.get(),
                        line.sku_id.get()
                    )));
                }

                // `ux_movements_after_sale_item(ref_id, sku_id)` 兜底：同一售后明细同一 SKU 只回补一次。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, created_by)
                    VALUES ($1, $2, 'return_in', $3, $4, $5, 'after_sale_item', $6, $7)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(line.unit_cost)
                .bind(line.amount)
                .bind(line.after_sale_item_id)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(())
        })
    }

    fn purchase_in<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [PurchaseInLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 锁序（AGENTS.md R3 / M4-07）：库存行按 sku_id 非降序逐行过账；
            // 金额按 `amount_cent / 100` 元进入 cost_value，移动加权均价由余额自然重算。
            for line in lines {
                let amount = Decimal::new(line.amount_cent, 2);
                let unit_cost = (amount / Decimal::from(line.qty_base)).round_dp(COST_SCALE);

                sqlx::query(
                    r#"
                    INSERT INTO stock_balances
                      (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
                    VALUES ($1, $2, $3, 0, $4, 1)
                    ON CONFLICT (warehouse_id, sku_id) DO UPDATE
                       SET on_hand = stock_balances.on_hand + EXCLUDED.on_hand,
                           cost_value = stock_balances.cost_value + EXCLUDED.cost_value,
                           version = stock_balances.version + 1,
                           updated_at = now()
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                // `ux_movements_purchase_receipt_item (ref_id)` 兜底：同一入库明细只过账一次。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, created_by)
                    VALUES ($1, $2, 'purchase_in', $3, $4, $5, 'purchase_receipt_item', $6, $7)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(unit_cost)
                .bind(amount)
                .bind(line.receipt_item_id)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(())
        })
    }

    fn manual_stock_in<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        doc_no: &'a str,
        lines: &'a [ManualStockInLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            // 锁序（AGENTS.md R3 / B3/S13）：库存行按 (sku_id, item_id) 非降序逐行过账；
            // 金额按 `amount_cent / 100` 元进入 cost_value，移动加权均价由余额自然重算。
            let mut ordered: Vec<&ManualStockInLine> = lines.iter().collect();
            ordered.sort_by_key(|line| (line.sku_id.get(), line.item_id));

            for line in ordered {
                let unit_cost = Decimal::new(line.unit_cost_cent, 2);
                let amount = Decimal::new(line.amount_cent, 2);

                let updated = sqlx::query(
                    r#"
                    INSERT INTO stock_balances
                      (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
                    VALUES ($1, $2, $3, 0, $4, 1)
                    ON CONFLICT (warehouse_id, sku_id) DO UPDATE
                       SET on_hand = stock_balances.on_hand + EXCLUDED.on_hand,
                           cost_value = stock_balances.cost_value + EXCLUDED.cost_value,
                           version = stock_balances.version + 1,
                           updated_at = now()
                     WHERE stock_balances.on_hand + EXCLUDED.on_hand <= $5
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(amount)
                .bind(MAX_STOCK_ON_HAND_PER_WAREHOUSE_SKU)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "qty_base",
                        format!(
                            "入库后库存数量超过上限 {}（仓库 {} 规格 {}）",
                            MAX_STOCK_ON_HAND_PER_WAREHOUSE_SKU,
                            warehouse_id.get(),
                            line.sku_id.get()
                        ),
                    )]));
                }

                // `ux_movements_manual_stock_in_item (ref_id)` 兜底：同一手工入库明细只过账一次。
                // 使用既有 `adjust_in` 入库类型，不改 stock_movements.kind 闭集。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, ref_no, created_by)
                    VALUES ($1, $2, 'adjust_in', $3, $4, $5, 'manual_stock_in_item', $6, $7, $8)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(unit_cost)
                .bind(amount)
                .bind(line.item_id)
                .bind(doc_no)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(())
        })
    }

    fn purchase_return_out<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [PurchaseReturnOutLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseReturnOutCost>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            let mut costs: Vec<PurchaseReturnOutCost> = Vec::with_capacity(lines.len());
            let mut gaps: Vec<FieldError> = Vec::new();

            // 锁序（AGENTS.md R3 / M4-07）：库存行按 sku_id 非降序逐行加锁；
            // 按退货仓**当前均价**结转（D-M4-13），可用库存 = on_hand − reserved。
            for line in lines {
                let balance = sqlx::query(
                    r#"
                    SELECT on_hand, reserved, cost_value FROM stock_balances
                     WHERE warehouse_id = $1 AND sku_id = $2
                     FOR UPDATE
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let Some(balance) = balance else {
                    gaps.push(FieldError::new(
                        "sku_id",
                        format!("缺 {} 件（基础单位）", line.qty_base),
                    ));
                    continue;
                };
                let on_hand: i64 = balance.try_get("on_hand").map_err(map_sqlx_error)?;
                let reserved: i64 = balance.try_get("reserved").map_err(map_sqlx_error)?;
                let cost_value: Decimal = balance.try_get("cost_value").map_err(map_sqlx_error)?;
                let available = (on_hand - reserved).max(0);
                if available < line.qty_base {
                    gaps.push(FieldError::new(
                        "sku_id",
                        format!("缺 {} 件（基础单位）", line.qty_base - available),
                    ));
                    continue;
                }
                let Some(allocation) = allocate(line.qty_base, on_hand, cost_value) else {
                    gaps.push(FieldError::new(
                        "sku_id",
                        format!("缺 {} 件（基础单位）", line.qty_base - on_hand.max(0)),
                    ));
                    continue;
                };

                // 条件更新：数量与金额都必须够扣；出清时金额一次结平（`on_hand = $3`），
                // 维持 `(on_hand = 0) = (cost_value = 0)` 不变式。
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand - $3,
                           cost_value = CASE WHEN on_hand = $3 THEN 0 ELSE cost_value - $4 END,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                       AND on_hand - reserved >= $3 AND cost_value >= $4
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty_base)
                .bind(allocation.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "采购退货扣减失败（余额或成本不足）：warehouse={} sku={} qty={}",
                        warehouse_id.get(),
                        line.sku_id.get(),
                        line.qty_base
                    )));
                }

                // `ux_movements_purchase_return_item (ref_id)` 兜底：同一退货明细只过账一次。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, created_by)
                    VALUES ($1, $2, 'purchase_return_out', $3, $4, $5,
                            'purchase_return_item', $6, $7)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(-line.qty_base)
                .bind(allocation.unit_cost)
                .bind(-allocation.amount)
                .bind(line.return_item_id)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                costs.push(PurchaseReturnOutCost {
                    return_item_id: line.return_item_id,
                    sku_id: line.sku_id,
                    qty_base: line.qty_base,
                    unit_cost: allocation.unit_cost,
                    amount: allocation.amount,
                });
            }

            if gaps.is_empty() {
                Ok(costs)
            } else {
                // 整单失败：可用库存不足的行不进账，由调用方回滚已改的行。
                Err(AppError::StockInsufficient(gaps))
            }
        })
    }

    fn snapshot_balances<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<b2b_modules::BalanceRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT sku_id, on_hand, reserved, cost_value FROM stock_balances
                 WHERE warehouse_id = $1
                   AND ($2::bigint[] IS NULL OR sku_id = ANY($2))
                 ORDER BY sku_id
                "#,
            )
            .bind(warehouse_id.get())
            .bind(sku_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(b2b_modules::BalanceRow {
                        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                        on_hand: row.try_get("on_hand").map_err(map_sqlx_error)?,
                        reserved: row.try_get("reserved").map_err(map_sqlx_error)?,
                        cost_value: row.try_get("cost_value").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn lock_balance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_id: SkuId,
    ) -> BoxFuture<'a, Result<Option<BalanceSnapshot>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT on_hand, reserved, cost_value FROM stock_balances
                 WHERE warehouse_id = $1 AND sku_id = $2
                 FOR UPDATE
                "#,
            )
            .bind(warehouse_id.get())
            .bind(sku_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            Ok(Some(BalanceSnapshot {
                on_hand: row.try_get("on_hand").map_err(map_sqlx_error)?,
                reserved: row.try_get("reserved").map_err(map_sqlx_error)?,
                cost_value: row.try_get("cost_value").map_err(map_sqlx_error)?,
            }))
        })
    }

    fn lock_active_reservations<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_id: SkuId,
    ) -> BoxFuture<'a, Result<Vec<ActiveReservation>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（R3 / M4-08）：预留行按 order_id、id 升序，先于库存行。
            let rows = sqlx::query(
                r#"
                SELECT id, order_id, sku_id, qty FROM reservations
                 WHERE warehouse_id = $1 AND sku_id = $2 AND status = 'active'
                 ORDER BY order_id, sku_id
                 FOR UPDATE
                "#,
            )
            .bind(warehouse_id.get())
            .bind(sku_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(ActiveReservation {
                        id: row.try_get("id").map_err(map_sqlx_error)?,
                        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
                        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn list_active_order_ids<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if sku_ids.is_empty() {
                return Ok(Vec::new());
            }
            // 只读、不加锁：换仓前先找出受影响订单，再按订单行锁串行化（评审 B1）。
            let rows = sqlx::query(
                r#"
                SELECT DISTINCT order_id FROM reservations
                 WHERE warehouse_id = $1 AND sku_id = ANY($2) AND status = 'active'
                 ORDER BY order_id
                "#,
            )
            .bind(warehouse_id.get())
            .bind(sku_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| row.try_get("order_id").map_err(map_sqlx_error))
                .collect()
        })
    }

    fn lock_order_reservations<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        order_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<ActiveReservation>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if order_ids.is_empty() {
                return Ok(Vec::new());
            }
            // 锁序（R3 / M4-08）：预留行按 order_id、sku_id 升序，先于库存行。
            let rows = sqlx::query(
                r#"
                SELECT id, order_id, sku_id, qty FROM reservations
                 WHERE warehouse_id = $1 AND order_id = ANY($2) AND status = 'active'
                 ORDER BY order_id, sku_id
                 FOR UPDATE
                "#,
            )
            .bind(warehouse_id.get())
            .bind(order_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(ActiveReservation {
                        id: row.try_get("id").map_err(map_sqlx_error)?,
                        order_id: row.try_get("order_id").map_err(map_sqlx_error)?,
                        sku_id: row.try_get("sku_id").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn lock_balance_rows<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_id: SkuId,
        warehouse_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 评审 P1：余额行必须按 warehouse_id 升序取锁，避免「源仓 id > 目标仓」时反向成环。
            let mut ids: Vec<i64> = warehouse_ids.to_vec();
            ids.sort_unstable();
            ids.dedup();
            sqlx::query(
                r#"
                SELECT warehouse_id FROM stock_balances
                 WHERE sku_id = $1 AND warehouse_id = ANY($2)
                 ORDER BY warehouse_id
                 FOR UPDATE
                "#,
            )
            .bind(sku_id.get())
            .bind(ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn move_order_reservations<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
        from_warehouse_id: WarehouseId,
        to_warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 评审 B1：以订单为单位迁移**全部** active 预留，保持「一单一仓」。
            let rows = sqlx::query(
                r#"
                SELECT id, sku_id, qty FROM reservations
                 WHERE order_id = $1 AND warehouse_id = $2 AND status = 'active'
                 ORDER BY sku_id
                 FOR UPDATE
                "#,
            )
            .bind(order_id)
            .bind(from_warehouse_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if rows.is_empty() {
                return Ok(());
            }

            let mut gaps: Vec<FieldError> = Vec::new();
            for row in &rows {
                let reservation_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
                let sku: i64 = row.try_get("sku_id").map_err(map_sqlx_error)?;
                let qty: i64 = row.try_get("qty").map_err(map_sqlx_error)?;

                // 两仓余额行按 warehouse_id 升序取锁（与 lock_balance_pair 同序）。
                sqlx::query(
                    r#"
                    SELECT warehouse_id FROM stock_balances
                     WHERE sku_id = $1 AND warehouse_id = ANY($2)
                     ORDER BY warehouse_id
                     FOR UPDATE
                    "#,
                )
                .bind(sku)
                .bind(vec![from_warehouse_id.get(), to_warehouse_id.get()])
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let released = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET reserved = reserved - $3, version = version + 1, updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2 AND reserved >= $3
                    RETURNING reserved
                    "#,
                )
                .bind(from_warehouse_id.get())
                .bind(sku)
                .bind(qty)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if released.is_none() {
                    return Err(AppError::Internal(format!(
                        "换仓释放锁定时余额不足：order={order_id} warehouse={} sku={sku} qty={qty}",
                        from_warehouse_id.get()
                    )));
                }

                let reserved = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET reserved = reserved + $3, version = version + 1, updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2 AND on_hand - reserved >= $3
                    RETURNING reserved
                    "#,
                )
                .bind(to_warehouse_id.get())
                .bind(sku)
                .bind(qty)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if reserved.is_none() {
                    // 目标仓该 SKU 可用不足：整单失败（调用方回滚），不得部分迁移。
                    gaps.push(FieldError::new(
                        "disposition_warehouse_id",
                        format!("目标仓 sku={sku} 可用库存不足，缺 {qty} 件（基础单位）"),
                    ));
                    continue;
                }

                let moved = sqlx::query(
                    r#"
                    UPDATE reservations
                       SET warehouse_id = $2
                     WHERE id = $1 AND status = 'active' AND warehouse_id = $3
                    "#,
                )
                .bind(reservation_id)
                .bind(to_warehouse_id.get())
                .bind(from_warehouse_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if moved.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "换仓时预留行状态已变更：reservation={reservation_id}"
                    )));
                }

                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
                    VALUES ($1, $2, 'release', 0, $3, 'order', $4)
                    "#,
                )
                .bind(from_warehouse_id.get())
                .bind(sku)
                .bind(-qty)
                .bind(order_id)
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
                .bind(to_warehouse_id.get())
                .bind(sku)
                .bind(qty)
                .bind(order_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            if gaps.is_empty() {
                Ok(())
            } else {
                Err(AppError::StockInsufficient(gaps))
            }
        })
    }

    fn post_variance_loss_marker<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        outbound_item_id: i64,
        sku_id: SkuId,
        reason: &'a str,
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 评审 P2-1：差异核销报损单不动余额，但补一条**零数量**流水，
            // 让「报损单 ↔ 流水」可 1:1 勾稽；`ux_movements_outbound_item` 兜底不重复。
            // 余额行不存在时先建零行（满足 `(on_hand = 0) = (cost_value = 0)` 不变式）。
            sqlx::query(
                r#"
                INSERT INTO stock_balances
                  (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
                VALUES ($1, $2, 0, 0, 0, 1)
                ON CONFLICT (warehouse_id, sku_id) DO NOTHING
                "#,
            )
            .bind(warehouse_id.get())
            .bind(sku_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            sqlx::query(
                r#"
                INSERT INTO stock_movements
                  (warehouse_id, sku_id, kind, qty_delta, reserved_delta, amount_delta,
                   ref_type, ref_id, reason, created_by)
                VALUES ($1, $2, 'loss_out', 0, 0, 0, 'outbound_item', $3, $4, $5)
                "#,
            )
            .bind(warehouse_id.get())
            .bind(sku_id.get())
            .bind(outbound_item_id)
            .bind(reason)
            .bind(operator_user_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn release_reservation_qty<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_id: SkuId,
        takes: &'a [ReservationTake],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            for item in takes {
                let released = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET reserved = reserved - $3, version = version + 1, updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2 AND reserved >= $3
                    RETURNING reserved
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(sku_id.get())
                .bind(item.qty)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if released.is_none() {
                    return Err(AppError::Internal(format!(
                        "缺货释放锁定时余额不足：warehouse={} sku={} qty={}",
                        warehouse_id.get(),
                        sku_id.get(),
                        item.qty
                    )));
                }

                // 整行释放 → released；部分释放 → 保留 active 并扣减数量。
                let closed = sqlx::query(
                    r#"
                    UPDATE reservations
                       SET status = CASE WHEN qty = $2 THEN 'released' ELSE status END,
                           closed_at = CASE WHEN qty = $2 THEN now() ELSE closed_at END,
                           qty = CASE WHEN qty = $2 THEN qty ELSE qty - $2 END
                     WHERE id = $1 AND status = 'active' AND qty >= $2
                    "#,
                )
                .bind(item.reservation_id)
                .bind(item.qty)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if closed.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "缺货释放时预留行状态已变更：reservation={}",
                        item.reservation_id
                    )));
                }

                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, reserved_delta, ref_type, ref_id)
                    VALUES ($1, $2, 'release', 0, $3, 'order', $4)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(sku_id.get())
                .bind(-item.qty)
                .bind(item.order_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(())
        })
    }

    fn count_post<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [CountPostLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<CountPostResult>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let mut results: Vec<CountPostResult> = Vec::with_capacity(lines.len());

            // 锁序（R3 / M4-08）：库存行按 sku_id 严格升序逐行过账。
            for line in lines {
                if line.diff_qty == 0 {
                    continue;
                }
                let balance = sqlx::query(
                    r#"
                    SELECT on_hand, reserved, cost_value FROM stock_balances
                     WHERE warehouse_id = $1 AND sku_id = $2
                     FOR UPDATE
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                let (on_hand, cost_value) = match &balance {
                    Some(row) => (
                        row.try_get::<i64, _>("on_hand").map_err(map_sqlx_error)?,
                        row.try_get::<Decimal, _>("cost_value")
                            .map_err(map_sqlx_error)?,
                    ),
                    None => (0_i64, Decimal::ZERO),
                };

                if line.diff_qty > 0 {
                    // 盘盈：有可用成本按当前均价，无可用成本必须录入（U179）。
                    let unit_cost = if on_hand > 0 && cost_value > Decimal::ZERO {
                        (cost_value / Decimal::from(on_hand)).round_dp(COST_SCALE)
                    } else {
                        match line.unit_cost {
                            Some(cost) if cost > Decimal::ZERO => cost,
                            _ => {
                                return Err(AppError::Validation(vec![FieldError::new(
                                    "unit_cost",
                                    "盘盈且仓库无可用成本，必须录入单位成本",
                                )]));
                            }
                        }
                    };
                    let amount = (unit_cost * Decimal::from(line.diff_qty)).round_dp(COST_SCALE);
                    if amount <= Decimal::ZERO {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "unit_cost",
                            "盘盈金额必须大于 0",
                        )]));
                    }

                    sqlx::query(
                        r#"
                        INSERT INTO stock_balances
                          (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
                        VALUES ($1, $2, $3, 0, $4, 1)
                        ON CONFLICT (warehouse_id, sku_id) DO UPDATE
                           SET on_hand = stock_balances.on_hand + EXCLUDED.on_hand,
                               cost_value = stock_balances.cost_value + EXCLUDED.cost_value,
                               version = stock_balances.version + 1,
                               updated_at = now()
                        "#,
                    )
                    .bind(warehouse_id.get())
                    .bind(line.sku_id.get())
                    .bind(line.diff_qty)
                    .bind(amount)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

                    // `ux_movements_stock_count_item (ref_id)` 兜底：同一盘点明细只过账一次。
                    sqlx::query(
                        r#"
                        INSERT INTO stock_movements
                          (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                           ref_type, ref_id, created_by)
                        VALUES ($1, $2, 'count_gain', $3, $4, $5, 'stock_count_item', $6, $7)
                        "#,
                    )
                    .bind(warehouse_id.get())
                    .bind(line.sku_id.get())
                    .bind(line.diff_qty)
                    .bind(unit_cost)
                    .bind(amount)
                    .bind(line.count_item_id)
                    .bind(operator_user_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

                    results.push(CountPostResult {
                        count_item_id: line.count_item_id,
                        sku_id: line.sku_id,
                        movement_kind: "count_gain".to_owned(),
                        qty: line.diff_qty,
                        unit_cost,
                        amount,
                    });
                    continue;
                }

                // 盘亏：按当前均价结转，出清一次结平。
                let qty = -line.diff_qty;
                let Some(allocation) = allocate(qty, on_hand, cost_value) else {
                    return Err(AppError::Internal(format!(
                        "盘亏过账失败（账面不足）：warehouse={} sku={} qty={} on_hand={}",
                        warehouse_id.get(),
                        line.sku_id.get(),
                        qty,
                        on_hand
                    )));
                };
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand - $3,
                           cost_value = CASE WHEN on_hand = $3 THEN 0 ELSE cost_value - $4 END,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                       AND on_hand >= $3 AND cost_value >= $4
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(qty)
                .bind(allocation.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "盘亏扣减失败（余额或成本不足）：warehouse={} sku={} qty={}",
                        warehouse_id.get(),
                        line.sku_id.get(),
                        qty
                    )));
                }

                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, created_by)
                    VALUES ($1, $2, 'count_loss', $3, $4, $5, 'stock_count_item', $6, $7)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(-qty)
                .bind(allocation.unit_cost)
                .bind(-allocation.amount)
                .bind(line.count_item_id)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                results.push(CountPostResult {
                    count_item_id: line.count_item_id,
                    sku_id: line.sku_id,
                    movement_kind: "count_loss".to_owned(),
                    qty,
                    unit_cost: allocation.unit_cost,
                    amount: allocation.amount,
                });
            }

            Ok(results)
        })
    }

    fn transfer_out<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [TransferOutLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<TransferOutCost>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let mut costs: Vec<TransferOutCost> = Vec::with_capacity(lines.len());
            let mut gaps: Vec<FieldError> = Vec::new();

            // 锁序（R3 / M4-08）：库存行按 sku_id 非降序加锁；不消耗锁定量。
            for (index, line) in lines.iter().enumerate() {
                let balance = sqlx::query(
                    r#"
                    SELECT on_hand, reserved, cost_value FROM stock_balances
                     WHERE warehouse_id = $1 AND sku_id = $2
                     FOR UPDATE
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let Some(balance) = balance else {
                    gaps.push(FieldError::at(
                        index,
                        "qty",
                        format!("sku={} 缺 {} 件（基础单位）", line.sku_id.get(), line.qty),
                    ));
                    continue;
                };
                let on_hand: i64 = balance.try_get("on_hand").map_err(map_sqlx_error)?;
                let reserved: i64 = balance.try_get("reserved").map_err(map_sqlx_error)?;
                let cost_value: Decimal = balance.try_get("cost_value").map_err(map_sqlx_error)?;
                let available = (on_hand - reserved).max(0);
                if available < line.qty {
                    gaps.push(FieldError::at(
                        index,
                        "qty",
                        format!(
                            "sku={} 缺 {} 件（基础单位）",
                            line.sku_id.get(),
                            line.qty - available
                        ),
                    ));
                    continue;
                }
                let Some(allocation) = allocate(line.qty, on_hand, cost_value) else {
                    gaps.push(FieldError::at(
                        index,
                        "qty",
                        format!(
                            "sku={} 缺 {} 件（基础单位）",
                            line.sku_id.get(),
                            line.qty - on_hand.max(0)
                        ),
                    ));
                    continue;
                };

                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand - $3,
                           cost_value = CASE WHEN on_hand = $3 THEN 0 ELSE cost_value - $4 END,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                       AND on_hand - reserved >= $3 AND cost_value >= $4
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty)
                .bind(allocation.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "调拨调出扣减失败（余额或成本不足）：warehouse={} sku={} qty={}",
                        warehouse_id.get(),
                        line.sku_id.get(),
                        line.qty
                    )));
                }

                // `ux_movements_transfer_out_item (ref_id)` 兜底：同一调拨明细只调出一次。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, created_by)
                    VALUES ($1, $2, 'transfer_out', $3, $4, $5, 'transfer_item', $6, $7)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(-line.qty)
                .bind(allocation.unit_cost)
                .bind(-allocation.amount)
                .bind(line.transfer_item_id)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                costs.push(TransferOutCost {
                    transfer_item_id: line.transfer_item_id,
                    sku_id: line.sku_id,
                    qty: line.qty,
                    unit_cost: allocation.unit_cost,
                    amount: allocation.amount,
                });
            }

            if gaps.is_empty() {
                Ok(costs)
            } else {
                // 整单失败（U174）：不足的行不进账，由调用方回滚已改的行。
                Err(AppError::StockInsufficient(gaps))
            }
        })
    }

    fn transfer_in<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [TransferInLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（R3 / M4-08）：库存行按 sku_id 非降序；金额按调出成本。
            for line in lines {
                sqlx::query(
                    r#"
                    INSERT INTO stock_balances
                      (warehouse_id, sku_id, on_hand, reserved, cost_value, version)
                    VALUES ($1, $2, $3, 0, $4, 1)
                    ON CONFLICT (warehouse_id, sku_id) DO UPDATE
                       SET on_hand = stock_balances.on_hand + EXCLUDED.on_hand,
                           cost_value = stock_balances.cost_value + EXCLUDED.cost_value,
                           version = stock_balances.version + 1,
                           updated_at = now()
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty)
                .bind(line.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                // `ux_movements_transfer_in_item (ref_id)` 兜底：同一调拨明细只入账一次。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, created_by)
                    VALUES ($1, $2, 'transfer_in', $3, $4, $5, 'transfer_item', $6, $7)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty)
                .bind(line.unit_cost)
                .bind(line.amount)
                .bind(line.transfer_item_id)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(())
        })
    }

    fn stock_outbound_post<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        movement_kind: &'a str,
        reason: &'a str,
        lines: &'a [StockOutboundPostLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<StockOutboundPostCost>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let mut costs: Vec<StockOutboundPostCost> = Vec::with_capacity(lines.len());
            let mut gaps: Vec<FieldError> = Vec::new();

            // 锁序（R3 / M4-08）：库存行按 sku_id 非降序；不消耗锁定量。
            for (index, line) in lines.iter().enumerate() {
                let balance = sqlx::query(
                    r#"
                    SELECT on_hand, reserved, cost_value FROM stock_balances
                     WHERE warehouse_id = $1 AND sku_id = $2
                     FOR UPDATE
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let Some(balance) = balance else {
                    gaps.push(FieldError::at(
                        index,
                        "qty",
                        format!("sku={} 缺 {} 件（基础单位）", line.sku_id.get(), line.qty),
                    ));
                    continue;
                };
                let on_hand: i64 = balance.try_get("on_hand").map_err(map_sqlx_error)?;
                let reserved: i64 = balance.try_get("reserved").map_err(map_sqlx_error)?;
                let cost_value: Decimal = balance.try_get("cost_value").map_err(map_sqlx_error)?;
                let available = (on_hand - reserved).max(0);
                if available < line.qty {
                    gaps.push(FieldError::at(
                        index,
                        "qty",
                        format!(
                            "sku={} 缺 {} 件（基础单位）",
                            line.sku_id.get(),
                            line.qty - available
                        ),
                    ));
                    continue;
                }
                let Some(allocation) = allocate(line.qty, on_hand, cost_value) else {
                    gaps.push(FieldError::at(
                        index,
                        "qty",
                        format!(
                            "sku={} 缺 {} 件（基础单位）",
                            line.sku_id.get(),
                            line.qty - on_hand.max(0)
                        ),
                    ));
                    continue;
                };

                let updated = sqlx::query(
                    r#"
                    UPDATE stock_balances
                       SET on_hand = on_hand - $3,
                           cost_value = CASE WHEN on_hand = $3 THEN 0 ELSE cost_value - $4 END,
                           version = version + 1,
                           updated_at = now()
                     WHERE warehouse_id = $1 AND sku_id = $2
                       AND on_hand - reserved >= $3 AND cost_value >= $4
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(line.qty)
                .bind(allocation.amount)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::Internal(format!(
                        "报损/其他出库扣减失败（余额或成本不足）：warehouse={} sku={} qty={}",
                        warehouse_id.get(),
                        line.sku_id.get(),
                        line.qty
                    )));
                }

                // `ux_movements_outbound_item (ref_id)` 兜底：同一出库明细只过账一次；
                // `ck_movements_reason_required` 兜底报损/调整出库必须带原因。
                sqlx::query(
                    r#"
                    INSERT INTO stock_movements
                      (warehouse_id, sku_id, kind, qty_delta, unit_cost, amount_delta,
                       ref_type, ref_id, reason, created_by)
                    VALUES ($1, $2, $8, $3, $4, $5, 'outbound_item', $6, $7, $9)
                    "#,
                )
                .bind(warehouse_id.get())
                .bind(line.sku_id.get())
                .bind(-line.qty)
                .bind(allocation.unit_cost)
                .bind(-allocation.amount)
                .bind(line.outbound_item_id)
                .bind(reason)
                .bind(movement_kind)
                .bind(operator_user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                costs.push(StockOutboundPostCost {
                    outbound_item_id: line.outbound_item_id,
                    sku_id: line.sku_id,
                    qty: line.qty,
                    unit_cost: allocation.unit_cost,
                    amount: allocation.amount,
                });
            }

            if gaps.is_empty() {
                Ok(costs)
            } else {
                Err(AppError::StockInsufficient(gaps))
            }
        })
    }
}
