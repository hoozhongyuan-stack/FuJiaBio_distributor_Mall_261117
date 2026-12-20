//! stock_ops 模块：盘点 / 缺货工单 / 调拨 / 报损与其他出库（M4-08，U171–U180）。
//!
//! 写入主权（R1 / R2）：
//! - `stock_counts` / `stock_count_items` / `stock_shortage_tickets` / `transfers` /
//!   `transfer_items` / `transfer_variances` 只允许经 [`StockOpsRepository`] 读写；
//! - 库存过账（盘点盈亏 / 调拨出入 / 报损与其他出库）只走 `InventoryFacade`（D-M4-14），
//!   本模块不出现库存表名；
//! - 报损 / 其他出库单写既有 `outbounds`，经 `OutboundFacade`（fulfillment 门面），
//!   本模块不直接写 `outbounds` / `outbound_items`；
//! - 单据状态迁移一律条件更新，0 行即 409；状态变更写 `doc_status_logs`（只追加，
//!   0013 声明为「采购 / 库存作业 / 供应商单据共用」）。
//!
//! 锁序（AGENTS.md R3 / M4-08）：
//! - 盘点确认 = 盘点单头（`FOR UPDATE`）→ 盘点明细（`id` 升序）→ 预留行（`order_id` 升序、
//!   `id` 升序）→ 库存行（`sku_id` 升序；换仓处置按 `(warehouse_id, sku_id)` 排序）→ 流水；
//! - 调拨调出 / 接收 = 调拨单头 → 调拨明细（`id` 升序）→ 库存行（`sku_id` 升序）→ 流水；
//! - 调拨差异核销 = 调拨单头 → 调拨明细（`id` 升序）→ 库存行（`return` 时退回原调出仓）→
//!   报损出库单 / 反向调拨（INSERT）→ 差异行（INSERT）；
//! - 报损 / 其他出库确认 = 出库单头（`FOR UPDATE`）→ 出库明细（`id` 升序）→
//!   库存行（`sku_id` 升序）→ 流水 → 出库单条件更新；
//! - 缺货工单处置 = 工单行（`FOR UPDATE`）→（`resolved_transfer` 时）库存行（`sku_id` 升序）。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// 盘点明细（契约 `StockCount.items[]`）。
#[derive(Debug, Clone)]
pub struct StockCountItemRecord {
    pub id: i64,
    pub sku_id: i64,
    pub book_qty: i64,
    pub reserved_qty_snapshot: i64,
    pub counted_qty: Option<i64>,
    pub unit_cost: Option<Decimal>,
    pub reason: String,
    pub disposition: String,
    pub disposition_warehouse_id: Option<i64>,
    pub disposition_ref: Option<String>,
}

impl StockCountItemRecord {
    /// 差异 = 实存 − 账面（未录入实盘时为 `None`）。
    #[must_use]
    pub fn diff_qty(&self) -> Option<i64> {
        self.counted_qty.map(|counted| counted - self.book_qty)
    }

    /// 实存 < 锁定量且未选处置（确认前必须补处置，C07）。
    #[must_use]
    pub fn needs_disposition(&self) -> bool {
        self.counted_qty
            .is_some_and(|counted| counted < self.reserved_qty_snapshot)
            && self.disposition == "none"
    }
}

/// 盘点单（契约 `StockCount`）。
#[derive(Debug, Clone)]
pub struct StockCountRecord {
    pub id: i64,
    pub count_no: String,
    pub warehouse_id: i64,
    pub scope: String,
    pub scope_ref: String,
    pub status: String,
    pub remark: String,
    pub operator_id: Option<i64>,
    pub snapshot_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub items: Vec<StockCountItemRecord>,
}

/// 缺货工单（契约 `StockShortageTicket`）。
#[derive(Debug, Clone)]
pub struct StockShortageTicketRecord {
    pub id: i64,
    pub count_id: Option<i64>,
    pub count_item_id: Option<i64>,
    pub order_id: i64,
    pub order_item_id: Option<i64>,
    pub warehouse_id: i64,
    pub sku_id: i64,
    pub shortage_qty: i64,
    pub status: String,
    pub handler_id: Option<i64>,
    pub result: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// 调拨明细。
#[derive(Debug, Clone)]
pub struct TransferItemRecord {
    pub id: i64,
    pub sku_id: i64,
    pub qty: i64,
    pub unit_cost: Decimal,
    pub amount: Decimal,
    pub qty_received: i64,
    pub qty_variance: i64,
    pub received_amount: Decimal,
}

impl TransferItemRecord {
    /// 在途 = 调出 − 已接收 − 已核销。
    #[must_use]
    pub fn in_transit(&self) -> i64 {
        self.qty - self.qty_received - self.qty_variance
    }
}

/// 调拨差异核销行（只追加）。
#[derive(Debug, Clone)]
pub struct TransferVarianceRecord {
    pub id: i64,
    pub kind: String,
    pub sku_id: i64,
    pub qty: i64,
    pub amount: Decimal,
    pub reason: String,
    pub outbound_no: Option<String>,
    pub reverse_transfer_no: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// 调拨单（契约 `Transfer`）。
#[derive(Debug, Clone)]
pub struct TransferRecord {
    pub id: i64,
    pub transfer_no: String,
    pub from_warehouse_id: i64,
    pub to_warehouse_id: i64,
    pub business_date: NaiveDate,
    pub status: String,
    pub operator_id: Option<i64>,
    pub remark: String,
    pub source_transfer_no: Option<String>,
    pub out_confirmed_at: Option<DateTime<Utc>>,
    pub received_at: Option<DateTime<Utc>>,
    pub variance_closed_at: Option<DateTime<Utc>>,
    pub items: Vec<TransferItemRecord>,
    pub variances: Vec<TransferVarianceRecord>,
}

impl TransferRecord {
    /// 整单在途数量。
    #[must_use]
    pub fn in_transit_base(&self) -> i64 {
        self.items.iter().map(TransferItemRecord::in_transit).sum()
    }
}

/// 在途异常清单一行（契约 `/admin/transfers/in-transit`）。
#[derive(Debug, Clone)]
pub struct InTransitRow {
    pub transfer_no: String,
    pub from_warehouse_id: i64,
    pub to_warehouse_id: i64,
    pub sku_id: i64,
    pub in_transit_base: i64,
    pub days_in_transit: i32,
    pub overdue: bool,
}

/// 损耗指标一行（报损单列，不进货品毛利）。
#[derive(Debug, Clone)]
pub struct LossSummaryRow {
    pub warehouse_id: i64,
    pub month: NaiveDate,
    pub doc_count: i64,
    pub loss_qty_base: i64,
    pub loss_value: Decimal,
}

/// 盘点单列表过滤（`created_from` / `created_to` 为店铺时区业务日换算后的 UTC 半开区间）。
#[derive(Debug, Clone, Default)]
pub struct StockCountFilter {
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub created_from: Option<DateTime<Utc>>,
    pub created_to: Option<DateTime<Utc>>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub page: i64,
    pub page_size: i64,
}

/// 缺货工单列表过滤。
#[derive(Debug, Clone, Default)]
pub struct ShortageTicketFilter {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub order_id: Option<i64>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub page: i64,
    pub page_size: i64,
}

/// 调拨单列表过滤。
#[derive(Debug, Clone, Default)]
pub struct TransferFilter {
    pub from_warehouse_id: Option<i64>,
    pub to_warehouse_id: Option<i64>,
    pub status: Option<String>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub page: i64,
    pub page_size: i64,
}

/// 在途清单过滤（`now` 由用例层注入，保证超期判定可复现）。
#[derive(Debug, Clone)]
pub struct InTransitFilter {
    pub warehouse_id: Option<i64>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub overdue_only: bool,
    pub now: DateTime<Utc>,
    pub page: i64,
    pub page_size: i64,
}

/// 损耗指标过滤（`tz_offset_minutes` 为店铺时区偏移，月度按店铺时区归集）。
#[derive(Debug, Clone)]
pub struct LossSummaryFilter {
    pub warehouse_id: Option<i64>,
    pub month: Option<NaiveDate>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub tz_offset_minutes: i32,
    pub page: i64,
    pub page_size: i64,
}

/// 新建盘点单。
#[derive(Debug, Clone)]
pub struct NewStockCount<'a> {
    pub count_no: &'a str,
    pub warehouse_id: i64,
    pub scope: &'a str,
    pub scope_ref: &'a str,
    pub remark: &'a str,
    pub operator_id: Option<i64>,
}

/// 账面快照一行。
#[derive(Debug, Clone)]
pub struct NewStockCountItem {
    pub sku_id: i64,
    pub book_qty: i64,
    pub reserved_qty_snapshot: i64,
}

/// 录入实盘与处置一行。
#[derive(Debug, Clone)]
pub struct CountEntry {
    pub sku_id: i64,
    pub counted_qty: i64,
    pub reason: String,
    pub unit_cost: Option<Decimal>,
    /// `None` = 保持原处置；`Some("none")` = 显式清空。
    pub disposition: Option<String>,
    pub disposition_warehouse_id: Option<i64>,
}

/// 新建缺货工单。
#[derive(Debug, Clone)]
pub struct NewShortageTicket {
    pub count_id: Option<i64>,
    pub count_item_id: Option<i64>,
    pub order_id: i64,
    pub order_item_id: Option<i64>,
    pub warehouse_id: i64,
    pub sku_id: i64,
    pub shortage_qty: i64,
}

/// 新建调拨单。
#[derive(Debug, Clone)]
pub struct NewTransfer<'a> {
    pub transfer_no: &'a str,
    pub from_warehouse_id: i64,
    pub to_warehouse_id: i64,
    pub business_date: NaiveDate,
    pub remark: &'a str,
    pub operator_id: Option<i64>,
    /// 差异核销 `return` 生成的反向调拨时指向原单。
    pub source_transfer_id: Option<i64>,
    /// 常规建单为 `draft`；反向调拨直接落 `received`（在途退回原调出仓，同事务完成）。
    pub status: &'a str,
    pub out_confirmed_at: Option<DateTime<Utc>>,
    pub received_at: Option<DateTime<Utc>>,
}

/// 调拨明细入参（数量为基础单位）。
#[derive(Debug, Clone)]
pub struct NewTransferItem {
    pub sku_id: i64,
    pub qty: i64,
}

/// 新建差异核销行。
#[derive(Debug, Clone)]
pub struct NewTransferVariance<'a> {
    pub transfer_id: i64,
    pub transfer_item_id: i64,
    pub kind: &'a str,
    pub qty: i64,
    pub amount: Decimal,
    pub reason: &'a str,
    /// `return` 核销生成的反向调拨；`loss` 为 `None`（报损单经 `outbounds.source_id` 反向关联）。
    pub reverse_transfer_id: Option<i64>,
    pub created_by: Option<i64>,
}

/// 单据状态流水（`doc_status_logs`；库存作业四类单据共用）。
#[derive(Debug, Clone)]
pub struct NewStockDocLog<'a> {
    pub doc_type: &'a str,
    pub doc_id: i64,
    pub from_status: Option<&'a str>,
    pub to_status: &'a str,
    pub event: &'a str,
    pub operator_id: Option<i64>,
    pub reason: Option<&'a str>,
    pub request_id: Option<&'a str>,
}

/// 库存作业仓库端口（库存作业六表的唯一写出口）。
///
/// 默认实现返回 `NotImplemented`，仅 PostgreSQL 适配器覆盖。
pub trait StockOpsRepository: Send + Sync + std::fmt::Debug {
    // ------------------------------------------------------------ 盘点
    fn list_stock_counts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a StockCountFilter,
    ) -> BoxFuture<'a, Result<(Vec<StockCountRecord>, i64), AppError>> {
        not_implemented("stock_ops::list_stock_counts")
    }

    fn insert_stock_count<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewStockCount<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("stock_ops::insert_stock_count")
    }

    fn find_stock_count_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockCountRecord>, AppError>> {
        not_implemented("stock_ops::find_stock_count_by_no")
    }

    /// 盘点单头行锁（`FOR UPDATE`）：开始 / 录入 / 确认在此排队。
    fn lock_stock_count_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<StockCountRecord>, AppError>> {
        not_implemented("stock_ops::lock_stock_count_by_no")
    }

    /// 盘点明细行锁（`id` 升序）。
    fn lock_stock_count_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_id: i64,
    ) -> BoxFuture<'a, Result<Vec<StockCountItemRecord>, AppError>> {
        not_implemented("stock_ops::lock_stock_count_items")
    }

    /// 取 / 重取账面快照：条件更新头状态并整体替换明细；0 行即状态冲突。
    fn replace_count_snapshot<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_id: i64,
        _items: &'a [NewStockCountItem],
        _snapshot_at: DateTime<Utc>,
        _started_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::replace_count_snapshot")
    }

    /// 录入实盘与处置；返回**不在快照内**的 `sku_id`（调用方转 422）。
    fn record_count_entries<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_id: i64,
        _entries: &'a [CountEntry],
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>> {
        not_implemented("stock_ops::record_count_entries")
    }

    fn set_count_item_disposition_ref<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _item_id: i64,
        _disposition_ref: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        not_implemented("stock_ops::set_count_item_disposition_ref")
    }

    /// 条件更新盘点单状态（`counting ↔ pending_disposition`）。
    fn mark_stock_count_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::mark_stock_count_status")
    }

    /// 条件确认（`counting` / `pending_disposition` → `confirmed`），0 行即冲突。
    fn mark_stock_count_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _count_id: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::mark_stock_count_confirmed")
    }

    // ------------------------------------------------------------ 缺货工单
    fn list_shortage_tickets<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ShortageTicketFilter,
    ) -> BoxFuture<'a, Result<(Vec<StockShortageTicketRecord>, i64), AppError>> {
        not_implemented("stock_ops::list_shortage_tickets")
    }

    fn insert_shortage_ticket<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewShortageTicket,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("stock_ops::insert_shortage_ticket")
    }

    fn find_shortage_ticket<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _ticket_id: i64,
    ) -> BoxFuture<'a, Result<Option<StockShortageTicketRecord>, AppError>> {
        not_implemented("stock_ops::find_shortage_ticket")
    }

    fn lock_shortage_ticket<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _ticket_id: i64,
    ) -> BoxFuture<'a, Result<Option<StockShortageTicketRecord>, AppError>> {
        not_implemented("stock_ops::lock_shortage_ticket")
    }

    /// 条件更新工单状态（0 行即冲突），可同时落处理人 / 结论 / 解决时间。
    #[allow(clippy::too_many_arguments)]
    fn mark_shortage_ticket_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _ticket_id: i64,
        _from_status: &'a str,
        _to_status: &'a str,
        _handler_id: Option<i64>,
        _result: Option<&'a str>,
        _resolved_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::mark_shortage_ticket_status")
    }

    // ------------------------------------------------------------ 调拨
    fn list_transfers<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a TransferFilter,
    ) -> BoxFuture<'a, Result<(Vec<TransferRecord>, i64), AppError>> {
        not_implemented("stock_ops::list_transfers")
    }

    fn insert_transfer<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewTransfer<'a>,
        _items: &'a [NewTransferItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("stock_ops::insert_transfer")
    }

    fn find_transfer_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _transfer_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRecord>, AppError>> {
        not_implemented("stock_ops::find_transfer_by_no")
    }

    /// 调拨单头行锁（`FOR UPDATE`）：调出 / 接收 / 核销在此排队。
    fn lock_transfer_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _transfer_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRecord>, AppError>> {
        not_implemented("stock_ops::lock_transfer_by_no")
    }

    /// 调拨明细行锁（`id` 升序）。
    fn lock_transfer_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _transfer_id: i64,
    ) -> BoxFuture<'a, Result<Vec<TransferItemRecord>, AppError>> {
        not_implemented("stock_ops::lock_transfer_items")
    }

    /// 条件更新 `draft → in_transit`，0 行即冲突。
    fn mark_transfer_out_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _transfer_id: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::mark_transfer_out_confirmed")
    }

    /// 调出确认后回写明细成本快照。
    fn set_transfer_item_cost<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _item_id: i64,
        _unit_cost: Decimal,
        _amount: Decimal,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        not_implemented("stock_ops::set_transfer_item_cost")
    }

    /// 接收一行：**同一明细只允许一次接收**（`qty_received = 0` 守卫），0 行即冲突。
    fn receive_transfer_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _item_id: i64,
        _qty: i64,
        _received_amount: Decimal,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::receive_transfer_item")
    }

    /// 累加差异核销数量（不得超过在途），0 行即超在途。
    fn add_transfer_item_variance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _item_id: i64,
        _qty: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::add_transfer_item_variance")
    }

    /// 条件更新接收后状态（`in_transit` / `partially_received` → `partially_received` / `received`）。
    fn mark_transfer_received<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _transfer_id: i64,
        _status: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::mark_transfer_received")
    }

    /// 条件关闭差异（`in_transit` / `partially_received` → `closed`）。
    fn mark_transfer_variance_closed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _transfer_id: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("stock_ops::mark_transfer_variance_closed")
    }

    fn insert_transfer_variance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewTransferVariance<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("stock_ops::insert_transfer_variance")
    }

    fn list_in_transit<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a InTransitFilter,
    ) -> BoxFuture<'a, Result<(Vec<InTransitRow>, i64), AppError>> {
        not_implemented("stock_ops::list_in_transit")
    }

    // ------------------------------------------------------------ 损耗指标
    fn list_loss_summary<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a LossSummaryFilter,
    ) -> BoxFuture<'a, Result<(Vec<LossSummaryRow>, i64), AppError>> {
        not_implemented("stock_ops::list_loss_summary")
    }

    // ------------------------------------------------------------ 状态流水
    fn insert_doc_status_log<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewStockDocLog<'a>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        not_implemented("stock_ops::insert_doc_status_log")
    }
}

/// 端口默认实现：仅 PostgreSQL 适配器覆盖，其余装配（stub）一律 `NotImplemented`。
fn not_implemented<T: Send + 'static>(
    what: &'static str,
) -> BoxFuture<'static, Result<T, AppError>> {
    Box::pin(async move { Err(AppError::NotImplemented(what)) })
}

/// 库存作业门面。HTTP 层与用例层只能通过它读写库存作业六表。
#[derive(Debug, Clone)]
pub struct StockOpsFacade {
    repo: Arc<dyn StockOpsRepository>,
}

impl StockOpsFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn StockOpsRepository>) -> Self {
        Self { repo }
    }

    // ------------------------------------------------------------ 盘点
    pub async fn list_stock_counts(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &StockCountFilter,
    ) -> Result<(Vec<StockCountRecord>, i64), AppError> {
        self.repo.list_stock_counts(tx, filter).await
    }

    pub async fn insert_stock_count(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewStockCount<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_stock_count(tx, input).await
    }

    pub async fn find_stock_count_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        count_no: &str,
    ) -> Result<Option<StockCountRecord>, AppError> {
        self.repo.find_stock_count_by_no(tx, count_no).await
    }

    pub async fn lock_stock_count_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        count_no: &str,
    ) -> Result<Option<StockCountRecord>, AppError> {
        self.repo.lock_stock_count_by_no(tx, count_no).await
    }

    pub async fn lock_stock_count_items(
        &self,
        tx: &mut dyn TransactionHandle,
        count_id: i64,
    ) -> Result<Vec<StockCountItemRecord>, AppError> {
        self.repo.lock_stock_count_items(tx, count_id).await
    }

    pub async fn replace_count_snapshot(
        &self,
        tx: &mut dyn TransactionHandle,
        count_id: i64,
        items: &[NewStockCountItem],
        snapshot_at: DateTime<Utc>,
        started_at: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .replace_count_snapshot(tx, count_id, items, snapshot_at, started_at)
            .await
    }

    pub async fn record_count_entries(
        &self,
        tx: &mut dyn TransactionHandle,
        count_id: i64,
        entries: &[CountEntry],
    ) -> Result<Vec<i64>, AppError> {
        self.repo.record_count_entries(tx, count_id, entries).await
    }

    pub async fn set_count_item_disposition_ref(
        &self,
        tx: &mut dyn TransactionHandle,
        item_id: i64,
        disposition_ref: &str,
    ) -> Result<(), AppError> {
        self.repo
            .set_count_item_disposition_ref(tx, item_id, disposition_ref)
            .await
    }

    pub async fn mark_stock_count_status(
        &self,
        tx: &mut dyn TransactionHandle,
        count_id: i64,
        from_status: &str,
        to_status: &str,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_stock_count_status(tx, count_id, from_status, to_status)
            .await
    }

    pub async fn mark_stock_count_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        count_id: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_stock_count_confirmed(tx, count_id, now)
            .await
    }

    // ------------------------------------------------------------ 缺货工单
    pub async fn list_shortage_tickets(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ShortageTicketFilter,
    ) -> Result<(Vec<StockShortageTicketRecord>, i64), AppError> {
        self.repo.list_shortage_tickets(tx, filter).await
    }

    pub async fn insert_shortage_ticket(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewShortageTicket,
    ) -> Result<i64, AppError> {
        self.repo.insert_shortage_ticket(tx, input).await
    }

    pub async fn find_shortage_ticket(
        &self,
        tx: &mut dyn TransactionHandle,
        ticket_id: i64,
    ) -> Result<Option<StockShortageTicketRecord>, AppError> {
        self.repo.find_shortage_ticket(tx, ticket_id).await
    }

    pub async fn lock_shortage_ticket(
        &self,
        tx: &mut dyn TransactionHandle,
        ticket_id: i64,
    ) -> Result<Option<StockShortageTicketRecord>, AppError> {
        self.repo.lock_shortage_ticket(tx, ticket_id).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn mark_shortage_ticket_status(
        &self,
        tx: &mut dyn TransactionHandle,
        ticket_id: i64,
        from_status: &str,
        to_status: &str,
        handler_id: Option<i64>,
        result: Option<&str>,
        resolved_at: Option<DateTime<Utc>>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_shortage_ticket_status(
                tx,
                ticket_id,
                from_status,
                to_status,
                handler_id,
                result,
                resolved_at,
            )
            .await
    }

    // ------------------------------------------------------------ 调拨
    pub async fn list_transfers(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &TransferFilter,
    ) -> Result<(Vec<TransferRecord>, i64), AppError> {
        self.repo.list_transfers(tx, filter).await
    }

    pub async fn insert_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewTransfer<'_>,
        items: &[NewTransferItem],
    ) -> Result<i64, AppError> {
        self.repo.insert_transfer(tx, input, items).await
    }

    pub async fn find_transfer_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        transfer_no: &str,
    ) -> Result<Option<TransferRecord>, AppError> {
        self.repo.find_transfer_by_no(tx, transfer_no).await
    }

    pub async fn lock_transfer_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        transfer_no: &str,
    ) -> Result<Option<TransferRecord>, AppError> {
        self.repo.lock_transfer_by_no(tx, transfer_no).await
    }

    pub async fn lock_transfer_items(
        &self,
        tx: &mut dyn TransactionHandle,
        transfer_id: i64,
    ) -> Result<Vec<TransferItemRecord>, AppError> {
        self.repo.lock_transfer_items(tx, transfer_id).await
    }

    pub async fn mark_transfer_out_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        transfer_id: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_transfer_out_confirmed(tx, transfer_id, now)
            .await
    }

    pub async fn set_transfer_item_cost(
        &self,
        tx: &mut dyn TransactionHandle,
        item_id: i64,
        unit_cost: Decimal,
        amount: Decimal,
    ) -> Result<(), AppError> {
        self.repo
            .set_transfer_item_cost(tx, item_id, unit_cost, amount)
            .await
    }

    pub async fn receive_transfer_item(
        &self,
        tx: &mut dyn TransactionHandle,
        item_id: i64,
        qty: i64,
        received_amount: Decimal,
    ) -> Result<bool, AppError> {
        self.repo
            .receive_transfer_item(tx, item_id, qty, received_amount)
            .await
    }

    pub async fn add_transfer_item_variance(
        &self,
        tx: &mut dyn TransactionHandle,
        item_id: i64,
        qty: i64,
    ) -> Result<bool, AppError> {
        self.repo.add_transfer_item_variance(tx, item_id, qty).await
    }

    pub async fn mark_transfer_received(
        &self,
        tx: &mut dyn TransactionHandle,
        transfer_id: i64,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_transfer_received(tx, transfer_id, status, now)
            .await
    }

    pub async fn mark_transfer_variance_closed(
        &self,
        tx: &mut dyn TransactionHandle,
        transfer_id: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_transfer_variance_closed(tx, transfer_id, now)
            .await
    }

    pub async fn insert_transfer_variance(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewTransferVariance<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_transfer_variance(tx, input).await
    }

    pub async fn list_in_transit(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &InTransitFilter,
    ) -> Result<(Vec<InTransitRow>, i64), AppError> {
        self.repo.list_in_transit(tx, filter).await
    }

    // ------------------------------------------------------------ 损耗指标
    pub async fn list_loss_summary(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &LossSummaryFilter,
    ) -> Result<(Vec<LossSummaryRow>, i64), AppError> {
        self.repo.list_loss_summary(tx, filter).await
    }

    // ------------------------------------------------------------ 状态流水
    pub async fn insert_doc_status_log(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewStockDocLog<'_>,
    ) -> Result<(), AppError> {
        self.repo.insert_doc_status_log(tx, input).await
    }
}

/// 盘点单状态动作（前端直接渲染，不推断）。
#[must_use]
pub fn stock_count_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["start_count".to_owned()],
        "counting" | "pending_disposition" => vec![
            "record_count".to_owned(),
            "confirm_count".to_owned(),
            "restart_count".to_owned(),
        ],
        _ => Vec::new(),
    }
}

/// 缺货工单状态动作。
#[must_use]
pub fn shortage_ticket_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "open" => vec!["contact_ticket".to_owned()],
        "contacting" => vec!["resolve_ticket".to_owned(), "close_ticket".to_owned()],
        "resolved_reduce" | "resolved_cancel" | "resolved_transfer" => {
            vec!["close_ticket".to_owned()]
        }
        _ => Vec::new(),
    }
}

/// 调拨单状态动作。
#[must_use]
pub fn transfer_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["confirm_transfer_out".to_owned()],
        "in_transit" | "partially_received" => {
            vec!["receive_transfer".to_owned(), "close_variance".to_owned()]
        }
        _ => Vec::new(),
    }
}

/// 盘点明细响应（成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn stock_count_item_json(item: &StockCountItemRecord, cost_visible: bool) -> Value {
    json!({
        "sku_id": item.sku_id,
        "book_qty": item.book_qty,
        "reserved_qty_snapshot": item.reserved_qty_snapshot,
        "counted_qty": item.counted_qty,
        "diff_qty": item.diff_qty(),
        "unit_cost": if cost_visible { item.unit_cost.map(|cost| cost.to_string()) } else { None },
        "reason": item.reason,
        "disposition": item.disposition,
        "disposition_warehouse_id": item.disposition_warehouse_id,
        "disposition_ref": item.disposition_ref,
        "needs_disposition": item.needs_disposition(),
    })
}

/// 盘点单响应（契约 `StockCount`；成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn stock_count_json(record: &StockCountRecord, cost_visible: bool) -> Value {
    json!({
        "count_no": record.count_no,
        "warehouse_id": record.warehouse_id,
        "scope": record.scope,
        "status": record.status,
        "snapshot_at": record.snapshot_at,
        "started_at": record.started_at,
        "confirmed_at": record.confirmed_at,
        "remark": record.remark,
        "operator_id": record.operator_id,
        "allowed_actions": stock_count_allowed_actions(&record.status),
        "items": record
            .items
            .iter()
            .map(|item| stock_count_item_json(item, cost_visible))
            .collect::<Vec<_>>(),
    })
}

/// 缺货工单响应（契约 `StockShortageTicket`）。
#[must_use]
pub fn stock_shortage_ticket_json(record: &StockShortageTicketRecord) -> Value {
    json!({
        "id": record.id,
        "count_id": record.count_id,
        "count_item_id": record.count_item_id,
        "order_id": record.order_id,
        "order_item_id": record.order_item_id,
        "warehouse_id": record.warehouse_id,
        "sku_id": record.sku_id,
        "shortage_qty": record.shortage_qty,
        "status": record.status,
        "handler_id": record.handler_id,
        "result": record.result,
        "resolved_at": record.resolved_at,
        "created_at": record.created_at,
        "allowed_actions": shortage_ticket_allowed_actions(&record.status),
    })
}

/// 调拨明细响应（成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn transfer_item_json(item: &TransferItemRecord, cost_visible: bool) -> Value {
    json!({
        "sku_id": item.sku_id,
        "qty": item.qty,
        "unit_cost": if cost_visible { Some(item.unit_cost.to_string()) } else { None },
        "amount": if cost_visible { Some(item.amount.to_string()) } else { None },
        "qty_received": item.qty_received,
        "qty_variance": item.qty_variance,
        "in_transit_base": item.in_transit(),
        "received_amount": if cost_visible { Some(item.received_amount.to_string()) } else { None },
    })
}

/// 差异核销行响应（成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn transfer_variance_json(record: &TransferVarianceRecord, cost_visible: bool) -> Value {
    json!({
        "id": record.id,
        "kind": record.kind,
        "sku_id": record.sku_id,
        "qty": record.qty,
        "amount": if cost_visible { Some(record.amount.to_string()) } else { None },
        "reason": record.reason,
        "outbound_no": record.outbound_no,
        "reverse_transfer_no": record.reverse_transfer_no,
        "created_at": record.created_at,
    })
}

/// 调拨单响应（契约 `Transfer`；成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn transfer_json(record: &TransferRecord, cost_visible: bool) -> Value {
    json!({
        "transfer_no": record.transfer_no,
        "from_warehouse_id": record.from_warehouse_id,
        "to_warehouse_id": record.to_warehouse_id,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "operator_id": record.operator_id,
        "remark": record.remark,
        "source_transfer_no": record.source_transfer_no,
        "out_confirmed_at": record.out_confirmed_at,
        "received_at": record.received_at,
        "variance_closed_at": record.variance_closed_at,
        "in_transit_base": record.in_transit_base(),
        "allowed_actions": transfer_allowed_actions(&record.status),
        "items": record
            .items
            .iter()
            .map(|item| transfer_item_json(item, cost_visible))
            .collect::<Vec<_>>(),
        "variances": record
            .variances
            .iter()
            .map(|row| transfer_variance_json(row, cost_visible))
            .collect::<Vec<_>>(),
    })
}

/// 在途清单行响应。
#[must_use]
pub fn in_transit_json(row: &InTransitRow) -> Value {
    json!({
        "transfer_no": row.transfer_no,
        "from_warehouse_id": row.from_warehouse_id,
        "to_warehouse_id": row.to_warehouse_id,
        "sku_id": row.sku_id,
        "in_transit_base": row.in_transit_base,
        "days_in_transit": row.days_in_transit,
        "overdue": row.overdue,
    })
}

/// 损耗指标行响应。
#[must_use]
pub fn loss_summary_json(row: &LossSummaryRow) -> Value {
    json!({
        "warehouse_id": row.warehouse_id,
        "month": row.month.format("%Y-%m-%d").to_string(),
        "doc_count": row.doc_count,
        "loss_qty_base": row.loss_qty_base,
        "loss_value": row.loss_value.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_actions_follow_status() {
        assert_eq!(
            stock_count_allowed_actions("draft"),
            vec!["start_count".to_owned()]
        );
        assert_eq!(
            stock_count_allowed_actions("pending_disposition"),
            vec![
                "record_count".to_owned(),
                "confirm_count".to_owned(),
                "restart_count".to_owned()
            ]
        );
        assert!(stock_count_allowed_actions("confirmed").is_empty());
        assert_eq!(
            shortage_ticket_allowed_actions("open"),
            vec!["contact_ticket".to_owned()]
        );
        assert!(shortage_ticket_allowed_actions("closed").is_empty());
        assert_eq!(
            transfer_allowed_actions("in_transit"),
            vec!["receive_transfer".to_owned(), "close_variance".to_owned()]
        );
        assert!(transfer_allowed_actions("received").is_empty());
    }

    #[test]
    fn disposition_is_required_when_counted_below_reserved() {
        let item = StockCountItemRecord {
            id: 1,
            sku_id: 2,
            book_qty: 100,
            reserved_qty_snapshot: 30,
            counted_qty: Some(20),
            unit_cost: None,
            reason: String::new(),
            disposition: "none".to_owned(),
            disposition_warehouse_id: None,
            disposition_ref: None,
        };
        assert!(item.needs_disposition());
        assert_eq!(item.diff_qty(), Some(-80));

        let resolved = StockCountItemRecord {
            disposition: "shortage_ticket".to_owned(),
            ..item.clone()
        };
        assert!(!resolved.needs_disposition());

        let enough = StockCountItemRecord {
            counted_qty: Some(30),
            ..item
        };
        assert!(!enough.needs_disposition());
    }

    #[test]
    fn in_transit_is_qty_minus_received_minus_variance() {
        let item = TransferItemRecord {
            id: 1,
            sku_id: 2,
            qty: 120,
            unit_cost: Decimal::new(325, 2),
            amount: Decimal::new(390, 0),
            qty_received: 100,
            qty_variance: 20,
            received_amount: Decimal::new(325, 0),
        };
        assert_eq!(item.in_transit(), 0);
    }
}
