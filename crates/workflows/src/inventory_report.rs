//! 库存只读报表：期初导入后核对「流水来源、库存金额、历史订单数」（U39）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, TransactionHandle};
use b2b_modules::{InventoryFacade, StockBalanceView, StockMovementView, TradeFacade};

/// 库存核对结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockReport {
    pub balance: Vec<StockBalanceView>,
    pub movements: Vec<StockMovementView>,
    /// 历史销售订单数：期初导入后必须为 0（不迁移历史订单）。
    pub sales_order_count: i64,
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

    pub async fn stock(&self, sku_code: &str) -> Result<StockReport, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let balance = self.inventory.stock_balances(&mut *tx, sku_code).await?;
            let movements = self
                .inventory
                .stock_movements(&mut *tx, sku_code, 50)
                .await?;
            let sales_order_count = self
                .trade
                .count_historical_orders(&mut *tx, sku_code)
                .await?;
            Ok(StockReport {
                balance,
                movements,
                sales_order_count,
            })
        }
        .await;
        finish(tx, result).await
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
