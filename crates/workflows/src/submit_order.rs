//! 「提交订单」用例编排骨架。
//!
//! 真实规则（M2）：报价未过期 → 整单锁库 → 取号 → 落单 → 券占用 → outbox。
//! M0 只固定依赖方向与调用顺序：platform → inventory → trade，
//! 每一步都必须经模块门面，HTTP 层不得越层写库存表。

use std::sync::Arc;

use b2b_core::{AppError, DocumentNo, OrderId};
use b2b_modules::{
    InventoryFacade, PlatformFacade, ReservationLine, SubmitOrderInput, TradeFacade,
};
use chrono::Utc;

/// 提交订单用例。
#[derive(Clone)]
pub struct SubmitOrderWorkflow {
    platform: Arc<PlatformFacade>,
    inventory: Arc<InventoryFacade>,
    trade: Arc<TradeFacade>,
}

impl SubmitOrderWorkflow {
    #[must_use]
    pub fn new(
        platform: Arc<PlatformFacade>,
        inventory: Arc<InventoryFacade>,
        trade: Arc<TradeFacade>,
    ) -> Self {
        Self {
            platform,
            inventory,
            trade,
        }
    }

    /// 执行提交订单。骨架阶段返回第一个门面的 `NOT_IMPLEMENTED`，用于守住调用顺序。
    pub async fn execute(&self, input: SubmitOrderInput) -> Result<DocumentNo, AppError> {
        // 订单 id 由 trade 分配后贯穿库存预留与落单（M2 接入真实分配）。
        let order_id = OrderId::new(0);
        let business_date = input
            .requested_date
            .unwrap_or_else(|| Utc::now().date_naive());

        // 1) 取号：必须与落单同事务（M2 落到同一个 commit 里）。
        let order_no = self.platform.next_document_no("XS", business_date).await?;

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
            .reserve(order_id, input.warehouse_id, &lines)
            .await?;

        // 3) 落单：状态迁移走条件更新，0 行即 409。
        let persisted = self.trade.submit_order(order_id, &input).await?;

        if persisted != order_no {
            return Err(AppError::Internal(format!(
                "落单返回的单号 {persisted} 与已取号 {order_no} 不一致"
            )));
        }
        Ok(persisted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::{CustomerId, Money, Quantity, QuoteId, SkuId, WarehouseId};

    fn sample_input() -> SubmitOrderInput {
        SubmitOrderInput {
            quote_id: QuoteId::new(1),
            customer_id: CustomerId::new(2),
            warehouse_id: WarehouseId::new(3),
            acting_identity_id: None,
            idempotency_key: "idem-1".to_owned(),
            goods_amount: Money::from_cent(6000),
            payable: Money::from_cent(6000),
            requested_date: None,
            lines: vec![b2b_modules::SubmitOrderLine {
                sku_id: SkuId::new(4),
                qty: Quantity::new(12),
            }],
        }
    }

    #[tokio::test]
    async fn skeleton_workflow_stops_at_first_unimplemented_facade() {
        let workflow = SubmitOrderWorkflow::new(
            Arc::new(PlatformFacade::new()),
            Arc::new(InventoryFacade::new()),
            Arc::new(TradeFacade::new()),
        );

        let err = workflow.execute(sample_input()).await.unwrap_err();

        assert!(
            matches!(err, AppError::NotImplemented("platform::next_document_no")),
            "应当先取号：取号是单据创建的前置，实际错误：{err:?}"
        );
    }
}
