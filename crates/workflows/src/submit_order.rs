//! 「提交订单」用例编排骨架。
//!
//! 真实规则（M2）：报价未过期 → 整单锁库 → 取号 → 落单 → 券占用 → outbox。
//! M0 只固定三件事：依赖方向（platform/inventory/trade 三个门面）、事务边界（本层开启）、
//! 调用顺序。每一步都必须经模块门面，HTTP 层不得越层写库存表。

use std::sync::Arc;

use b2b_core::ports::{TransactionHandle, UnitOfWork};
use b2b_core::{AppError, DocumentNo, OrderId};
use b2b_modules::{
    InventoryFacade, PlatformFacade, ReservationLine, SubmitOrderInput, TradeFacade,
};
use chrono::Utc;
use tracing::warn;

/// 提交订单用例。
#[derive(Clone)]
pub struct SubmitOrderWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    inventory: Arc<InventoryFacade>,
    trade: Arc<TradeFacade>,
}

impl SubmitOrderWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        inventory: Arc<InventoryFacade>,
        trade: Arc<TradeFacade>,
    ) -> Self {
        Self {
            uow,
            platform,
            inventory,
            trade,
        }
    }

    /// 执行提交订单：事务边界在这里，门面只在句柄上写。
    pub async fn execute(&self, input: SubmitOrderInput) -> Result<DocumentNo, AppError> {
        let mut tx = self.uow.begin().await?;

        match self.run(&mut *tx, input).await {
            Ok(order_no) => {
                tx.commit().await?;
                Ok(order_no)
            }
            Err(err) => {
                // 回滚失败不能覆盖业务错误，但必须留痕（否则连接状态异常会被忽视）。
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "提交订单失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 事务内的实际步骤。所有门面调用共享同一个 `tx`。
    async fn run(
        &self,
        tx: &mut dyn TransactionHandle,
        input: SubmitOrderInput,
    ) -> Result<DocumentNo, AppError> {
        // 订单 id 贯穿库存预留与落单：先分配，再锁库、取号、落单。
        let order_id: OrderId = self.trade.allocate_order_id(tx).await?;
        let business_date = input
            .requested_date
            .unwrap_or_else(|| Utc::now().date_naive());

        // 1) 取号：与落单同事务，取号失败不回收复用（C23）。
        let order_no = self
            .platform
            .next_document_no(tx, "XS", business_date)
            .await?;

        // 2) 整单锁定：任一行不足则整单失败（STOCK_INSUFFICIENT）。
        let lines: Vec<ReservationLine> = input
            .lines
            .iter()
            .map(|line| ReservationLine {
                sku_id: line.sku_id,
                qty: line.qty,
            })
            .collect();
        self.inventory
            .reserve(tx, order_id, input.warehouse_id, &lines)
            .await?;

        // 3) 落单：状态迁移走条件更新，0 行即 409。
        self.trade
            .submit_order(tx, order_id, &order_no, &input)
            .await?;

        Ok(order_no)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::ports::{BoxFuture, TransactionHandle};
    use b2b_core::{CustomerId, Money, Quantity, QuoteId, SkuId, WarehouseId};
    use b2b_modules::{DocumentSequenceRepository, OrderRepository, ReservationRepository};
    use std::any::Any;
    use std::sync::Mutex;

    /// 记录事务动作与门面调用顺序，验证「失败必回滚」。
    #[derive(Debug, Default)]
    struct FakeUow {
        log: Arc<Mutex<Vec<String>>>,
    }

    impl FakeUow {
        fn new() -> Self {
            Self::default()
        }

        fn calls(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    impl UnitOfWork for FakeUow {
        fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
            Box::pin(async {
                Ok(Box::new(FakeTransaction {
                    log: Arc::clone(&self.log),
                }) as Box<dyn TransactionHandle>)
            })
        }

        fn begin_funds(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
            self.begin()
        }
    }

    #[derive(Debug)]
    struct FakeTransaction {
        log: Arc<Mutex<Vec<String>>>,
    }

    impl TransactionHandle for FakeTransaction {
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }

        fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
            Box::pin(async move {
                self.log.lock().unwrap().push("commit".to_owned());
                Ok(())
            })
        }

        fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
            Box::pin(async move {
                self.log.lock().unwrap().push("rollback".to_owned());
                Ok(())
            })
        }
    }

    /// 仅实现取号，其余端口一律未实现：用于验证失败路径的事务语义。
    #[derive(Debug, Default, Clone, Copy)]
    struct OnlySequence;

    impl DocumentSequenceRepository for OnlySequence {
        fn next_document_no<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _prefix: &'a str,
            _date: chrono::NaiveDate,
        ) -> BoxFuture<'a, Result<DocumentNo, AppError>> {
            Box::pin(async {
                DocumentNo::parse("XS202612150001")
                    .map_err(|err| AppError::Internal(err.to_string()))
            })
        }
    }

    impl OrderRepository for OnlySequence {
        fn allocate_order_id<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
        ) -> BoxFuture<'a, Result<OrderId, AppError>> {
            Box::pin(async { Ok(OrderId::new(1)) })
        }

        fn submit_order<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_id: OrderId,
            _order_no: &'a DocumentNo,
            _input: &'a SubmitOrderInput,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("trade::submit_order")) })
        }

        fn cancel_order<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_no: &'a DocumentNo,
            _reason: &'a str,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("trade::cancel_order")) })
        }
    }

    impl ReservationRepository for OnlySequence {
        fn reserve<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_id: OrderId,
            _warehouse_id: WarehouseId,
            _lines: &'a [ReservationLine],
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("inventory::reserve")) })
        }

        fn release<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_id: OrderId,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("inventory::release")) })
        }

        fn consume<'a>(
            &'a self,
            _tx: &'a mut dyn TransactionHandle,
            _order_id: OrderId,
        ) -> BoxFuture<'a, Result<(), AppError>> {
            Box::pin(async { Err(AppError::NotImplemented("inventory::consume")) })
        }
    }

    fn sample_input() -> SubmitOrderInput {
        SubmitOrderInput {
            quote_id: QuoteId::new(1),
            customer_id: CustomerId::new(2),
            warehouse_id: WarehouseId::new(3),
            acting_identity_id: None,
            idempotency_key: "idem-1".to_owned(),
            goods_amount: Money::from_cent(6000),
            payable: Money::from_cent(6000),
            requested_date: Some(chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()),
            lines: vec![b2b_modules::SubmitOrderLine {
                sku_id: SkuId::new(4),
                qty: Quantity::new(12),
            }],
        }
    }

    #[tokio::test]
    async fn facade_failure_is_returned_and_transaction_is_rolled_back() {
        let repo = Arc::new(OnlySequence);
        let uow = Arc::new(FakeUow::new());
        let workflow = SubmitOrderWorkflow::new(
            uow.clone(),
            Arc::new(PlatformFacade::new(repo.clone())),
            Arc::new(InventoryFacade::new(repo.clone())),
            Arc::new(TradeFacade::new(repo)),
        );

        let err = workflow.execute(sample_input()).await.unwrap_err();

        assert!(
            matches!(err, AppError::NotImplemented("inventory::reserve")),
            "取号后应当进入锁库，实际错误：{err:?}"
        );
        assert_eq!(
            uow.calls(),
            vec!["rollback".to_owned()],
            "用例失败必须回滚，不得提交半截数据"
        );
    }
}
