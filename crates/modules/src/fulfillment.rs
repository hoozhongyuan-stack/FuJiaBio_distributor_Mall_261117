//! fulfillment 模块：销售出库单（唯一写入主权）。
//!
//! 职责边界（`design/state-machines.md` §7 / M3 §3.1 O8）：
//! - `outbounds` + `outbound_items` 只允许本模块经 [`OutboundRepository`] 写入；
//! - 出库即生成配送任务（`delivery_tasks`，`status='pending_assign'`）并回填
//!   `delivery_notes.outbound_id`，两者与出库单**同一事务**，不允许分两次提交；
//! - 单据号由用例层经 `PlatformFacade::next_document_no` 取好后传入，
//!   本模块不自己取号（C23）。
//!
//! 本模块不碰库存：扣减与成本结转由 `InventoryFacade` 完成，用例层负责调用顺序。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, DocumentNo, OrderId, TransactionHandle, UserId, WarehouseId};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

/// 出库单的一行（数量为基础单位，成本取自库存结转结果）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleOutboundLine {
    pub sku_id: b2b_core::SkuId,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 创建销售出库单的入参。
#[derive(Debug, Clone)]
pub struct NewSaleOutbound {
    pub order_id: OrderId,
    pub warehouse_id: WarehouseId,
    /// `CK` 前缀出库单号（用例层取号，仓库层不得另行取号）。
    pub outbound_no: DocumentNo,
    /// `PS` 前缀配送任务号（与出库单同事务创建）。
    pub task_no: DocumentNo,
    pub operator_user_id: UserId,
    pub lines: Vec<SaleOutboundLine>,
}

/// 创建结果：出库单头 + 明细 id（`sale_out` 流水按明细幂等）。
#[derive(Debug, Clone)]
pub struct CreatedSaleOutbound {
    pub outbound_id: i64,
    pub outbound_no: String,
    pub warehouse_id: WarehouseId,
    pub total_cost: Decimal,
    pub confirmed_at: DateTime<Utc>,
    /// 与入参同序（`sku_id` 升序）。
    pub items: Vec<CreatedOutboundItem>,
}

/// 已落库的一条出库明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedOutboundItem {
    pub outbound_item_id: i64,
    pub sku_id: b2b_core::SkuId,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 出库单仓库端口（`outbounds` / `outbound_items` 的唯一出口）。
pub trait OutboundRepository: Send + Sync + std::fmt::Debug {
    /// 落销售出库单，并在同一事务里生成配送任务、回填送货单的 `outbound_id`。
    ///
    /// 一单一出库单：`ux_outbounds_sale_order` 兜底并发重复建单，
    /// 命中唯一冲突必须原样上抛，由用例层按「已出库」处理，不得静默吞掉。
    fn create_sale_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSaleOutbound,
    ) -> BoxFuture<'a, Result<CreatedSaleOutbound, AppError>>;
}

/// fulfillment 门面。
#[derive(Debug, Clone)]
pub struct OutboundFacade {
    outbounds: Arc<dyn OutboundRepository>,
}

impl OutboundFacade {
    #[must_use]
    pub fn new(outbounds: Arc<dyn OutboundRepository>) -> Self {
        Self { outbounds }
    }

    /// 落销售出库单（含配送任务与送货单回填），必须与库存扣减同事务。
    pub async fn create_sale_outbound(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSaleOutbound,
    ) -> Result<CreatedSaleOutbound, AppError> {
        if input.lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "lines",
                "销售出库至少需要一行商品",
            )]));
        }
        // 确定性锁序（AGENTS.md R3）：逐行按 sku_id 升序写库存与明细。
        if input
            .lines
            .windows(2)
            .any(|pair| pair[0].sku_id.get() >= pair[1].sku_id.get())
        {
            return Err(AppError::Internal(
                "出库明细必须按 sku_id 严格升序（确定性锁序）".to_owned(),
            ));
        }
        self.outbounds.create_sale_outbound(tx, input).await
    }
}
