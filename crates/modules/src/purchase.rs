//! purchase 模块：供应商档案、采购单 / 入库 / 退货、供应商付款与往来台账、期间对账
//! （M4-07，U161–U170 / U183 / U184）。
//!
//! 写入主权（R1 / R2）：
//! - `suppliers` / `purchase_orders` / `purchase_order_items` / `purchase_receipts` /
//!   `purchase_receipt_items` / `purchase_returns` / `purchase_return_items` /
//!   `supplier_payments` / `supplier_ledger_entries` / `supplier_settlements` /
//!   `doc_status_logs` 只允许经 [`PurchaseRepository`] 读写；
//! - 库存过账仍只走 `InventoryFacade`（D-M4-14），本模块不出现库存表名；
//! - 跨模块只走门面：采购单位与仓库经 `CatalogFacade`，库存经 `InventoryFacade`；
//! - 单据状态迁移一律条件更新，0 行即 409；状态变更写 `doc_status_logs`（只追加）；
//! - 往来台账只追加、带符号：`期末 = 期初 + 入库 − 退货 − 付款 + 收回退款 + 其他`。
//!
//! 锁序（AGENTS.md R3 / M4-07）：
//! - 采购入库确认 = 入库单（`FOR UPDATE`）→ 采购单（`FOR UPDATE`）→ 采购明细（`id` 升序）
//!   → 库存行（`sku_id` 升序）→ 往来（INSERT）→ 状态流水（INSERT）；
//! - 采购退货确认 = 退货单（`FOR UPDATE`）→ 入库明细（`id` 升序）→ 库存行（`sku_id` 升序）
//!   → 往来（INSERT）→ 状态流水（INSERT）；
//! - 建单类（采购单 / 入库单 / 退货单 / 付款单）= 供应商（`FOR SHARE`，防「校验后被停用」）→ 取号 → 单据 INSERT；
//! - 采购单提交 / 关闭 / 取消 = 采购单（`FOR UPDATE`）→ 采购明细（`id` 升序，关闭时）；
//! - 付款确认 = 付款单（`FOR UPDATE`）→ 往来（INSERT）→ 状态流水；
//! - 对账单生成 = 供应商（`FOR UPDATE`）→ 期间重叠检查（读）→ 往来聚合（读）→ 对账单 INSERT；
//! - 对账单确认 = 对账单（`FOR UPDATE`）→ 状态流水；供应商启停 = 供应商（`FOR UPDATE`）单行。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, FundsTx, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};

/// 供应商档案（契约 `Supplier`）。
#[derive(Debug, Clone)]
pub struct SupplierRecord {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub contact_name: String,
    pub phone: String,
    pub address: String,
    pub status: String,
    pub note: String,
}

/// 采购单明细（采购单位下单，基础单位记进度）。
#[derive(Debug, Clone)]
pub struct PurchaseOrderItemRecord {
    pub id: i64,
    pub line_no: i32,
    pub sku_id: i64,
    pub sku_unit_id: i64,
    pub qty_ordered: i64,
    pub factor_snapshot: i32,
    pub qty_base_ordered: i64,
    pub unit_price_cent: i64,
    pub amount_cent: i64,
    pub qty_received_base: i64,
    pub qty_closed_base: i64,
}

impl PurchaseOrderItemRecord {
    /// 待收数量（基础单位）= 下单 − 已收 − 已关闭。
    #[must_use]
    pub fn open_base(&self) -> i64 {
        self.qty_base_ordered - self.qty_received_base - self.qty_closed_base
    }

    /// 基础单位单价（分）= 采购单位单价 ÷ 换算倍数（建单时已校验整除）。
    #[must_use]
    pub fn base_unit_price_cent(&self) -> i64 {
        if self.factor_snapshot <= 0 {
            return 0;
        }
        self.unit_price_cent / i64::from(self.factor_snapshot)
    }
}

/// 采购单（契约 `PurchaseOrder`）。
#[derive(Debug, Clone)]
pub struct PurchaseOrderRecord {
    pub id: i64,
    pub po_no: String,
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub operator_id: Option<i64>,
    pub status: String,
    pub total_amount_cent: i64,
    pub remark: String,
    pub close_reason: Option<String>,
    pub items: Vec<PurchaseOrderItemRecord>,
    /// 关联入库单摘要（详情下钻用）。
    pub receipts: Vec<PurchaseReceiptSummary>,
}

impl PurchaseOrderRecord {
    #[must_use]
    pub fn received_base(&self) -> i64 {
        self.items.iter().map(|item| item.qty_received_base).sum()
    }

    #[must_use]
    pub fn closed_base(&self) -> i64 {
        self.items.iter().map(|item| item.qty_closed_base).sum()
    }

    #[must_use]
    pub fn open_base(&self) -> i64 {
        self.items
            .iter()
            .map(PurchaseOrderItemRecord::open_base)
            .sum()
    }
}

/// 关联入库单摘要（采购单详情下钻）。
#[derive(Debug, Clone)]
pub struct PurchaseReceiptSummary {
    pub receipt_no: String,
    pub status: String,
    pub business_date: NaiveDate,
    pub total_qty_base: i64,
    pub total_amount_cent: i64,
}

/// 采购入库明细。
#[derive(Debug, Clone)]
pub struct PurchaseReceiptItemRecord {
    pub id: i64,
    pub po_item_id: i64,
    pub sku_id: i64,
    pub qty_base: i64,
    pub unit_price_cent: i64,
    pub amount_cent: i64,
    pub qty_returned_base: i64,
}

impl PurchaseReceiptItemRecord {
    /// 未退数量（基础单位）。
    #[must_use]
    pub fn returnable_base(&self) -> i64 {
        self.qty_base - self.qty_returned_base
    }
}

/// 采购入库单（契约 `PurchaseReceipt`）。
#[derive(Debug, Clone)]
pub struct PurchaseReceiptRecord {
    pub id: i64,
    pub receipt_no: String,
    pub po_id: i64,
    pub po_no: String,
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub status: String,
    pub total_qty_base: i64,
    pub total_amount_cent: i64,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub remark: String,
    pub items: Vec<PurchaseReceiptItemRecord>,
}

/// 采购退货明细。
#[derive(Debug, Clone)]
pub struct PurchaseReturnItemRecord {
    pub id: i64,
    pub receipt_item_id: i64,
    pub sku_id: i64,
    pub qty_base: i64,
    pub unit_price_cent: i64,
    pub amount_cent: i64,
    /// 按退货仓当前均价出库的结转金额（元，8 位小数）；成本字段。
    pub cost_value: Decimal,
}

/// 采购退货单（契约 `PurchaseReturn`）。
#[derive(Debug, Clone)]
pub struct PurchaseReturnRecord {
    pub id: i64,
    pub return_no: String,
    pub receipt_id: i64,
    pub receipt_no: String,
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub status: String,
    pub total_qty_base: i64,
    pub total_amount_cent: i64,
    /// 退货总成本（元，8 位小数）；成本字段。
    pub total_cost_value: Decimal,
    /// 价差快照（分）= `round(总成本 × 100) − 总退货金额`；成本字段。
    pub price_diff_cent: i64,
    pub reason: String,
    pub evidence_file_id: Option<i64>,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub items: Vec<PurchaseReturnItemRecord>,
}

/// 供应商付款 / 收回退款（契约 `SupplierPayment`）。
#[derive(Debug, Clone)]
pub struct SupplierPaymentRecord {
    pub id: i64,
    pub payment_no: String,
    pub supplier_id: i64,
    pub kind: String,
    pub amount_cent: i64,
    pub business_date: NaiveDate,
    pub method: String,
    pub voucher_file_id: Option<i64>,
    pub status: String,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub note: String,
}

/// 供应商往来明细行。
#[derive(Debug, Clone)]
pub struct SupplierLedgerEntryRecord {
    pub id: i64,
    pub entry_date: NaiveDate,
    pub kind: String,
    pub amount_cent: i64,
    pub source_type: String,
    pub source_id: Option<i64>,
    pub source_no: Option<String>,
    pub note: String,
}

/// 供应商往来汇总行（契约 `ReconciliationSupplier`）。
#[derive(Debug, Clone)]
pub struct SupplierReconciliationRow {
    pub supplier_id: i64,
    pub code: String,
    pub name: String,
    pub balance_cent: i64,
    pub receipt_cent: i64,
    pub return_cent: i64,
    pub payment_cent: i64,
    pub supplier_refund_cent: i64,
}

/// 供应商期间汇总（对账单生成用；全部来自往来台账）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SupplierPeriodTotals {
    /// 期间开始日之前的全部往来合计（含期初与调整）。
    pub opening_balance_cent: i64,
    pub receipt_cent: i64,
    pub return_cent: i64,
    pub payment_cent: i64,
    pub supplier_refund_cent: i64,
    /// 期间内 `opening` / `adjustment` 合计（恒等式的「其他」项）。
    pub adjustment_cent: i64,
    /// `opening + receipt − return − payment + supplier_refund + adjustment`。
    pub closing_balance_cent: i64,
    /// 期间结束日（含）之前的台账逐行合计，用于与 `closing_balance_cent` 勾稽。
    pub ledger_closing_cent: i64,
}

/// 供应商期间对账单（契约 `SupplierSettlement`）。
#[derive(Debug, Clone)]
pub struct SupplierSettlementRecord {
    pub id: i64,
    pub supplier_id: i64,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub status: String,
    pub opening_balance_cent: i64,
    pub receipt_cent: i64,
    pub return_cent: i64,
    pub payment_cent: i64,
    pub supplier_refund_cent: i64,
    pub adjustment_cent: i64,
    pub closing_balance_cent: i64,
    pub confirmed_by: Option<i64>,
    pub confirmed_at: Option<DateTime<Utc>>,
}

/// 供应商列表筛选。
#[derive(Debug, Clone, Default)]
pub struct SupplierListFilter {
    pub status: Option<String>,
    pub keyword: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 采购单 / 入库单 / 退货单列表筛选（含数据范围）。
#[derive(Debug, Clone, Default)]
pub struct PurchaseDocFilter {
    pub supplier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub status: Option<String>,
    /// 上级单据 id：入库单按 `po_id`、退货单按 `receipt_id` 过滤。
    pub parent_id: Option<i64>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    /// 受限仓库集合；`Some([])` 由适配器 fail-closed 返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 时间范围下限（D-M4-18 默认近 24 个月，由后端注入）。
    pub scope_after_date: Option<NaiveDate>,
    pub page: i64,
    pub page_size: i64,
}

/// 供应商付款列表筛选。
#[derive(Debug, Clone, Default)]
pub struct SupplierPaymentFilter {
    pub supplier_id: Option<i64>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub scope_after_date: Option<NaiveDate>,
    pub page: i64,
    pub page_size: i64,
}

/// 供应商往来明细筛选。
#[derive(Debug, Clone, Default)]
pub struct SupplierLedgerFilter {
    pub supplier_id: i64,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub scope_after_date: Option<NaiveDate>,
    pub page: i64,
    pub page_size: i64,
}

/// 供应商往来汇总筛选。
#[derive(Debug, Clone, Default)]
pub struct SupplierReconciliationFilter {
    pub supplier_id: Option<i64>,
    pub page: i64,
    pub page_size: i64,
}

/// 供应商对账单列表筛选。
#[derive(Debug, Clone, Default)]
pub struct SupplierSettlementFilter {
    pub supplier_id: Option<i64>,
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 新建供应商入参。
#[derive(Debug, Clone)]
pub struct NewSupplier<'a> {
    pub code: &'a str,
    pub name: &'a str,
    pub contact_name: &'a str,
    pub phone: &'a str,
    pub address: &'a str,
    pub note: &'a str,
}

/// 编辑供应商入参（编码不可改）。
#[derive(Debug, Clone)]
pub struct SupplierUpdate<'a> {
    pub name: &'a str,
    pub contact_name: &'a str,
    pub phone: &'a str,
    pub address: &'a str,
    pub note: &'a str,
}

/// 新建采购单入参。
#[derive(Debug, Clone)]
pub struct NewPurchaseOrder<'a> {
    pub po_no: &'a str,
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub operator_id: Option<i64>,
    pub remark: &'a str,
}

/// 新建采购明细入参（数量与金额恒等式由适配器按入参落库，库层 CHECK 兜底）。
#[derive(Debug, Clone)]
pub struct NewPurchaseOrderItem {
    pub line_no: i32,
    pub sku_id: i64,
    pub sku_unit_id: i64,
    pub qty_ordered: i64,
    pub factor_snapshot: i32,
    pub qty_base_ordered: i64,
    pub unit_price_cent: i64,
    pub amount_cent: i64,
}

/// 新建入库单入参。
#[derive(Debug, Clone)]
pub struct NewPurchaseReceipt<'a> {
    pub receipt_no: &'a str,
    pub po_id: i64,
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub operator_id: Option<i64>,
    pub remark: &'a str,
    pub total_qty_base: i64,
    pub total_amount_cent: i64,
}

/// 新建入库明细入参。
#[derive(Debug, Clone)]
pub struct NewPurchaseReceiptItem {
    pub po_item_id: i64,
    pub sku_id: i64,
    pub qty_base: i64,
    pub unit_price_cent: i64,
    pub amount_cent: i64,
}

/// 新建退货单入参。
#[derive(Debug, Clone)]
pub struct NewPurchaseReturn<'a> {
    pub return_no: &'a str,
    pub receipt_id: i64,
    pub supplier_id: i64,
    pub warehouse_id: i64,
    pub business_date: NaiveDate,
    pub reason: &'a str,
    pub evidence_file_id: Option<i64>,
    pub operator_id: Option<i64>,
    pub total_qty_base: i64,
    pub total_amount_cent: i64,
}

/// 新建退货明细入参。
#[derive(Debug, Clone)]
pub struct NewPurchaseReturnItem {
    pub receipt_item_id: i64,
    pub sku_id: i64,
    pub qty_base: i64,
    pub unit_price_cent: i64,
    pub amount_cent: i64,
}

/// 新建供应商付款 / 收回退款入参。
#[derive(Debug, Clone)]
pub struct NewSupplierPayment<'a> {
    pub payment_no: &'a str,
    pub supplier_id: i64,
    pub kind: &'a str,
    pub amount_cent: i64,
    pub business_date: NaiveDate,
    pub method: &'a str,
    pub voucher_file_id: Option<i64>,
    pub operator_id: Option<i64>,
    pub note: &'a str,
}

/// 新建供应商对账单入参。
#[derive(Debug, Clone)]
pub struct NewSupplierSettlement {
    pub supplier_id: i64,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub opening_balance_cent: i64,
    pub receipt_cent: i64,
    pub return_cent: i64,
    pub payment_cent: i64,
    pub supplier_refund_cent: i64,
    pub adjustment_cent: i64,
    pub closing_balance_cent: i64,
    pub created_by: Option<i64>,
}

/// 追加往来台账入参（只追加、带符号）。
#[derive(Debug, Clone)]
pub struct NewLedgerEntry<'a> {
    pub supplier_id: i64,
    pub entry_date: NaiveDate,
    pub kind: &'a str,
    pub amount_cent: i64,
    pub source_type: &'a str,
    pub source_id: Option<i64>,
    pub source_no: Option<&'a str>,
    pub note: &'a str,
    pub created_by: Option<i64>,
}

/// 追加单据状态流水入参（只追加）。
#[derive(Debug, Clone)]
pub struct NewDocStatusLog<'a> {
    pub doc_type: &'a str,
    pub doc_id: i64,
    pub from_status: Option<&'a str>,
    pub to_status: &'a str,
    pub event: &'a str,
    pub operator_id: Option<i64>,
    pub reason: Option<&'a str>,
    pub request_id: Option<&'a str>,
}

/// 采购仓库端口（采购 / 供应商相关表的唯一写出口）。
///
/// 默认实现返回 `NotImplemented`，仅 PostgreSQL 适配器覆盖。
pub trait PurchaseRepository: Send + Sync + std::fmt::Debug {
    // ------------------------------------------------------------ 供应商
    fn list_suppliers<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SupplierListFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierRecord>, i64), AppError>> {
        not_implemented("purchase::list_suppliers")
    }

    fn insert_supplier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSupplier<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_supplier")
    }

    fn find_supplier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierRecord>, AppError>> {
        not_implemented("purchase::find_supplier")
    }

    /// 供应商行锁（`FOR UPDATE`）：启停 / 编辑 / 对账单生成在此排队。
    fn lock_supplier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierRecord>, AppError>> {
        not_implemented("purchase::lock_supplier")
    }

    /// 供应商共享锁（`FOR SHARE`）：建单时防「校验通过后被停用」。
    fn lock_supplier_shared<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierRecord>, AppError>> {
        not_implemented("purchase::lock_supplier_shared")
    }

    fn update_supplier<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _input: &'a SupplierUpdate<'a>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::update_supplier")
    }

    /// 条件更新供应商状态：`WHERE id = $1 AND status = $2`，0 行即冲突。
    fn set_supplier_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _from: &'a str,
        _to: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::set_supplier_status")
    }

    fn list_supplier_ledger<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SupplierLedgerFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierLedgerEntryRecord>, i64), AppError>> {
        not_implemented("purchase::list_supplier_ledger")
    }

    fn list_supplier_reconciliation<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SupplierReconciliationFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierReconciliationRow>, i64), AppError>> {
        not_implemented("purchase::list_supplier_reconciliation")
    }

    /// 期间汇总（只读）：全部来自 `supplier_ledger_entries`。
    fn supplier_period_totals<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<SupplierPeriodTotals, AppError>> {
        not_implemented("purchase::supplier_period_totals")
    }

    // ------------------------------------------------------------ 采购单
    fn list_purchase_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a PurchaseDocFilter,
    ) -> BoxFuture<'a, Result<(Vec<PurchaseOrderRecord>, i64), AppError>> {
        not_implemented("purchase::list_purchase_orders")
    }

    fn insert_purchase_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewPurchaseOrder<'a>,
        _items: &'a [NewPurchaseOrderItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_purchase_order")
    }

    fn find_purchase_order_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseOrderRecord>, AppError>> {
        not_implemented("purchase::find_purchase_order_by_no")
    }

    /// 采购单行锁（`FOR UPDATE`）：提交 / 关闭 / 取消 / 入库确认在此排队。
    fn lock_purchase_order_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseOrderRecord>, AppError>> {
        not_implemented("purchase::lock_purchase_order_by_no")
    }

    /// 采购明细行锁（`FOR UPDATE`，`id` 升序）。
    fn lock_purchase_order_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseOrderItemRecord>, AppError>> {
        not_implemented("purchase::lock_purchase_order_items")
    }

    fn mark_purchase_order_submitted<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_purchase_order_submitted")
    }

    fn mark_purchase_order_closed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
        _reason: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_purchase_order_closed")
    }

    fn mark_purchase_order_cancelled<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_purchase_order_cancelled")
    }

    /// 入库确认后的采购单状态推进（`submitted|partially_received → next`）。
    fn set_purchase_order_receipt_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
        _next: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::set_purchase_order_receipt_status")
    }

    /// 条件累加已收量：超出「下单 − 已收 − 已关闭」时 0 行（超收）。
    fn receive_purchase_order_item<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_item_id: i64,
        _qty_base: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::receive_purchase_order_item")
    }

    /// 关闭剩余：把每行未收数量记入 `qty_closed_base`，返回受影响行数。
    fn close_purchase_order_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::close_purchase_order_items")
    }

    /// 该采购单的入库单数（草稿 + 已确认）；取消前置判定用。
    fn count_purchase_receipts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::count_purchase_receipts")
    }

    fn purchase_order_receipt_summaries<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _po_id: i64,
    ) -> BoxFuture<'a, Result<Vec<PurchaseReceiptSummary>, AppError>> {
        not_implemented("purchase::purchase_order_receipt_summaries")
    }

    // ------------------------------------------------------------ 入库单
    fn list_purchase_receipts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a PurchaseDocFilter,
    ) -> BoxFuture<'a, Result<(Vec<PurchaseReceiptRecord>, i64), AppError>> {
        not_implemented("purchase::list_purchase_receipts")
    }

    fn insert_purchase_receipt<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewPurchaseReceipt<'a>,
        _items: &'a [NewPurchaseReceiptItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_purchase_receipt")
    }

    fn find_purchase_receipt_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReceiptRecord>, AppError>> {
        not_implemented("purchase::find_purchase_receipt_by_no")
    }

    /// 入库单行锁（`FOR UPDATE`）：确认入库的第一把锁。
    fn lock_purchase_receipt_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReceiptRecord>, AppError>> {
        not_implemented("purchase::lock_purchase_receipt_by_no")
    }

    /// 入库明细行锁（`FOR UPDATE`，`id` 升序）：退货确认按它核销未退量。
    fn lock_purchase_receipt_items<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_item_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<PurchaseReceiptItemRecord>, AppError>> {
        not_implemented("purchase::lock_purchase_receipt_items")
    }

    fn mark_purchase_receipt_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_purchase_receipt_confirmed")
    }

    // ------------------------------------------------------------ 退货单
    fn list_purchase_returns<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a PurchaseDocFilter,
    ) -> BoxFuture<'a, Result<(Vec<PurchaseReturnRecord>, i64), AppError>> {
        not_implemented("purchase::list_purchase_returns")
    }

    fn insert_purchase_return<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewPurchaseReturn<'a>,
        _items: &'a [NewPurchaseReturnItem],
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_purchase_return")
    }

    fn find_purchase_return_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _return_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReturnRecord>, AppError>> {
        not_implemented("purchase::find_purchase_return_by_no")
    }

    /// 退货单行锁（`FOR UPDATE`）：确认退货的第一把锁。
    fn lock_purchase_return_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _return_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PurchaseReturnRecord>, AppError>> {
        not_implemented("purchase::lock_purchase_return_by_no")
    }

    /// 条件累加已退量：超出入库量时 0 行（超退）。
    fn add_receipt_item_returned<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _receipt_item_id: i64,
        _qty_base: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::add_receipt_item_returned")
    }

    /// 落退货明细的出库成本（按退货仓当前均价）。
    fn set_purchase_return_item_cost<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _return_item_id: i64,
        _cost_value: Decimal,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::set_purchase_return_item_cost")
    }

    /// 确认退货并落价差快照（`WHERE status = 'draft'`）。
    fn mark_purchase_return_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _return_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
        _total_cost_value: Decimal,
        _price_diff_cent: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_purchase_return_confirmed")
    }

    // ------------------------------------------------------------ 付款 / 收回退款
    fn list_supplier_payments<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SupplierPaymentFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierPaymentRecord>, i64), AppError>> {
        not_implemented("purchase::list_supplier_payments")
    }

    fn insert_supplier_payment<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSupplierPayment<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_supplier_payment")
    }

    fn find_supplier_payment_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<SupplierPaymentRecord>, AppError>> {
        not_implemented("purchase::find_supplier_payment_by_no")
    }

    /// 付款单行锁（`FOR UPDATE`）。
    fn lock_supplier_payment_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<SupplierPaymentRecord>, AppError>> {
        not_implemented("purchase::lock_supplier_payment_by_no")
    }

    fn mark_supplier_payment_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _payment_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_supplier_payment_confirmed")
    }

    // ------------------------------------------------------------ 往来与状态流水
    fn insert_ledger_entry<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewLedgerEntry<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_ledger_entry")
    }

    fn insert_doc_status_log<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewDocStatusLog<'a>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        not_implemented("purchase::insert_doc_status_log")
    }

    // ------------------------------------------------------------ 期间对账单
    fn list_supplier_settlements<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SupplierSettlementFilter,
    ) -> BoxFuture<'a, Result<(Vec<SupplierSettlementRecord>, i64), AppError>> {
        not_implemented("purchase::list_supplier_settlements")
    }

    fn insert_supplier_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: &'a NewSupplierSettlement,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_supplier_settlement")
    }

    fn find_supplier_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierSettlementRecord>, AppError>> {
        not_implemented("purchase::find_supplier_settlement")
    }

    /// 对账单行锁（`FOR UPDATE`）。
    fn lock_supplier_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
    ) -> BoxFuture<'a, Result<Option<SupplierSettlementRecord>, AppError>> {
        not_implemented("purchase::lock_supplier_settlement")
    }

    /// 期间是否与既有对账单重叠（`draft` / `confirmed` 都算）。
    fn has_overlapping_supplier_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::has_overlapping_supplier_settlement")
    }

    fn mark_supplier_settlement_confirmed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_supplier_settlement_confirmed")
    }

    // ------------------------------------------------------------ 封账 / 作废 / 付款提示
    /// 覆盖某业务日的**已确认**对账单（封账判定，只读、不加锁）。
    ///
    /// 命中即表示该业务日已被对账确认冻结：倒签 / 补录 / 退货 / 付款等会写往来台账的动作
    /// 一律 409（评审 P1-2）。
    fn find_frozen_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _entry_date: NaiveDate,
    ) -> BoxFuture<'a, Result<Option<SupplierSettlementRecord>, AppError>> {
        not_implemented("purchase::find_frozen_settlement")
    }

    /// 作废对账单（条件删除 `WHERE id = $1 AND status = $2`）；0 行即状态已变。
    ///
    /// 物理删除后该 `(供应商, 期间)` 可重新生成；已确认期间的作废另由用例层判定
    /// 「期间内无已确认付款」。
    fn delete_supplier_settlement<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _settlement_id: i64,
        _expected_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::delete_supplier_settlement")
    }

    /// 期间内**已确认**的供应商付款单数（作废前置：已付款不可作废）。
    fn count_confirmed_payments_in_period<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::count_confirmed_payments_in_period")
    }

    /// 供应商当前应付余额（分，负数表示预付）。
    fn supplier_balance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::supplier_balance")
    }

    /// 是否存在「同供应商 + 同类型 + 同金额 + 同业务日 + 同方式」的**已确认**付款
    /// （疑似重复付款提示；`exclude_payment_id` 排除本单）。
    #[allow(clippy::too_many_arguments)]
    fn has_duplicate_confirmed_payment<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _supplier_id: i64,
        _kind: &'a str,
        _amount_cent: i64,
        _business_date: NaiveDate,
        _method: &'a str,
        _exclude_payment_id: Option<i64>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::has_duplicate_confirmed_payment")
    }

    // ------------------------------------------------------------ 资金事务写入（L10）
    /// 供应商付款 / 收回退款确认（**资金事务**）：`WHERE id = $1 AND status = 'draft'`。
    fn mark_supplier_payment_confirmed_in_funds<'a>(
        &'a self,
        _tx: &'a mut FundsTx,
        _payment_id: i64,
        _confirmed_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        not_implemented("purchase::mark_supplier_payment_confirmed_in_funds")
    }

    /// 往来台账追加（**资金事务**）：付款凭证与应付变动同事务落账。
    fn insert_ledger_entry_in_funds<'a>(
        &'a self,
        _tx: &'a mut FundsTx,
        _input: &'a NewLedgerEntry<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        not_implemented("purchase::insert_ledger_entry_in_funds")
    }
}

/// 端口默认实现：仅 PostgreSQL 适配器覆盖，其余装配（stub）一律 `NotImplemented`。
fn not_implemented<T: Send + 'static>(
    what: &'static str,
) -> BoxFuture<'static, Result<T, AppError>> {
    Box::pin(async move { Err(AppError::NotImplemented(what)) })
}

/// 采购门面。HTTP 层与用例层只能通过它读写采购 / 供应商数据。
#[derive(Debug, Clone)]
pub struct PurchaseFacade {
    repo: Arc<dyn PurchaseRepository>,
}

impl PurchaseFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn PurchaseRepository>) -> Self {
        Self { repo }
    }

    // ------------------------------------------------------------ 供应商
    pub async fn list_suppliers(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SupplierListFilter,
    ) -> Result<(Vec<SupplierRecord>, i64), AppError> {
        self.repo.list_suppliers(tx, filter).await
    }

    pub async fn insert_supplier(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSupplier<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_supplier(tx, input).await
    }

    pub async fn find_supplier(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> Result<Option<SupplierRecord>, AppError> {
        self.repo.find_supplier(tx, supplier_id).await
    }

    pub async fn lock_supplier(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> Result<Option<SupplierRecord>, AppError> {
        self.repo.lock_supplier(tx, supplier_id).await
    }

    pub async fn lock_supplier_shared(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> Result<Option<SupplierRecord>, AppError> {
        self.repo.lock_supplier_shared(tx, supplier_id).await
    }

    pub async fn update_supplier(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        input: &SupplierUpdate<'_>,
    ) -> Result<bool, AppError> {
        self.repo.update_supplier(tx, supplier_id, input).await
    }

    pub async fn set_supplier_status(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        from: &str,
        to: &str,
    ) -> Result<bool, AppError> {
        self.repo
            .set_supplier_status(tx, supplier_id, from, to)
            .await
    }

    pub async fn list_supplier_ledger(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SupplierLedgerFilter,
    ) -> Result<(Vec<SupplierLedgerEntryRecord>, i64), AppError> {
        self.repo.list_supplier_ledger(tx, filter).await
    }

    pub async fn list_supplier_reconciliation(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SupplierReconciliationFilter,
    ) -> Result<(Vec<SupplierReconciliationRow>, i64), AppError> {
        self.repo.list_supplier_reconciliation(tx, filter).await
    }

    pub async fn supplier_period_totals(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> Result<SupplierPeriodTotals, AppError> {
        self.repo
            .supplier_period_totals(tx, supplier_id, period_start, period_end)
            .await
    }

    // ------------------------------------------------------------ 采购单
    pub async fn list_purchase_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &PurchaseDocFilter,
    ) -> Result<(Vec<PurchaseOrderRecord>, i64), AppError> {
        self.repo.list_purchase_orders(tx, filter).await
    }

    pub async fn insert_purchase_order(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewPurchaseOrder<'_>,
        items: &[NewPurchaseOrderItem],
    ) -> Result<i64, AppError> {
        self.repo.insert_purchase_order(tx, input, items).await
    }

    pub async fn find_purchase_order_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        po_no: &str,
    ) -> Result<Option<PurchaseOrderRecord>, AppError> {
        self.repo.find_purchase_order_by_no(tx, po_no).await
    }

    pub async fn lock_purchase_order_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        po_no: &str,
    ) -> Result<Option<PurchaseOrderRecord>, AppError> {
        self.repo.lock_purchase_order_by_no(tx, po_no).await
    }

    pub async fn lock_purchase_order_items(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
    ) -> Result<Vec<PurchaseOrderItemRecord>, AppError> {
        self.repo.lock_purchase_order_items(tx, po_id).await
    }

    pub async fn mark_purchase_order_submitted(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.mark_purchase_order_submitted(tx, po_id).await
    }

    pub async fn mark_purchase_order_closed(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_purchase_order_closed(tx, po_id, reason, now)
            .await
    }

    pub async fn mark_purchase_order_cancelled(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_purchase_order_cancelled(tx, po_id, now)
            .await
    }

    pub async fn set_purchase_order_receipt_status(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
        next: &str,
    ) -> Result<bool, AppError> {
        self.repo
            .set_purchase_order_receipt_status(tx, po_id, next)
            .await
    }

    pub async fn receive_purchase_order_item(
        &self,
        tx: &mut dyn TransactionHandle,
        po_item_id: i64,
        qty_base: i64,
    ) -> Result<bool, AppError> {
        self.repo
            .receive_purchase_order_item(tx, po_item_id, qty_base)
            .await
    }

    pub async fn close_purchase_order_items(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
    ) -> Result<i64, AppError> {
        self.repo.close_purchase_order_items(tx, po_id).await
    }

    pub async fn count_purchase_receipts(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
    ) -> Result<i64, AppError> {
        self.repo.count_purchase_receipts(tx, po_id).await
    }

    pub async fn purchase_order_receipt_summaries(
        &self,
        tx: &mut dyn TransactionHandle,
        po_id: i64,
    ) -> Result<Vec<PurchaseReceiptSummary>, AppError> {
        self.repo.purchase_order_receipt_summaries(tx, po_id).await
    }

    // ------------------------------------------------------------ 入库单
    pub async fn list_purchase_receipts(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &PurchaseDocFilter,
    ) -> Result<(Vec<PurchaseReceiptRecord>, i64), AppError> {
        self.repo.list_purchase_receipts(tx, filter).await
    }

    pub async fn insert_purchase_receipt(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewPurchaseReceipt<'_>,
        items: &[NewPurchaseReceiptItem],
    ) -> Result<i64, AppError> {
        self.repo.insert_purchase_receipt(tx, input, items).await
    }

    pub async fn find_purchase_receipt_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_no: &str,
    ) -> Result<Option<PurchaseReceiptRecord>, AppError> {
        self.repo.find_purchase_receipt_by_no(tx, receipt_no).await
    }

    pub async fn lock_purchase_receipt_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_no: &str,
    ) -> Result<Option<PurchaseReceiptRecord>, AppError> {
        self.repo.lock_purchase_receipt_by_no(tx, receipt_no).await
    }

    pub async fn lock_purchase_receipt_items(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_item_ids: &[i64],
    ) -> Result<Vec<PurchaseReceiptItemRecord>, AppError> {
        self.repo
            .lock_purchase_receipt_items(tx, receipt_item_ids)
            .await
    }

    pub async fn mark_purchase_receipt_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_purchase_receipt_confirmed(tx, receipt_id, confirmed_by, now)
            .await
    }

    // ------------------------------------------------------------ 退货单
    pub async fn list_purchase_returns(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &PurchaseDocFilter,
    ) -> Result<(Vec<PurchaseReturnRecord>, i64), AppError> {
        self.repo.list_purchase_returns(tx, filter).await
    }

    pub async fn insert_purchase_return(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewPurchaseReturn<'_>,
        items: &[NewPurchaseReturnItem],
    ) -> Result<i64, AppError> {
        self.repo.insert_purchase_return(tx, input, items).await
    }

    pub async fn find_purchase_return_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        return_no: &str,
    ) -> Result<Option<PurchaseReturnRecord>, AppError> {
        self.repo.find_purchase_return_by_no(tx, return_no).await
    }

    pub async fn lock_purchase_return_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        return_no: &str,
    ) -> Result<Option<PurchaseReturnRecord>, AppError> {
        self.repo.lock_purchase_return_by_no(tx, return_no).await
    }

    pub async fn add_receipt_item_returned(
        &self,
        tx: &mut dyn TransactionHandle,
        receipt_item_id: i64,
        qty_base: i64,
    ) -> Result<bool, AppError> {
        self.repo
            .add_receipt_item_returned(tx, receipt_item_id, qty_base)
            .await
    }

    pub async fn set_purchase_return_item_cost(
        &self,
        tx: &mut dyn TransactionHandle,
        return_item_id: i64,
        cost_value: Decimal,
    ) -> Result<bool, AppError> {
        self.repo
            .set_purchase_return_item_cost(tx, return_item_id, cost_value)
            .await
    }

    pub async fn mark_purchase_return_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        return_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
        total_cost_value: Decimal,
        price_diff_cent: i64,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_purchase_return_confirmed(
                tx,
                return_id,
                confirmed_by,
                now,
                total_cost_value,
                price_diff_cent,
            )
            .await
    }

    // ------------------------------------------------------------ 付款 / 收回退款
    pub async fn list_supplier_payments(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SupplierPaymentFilter,
    ) -> Result<(Vec<SupplierPaymentRecord>, i64), AppError> {
        self.repo.list_supplier_payments(tx, filter).await
    }

    pub async fn insert_supplier_payment(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSupplierPayment<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_supplier_payment(tx, input).await
    }

    pub async fn find_supplier_payment_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_no: &str,
    ) -> Result<Option<SupplierPaymentRecord>, AppError> {
        self.repo.find_supplier_payment_by_no(tx, payment_no).await
    }

    pub async fn lock_supplier_payment_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_no: &str,
    ) -> Result<Option<SupplierPaymentRecord>, AppError> {
        self.repo.lock_supplier_payment_by_no(tx, payment_no).await
    }

    pub async fn mark_supplier_payment_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_supplier_payment_confirmed(tx, payment_id, confirmed_by, now)
            .await
    }

    // ------------------------------------------------------------ 往来与状态流水
    pub async fn insert_ledger_entry(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewLedgerEntry<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_ledger_entry(tx, input).await
    }

    pub async fn insert_doc_status_log(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewDocStatusLog<'_>,
    ) -> Result<(), AppError> {
        self.repo.insert_doc_status_log(tx, input).await
    }

    // ------------------------------------------------------------ 期间对账单
    pub async fn list_supplier_settlements(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SupplierSettlementFilter,
    ) -> Result<(Vec<SupplierSettlementRecord>, i64), AppError> {
        self.repo.list_supplier_settlements(tx, filter).await
    }

    pub async fn insert_supplier_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSupplierSettlement,
    ) -> Result<i64, AppError> {
        self.repo.insert_supplier_settlement(tx, input).await
    }

    pub async fn find_supplier_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> Result<Option<SupplierSettlementRecord>, AppError> {
        self.repo.find_supplier_settlement(tx, settlement_id).await
    }

    pub async fn lock_supplier_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
    ) -> Result<Option<SupplierSettlementRecord>, AppError> {
        self.repo.lock_supplier_settlement(tx, settlement_id).await
    }

    pub async fn has_overlapping_supplier_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> Result<bool, AppError> {
        self.repo
            .has_overlapping_supplier_settlement(tx, supplier_id, period_start, period_end)
            .await
    }

    pub async fn mark_supplier_settlement_confirmed(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_supplier_settlement_confirmed(tx, settlement_id, confirmed_by, now)
            .await
    }

    // ------------------------------------------------------------ 封账 / 作废 / 付款提示
    pub async fn find_frozen_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        entry_date: NaiveDate,
    ) -> Result<Option<SupplierSettlementRecord>, AppError> {
        self.repo
            .find_frozen_settlement(tx, supplier_id, entry_date)
            .await
    }

    pub async fn delete_supplier_settlement(
        &self,
        tx: &mut dyn TransactionHandle,
        settlement_id: i64,
        expected_status: &str,
    ) -> Result<bool, AppError> {
        self.repo
            .delete_supplier_settlement(tx, settlement_id, expected_status)
            .await
    }

    pub async fn count_confirmed_payments_in_period(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> Result<i64, AppError> {
        self.repo
            .count_confirmed_payments_in_period(tx, supplier_id, period_start, period_end)
            .await
    }

    pub async fn supplier_balance(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
    ) -> Result<i64, AppError> {
        self.repo.supplier_balance(tx, supplier_id).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn has_duplicate_confirmed_payment(
        &self,
        tx: &mut dyn TransactionHandle,
        supplier_id: i64,
        kind: &str,
        amount_cent: i64,
        business_date: NaiveDate,
        method: &str,
        exclude_payment_id: Option<i64>,
    ) -> Result<bool, AppError> {
        self.repo
            .has_duplicate_confirmed_payment(
                tx,
                supplier_id,
                kind,
                amount_cent,
                business_date,
                method,
                exclude_payment_id,
            )
            .await
    }

    // ------------------------------------------------------------ 资金事务写入（L10）
    pub async fn mark_supplier_payment_confirmed_in_funds(
        &self,
        tx: &mut FundsTx,
        payment_id: i64,
        confirmed_by: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.repo
            .mark_supplier_payment_confirmed_in_funds(tx, payment_id, confirmed_by, now)
            .await
    }

    pub async fn insert_ledger_entry_in_funds(
        &self,
        tx: &mut FundsTx,
        input: &NewLedgerEntry<'_>,
    ) -> Result<i64, AppError> {
        self.repo.insert_ledger_entry_in_funds(tx, input).await
    }
}

/// 采购单允许动作（契约 `allowed_actions` 闭集）。
#[must_use]
pub fn purchase_order_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["submit_purchase".to_owned(), "cancel_purchase".to_owned()],
        "submitted" => vec![
            "receive_purchase".to_owned(),
            "close_purchase".to_owned(),
            "cancel_purchase".to_owned(),
        ],
        "partially_received" => vec!["receive_purchase".to_owned(), "close_purchase".to_owned()],
        _ => Vec::new(),
    }
}

/// 入库单允许动作。
#[must_use]
pub fn purchase_receipt_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["receive_purchase".to_owned()],
        _ => Vec::new(),
    }
}

/// 退货单允许动作。
#[must_use]
pub fn purchase_return_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["return_purchase".to_owned()],
        _ => Vec::new(),
    }
}

/// 供应商付款 / 收回退款允许动作。
#[must_use]
pub fn supplier_payment_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["pay_supplier".to_owned()],
        _ => Vec::new(),
    }
}

/// 供应商对账单允许动作。
#[must_use]
pub fn supplier_settlement_allowed_actions(status: &str) -> Vec<String> {
    match status {
        "draft" => vec!["confirm_settlement".to_owned()],
        _ => Vec::new(),
    }
}

/// 供应商档案响应（契约 `Supplier`）。
#[must_use]
pub fn supplier_json(record: &SupplierRecord) -> Value {
    json!({
        "id": record.id,
        "code": record.code,
        "name": record.name,
        "contact_name": record.contact_name,
        "phone": record.phone,
        "address": record.address,
        "status": record.status,
        "note": record.note,
    })
}

/// 采购单明细响应。
#[must_use]
pub fn purchase_order_item_json(item: &PurchaseOrderItemRecord) -> Value {
    json!({
        "id": item.id,
        "line_no": item.line_no,
        "sku_id": item.sku_id,
        "sku_unit_id": item.sku_unit_id,
        "qty_ordered": item.qty_ordered,
        "factor_snapshot": item.factor_snapshot,
        "qty_base_ordered": item.qty_base_ordered,
        "unit_price_cent": item.unit_price_cent,
        "base_unit_price_cent": item.base_unit_price_cent(),
        "amount_cent": item.amount_cent,
        "qty_received_base": item.qty_received_base,
        "qty_closed_base": item.qty_closed_base,
        "open_base": item.open_base(),
    })
}

/// 采购单响应（契约 `PurchaseOrder`）。
#[must_use]
pub fn purchase_order_json(record: &PurchaseOrderRecord) -> Value {
    json!({
        "po_no": record.po_no,
        "supplier_id": record.supplier_id,
        "warehouse_id": record.warehouse_id,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "operator_id": record.operator_id,
        "status": record.status,
        "total_amount_cent": record.total_amount_cent,
        "remark": record.remark,
        "close_reason": record.close_reason,
        "received_base": record.received_base(),
        "closed_base": record.closed_base(),
        "open_base": record.open_base(),
        "items": record.items.iter().map(purchase_order_item_json).collect::<Vec<_>>(),
        "receipts": record.receipts.iter().map(|summary| json!({
            "receipt_no": summary.receipt_no,
            "status": summary.status,
            "business_date": summary.business_date.format("%Y-%m-%d").to_string(),
            "total_qty_base": summary.total_qty_base,
            "total_amount_cent": summary.total_amount_cent,
        })).collect::<Vec<_>>(),
    })
}

/// 入库单明细响应。
#[must_use]
pub fn purchase_receipt_item_json(item: &PurchaseReceiptItemRecord) -> Value {
    json!({
        "id": item.id,
        "po_item_id": item.po_item_id,
        "sku_id": item.sku_id,
        "qty_base": item.qty_base,
        "unit_price_cent": item.unit_price_cent,
        "amount_cent": item.amount_cent,
        "qty_returned_base": item.qty_returned_base,
        "returnable_base": item.returnable_base(),
    })
}

/// 入库单响应（契约 `PurchaseReceipt`）。
#[must_use]
pub fn purchase_receipt_json(record: &PurchaseReceiptRecord) -> Value {
    json!({
        "receipt_no": record.receipt_no,
        "po_no": record.po_no,
        "supplier_id": record.supplier_id,
        "warehouse_id": record.warehouse_id,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "total_qty_base": record.total_qty_base,
        "total_amount_cent": record.total_amount_cent,
        "confirmed_by": record.confirmed_by,
        "confirmed_at": record.confirmed_at,
        "remark": record.remark,
        "items": record.items.iter().map(purchase_receipt_item_json).collect::<Vec<_>>(),
    })
}

/// 退货单明细响应（成本字段按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn purchase_return_item_json(item: &PurchaseReturnItemRecord, cost_visible: bool) -> Value {
    json!({
        "id": item.id,
        "receipt_item_id": item.receipt_item_id,
        "sku_id": item.sku_id,
        "qty_base": item.qty_base,
        "unit_price_cent": item.unit_price_cent,
        "amount_cent": item.amount_cent,
        "cost_value": if cost_visible { Some(item.cost_value.to_string()) } else { None },
    })
}

/// 退货单响应（契约 `PurchaseReturn`；成本与价差按 `cost_visible` 过滤，R12）。
#[must_use]
pub fn purchase_return_json(record: &PurchaseReturnRecord, cost_visible: bool) -> Value {
    json!({
        "return_no": record.return_no,
        "receipt_no": record.receipt_no,
        "supplier_id": record.supplier_id,
        "warehouse_id": record.warehouse_id,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "total_qty_base": record.total_qty_base,
        "total_amount_cent": record.total_amount_cent,
        "total_cost_value": if cost_visible { Some(record.total_cost_value.to_string()) } else { None },
        "price_diff_cent": if cost_visible { Some(record.price_diff_cent) } else { None },
        "reason": record.reason,
        "evidence_file_id": record.evidence_file_id,
        "confirmed_by": record.confirmed_by,
        "confirmed_at": record.confirmed_at,
        "items": record
            .items
            .iter()
            .map(|item| purchase_return_item_json(item, cost_visible))
            .collect::<Vec<_>>(),
    })
}

/// 供应商付款 / 收回退款响应（契约 `SupplierPayment`）。
#[must_use]
pub fn supplier_payment_json(record: &SupplierPaymentRecord) -> Value {
    json!({
        "payment_no": record.payment_no,
        "supplier_id": record.supplier_id,
        "kind": record.kind,
        "amount_cent": record.amount_cent,
        "business_date": record.business_date.format("%Y-%m-%d").to_string(),
        "method": record.method,
        "voucher_file_id": record.voucher_file_id,
        "status": record.status,
        "confirmed_by": record.confirmed_by,
        "confirmed_at": record.confirmed_at,
        "note": record.note,
    })
}

/// 供应商付款 / 收回退款响应（带余额与提示字段，评审 P2-1）。
///
/// - `current_balance_cent`：确认前（或草稿时）的应付余额；
/// - `balance_after_cent`：确认后的应付余额（草稿为 `null`）；
/// - `overpaid`：确认后余额为负（预付）；**允许**超付，但必须可见 + 审计标记；
/// - `duplicate_suspect`：存在同供应商 + 同类型 + 同金额 + 同业务日 + 同方式的已确认付款。
#[must_use]
pub fn supplier_payment_json_with_hints(
    record: &SupplierPaymentRecord,
    current_balance_cent: i64,
    balance_after_cent: Option<i64>,
    overpaid: bool,
    duplicate_suspect: bool,
) -> Value {
    let mut value = supplier_payment_json(record);
    value["current_balance_cent"] = json!(current_balance_cent);
    value["balance_after_cent"] = match balance_after_cent {
        Some(balance) => json!(balance),
        None => Value::Null,
    };
    value["overpaid"] = json!(overpaid);
    value["duplicate_suspect"] = json!(duplicate_suspect);
    value
}

/// 供应商往来明细响应。
#[must_use]
pub fn supplier_ledger_entry_json(record: &SupplierLedgerEntryRecord) -> Value {
    json!({
        "id": record.id,
        "entry_date": record.entry_date.format("%Y-%m-%d").to_string(),
        "kind": record.kind,
        "amount_cent": record.amount_cent,
        "source_type": record.source_type,
        "source_id": record.source_id,
        "source_no": record.source_no,
        "note": record.note,
    })
}

/// 供应商往来汇总响应（契约 `ReconciliationSupplier`）。
#[must_use]
pub fn supplier_reconciliation_json(record: &SupplierReconciliationRow) -> Value {
    json!({
        "supplier_id": record.supplier_id,
        "code": record.code,
        "name": record.name,
        "balance_cent": record.balance_cent,
        "receipt_cent": record.receipt_cent,
        "return_cent": record.return_cent,
        "payment_cent": record.payment_cent,
        "supplier_refund_cent": record.supplier_refund_cent,
    })
}

/// 供应商期间对账单响应（契约 `SupplierSettlement`）。
#[must_use]
pub fn supplier_settlement_json(record: &SupplierSettlementRecord) -> Value {
    json!({
        "id": record.id,
        "supplier_id": record.supplier_id,
        "period_start": record.period_start.format("%Y-%m-%d").to_string(),
        "period_end": record.period_end.format("%Y-%m-%d").to_string(),
        "status": record.status,
        "opening_balance_cent": record.opening_balance_cent,
        "receipt_cent": record.receipt_cent,
        "return_cent": record.return_cent,
        "payment_cent": record.payment_cent,
        "supplier_refund_cent": record.supplier_refund_cent,
        "adjustment_cent": record.adjustment_cent,
        "closing_balance_cent": record.closing_balance_cent,
        "confirmed_by": record.confirmed_by,
        "confirmed_at": record.confirmed_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_actions_follow_status() {
        assert_eq!(
            purchase_order_allowed_actions("draft"),
            vec!["submit_purchase".to_owned(), "cancel_purchase".to_owned()]
        );
        assert_eq!(
            purchase_order_allowed_actions("partially_received"),
            vec!["receive_purchase".to_owned(), "close_purchase".to_owned()]
        );
        assert!(purchase_order_allowed_actions("completed").is_empty());
        assert_eq!(
            purchase_receipt_allowed_actions("draft"),
            vec!["receive_purchase".to_owned()]
        );
        assert!(purchase_receipt_allowed_actions("confirmed").is_empty());
        assert_eq!(
            purchase_return_allowed_actions("draft"),
            vec!["return_purchase".to_owned()]
        );
        assert_eq!(
            supplier_payment_allowed_actions("draft"),
            vec!["pay_supplier".to_owned()]
        );
        assert_eq!(
            supplier_settlement_allowed_actions("draft"),
            vec!["confirm_settlement".to_owned()]
        );
    }

    #[test]
    fn cost_fields_are_hidden_without_permission() {
        let record = PurchaseReturnRecord {
            id: 1,
            return_no: "TH202612200001".to_owned(),
            receipt_id: 2,
            receipt_no: "RK202612200001".to_owned(),
            supplier_id: 3,
            warehouse_id: 4,
            business_date: NaiveDate::from_ymd_opt(2026, 12, 20).expect("日期"),
            status: "confirmed".to_owned(),
            total_qty_base: 12,
            total_amount_cent: 3600,
            total_cost_value: Decimal::new(3900, 2),
            price_diff_cent: 300,
            reason: "质量问题".to_owned(),
            evidence_file_id: None,
            confirmed_by: None,
            confirmed_at: None,
            items: Vec::new(),
        };
        let hidden = purchase_return_json(&record, false);
        assert!(hidden["total_cost_value"].is_null());
        assert!(hidden["price_diff_cent"].is_null());
        let visible = purchase_return_json(&record, true);
        assert_eq!(visible["price_diff_cent"], json!(300));
    }
}
