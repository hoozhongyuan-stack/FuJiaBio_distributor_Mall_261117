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
use serde_json::{Value, json};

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

/// 销售出库行成本快照（M4-03 售后回库按原出库成本定价）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleOutboundCost {
    pub sku_id: SkuId,
    /// 原销售出库单位成本（元/基础单位）。
    pub unit_cost: Decimal,
}

/// 报损 / 其他出库单的一行（M4-08）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOutboundItemRecord {
    pub id: i64,
    pub sku_id: i64,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 报损 / 其他出库单（契约 `StockOutbound`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOutboundRecord {
    pub id: i64,
    pub outbound_no: String,
    pub warehouse_id: i64,
    pub kind: String,
    pub status: String,
    pub total_cost: Decimal,
    pub reason: String,
    pub source_type: Option<String>,
    pub source_id: Option<i64>,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub items: Vec<StockOutboundItemRecord>,
}

/// 报损 / 其他出库列表过滤（只列 `kind IN ('loss','other')`）。
///
/// `created_from` / `created_to` 为**店铺时区业务日换算后的 UTC 半开区间**
/// （`[from, to)`），由用例层注入，不依赖数据库会话时区。
#[derive(Debug, Clone, Default)]
pub struct StockOutboundFilter {
    pub warehouse_id: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub created_from: Option<DateTime<Utc>>,
    pub created_to: Option<DateTime<Utc>>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub page: i64,
    pub page_size: i64,
}

/// 新建报损 / 其他出库单（草稿；`source_type` / `source_id` 用于差异核销报损单）。
#[derive(Debug, Clone)]
pub struct NewStockOutbound<'a> {
    pub outbound_no: &'a str,
    pub warehouse_id: i64,
    pub kind: &'a str,
    pub reason: &'a str,
    pub source_type: Option<&'a str>,
    pub source_id: Option<i64>,
}

/// 报损 / 其他出库明细入参（数量为基础单位）。
#[derive(Debug, Clone)]
pub struct NewStockOutboundItem {
    pub sku_id: i64,
    pub qty: i64,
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

    /// 读取该订单销售出库的逐 SKU 成本快照（M4-03 收货回库定价；只读）。
    fn find_sale_unit_costs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<SaleOutboundCost>, AppError>>;

    /// 报损 / 其他出库列表（M4-08，只读）。
    fn list_stock_outbounds<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a StockOutboundFilter,
    ) -> BoxFuture<'a, Result<(Vec<StockOutboundRecord>, i64), AppError>>;

    /// 落报损 / 其他出库草稿（成本待确认时按当前均价回写）。
    fn insert_stock_outbound<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewStockOutbound<'a>,
        _items: &'a [NewStockOutboundItem],
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    fn find_stock_outbound_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _outbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockOutboundRecord>, AppError>>;

    /// 出库单头行锁（`FOR UPDATE`）：确认在此排队。
    fn lock_stock_outbound_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _outbound_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockOutboundRecord>, AppError>>;

    /// 回写明细成本（确认时按当前均价结转）。
    fn set_stock_outbound_item_cost<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _item_id: i64,
        _unit_cost: Decimal,
        _amount: Decimal,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 条件更新 `draft → confirmed`，0 行即冲突。
    fn mark_stock_outbound_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _outbound_id: i64,
        _total_cost: Decimal,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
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

    /// 读取该订单销售出库的逐 SKU 原出库成本（M4-03，只读）。
    pub async fn find_sale_unit_costs(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Vec<SaleOutboundCost>, AppError> {
        self.outbounds.find_sale_unit_costs(tx, order_id).await
    }

    /// 报损 / 其他出库列表（M4-08，只读）。
    pub async fn list_stock_outbounds(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &StockOutboundFilter,
    ) -> Result<(Vec<StockOutboundRecord>, i64), AppError> {
        self.outbounds.list_stock_outbounds(tx, filter).await
    }

    /// 落报损 / 其他出库草稿：类型必须是枚举 `loss` / `other`，原因必填（C08 / U178）。
    pub async fn insert_stock_outbound(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewStockOutbound<'_>,
        items: &[NewStockOutboundItem],
    ) -> Result<i64, AppError> {
        if !matches!(input.kind, "loss" | "other") {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "kind",
                "出库类型只能是 loss 或 other",
            )]));
        }
        if input.reason.trim().is_empty() {
            return Err(AppError::OutboundLossReasonRequired {
                details: vec![b2b_core::FieldError::new(
                    "reason",
                    "报损或调整出库必须填写原因",
                )],
            });
        }
        if items.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "出库至少需要一行商品",
            )]));
        }
        for (index, item) in items.iter().enumerate() {
            if item.qty <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::at(
                    index,
                    "qty",
                    "出库数量必须大于 0",
                )]));
            }
        }
        self.outbounds.insert_stock_outbound(tx, input, items).await
    }

    pub async fn find_stock_outbound_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        outbound_no: &str,
    ) -> Result<Option<StockOutboundRecord>, AppError> {
        self.outbounds
            .find_stock_outbound_by_no(tx, outbound_no)
            .await
    }

    pub async fn lock_stock_outbound_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        outbound_no: &str,
    ) -> Result<Option<StockOutboundRecord>, AppError> {
        self.outbounds
            .lock_stock_outbound_by_no(tx, outbound_no)
            .await
    }

    pub async fn set_stock_outbound_item_cost(
        &self,
        tx: &mut dyn TransactionHandle,
        item_id: i64,
        unit_cost: Decimal,
        amount: Decimal,
    ) -> Result<(), AppError> {
        self.outbounds
            .set_stock_outbound_item_cost(tx, item_id, unit_cost, amount)
            .await
    }

    pub async fn mark_stock_outbound_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        outbound_id: i64,
        total_cost: Decimal,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.outbounds
            .mark_stock_outbound_confirmed(tx, outbound_id, total_cost, confirmed_by, now)
            .await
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
/// `delivery_rejected`；来源决定关联字段与回补流水类型（不得混用）。
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnInboundRecord {
    pub inbound_id: i64,
    pub inbound_no: String,
    pub source: String,
    pub cancellation_id: Option<i64>,
    pub cancellation_no: Option<String>,
    pub order_id: i64,
    pub order_no: String,
    pub order_status: String,
    /// 客户归属业务员（员工范围判定，与 `OrderSnapshot` 同源）。
    pub order_customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope=self/assigned` 判定用）。
    pub order_salesperson_id: Option<IdentityId>,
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

/// 出库后取消退回单的一行（应退 = 取消单申报数量，销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCancellationInboundItem {
    pub order_item_id: i64,
    pub qty_expected: i64,
}

/// 出库后取消退回单（`source='cancel_after_outbound'`，一张取消单一张）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCancellationInbound {
    /// `RT` 前缀入库单号（用例层取号）。
    pub inbound_no: String,
    pub cancellation_id: i64,
    pub order_id: i64,
    pub warehouse_id: WarehouseId,
    pub items: Vec<NewCancellationInboundItem>,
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
/// 三类来源共用一张表：拒收退回（M3-08）、出库后取消与签收少货（M3-09）；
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

    /// 创建出库后取消退回单（`pending`）；一张取消单只能有一张（唯一索引兜底）。
    fn create_cancellation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCancellationInbound,
    ) -> BoxFuture<'a, Result<ReturnInboundRecord, AppError>>;

    /// 条件迁移 `pending → accepted` 并回写逐行数量；0 行表示已被并发验收。
    fn accept<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_id: i64,
        accepted_by: UserId,
        accepted_at: DateTime<Utc>,
        items: &'a [AcceptedReturnItem],
        remark: Option<&'a str>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 条件迁移 `pending → cancelled`（撤销取消单时作废入库单）；0 行表示已验收。
    fn mark_cancelled<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        inbound_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 该订单是否存在待验收的退货入库单（任意来源）；创建取消单前互斥检查用。
    fn has_pending_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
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

    /// 创建出库后取消退回单。
    pub async fn create_cancellation(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewCancellationInbound,
    ) -> Result<ReturnInboundRecord, AppError> {
        self.returns.create_cancellation(tx, input).await
    }

    /// 条件验收 `pending → accepted`。
    #[allow(clippy::too_many_arguments)]
    pub async fn accept(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound_id: i64,
        accepted_by: UserId,
        accepted_at: DateTime<Utc>,
        items: &[AcceptedReturnItem],
        remark: Option<&str>,
    ) -> Result<bool, AppError> {
        self.returns
            .accept(tx, inbound_id, accepted_by, accepted_at, items, remark)
            .await
    }

    /// 条件作废 `pending → cancelled`（撤销取消单）。
    pub async fn mark_cancelled(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound_id: i64,
    ) -> Result<bool, AppError> {
        self.returns.mark_cancelled(tx, inbound_id).await
    }

    /// 该订单是否存在待验收的退货入库单（任意来源）。
    pub async fn has_pending_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: i64,
    ) -> Result<bool, AppError> {
        self.returns.has_pending_for_order(tx, order_id).await
    }
}

/// 报损 / 其他出库单状态动作（前端直接渲染，不推断）。
#[must_use]
pub fn stock_outbound_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["confirm_stock_outbound".to_owned()],
        _ => Vec::new(),
    }
}

/// 报损 / 其他出库单响应（契约 `StockOutbound`；成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn stock_outbound_json(record: &StockOutboundRecord, cost_visible: bool) -> Value {
    json!({
        "outbound_no": record.outbound_no,
        "warehouse_id": record.warehouse_id,
        "kind": record.kind,
        "status": record.status,
        "total_cost": if cost_visible { Some(record.total_cost.to_string()) } else { None },
        "confirmed_at": record.confirmed_at,
        "confirmed_by": record.confirmed_by,
        "reason": record.reason,
        "source_type": record.source_type,
        "source_id": record.source_id,
        "allowed_actions": stock_outbound_allowed_actions(&record.status),
        "items": record
            .items
            .iter()
            .map(|item| json!({
                "sku_id": item.sku_id,
                "qty": item.qty,
                "unit_cost": if cost_visible { Some(item.unit_cost.to_string()) } else { None },
                "amount": if cost_visible { Some(item.amount.to_string()) } else { None },
            }))
            .collect::<Vec<_>>(),
    })
}
