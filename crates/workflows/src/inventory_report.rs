//! 库存只读报表：期初导入后核对「流水来源、库存金额、历史订单数」（U39）。
//!
//! 数据范围（安全复核 M1）：受限仓库的组只能看到 `DataScope.warehouse_ids` 内的余额与流水；
//! 受限但仓库集合为空时 fail-closed（直接 403），不能退化成「看全部仓库」。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, TransactionHandle};
use b2b_modules::{DataScope, InventoryFacade, StockBalanceView, StockMovementView, TradeFacade};

/// 库存核对结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockReport {
    pub balance: Vec<StockBalanceView>,
    pub movements: Vec<StockMovementView>,
    /// 历史销售订单数：期初导入后必须为 0（不迁移历史订单）。
    pub sales_order_count: i64,
    /// 历史销售订单数按仓库分组（`(warehouse_id, count)`），供前端按所选仓库过滤。
    pub sales_order_counts: Vec<(i64, i64)>,
}

impl StockReport {
    #[must_use]
    pub fn on_hand_total(&self) -> i64 {
        self.balance.iter().map(|row| row.on_hand).sum()
    }

    #[must_use]
    pub fn cost_value_cent_total(&self) -> i64 {
        self.balance.iter().map(|row| row.cost_value_cent).sum()
    }
}

/// 库存只读报表用例。
#[derive(Clone)]
pub struct InventoryReportWorkflow {
    uow: Arc<dyn UnitOfWork>,
    inventory: Arc<InventoryFacade>,
    trade: Arc<TradeFacade>,
}

impl InventoryReportWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        inventory: Arc<InventoryFacade>,
        trade: Arc<TradeFacade>,
    ) -> Self {
        Self {
            uow,
            inventory,
            trade,
        }
    }

    /// 按规格编码出库存报表。`scope` 是操作者的数据范围：受限组只返回授权仓库的行。
    pub async fn stock(&self, sku_code: &str, scope: &DataScope) -> Result<StockReport, AppError> {
        let warehouses = warehouses_in_scope(scope)?;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let balance = self.inventory.balances(&mut *tx, sku_code).await?;
            let movements = self.inventory.movements(&mut *tx, sku_code, 50).await?;
            let sales_order_counts = self
                .trade
                .historical_order_counts(&mut *tx, sku_code, warehouses)
                .await?;
            let sales_order_count = sales_order_counts.iter().map(|(_, count)| *count).sum();
            Ok(StockReport {
                balance: restrict_balance(balance, warehouses),
                movements: restrict_movements(movements, warehouses),
                sales_order_count,
                sales_order_counts,
            })
        }
        .await;
        finish(tx, result).await
    }
}

/// 受限范围必须给出仓库集合：空集合 fail-closed（不返回任何仓库的库存与成本）。
fn warehouses_in_scope(scope: &DataScope) -> Result<Option<&[i64]>, AppError> {
    match scope.visible_warehouses() {
        Some([]) => Err(AppError::Forbidden),
        other => Ok(other),
    }
}

fn restrict_balance(
    rows: Vec<StockBalanceView>,
    warehouses: Option<&[i64]>,
) -> Vec<StockBalanceView> {
    match warehouses {
        None => rows,
        Some(ids) => rows
            .into_iter()
            .filter(|row| ids.contains(&row.warehouse_id.get()))
            .collect(),
    }
}

fn restrict_movements(
    rows: Vec<StockMovementView>,
    warehouses: Option<&[i64]>,
) -> Vec<StockMovementView> {
    match warehouses {
        None => rows,
        Some(ids) => rows
            .into_iter()
            .filter(|row| ids.contains(&row.warehouse_id.get()))
            .collect(),
    }
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "库存报表回滚失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::{SkuId, WarehouseId};
    use b2b_modules::{CustomerScope, SalespersonScope};

    fn scope(all_warehouses: bool, warehouse_ids: Vec<i64>) -> DataScope {
        DataScope {
            warehouse_ids,
            all_warehouses,
            salesperson_scope: SalespersonScope::All,
            customer_scope: CustomerScope::All,
            months_limit: None,
        }
    }

    fn balance(warehouse_id: i64) -> StockBalanceView {
        StockBalanceView {
            warehouse_id: WarehouseId::new(warehouse_id),
            warehouse_name: format!("仓{warehouse_id}"),
            sku_id: SkuId::new(1),
            on_hand: 10,
            reserved: 0,
            cost_value_cent: 100,
        }
    }

    fn movement(warehouse_id: i64) -> StockMovementView {
        StockMovementView {
            movement_id: warehouse_id,
            warehouse_id: WarehouseId::new(warehouse_id),
            kind: "opening".to_owned(),
            qty_delta: 10,
            amount_cent: 100,
            ref_type: None,
            ref_no: None,
        }
    }

    #[test]
    fn restricted_scope_keeps_only_authorized_warehouses() {
        let rows = vec![balance(1), balance(2), balance(3)];
        let kept = restrict_balance(rows, Some(&[2]));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].warehouse_id.get(), 2);

        let movements = vec![movement(1), movement(2), movement(3)];
        let kept = restrict_movements(movements, Some(&[1, 3]));
        assert_eq!(
            kept.iter()
                .map(|row| row.warehouse_id.get())
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
    }

    #[test]
    fn all_warehouses_scope_keeps_everything() {
        assert!(
            warehouses_in_scope(&scope(true, Vec::new()))
                .unwrap()
                .is_none()
        );
        let rows = vec![balance(1), balance(2)];
        assert_eq!(restrict_balance(rows, None).len(), 2);
    }

    #[test]
    fn restricted_scope_without_warehouses_fails_closed() {
        let err = warehouses_in_scope(&scope(false, Vec::new())).expect_err("空范围必须拒绝");
        assert_eq!(err.code(), "FORBIDDEN");
        assert_eq!(err.http_status(), 403);
        assert_eq!(
            warehouses_in_scope(&scope(false, vec![7])).unwrap(),
            Some([7].as_slice())
        );
    }
}
