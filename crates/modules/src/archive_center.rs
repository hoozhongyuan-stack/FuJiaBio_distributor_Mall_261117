//! 归档中心（M5-05，D-M5-15）：归档批次 + 订单/库存流水冷表（只追加，热表不删除）。
//!
//! 写入主权：
//! - `archive_batches` 由归档用例创建（pending）并经 worker 状态迁移（running → completed | failed）；
//! - `archived_orders` / `archived_stock_movements` 只允许归档 worker 追加（库层对运行账号收回 UPDATE/DELETE）；
//! - 冷表查询为只读（`archive.view`），显式日期区间必填；库存流水成本字段由出口层按双条件过滤。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;

/// 归档批次记录。
#[derive(Debug, Clone)]
pub struct ArchiveBatchRecord {
    pub batch_id: i64,
    pub batch_no: String,
    pub archive_type: String,
    pub retention_months: i32,
    pub cutoff_at: DateTime<Utc>,
    pub status: String,
    pub row_count: i64,
    pub amount_cent: i64,
    pub qty_total: i64,
    pub cost_total: Decimal,
    pub error: Option<String>,
    pub created_by: Option<i64>,
    pub started_at: Option<DateTime<Utc>>,
    pub processing_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建归档批次入参（pending）。
#[derive(Debug, Clone)]
pub struct NewArchiveBatch {
    pub batch_no: String,
    pub archive_type: String,
    pub retention_months: i32,
    pub cutoff_at: DateTime<Utc>,
    pub created_by: Option<i64>,
    pub now: DateTime<Utc>,
}

/// 归档批次列表过滤。
#[derive(Debug, Clone, Default)]
pub struct ArchiveBatchFilter {
    pub archive_type: Option<String>,
    pub status: Option<String>,
}

/// 订单归档校验统计（源热表 vs 冷表）。
#[derive(Debug, Clone, Default)]
pub struct ArchiveOrdersSummary {
    pub source_count: i64,
    pub matched_count: i64,
    pub cold_count: i64,
    pub source_paid_cent: i64,
    pub cold_paid_cent: i64,
}

/// 库存流水归档校验统计（源热表 vs 冷表）。
#[derive(Debug, Clone, Default)]
pub struct ArchiveStockSummary {
    pub source_count: i64,
    pub matched_count: i64,
    pub cold_count: i64,
    pub source_qty: i64,
    pub cold_qty: i64,
    pub source_amount: Decimal,
    pub cold_amount: Decimal,
}

/// 订单冷表行。
#[derive(Debug, Clone)]
pub struct ArchivedOrderRow {
    pub order_id: i64,
    pub order_no: String,
    pub customer_id: i64,
    pub customer_name: String,
    pub salesperson_id: Option<i64>,
    pub warehouse_id: i64,
    pub warehouse_code: String,
    pub warehouse_name: String,
    pub status: String,
    pub payment_method: String,
    pub goods_amount_cent: i64,
    pub discount_cent: i64,
    pub payable_cent: i64,
    pub paid_cent: i64,
    pub collected_cent: i64,
    pub refunded_cent: i64,
    pub placed_at: DateTime<Utc>,
    pub closed_reason: Option<String>,
    pub batch_id: i64,
    pub archived_at: DateTime<Utc>,
}

/// 订单冷表查询过滤（显式 UTC 半开区间 + 可选仓库）。
#[derive(Debug, Clone)]
pub struct ArchivedOrderFilter {
    pub placed_from: DateTime<Utc>,
    pub placed_before: DateTime<Utc>,
    pub warehouse_id: Option<i64>,
}

/// 库存流水冷表行（成本字段 `unit_cost`/`amount_delta` 按双条件在出口层过滤）。
#[derive(Debug, Clone)]
pub struct ArchivedStockRow {
    pub movement_id: i64,
    pub warehouse_id: i64,
    pub warehouse_code: String,
    pub warehouse_name: String,
    pub sku_id: i64,
    pub sku_code: String,
    pub product_name: String,
    pub kind: String,
    pub qty_delta: i64,
    pub reserved_delta: i64,
    pub unit_cost: Option<Decimal>,
    pub amount_delta: Option<Decimal>,
    pub ref_type: Option<String>,
    pub ref_id: Option<i64>,
    pub ref_no: Option<String>,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub batch_id: i64,
    pub archived_at: DateTime<Utc>,
}

/// 库存流水冷表查询过滤（显式 UTC 半开区间 + 可选仓库/规格）。
#[derive(Debug, Clone)]
pub struct ArchivedStockFilter {
    pub created_from: DateTime<Utc>,
    pub created_before: DateTime<Utc>,
    pub warehouse_id: Option<i64>,
    pub sku_id: Option<i64>,
}

/// 归档仓库端口。
pub trait ArchiveRepository: Send + Sync + std::fmt::Debug {
    fn insert_archive_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch: &'a NewArchiveBatch,
    ) -> BoxFuture<'a, Result<ArchiveBatchRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::insert_archive_batch")) })
    }

    fn find_archive_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn find_active_archive_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _archive_type: &'a str,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn list_archive_batches<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ArchiveBatchFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ArchiveBatchRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::list_archive_batches")) })
    }

    fn claim_next_pending_archive_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn copy_archived_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _cutoff_at: DateTime<Utc>,
        _archived_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::copy_archived_orders")) })
    }

    fn verify_archived_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
    ) -> BoxFuture<'a, Result<ArchiveOrdersSummary, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::verify_archived_orders")) })
    }

    fn complete_archive_orders_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _processing_at: DateTime<Utc>,
        _row_count: i64,
        _amount_cent: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn copy_archived_stock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _cutoff_at: DateTime<Utc>,
        _archived_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::copy_archived_stock")) })
    }

    fn verify_archived_stock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
    ) -> BoxFuture<'a, Result<ArchiveStockSummary, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::verify_archived_stock")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_archive_stock_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _processing_at: DateTime<Utc>,
        _row_count: i64,
        _qty_total: i64,
        _cost_total: Decimal,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn fail_archive_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _batch_id: i64,
        _error: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 回收 `processing_at` 早于 `stale_before` 的 `running` 批次为 `failed`（P2-1 超时回收）。
    fn reclaim_stale_running_archive_batches<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _stale_before: DateTime<Utc>,
        _error: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<ArchiveBatchRecord>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn list_archived_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ArchivedOrderFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ArchivedOrderRow>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::list_archived_orders")) })
    }

    fn list_archived_stock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ArchivedStockFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ArchivedStockRow>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("archive::list_archived_stock")) })
    }
}

/// 归档中心门面。
#[derive(Debug, Clone)]
pub struct ArchiveFacade {
    repo: Arc<dyn ArchiveRepository>,
}

impl ArchiveFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn ArchiveRepository>) -> Self {
        Self { repo }
    }

    pub async fn insert_archive_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch: &NewArchiveBatch,
    ) -> Result<ArchiveBatchRecord, AppError> {
        self.repo.insert_archive_batch(tx, batch).await
    }

    pub async fn find_archive_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_no: &str,
    ) -> Result<Option<ArchiveBatchRecord>, AppError> {
        self.repo.find_archive_batch(tx, batch_no).await
    }

    pub async fn find_active_archive_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        archive_type: &str,
    ) -> Result<Option<ArchiveBatchRecord>, AppError> {
        self.repo.find_active_archive_batch(tx, archive_type).await
    }

    pub async fn list_archive_batches(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ArchiveBatchFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<ArchiveBatchRecord>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        self.repo
            .list_archive_batches(tx, filter, page_size, (page - 1) * page_size)
            .await
    }

    pub async fn claim_next_pending_archive_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        now: DateTime<Utc>,
    ) -> Result<Option<ArchiveBatchRecord>, AppError> {
        self.repo.claim_next_pending_archive_batch(tx, now).await
    }

    pub async fn copy_archived_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        cutoff_at: DateTime<Utc>,
        archived_at: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo
            .copy_archived_orders(tx, batch_id, cutoff_at, archived_at)
            .await
    }

    pub async fn verify_archived_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
    ) -> Result<ArchiveOrdersSummary, AppError> {
        self.repo.verify_archived_orders(tx, batch_id).await
    }

    pub async fn complete_archive_orders_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        processing_at: DateTime<Utc>,
        row_count: i64,
        amount_cent: i64,
        now: DateTime<Utc>,
    ) -> Result<Option<ArchiveBatchRecord>, AppError> {
        self.repo
            .complete_archive_orders_batch(tx, batch_id, processing_at, row_count, amount_cent, now)
            .await
    }

    pub async fn copy_archived_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        cutoff_at: DateTime<Utc>,
        archived_at: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo
            .copy_archived_stock(tx, batch_id, cutoff_at, archived_at)
            .await
    }

    pub async fn verify_archived_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
    ) -> Result<ArchiveStockSummary, AppError> {
        self.repo.verify_archived_stock(tx, batch_id).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn complete_archive_stock_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        processing_at: DateTime<Utc>,
        row_count: i64,
        qty_total: i64,
        cost_total: Decimal,
        now: DateTime<Utc>,
    ) -> Result<Option<ArchiveBatchRecord>, AppError> {
        self.repo
            .complete_archive_stock_batch(
                tx,
                batch_id,
                processing_at,
                row_count,
                qty_total,
                cost_total,
                now,
            )
            .await
    }

    pub async fn fail_archive_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        error: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ArchiveBatchRecord>, AppError> {
        self.repo.fail_archive_batch(tx, batch_id, error, now).await
    }

    pub async fn reclaim_stale_running_archive_batches(
        &self,
        tx: &mut dyn TransactionHandle,
        stale_before: DateTime<Utc>,
        error: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<ArchiveBatchRecord>, AppError> {
        self.repo
            .reclaim_stale_running_archive_batches(tx, stale_before, error, now)
            .await
    }

    pub async fn list_archived_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ArchivedOrderFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<ArchivedOrderRow>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        self.repo
            .list_archived_orders(tx, filter, page_size, (page - 1) * page_size)
            .await
    }

    pub async fn list_archived_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ArchivedStockFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<ArchivedStockRow>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        self.repo
            .list_archived_stock(tx, filter, page_size, (page - 1) * page_size)
            .await
    }
}

/// 归档批次 JSON（契约 `ArchiveBatch`）。
/// `cost_total` 按 `cost.view` + `can_view_cost` 双条件返回：`cost_visible=false` 时为 `null`（B1 修复）。
#[must_use]
pub fn archive_batch_json(batch: &ArchiveBatchRecord, cost_visible: bool) -> Value {
    serde_json::json!({
        "batch_no": batch.batch_no,
        "archive_type": batch.archive_type,
        "retention_months": batch.retention_months,
        "cutoff_at": batch.cutoff_at.to_rfc3339(),
        "status": batch.status,
        "row_count": batch.row_count,
        "amount_cent": batch.amount_cent,
        "qty_total": batch.qty_total,
        "cost_total": if cost_visible {
            Some(batch.cost_total.to_string())
        } else {
            None
        },
        "cost_visible": cost_visible,
        "error": batch.error,
        "created_by": batch.created_by,
        "started_at": batch.started_at.map(|value| value.to_rfc3339()),
        "processing_at": batch.processing_at.map(|value| value.to_rfc3339()),
        "finished_at": batch.finished_at.map(|value| value.to_rfc3339()),
        "created_at": batch.created_at.to_rfc3339(),
        "updated_at": batch.updated_at.to_rfc3339(),
    })
}
