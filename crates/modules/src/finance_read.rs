//! 财务只读视图（S11/S12）：差异核对登记、销售收款流水、回收记录。
//!
//! 三个视图全部只读，不提供任何写入口：
//! - 差异核对登记聚合调拨差异核销与对应报损单，响应显式带 `read_only: true`；
//! - 销售收款按资金台账逐笔列示在线收款 / COD 已交 / 退款抵扣流水；
//! - 回收记录按签收时的回收抵扣明细逐笔列示。
//!
//! 写入主权不在本模块：本模块仅定义只读查询端口，由适配器实现 SQL。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

/// 差异核对登记筛选（只读）。
#[derive(Debug, Clone, Default)]
pub struct VarianceRegisterFilter {
    pub warehouse_id: Option<i64>,
    pub kind: Option<String>,
    pub transfer_no: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// `None` = 全部仓库；`Some([])` 由用例层 fail-closed 返回空页。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 近 N 月下限（按核销创建时刻）。
    pub scope_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 差异核对登记行（关联调拨差异核销 + 报损单）。
#[derive(Debug, Clone, PartialEq)]
pub struct VarianceRegisterRow {
    pub variance_id: i64,
    pub transfer_id: i64,
    pub transfer_no: String,
    pub transfer_item_id: i64,
    pub kind: String,
    pub qty: i64,
    /// 金额（元，numeric(28,8)）；仅成本可见时输出。
    pub amount: Decimal,
    pub reason: String,
    pub reverse_transfer_id: Option<i64>,
    pub reverse_transfer_no: Option<String>,
    pub outbound_id: Option<i64>,
    pub outbound_no: Option<String>,
    pub from_warehouse_id: i64,
    pub to_warehouse_id: i64,
    pub sku_id: i64,
    pub sku_code: String,
    pub product_name: String,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

/// 销售收款流水筛选。
#[derive(Debug, Clone, Default)]
pub struct SalesReceiptFilter {
    pub customer_id: Option<i64>,
    pub order_id: Option<i64>,
    /// `online` / `cod` / `refund`。
    pub method: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub scope_owner_salesperson: Option<i64>,
    pub scope_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 销售收款流水行（来源：资金台账 `payment` / `remitted` / `refund_offset`）。
#[derive(Debug, Clone, PartialEq)]
pub struct SalesReceiptRow {
    pub entry_id: i64,
    pub kind: String,
    pub method: String,
    pub direction: String,
    /// 台账原生带符号金额（payment > 0，remitted/refund_offset < 0）。
    pub amount_cent: i64,
    pub occurred_at: DateTime<Utc>,
    pub order_id: Option<i64>,
    pub order_no: Option<String>,
    pub customer_id: Option<i64>,
    pub customer_name: Option<String>,
    pub task_no: Option<String>,
    pub source_type: String,
    pub source_no: Option<String>,
    pub note: String,
}

/// 销售收款合计（与客户对账口径对齐）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SalesReceiptSummary {
    /// 收款合计 = 在线收款 + COD 已交（正数）。
    pub receipt_total_cent: i64,
    /// 退款抵扣合计（正数）。
    pub refund_total_cent: i64,
    /// 净收款 = 收款合计 − 退款抵扣。
    pub net_total_cent: i64,
}

/// 销售收款列表结果：（当前页行、总条数、筛选范围内合计）。
pub type SalesReceiptList = (Vec<SalesReceiptRow>, i64, SalesReceiptSummary);

/// 回收记录筛选。
#[derive(Debug, Clone, Default)]
pub struct RecoveryRecordFilter {
    pub customer_id: Option<i64>,
    pub order_id: Option<i64>,
    pub recovery_product_id: Option<i64>,
    /// 订单状态（`completed` / `closed` 等）。
    pub status: Option<String>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub scope_warehouse_ids: Option<Vec<i64>>,
    pub scope_owner_salesperson: Option<i64>,
    pub scope_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 回收记录行（来源：签收时回收抵扣明细，单价为签收快照）。
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryRecordRow {
    pub recovery_item_id: i64,
    pub sign_id: i64,
    pub order_id: i64,
    pub order_no: String,
    pub order_status: String,
    pub task_no: Option<String>,
    pub customer_id: i64,
    pub customer_name: String,
    pub recovery_product_id: i64,
    pub product_name: String,
    pub unit_name: String,
    pub unit_price_cent: i64,
    pub qty: i64,
    pub amount_cent: i64,
    pub signed_at: Option<DateTime<Utc>>,
    pub warehouse_id: i64,
}

/// 财务只读查询仓库端口（默认返回未实现，仅 PostgreSQL 适配器覆盖）。
pub trait FinanceReadRepository: Send + Sync + std::fmt::Debug {
    fn list_variance_register<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a VarianceRegisterFilter,
    ) -> BoxFuture<'a, Result<(Vec<VarianceRegisterRow>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance_read::variance_register")) })
    }

    fn list_sales_receipts<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SalesReceiptFilter,
    ) -> BoxFuture<'a, Result<SalesReceiptList, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance_read::sales_receipts")) })
    }

    fn list_recovery_records<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a RecoveryRecordFilter,
    ) -> BoxFuture<'a, Result<(Vec<RecoveryRecordRow>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("finance_read::recovery_records")) })
    }
}

/// 财务只读视图门面。
#[derive(Debug, Clone)]
pub struct FinanceReadFacade {
    repo: Arc<dyn FinanceReadRepository>,
}

impl FinanceReadFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn FinanceReadRepository>) -> Self {
        Self { repo }
    }

    pub async fn list_variance_register(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &VarianceRegisterFilter,
    ) -> Result<(Vec<VarianceRegisterRow>, i64), AppError> {
        self.repo.list_variance_register(tx, filter).await
    }

    pub async fn list_sales_receipts(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SalesReceiptFilter,
    ) -> Result<SalesReceiptList, AppError> {
        self.repo.list_sales_receipts(tx, filter).await
    }

    pub async fn list_recovery_records(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &RecoveryRecordFilter,
    ) -> Result<(Vec<RecoveryRecordRow>, i64), AppError> {
        self.repo.list_recovery_records(tx, filter).await
    }
}
