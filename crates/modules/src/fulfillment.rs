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

use b2b_core::{
    AppError, BoxFuture, DocumentNo, IdentityId, OrderId, SkuId, TransactionHandle, UserId,
    WarehouseId,
};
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

/// 退货入库单的一行（含原销售出库成本，供验收回补定价）。
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnInboundItemRecord {
    pub order_item_id: i64,
    pub sku_id: SkuId,
    /// 应退数量（销售单位）。
    pub qty_expected: i64,
    pub qty_received: i64,
    pub qty_restock: i64,
    pub qty_damaged: i64,
    /// 销售单位换算为基础单位的倍数（`order_items.factor_to_base`）。
    pub factor_to_base: i64,
    /// 原销售出库单位成本（元）；拒收退回必须有值，缺失视为数据异常。
    pub unit_cost: Option<Decimal>,
}

/// 退货入库单（`return_inbounds` + 明细，只读视图）。
///
/// 三类来源共用一张单据：`cancel_after_outbound` / `delivery_shortage` /
/// `delivery_rejected`；M3-08 只创建与验收拒收退回，取消/少货由 M3-09 接入。
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnInboundRecord {
    pub inbound_id: i64,
    pub inbound_no: String,
    pub source: String,
    pub order_id: i64,
    pub order_no: String,
    pub order_status: String,
    /// 客户归属业务员（员工范围判定，与 `OrderSnapshot` 同源）。
    pub order_customer_salesperson_id: Option<IdentityId>,
    pub order_placed_at: DateTime<Utc>,
    pub warehouse_id: WarehouseId,
    pub delivery_task_id: Option<i64>,
    pub delivery_task_no: Option<String>,
    pub status: String,
    pub accepted_by: Option<i64>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub remark: Option<String>,
    pub items: Vec<ReturnInboundItemRecord>,
}

/// 拒收退回单的一行（应退 = 该订单行全部数量，销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRejectedInboundItem {
    pub order_item_id: i64,
    pub qty_expected: i64,
}

/// 整单拒收退回单（`source='delivery_rejected'`，一任务一张）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRejectedInbound {
    /// `RT` 前缀入库单号（用例层取号）。
    pub inbound_no: String,
    pub task_id: i64,
    pub order_id: i64,
    pub warehouse_id: WarehouseId,
    pub items: Vec<NewRejectedInboundItem>,
}

/// 验收时逐行上报的实收/可回库/破损（销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedReturnItem {
    pub order_item_id: i64,
    pub qty_received: i64,
    pub qty_restock: i64,
    pub qty_damaged: i64,
}

/// 退货入库单仓库端口（`return_inbounds` / `return_inbound_items` 的唯一写出口）。
///
/// M3-08 只实现拒收退回的创建与验收；M3-09 在同一端口扩展取消/少货来源，
/// 库存回补仍只经 `InventoryFacade`（AGENTS.md R1）。
pub trait ReturnInboundRepository: Send + Sync + std::fmt::Debug {
    /// 按单号只读（不存在返回 `None`）。
    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReturnInboundRecord>, AppError>>;

    /// 锁定入库单（`FOR UPDATE`），必须作为验收事务的第一把锁。
    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReturnInboundRecord>, AppError>>;

    /// 创建整单拒收退回单（`pending`）；同一任务重复创建由唯一索引兜底。
    fn create_rejected<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewRejectedInbound,
    ) -> BoxFuture<'a, Result<ReturnInboundRecord, AppError>>;

    /// 条件迁移 `pending → accepted` 并回写逐行数量；0 行表示已被并发验收。
    fn accept_rejected<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_id: i64,
        accepted_by: UserId,
        accepted_at: DateTime<Utc>,
        items: &'a [AcceptedReturnItem],
        remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
}

/// 退货入库单门面。
#[derive(Debug, Clone)]
pub struct ReturnInboundFacade {
    returns: Arc<dyn ReturnInboundRepository>,
}

impl ReturnInboundFacade {
    #[must_use]
    pub fn new(returns: Arc<dyn ReturnInboundRepository>) -> Self {
        Self { returns }
    }

    /// 按单号只读。
    pub async fn find_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound_no: &str,
    ) -> Result<Option<ReturnInboundRecord>, AppError> {
        self.returns.find_by_no(tx, inbound_no).await
    }

    /// 锁定入库单（验收事务的第一把锁）。
    pub async fn lock_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound_no: &str,
    ) -> Result<Option<ReturnInboundRecord>, AppError> {
        self.returns.lock_by_no(tx, inbound_no).await
    }

    /// 创建整单拒收退回单。
    pub async fn create_rejected(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewRejectedInbound,
    ) -> Result<ReturnInboundRecord, AppError> {
        self.returns.create_rejected(tx, input).await
    }

    /// 条件验收 `pending → accepted`。
    #[allow(clippy::too_many_arguments)]
    pub async fn accept_rejected(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound_id: i64,
        accepted_by: UserId,
        accepted_at: DateTime<Utc>,
        items: &[AcceptedReturnItem],
        remark: Option<&str>,
    ) -> Result<bool, AppError> {
        self.returns
            .accept_rejected(tx, inbound_id, accepted_by, accepted_at, items, remark)
            .await
    }
}
