//! inventory 模块：库存余额、预留、出库扣减、成本与流水（唯一写入主权）。
//!
//! 约束（`design/state-machines.md` §7）：
//! - 热行走条件更新 `WHERE on_hand - reserved >= $qty`，0 行即失败，禁止「先查后写」；
//! - 释放锁定必须走统一释放流程，禁止直接改库存数量；
//! - `stock_movements` 只追加（运行账号无 UPDATE/DELETE 权限），`(kind, ref_type, ref_id)` 唯一兜底重复回补。
//!
//! 库存表只允许本模块经 [`ReservationRepository`] 写入；HTTP 层与 workflow 不得出现表名与 SQL。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, OrderId, Quantity, SkuId, TransactionHandle, WarehouseId};
use rust_decimal::Decimal;

/// 一条预留行。
#[derive(Debug, Clone)]
pub struct ReservationLine {
    pub sku_id: SkuId,
    pub qty: Quantity,
}

/// 出库成本计划的一行（按 `sku_id` 升序，数量为基础单位）。
///
/// 数量与成本在这一步只**算**不写：`plan_outbound` 会锁住对应库存行，
/// 单据落库后再由 `consume` 在同一事务里扣减，两步之间不允许任何其他写入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundCostLine {
    pub sku_id: SkuId,
    pub qty: i64,
    /// 单位成本（元，8 位小数，对应 `numeric(28,8)`）。
    pub unit_cost: Decimal,
    /// 整行结转金额（元，8 位小数）。
    pub amount: Decimal,
}

/// 出库成本计划：仓库 + 逐行成本（尚未扣库存、尚未落单据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundCostPlan {
    pub warehouse_id: WarehouseId,
    pub lines: Vec<OutboundCostLine>,
}

/// 已落单后的一行消耗（`outbound_item_id` 供 `sale_out` 流水按明细幂等）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumedOutboundLine {
    pub sku_id: SkuId,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
    pub outbound_item_id: i64,
}

/// 退货回补的一行（数量为基础单位，成本为原出库单位成本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnRestockLine {
    pub sku_id: SkuId,
    /// 可回库数量（基础单位）= 销售单位 × `factor_to_base`。
    pub qty_base: i64,
    /// 原销售出库单位成本（元）。
    pub unit_cost: Decimal,
    /// 整行回补金额（元）= `qty_base × unit_cost`。
    pub amount: Decimal,
}

/// 售后回库的一行（M4-03，D-M4-08/D-M4-09）：按 `after_sale_items.id` 记流水，
/// `kind='return_in'`、`ref_type='after_sale_item'`，每个售后明细一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AfterSaleRestockLine {
    pub after_sale_item_id: i64,
    pub sku_id: SkuId,
    /// 可回库数量（基础单位）= 可回库销售单位 × `factor_to_base`。
    pub qty_base: i64,
    /// 原销售出库单位成本（元/基础单位）。
    pub unit_cost: Decimal,
    /// 回库金额（元）= `qty_base × unit_cost`。
    pub amount: Decimal,
}

/// 期初库存导入的一行（金额为整行成本，单位：分）。
///
/// 期初只允许 `kind = 'opening'` 流水，并按导入行幂等（C29 / U39）：
/// 同一 `import_row_id` 重复提交不会二次增加库存。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningStockLine {
    pub import_row_id: i64,
    pub warehouse_id: WarehouseId,
    pub sku_id: SkuId,
    /// 基础单位数量 = 导入数量 × 换算倍数（由调用方算好，库存层不再折算）。
    pub qty_base: i64,
    /// 整行成本（分）：库存金额与流水金额必须以它为准，保证「库存金额等于导入金额」。
    pub amount_cent: i64,
    pub batch_no: String,
}

/// 采购入库的一行（M4-07，D-M4-13）：库存金额按 `amount_cent / 100` 元入账，
/// 移动加权均价由 `(cost_value / on_hand)` 自然重算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseInLine {
    /// `purchase_receipt_items.id`：流水 `ref_type='purchase_receipt_item'`、`ref_id` 取它。
    pub receipt_item_id: i64,
    pub sku_id: SkuId,
    /// 入库数量（基础单位）。
    pub qty_base: i64,
    /// 整行入库金额（分）；必须为正（零金额入库会破坏「零库存对应零金额」不变式）。
    pub amount_cent: i64,
}

/// 手工入库的一行（B3/S13）：成本按录入单价入账，库存金额 = `amount_cent / 100` 元。
///
/// `item_id` 是 `manual_stock_in_items.id`：流水 `ref_type='manual_stock_in_item'`、
/// `ref_id` 取它，`ux_movements_manual_stock_in_item` 兜底同一明细只过账一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualStockInLine {
    pub item_id: i64,
    pub sku_id: SkuId,
    pub qty_base: i64,
    /// 成本单价（分/基础单位）；必填且 > 0。
    pub unit_cost_cent: i64,
    /// 行成本金额（分）= qty_base × unit_cost_cent。
    pub amount_cent: i64,
}

/// 采购退货出库的一行（M4-07，D-M4-13）：按退货仓**当前均价**出库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseReturnOutLine {
    /// `purchase_return_items.id`：流水 `ref_type='purchase_return_item'`、`ref_id` 取它。
    pub return_item_id: i64,
    pub sku_id: SkuId,
    /// 退货数量（基础单位）。
    pub qty_base: i64,
}

/// 采购退货出库的成本结果（按退货仓当前均价分摊，供退货单落价差快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseReturnOutCost {
    pub return_item_id: i64,
    pub sku_id: SkuId,
    pub qty_base: i64,
    /// 单位成本（元，8 位小数）。
    pub unit_cost: Decimal,
    /// 整行结转金额（元，8 位小数）。
    pub amount: Decimal,
}

/// 余额快照一行（M4-08 盘点 `start` 取账面快照；只读，不加锁）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceRow {
    pub sku_id: i64,
    pub on_hand: i64,
    pub reserved: i64,
    pub cost_value: Decimal,
}

/// 余额行锁读结果（M4-08 盘点复核账面 / 处置前置校验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceSnapshot {
    pub on_hand: i64,
    pub reserved: i64,
    pub cost_value: Decimal,
}

/// 一条 active 预留行（`order_id` 升序、`sku_id` 升序锁读，R3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveReservation {
    pub id: i64,
    pub order_id: i64,
    pub sku_id: i64,
    pub qty: i64,
}

/// 预留缺口释放的一行（盘点处置 `shortage_ticket`：扣减或整行释放）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservationTake {
    pub reservation_id: i64,
    pub order_id: i64,
    pub qty: i64,
}

/// 盘点盈亏过账的一行（M4-08）：`diff_qty` 为带符号差异（实存 − 账面）。
///
/// `unit_cost` 仅在**盘盈且仓库无可用成本**（`on_hand = 0`）时必填；
/// 缺失时返回 422（`details[field=unit_cost]`，U179）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountPostLine {
    pub count_item_id: i64,
    pub sku_id: SkuId,
    pub diff_qty: i64,
    pub unit_cost: Option<Decimal>,
}

/// 盘点盈亏过账结果（差异为 0 的行不入账、不返回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountPostResult {
    pub count_item_id: i64,
    pub sku_id: SkuId,
    /// 流水 `kind`：`count_gain` / `count_loss`。
    pub movement_kind: String,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 调拨调出的一行（按调出仓当前均价结转，不消耗锁定量）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferOutLine {
    pub transfer_item_id: i64,
    pub sku_id: SkuId,
    pub qty: i64,
}

/// 调拨调出的成本结果（供调拨明细落成本快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferOutCost {
    pub transfer_item_id: i64,
    pub sku_id: SkuId,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 调拨接收的一行（按**调出成本**入目标仓）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferInLine {
    pub transfer_item_id: i64,
    pub sku_id: SkuId,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 报损 / 其他出库的一行（按当前均价扣减，不消耗锁定量）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOutboundPostLine {
    pub outbound_item_id: i64,
    pub sku_id: SkuId,
    pub qty: i64,
}

/// 报损 / 其他出库的成本结果（供出库明细回写成本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockOutboundPostCost {
    pub outbound_item_id: i64,
    pub sku_id: SkuId,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
}

/// 库存余额查询结果（只读，供导入后核对）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockBalanceView {
    pub warehouse_id: WarehouseId,
    pub warehouse_name: String,
    pub sku_id: SkuId,
    pub on_hand: i64,
    pub reserved: i64,
    /// `cost_value numeric(28,8)` 元换算为分后的四舍五入值。
    pub cost_value_cent: i64,
}

/// 库存流水查询结果（只读）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockMovementView {
    pub movement_id: i64,
    /// 发生仓库：受限范围的报表按它过滤，不能返回范围外的流水。
    pub warehouse_id: WarehouseId,
    pub kind: String,
    pub qty_delta: i64,
    pub amount_cent: i64,
    pub ref_type: Option<String>,
    pub ref_no: Option<String>,
}

/// 预留仓库端口（库存写入主权的唯一出口）。
pub trait ReservationRepository: Send + Sync + std::fmt::Debug {
    /// 整单锁定；任一行不足则整单失败（`STOCK_INSUFFICIENT`）。
    fn reserve<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 释放该订单的全部 active 预留（取消/关单/换仓转出）。
    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 出库成本计划：按 `sku_id` 升序锁住该单 active 预留对应的库存行，
    /// 用移动加权平均算出逐行成本；库存不足返回 `STOCK_INSUFFICIENT`（逐行缺口）。
    ///
    /// 本方法**不写任何数据**（不扣库存、不动预留、不记流水），
    /// 落单后必须紧接着调用 [`ReservationRepository::consume`]。
    fn plan_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<OutboundCostPlan, AppError>>;

    /// 锁定转消耗：扣减 `on_hand` 与 `cost_value`、释放锁定，
    /// 并追加 `consume`（释放锁定）与 `sale_out`（出库结转）两条流水。
    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &'a [ConsumedOutboundLine],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 退货验收回补：按 `sku_id` 升序增加 `on_hand` 与 `cost_value`，并追加
    /// `movement_kind` 指定的回补流水（`ref_type='return_inbound'`，一入库单每个 SKU 一条）。
    ///
    /// `movement_kind` 由来源决定（取消 `cancel_return_in` / 少货 `shortage_return_in` /
    /// 拒收 `delivery_rejected_in`），不得混用；库层 CHECK 与唯一索引兜底。
    /// 破损部分不进可售库存也不计金额（由调用方只下发可回库数量）；
    /// 回补金额按**原出库成本**，不走当前移动加权平均（C05）。
    fn restock_return<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        inbound_id: i64,
        movement_kind: &'a str,
        lines: &'a [ReturnRestockLine],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 售后回库（M4-03）：按 `sku_id` 非降序增加 `on_hand` 与 `cost_value`，并逐售后明细追加
    /// `kind='return_in'`、`ref_type='after_sale_item'`、`ref_id=after_sale_items.id` 的流水。
    /// 成本按原销售出库单价，不取当前均价；破损不在此列（调用方只下发可回库数量）。
    fn restock_after_sale<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [AfterSaleRestockLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 采购入库过账（M4-07，D-M4-13）：按 `sku_id` 非降序增加 `on_hand` 与 `cost_value`
    /// （`amount_cent / 100` 元），逐入库明细追加 `kind='purchase_in'`、
    /// `ref_type='purchase_receipt_item'`、`ref_id=purchase_receipt_items.id` 的流水；
    /// 余额行不存在时先建行（`ON CONFLICT` 收敛）。`ux_movements_purchase_receipt_item`
    /// 兜底同一入库明细只过账一次。
    fn purchase_in<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [PurchaseInLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 手工入库过账（B3/S13）：按 `sku_id` 非降序增加 `on_hand` 与 `cost_value`
    /// （`amount_cent / 100` 元，成本按录入单价），逐明细追加 `kind='adjust_in'`、
    /// `ref_type='manual_stock_in_item'`、`ref_id=manual_stock_in_items.id` 的流水；
    /// 余额行不存在时先建行（`ON CONFLICT` 收敛）。`ux_movements_manual_stock_in_item`
    /// 兜底同一明细只过账一次。
    fn manual_stock_in<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _doc_no: &'a str,
        _lines: &'a [ManualStockInLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::manual_stock_in")) })
    }

    /// 采购退货出库（M4-07，D-M4-13）：按 `sku_id` 非降序、按退货仓**当前均价**扣减
    /// `on_hand` 与 `cost_value`（出清一次结平），逐退货明细追加 `kind='purchase_return_out'`、
    /// `ref_type='purchase_return_item'` 的流水；可用库存（`on_hand − reserved`）不足时返回
    /// `STOCK_INSUFFICIENT`（逐行缺口），由用例层翻译为 `PURCHASE_RETURN_QTY_EXCEEDED`。
    fn purchase_return_out<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &'a [PurchaseReturnOutLine],
        operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseReturnOutCost>, AppError>>;

    /// 余额快照（只读、不加锁，M4-08 盘点 `start`）：`sku_ids = None` 取该仓全部余额行。
    fn snapshot_balances<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<BalanceRow>, AppError>>;

    /// 余额行锁读（`FOR UPDATE`，M4-08）：盘点复核账面快照、处置前置校验。
    fn lock_balance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_id: SkuId,
    ) -> BoxFuture<'a, Result<Option<BalanceSnapshot>, AppError>>;

    /// active 预留行锁读（`FOR UPDATE`，`order_id` 升序、`id` 升序，R3）。
    fn lock_active_reservations<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_id: SkuId,
    ) -> BoxFuture<'a, Result<Vec<ActiveReservation>, AppError>>;

    /// 受影响订单 id（只读、不加锁）：指定仓、指定 SKU 上有 active 预留的订单（升序去重）。
    fn list_active_order_ids<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>>;

    /// 订单在指定仓的**全部** active 预留行锁读（`FOR UPDATE`，`order_id` 升序、`sku_id` 升序，R3）。
    fn lock_order_reservations<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _order_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<ActiveReservation>, AppError>>;

    /// 指定仓的余额行按 `warehouse_id` **升序**加锁（评审 P1：换仓前置，避免「源仓 id > 目标仓」时乱序成环）。
    fn lock_balance_rows<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_id: SkuId,
        _warehouse_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 以**订单**为单位换仓（评审 B1）：把该订单在源仓的全部 active 预留迁到目标仓，
    /// 逐 SKU 校验目标仓可用量，任一不足**整单失败**（`STOCK_INSUFFICIENT`），不得部分迁移；
    /// 保持「一单一仓」不变式（`plan_outbound` 不再读到跨仓预留）。
    fn move_order_reservations<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: i64,
        _from_warehouse_id: WarehouseId,
        _to_warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 差异核销报损单的**零数量流水**（评审 P2-1）：不动余额，只让「报损单 ↔ 流水」可 1:1 勾稽。
    fn post_variance_loss_marker<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _outbound_item_id: i64,
        _sku_id: SkuId,
        _reason: &'a str,
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 预留缺口释放（盘点处置 `shortage_ticket`）：按行扣减或整行释放，追加 `release` 流水。
    fn release_reservation_qty<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _sku_id: SkuId,
        _takes: &'a [ReservationTake],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 盘点盈亏过账（M4-08）：按 `sku_id` 升序逐行过账 `count_gain` / `count_loss`，
    /// `ref_type='stock_count_item'`；`ux_movements_stock_count_item` 兜底同一明细只过账一次。
    fn count_post<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [CountPostLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<CountPostResult>, AppError>>;

    /// 调拨调出过账（M4-08）：按 `sku_id` 升序、按调出仓当前均价扣减 `on_hand` / `cost_value`，
    /// 逐明细追加 `kind='transfer_out'`、`ref_type='transfer_item'` 的流水；可用库存不足返回
    /// `STOCK_INSUFFICIENT`（逐行缺口）。
    fn transfer_out<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [TransferOutLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<TransferOutCost>, AppError>>;

    /// 调拨接收过账（M4-08）：按调出成本增加目标仓 `on_hand` / `cost_value`，
    /// 逐明细追加 `kind='transfer_in'`、`ref_type='transfer_item'` 的流水。
    fn transfer_in<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _lines: &'a [TransferInLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 报损 / 其他出库过账（M4-08）：按 `sku_id` 升序、按当前均价扣减，
    /// 逐明细追加 `kind=movement_kind`（`loss_out` / `adjust_out`）、`ref_type='outbound_item'` 的流水；
    /// 原因必填（库层 `ck_movements_reason_required` 兜底）；可用库存不足返回 `STOCK_INSUFFICIENT`。
    fn stock_outbound_post<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _warehouse_id: WarehouseId,
        _movement_kind: &'a str,
        _reason: &'a str,
        _lines: &'a [StockOutboundPostLine],
        _operator_user_id: i64,
    ) -> BoxFuture<'a, Result<Vec<StockOutboundPostCost>, AppError>>;
}

/// inventory 门面。HTTP 层与交易层都只能通过它改库存。
#[derive(Debug, Clone)]
pub struct InventoryFacade {
    reservations: Arc<dyn ReservationRepository>,
    opening: Arc<dyn OpeningStockRepository>,
}

impl InventoryFacade {
    #[must_use]
    pub fn new(
        reservations: Arc<dyn ReservationRepository>,
        opening: Arc<dyn OpeningStockRepository>,
    ) -> Self {
        Self {
            reservations,
            opening,
        }
    }

    /// 整单锁定：任一行不足则整单失败（返回缺口明细，对应 `STOCK_INSUFFICIENT`）。
    pub async fn reserve(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &[ReservationLine],
    ) -> Result<(), AppError> {
        self.reservations
            .reserve(tx, order_id, warehouse_id, lines)
            .await
    }

    /// 释放锁定（取消/关单/换仓转出），必须与券释放同事务。
    pub async fn release(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<(), AppError> {
        self.reservations.release(tx, order_id).await
    }

    /// 确认出库第一步：算成本并锁住库存行（不写数据）。
    pub async fn plan_outbound(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<OutboundCostPlan, AppError> {
        self.reservations.plan_outbound(tx, order_id).await
    }

    /// 确认出库第二步：扣减库存与成本、释放锁定并写两条流水。
    pub async fn consume(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &[ConsumedOutboundLine],
    ) -> Result<(), AppError> {
        self.reservations
            .consume(tx, order_id, warehouse_id, lines)
            .await
    }

    /// 退货验收回补（唯一入口；破损数量由调用方剔除）。
    ///
    /// 强制 `lines` 按 `sku_id` 严格升序（确定性锁序，AGENTS.md R3）；
    /// 乱序或重复直接拒绝，避免按调用顺序加锁形成死锁。
    pub async fn restock_return(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        inbound_id: i64,
        movement_kind: &str,
        lines: &[ReturnRestockLine],
    ) -> Result<(), AppError> {
        if lines.iter().any(|line| line.qty_base <= 0) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "qty_restock",
                "可回库数量必须大于 0",
            )]));
        }
        ensure_restock_ascending(lines)?;
        self.reservations
            .restock_return(tx, warehouse_id, inbound_id, movement_kind, lines)
            .await
    }

    /// 售后回库（M4-03）：校验 `sku_id` 非降序后经库存端口过账。
    pub async fn restock_after_sale(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &[AfterSaleRestockLine],
        operator_user_id: i64,
    ) -> Result<(), AppError> {
        for line in lines {
            if line.qty_base <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "qty_restock",
                    "可回库数量必须大于 0",
                )]));
            }
            if line.unit_cost < Decimal::ZERO || line.amount < Decimal::ZERO {
                return Err(AppError::Internal(format!(
                    "售后回库成本异常：after_sale_item={} qty={} unit_cost={} amount={}",
                    line.after_sale_item_id, line.qty_base, line.unit_cost, line.amount
                )));
            }
        }
        for pair in lines.windows(2) {
            if pair[0].sku_id.get() > pair[1].sku_id.get() {
                return Err(AppError::Internal(format!(
                    "售后回库行必须按 sku_id 非降序：{} 之后是 {}",
                    pair[0].sku_id.get(),
                    pair[1].sku_id.get()
                )));
            }
        }
        self.reservations
            .restock_after_sale(tx, warehouse_id, lines, operator_user_id)
            .await
    }

    /// 采购入库过账（M4-07）：校验数量与金额为正、`sku_id` 非降序后经库存端口过账。
    ///
    /// 金额按 `amount_cent / 100` 元进入 `cost_value`，移动加权均价由余额自然重算（D-M4-13）。
    pub async fn purchase_in(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &[PurchaseInLine],
        operator_user_id: i64,
    ) -> Result<(), AppError> {
        if lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "采购入库至少需要一行商品",
            )]));
        }
        for line in lines {
            if line.qty_base <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "qty_base",
                    "入库数量必须大于 0",
                )]));
            }
            if line.amount_cent <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "amount_cent",
                    "入库金额必须大于 0（零金额入库会破坏「零库存对应零金额」不变式）",
                )]));
            }
        }
        ensure_sku_non_decreasing(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .purchase_in(tx, warehouse_id, lines, operator_user_id)
            .await
    }

    /// 手工入库过账（B3/S13）：校验数量、成本单价与金额为正、`sku_id` 非降序后经库存端口过账。
    ///
    /// 金额按 `amount_cent / 100` 元进入 `cost_value`，移动加权均价由余额自然重算；
    /// 成本单价必填且 > 0（禁止无成本入库）。
    pub async fn manual_stock_in(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        doc_no: &str,
        lines: &[ManualStockInLine],
        operator_user_id: i64,
    ) -> Result<(), AppError> {
        if lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "手工入库至少需要一行商品",
            )]));
        }
        for line in lines {
            if line.qty_base <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "qty_base",
                    "入库数量必须大于 0",
                )]));
            }
            if line.qty_base > crate::manual_stock_in::MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "qty_base",
                    format!(
                        "单行入库数量不能超过 {}",
                        crate::manual_stock_in::MAX_MANUAL_STOCK_IN_QTY_BASE_PER_LINE
                    ),
                )]));
            }
            if line.unit_cost_cent <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "unit_cost_cent",
                    "成本单价必填且必须大于 0",
                )]));
            }
            if line.unit_cost_cent > crate::manual_stock_in::MAX_MANUAL_STOCK_IN_UNIT_COST_CENT {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "unit_cost_cent",
                    format!(
                        "单行成本单价不能超过 {}",
                        crate::manual_stock_in::MAX_MANUAL_STOCK_IN_UNIT_COST_CENT
                    ),
                )]));
            }
            if line.amount_cent <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "amount_cent",
                    "入库金额必须大于 0（零金额入库会破坏「零库存对应零金额」不变式）",
                )]));
            }
        }
        ensure_sku_non_decreasing(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .manual_stock_in(tx, warehouse_id, doc_no, lines, operator_user_id)
            .await
    }

    /// 采购退货出库（M4-07）：校验数量为正、`sku_id` 非降序后按退货仓当前均价扣减，
    /// 返回逐行结转成本（供退货单落价差快照）。
    pub async fn purchase_return_out(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &[PurchaseReturnOutLine],
        operator_user_id: i64,
    ) -> Result<Vec<PurchaseReturnOutCost>, AppError> {
        if lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "采购退货至少需要一行商品",
            )]));
        }
        for line in lines {
            if line.qty_base <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "qty_base",
                    "退货数量必须大于 0",
                )]));
            }
        }
        ensure_sku_non_decreasing(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .purchase_return_out(tx, warehouse_id, lines, operator_user_id)
            .await
    }

    /// 余额快照（只读）：盘点 `start` 取账面快照。
    pub async fn snapshot_balances(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_ids: Option<&[i64]>,
    ) -> Result<Vec<BalanceRow>, AppError> {
        self.reservations
            .snapshot_balances(tx, warehouse_id, sku_ids)
            .await
    }

    /// 余额行锁读（M4-08）：盘点复核账面快照、处置前置校验。
    pub async fn lock_balance(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_id: SkuId,
    ) -> Result<Option<BalanceSnapshot>, AppError> {
        self.reservations
            .lock_balance(tx, warehouse_id, sku_id)
            .await
    }

    /// active 预留行锁读（`order_id` 升序、`id` 升序，R3）。
    ///
    /// 门面方法名刻意避开库存表名（用例层与 HTTP 层的架构断言按表名子串扫描）。
    pub async fn lock_active_holds(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_id: SkuId,
    ) -> Result<Vec<ActiveReservation>, AppError> {
        self.reservations
            .lock_active_reservations(tx, warehouse_id, sku_id)
            .await
    }

    /// 受影响订单 id（只读）：指定仓、指定 SKU 上有 active 预留的订单。
    pub async fn list_active_order_ids(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_ids: &[i64],
    ) -> Result<Vec<i64>, AppError> {
        self.reservations
            .list_active_order_ids(tx, warehouse_id, sku_ids)
            .await
    }

    /// 订单在指定仓的全部 active 预留行锁读（`order_id` 升序、`sku_id` 升序，R3）。
    ///
    /// 门面方法名刻意避开库存表名（用例层与 HTTP 层的架构断言按表名子串扫描）。
    pub async fn lock_order_holds(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        order_ids: &[i64],
    ) -> Result<Vec<ActiveReservation>, AppError> {
        self.reservations
            .lock_order_reservations(tx, warehouse_id, order_ids)
            .await
    }

    /// 指定仓的余额行按 `warehouse_id` 升序加锁（评审 P1）。
    pub async fn lock_balance_rows(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_id: SkuId,
        warehouse_ids: &[i64],
    ) -> Result<(), AppError> {
        if warehouse_ids.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "warehouse_id",
                "至少需要一个仓库",
            )]));
        }
        self.reservations
            .lock_balance_rows(tx, sku_id, warehouse_ids)
            .await
    }

    /// 以**订单**为单位换仓（评审 B1）：整单迁移 + 目标仓逐 SKU 校验，不足整单 422。
    pub async fn move_order_holds_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: i64,
        from_warehouse_id: WarehouseId,
        to_warehouse_id: WarehouseId,
    ) -> Result<(), AppError> {
        if from_warehouse_id == to_warehouse_id {
            return Err(AppError::TransferSameWarehouse);
        }
        self.reservations
            .move_order_reservations(tx, order_id, from_warehouse_id, to_warehouse_id)
            .await
    }

    /// 差异核销报损单的零数量流水（评审 P2-1）：不动余额，只保证单据与流水可勾稽。
    pub async fn post_variance_loss_marker(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        outbound_item_id: i64,
        sku_id: SkuId,
        reason: &str,
        operator_user_id: i64,
    ) -> Result<(), AppError> {
        if reason.trim().is_empty() {
            return Err(AppError::OutboundLossReasonRequired {
                details: vec![b2b_core::FieldError::new(
                    "reason",
                    "报损或调整出库必须填写原因",
                )],
            });
        }
        self.reservations
            .post_variance_loss_marker(
                tx,
                warehouse_id,
                outbound_item_id,
                sku_id,
                reason,
                operator_user_id,
            )
            .await
    }

    /// 预留缺口释放（盘点处置 `shortage_ticket`）。
    pub async fn release_order_hold_qty(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        sku_id: SkuId,
        takes: &[ReservationTake],
    ) -> Result<(), AppError> {
        if takes.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "disposition",
                "缺货处置至少需要一条预留行",
            )]));
        }
        if takes.iter().any(|item| item.qty <= 0) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "qty",
                "释放数量必须大于 0",
            )]));
        }
        self.reservations
            .release_reservation_qty(tx, warehouse_id, sku_id, takes)
            .await
    }

    /// 盘点盈亏过账（M4-08）：`sku_id` 严格升序（同一盘点单一个 SKU 一行）。
    pub async fn count_post(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &[CountPostLine],
        operator_user_id: i64,
    ) -> Result<Vec<CountPostResult>, AppError> {
        for line in lines {
            if let Some(cost) = line.unit_cost {
                if cost <= Decimal::ZERO {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "unit_cost",
                        "录入成本必须大于 0",
                    )]));
                }
            }
        }
        ensure_sku_strictly_ascending(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .count_post(tx, warehouse_id, lines, operator_user_id)
            .await
    }

    /// 调拨调出过账（M4-08）：数量为正、`sku_id` 非降序。
    pub async fn transfer_out(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &[TransferOutLine],
        operator_user_id: i64,
    ) -> Result<Vec<TransferOutCost>, AppError> {
        if lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "调拨至少需要一行商品",
            )]));
        }
        if lines.iter().any(|line| line.qty <= 0) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "qty",
                "调出数量必须大于 0",
            )]));
        }
        ensure_sku_non_decreasing(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .transfer_out(tx, warehouse_id, lines, operator_user_id)
            .await
    }

    /// 调拨接收过账（M4-08）：数量为正、`sku_id` 非降序，金额按调出成本。
    pub async fn transfer_in(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        lines: &[TransferInLine],
        operator_user_id: i64,
    ) -> Result<(), AppError> {
        if lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "接收至少需要一行商品",
            )]));
        }
        for line in lines {
            if line.qty <= 0 {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "qty",
                    "接收数量必须大于 0",
                )]));
            }
            if line.unit_cost < Decimal::ZERO || line.amount < Decimal::ZERO {
                return Err(AppError::Internal(format!(
                    "调拨接收成本异常：transfer_item={} qty={} unit_cost={} amount={}",
                    line.transfer_item_id, line.qty, line.unit_cost, line.amount
                )));
            }
        }
        ensure_sku_non_decreasing(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .transfer_in(tx, warehouse_id, lines, operator_user_id)
            .await
    }

    /// 报损 / 其他出库过账（M4-08）：原因必填、数量为正、`sku_id` 非降序。
    pub async fn stock_outbound_post(
        &self,
        tx: &mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
        movement_kind: &str,
        reason: &str,
        lines: &[StockOutboundPostLine],
        operator_user_id: i64,
    ) -> Result<Vec<StockOutboundPostCost>, AppError> {
        if !matches!(movement_kind, "loss_out" | "adjust_out") {
            return Err(AppError::Internal(format!(
                "出库流水类型非法：{movement_kind}"
            )));
        }
        if reason.trim().is_empty() {
            return Err(AppError::OutboundLossReasonRequired {
                details: vec![b2b_core::FieldError::new(
                    "reason",
                    "报损或调整出库必须填写原因",
                )],
            });
        }
        if lines.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "items",
                "出库至少需要一行商品",
            )]));
        }
        if lines.iter().any(|line| line.qty <= 0) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "qty",
                "出库数量必须大于 0",
            )]));
        }
        ensure_sku_non_decreasing(lines.iter().map(|line| line.sku_id.get()))?;
        self.reservations
            .stock_outbound_post(
                tx,
                warehouse_id,
                movement_kind,
                reason,
                lines,
                operator_user_id,
            )
            .await
    }

    /// 期初库存过账：只追加 `kind='opening'` 流水，按导入行幂等。
    ///
    /// 必须在用例层的同一事务里逐行调用：任一行失败整批回滚，不出现半截库存。
    pub async fn post_opening_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        line: &OpeningStockLine,
    ) -> Result<(), AppError> {
        if line.qty_base <= 0 {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "qty_base",
                "期初数量必须大于零",
            )]));
        }
        if line.amount_cent < 0 {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "amount_cent",
                "期初金额不能为负",
            )]));
        }
        self.opening.post_opening_stock(tx, line).await
    }

    /// 按规格编码读取库存余额（只读，用于导入后核对）。
    pub async fn balances(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
    ) -> Result<Vec<StockBalanceView>, AppError> {
        self.opening.balances_for_sku(tx, sku_code).await
    }

    /// 按规格编码读取库存流水（只读，默认最近 50 条）。
    pub async fn movements(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
        limit: i64,
    ) -> Result<Vec<StockMovementView>, AppError> {
        self.opening
            .movements_for_sku(tx, sku_code, limit.clamp(1, 200))
            .await
    }

    /// 汇总可用库存 = Σ(on_hand − reserved)，只返回汇总，不暴露分仓明细（PRD §5.2）。
    pub async fn available_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_ids: &[SkuId],
    ) -> Result<Vec<(SkuId, i64)>, AppError> {
        self.opening.available_for_skus(tx, sku_ids).await
    }

    /// 按仓库编码定位仓库（期初库存导入按仓库/供应商分批，C29）。
    pub async fn warehouse_by_code(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<Option<WarehouseId>, AppError> {
        self.opening.warehouse_by_code(tx, code).await
    }
}

/// 期初库存与库存查询端口（`stock_balances` / `stock_movements` 的唯一写读口）。
pub trait OpeningStockRepository: Send + Sync + std::fmt::Debug {
    /// 过账一行期初：`on_hand += qty_base`、`cost_value += amount`，并追加 opening 流水。
    fn post_opening_stock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        line: &'a OpeningStockLine,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    fn balances_for_sku<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
    ) -> BoxFuture<'a, Result<Vec<StockBalanceView>, AppError>>;

    fn movements_for_sku<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<StockMovementView>, AppError>>;

    /// 可用库存汇总：`Σ(on_hand − reserved)`，按 `sku_id` 返回。
    fn available_for_skus<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_ids: &'a [SkuId],
    ) -> BoxFuture<'a, Result<Vec<(SkuId, i64)>, AppError>>;

    fn warehouse_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<WarehouseId>, AppError>>;
}

/// 采购过账行必须按 `sku_id` 非降序（同一 SKU 的多行按明细顺序逐行过账，锁序仍确定）。
fn ensure_sku_non_decreasing(sku_ids: impl Iterator<Item = i64>) -> Result<(), AppError> {
    let mut previous: Option<i64> = None;
    for sku_id in sku_ids {
        if let Some(prev) = previous {
            if sku_id < prev {
                return Err(AppError::Internal(format!(
                    "采购过账行必须按 sku_id 非降序：{prev} 之后是 {sku_id}"
                )));
            }
        }
        previous = Some(sku_id);
    }
    Ok(())
}

/// 过账行必须按 `sku_id` 严格升序（同一单据一个 SKU 只允许一行）。
fn ensure_sku_strictly_ascending(sku_ids: impl Iterator<Item = i64>) -> Result<(), AppError> {
    let mut previous: Option<i64> = None;
    for sku_id in sku_ids {
        if let Some(prev) = previous {
            if sku_id <= prev {
                return Err(AppError::Internal(format!(
                    "过账行必须按 sku_id 严格升序：{prev} 之后是 {sku_id}"
                )));
            }
        }
        previous = Some(sku_id);
    }
    Ok(())
}

/// 回补行必须按 `sku_id` 严格升序（重复 SKU 同样拒绝）：锁序确定性由门面兜底。
fn ensure_restock_ascending(lines: &[ReturnRestockLine]) -> Result<(), AppError> {
    for pair in lines.windows(2) {
        if pair[0].sku_id.get() >= pair[1].sku_id.get() {
            return Err(AppError::Internal(format!(
                "退货回补行必须按 sku_id 严格升序：{} 之后是 {}",
                pair[0].sku_id.get(),
                pair[1].sku_id.get()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(sku_id: i64) -> ReturnRestockLine {
        ReturnRestockLine {
            sku_id: SkuId::new(sku_id),
            qty_base: 1,
            unit_cost: Decimal::new(100, 2),
            amount: Decimal::new(100, 2),
        }
    }

    #[test]
    fn restock_lines_must_be_strictly_ascending() {
        assert!(ensure_restock_ascending(&[line(1), line(2), line(9)]).is_ok());
        assert!(ensure_restock_ascending(&[line(2), line(1)]).is_err());
        assert!(ensure_restock_ascending(&[line(1), line(1)]).is_err());
        assert!(ensure_restock_ascending(&[line(3), line(3), line(4)]).is_err());
    }
}
