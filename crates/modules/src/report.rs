//! report 模块：经营报表（日订单/日库存）、报表快照与异步导出任务（M5-04，D-M5-13/14）。
//!
//! 写入主权：
//! - `report_daily_orders` / `report_daily_stock` 只允许经重建（同事务按业务日+仓库 upsert）写；
//! - `report_snapshots` 只追加；同一报表类型 + 期间（含仓库）唯一确认，已确认期间不可变；
//! - `export_jobs` 状态 `pending → running → succeeded | failed`；产物落 `files` 私有文件；
//! - 成本金额（numeric(28,8)）由出口层按 `cost.view` + 权限组 `can_view_cost` 双条件决定是否返回。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::Value;

/// 日订单报表行（店铺时区业务日 + 仓库）。
#[derive(Debug, Clone)]
pub struct DailyOrderRow {
    pub business_date: NaiveDate,
    pub warehouse_id: i64,
    pub warehouse_code: String,
    pub warehouse_name: String,
    pub order_count: i64,
    pub gross_amount_cent: i64,
    pub discount_cent: i64,
    pub net_received_cent: i64,
    pub refund_cent: i64,
    pub sale_cost: Decimal,
    pub gross_profit: Decimal,
    pub rebuilt_at: DateTime<Utc>,
}

/// 日库存报表行（店铺时区业务日 + 仓库）。
#[derive(Debug, Clone)]
pub struct DailyStockRow {
    pub business_date: NaiveDate,
    pub warehouse_id: i64,
    pub warehouse_code: String,
    pub warehouse_name: String,
    pub in_qty: i64,
    pub out_qty: i64,
    pub net_qty: i64,
    pub closing_qty: i64,
    pub closing_cost_value: Decimal,
    pub rebuilt_at: DateTime<Utc>,
}

/// 报表查询过滤（日期闭区间 + 可选仓库）。
#[derive(Debug, Clone, Default)]
pub struct ReportFilter {
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub warehouse_id: Option<i64>,
}

/// 报表快照记录（只追加）。
#[derive(Debug, Clone)]
pub struct ReportSnapshotRecord {
    pub snapshot_id: i64,
    pub report_type: String,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub warehouse_id: Option<i64>,
    pub row_count: i64,
    pub total_net_received_cent: i64,
    pub total_sale_cost: Decimal,
    pub total_gross_profit: Decimal,
    pub payload: Value,
    pub confirmed_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

/// 新建快照入参。
#[derive(Debug, Clone)]
pub struct NewReportSnapshot {
    pub report_type: String,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub warehouse_id: Option<i64>,
    pub row_count: i64,
    pub total_net_received_cent: i64,
    pub total_sale_cost: Decimal,
    pub total_gross_profit: Decimal,
    pub payload: Value,
    pub confirmed_by: Option<i64>,
    pub now: DateTime<Utc>,
}

/// 快照查询过滤。
#[derive(Debug, Clone, Default)]
pub struct SnapshotFilter {
    pub report_type: Option<String>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

/// 导出任务记录。
#[derive(Debug, Clone)]
pub struct ExportJobRecord {
    pub job_id: i64,
    pub job_no: String,
    pub export_type: String,
    pub filters: Value,
    pub cost_visible: bool,
    pub status: String,
    pub file_id: Option<i64>,
    pub row_count: i64,
    pub error: Option<String>,
    pub attempts: i32,
    pub created_by: Option<i64>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 新建导出任务入参。
#[derive(Debug, Clone)]
pub struct NewExportJob {
    pub job_no: String,
    pub export_type: String,
    pub filters: Value,
    pub cost_visible: bool,
    pub created_by: Option<i64>,
    pub now: DateTime<Utc>,
}

/// 导出任务列表过滤。
#[derive(Debug, Clone, Default)]
pub struct ExportJobFilter {
    pub export_type: Option<String>,
    pub status: Option<String>,
    pub created_by: Option<i64>,
}

/// 报表仓库端口。
pub trait ReportRepository: Send + Sync + std::fmt::Debug {
    fn rebuild_daily_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _date_from: NaiveDate,
        _date_to: NaiveDate,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::rebuild_daily_orders")) })
    }

    fn rebuild_daily_stock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _date_from: NaiveDate,
        _date_to: NaiveDate,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::rebuild_daily_stock")) })
    }

    fn list_daily_orders<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ReportFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<DailyOrderRow>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::list_daily_orders")) })
    }

    fn list_daily_stock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ReportFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<DailyStockRow>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::list_daily_stock")) })
    }

    /// 同报表类型 + 同仓库维度（`warehouse_id IS NOT DISTINCT FROM`）+ 重叠期间是否存在快照。
    fn has_snapshot_overlap<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _report_type: &'a str,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
        _warehouse_id: Option<i64>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::has_snapshot_overlap")) })
    }

    /// 同报表类型 + 重叠期间是否存在任意仓库（含全店）快照（区间重建使用）。
    fn has_any_snapshot_overlap<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _report_type: &'a str,
        _period_start: NaiveDate,
        _period_end: NaiveDate,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::has_any_snapshot_overlap")) })
    }

    fn insert_snapshot<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _snapshot: &'a NewReportSnapshot,
    ) -> BoxFuture<'a, Result<ReportSnapshotRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::insert_snapshot")) })
    }

    fn list_snapshots<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a SnapshotFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ReportSnapshotRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::list_snapshots")) })
    }

    fn insert_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job: &'a NewExportJob,
    ) -> BoxFuture<'a, Result<ExportJobRecord, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::insert_export_job")) })
    }

    fn find_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn claim_next_pending_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _now: DateTime<Utc>,
        _max_attempts: i32,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 回收处理超时的 `running` 任务：`attempts` 未达上限回 `pending`，达到上限转 `failed`。
    fn reclaim_next_stale_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _stale_before: DateTime<Utc>,
        _max_attempts: i32,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn complete_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_no: &'a str,
        _file_id: i64,
        _row_count: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn fail_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_no: &'a str,
        _error: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn requeue_failed_export_job<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _job_no: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<ExportJobRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    fn list_export_jobs<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a ExportJobFilter,
        _limit: i64,
        _offset: i64,
    ) -> BoxFuture<'a, Result<(Vec<ExportJobRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("report::list_export_jobs")) })
    }
}

/// 报表门面。
#[derive(Debug, Clone)]
pub struct ReportFacade {
    repo: Arc<dyn ReportRepository>,
}

impl ReportFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn ReportRepository>) -> Self {
        Self { repo }
    }

    pub async fn rebuild_daily_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        date_from: NaiveDate,
        date_to: NaiveDate,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo
            .rebuild_daily_orders(tx, date_from, date_to, now)
            .await
    }

    pub async fn rebuild_daily_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        date_from: NaiveDate,
        date_to: NaiveDate,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo
            .rebuild_daily_stock(tx, date_from, date_to, now)
            .await
    }

    pub async fn list_daily_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ReportFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<DailyOrderRow>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 500);
        self.repo
            .list_daily_orders(tx, filter, page_size, (page - 1) * page_size)
            .await
    }

    pub async fn list_daily_stock(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ReportFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<DailyStockRow>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 500);
        self.repo
            .list_daily_stock(tx, filter, page_size, (page - 1) * page_size)
            .await
    }

    pub async fn has_snapshot_overlap(
        &self,
        tx: &mut dyn TransactionHandle,
        report_type: &str,
        period_start: NaiveDate,
        period_end: NaiveDate,
        warehouse_id: Option<i64>,
    ) -> Result<bool, AppError> {
        self.repo
            .has_snapshot_overlap(tx, report_type, period_start, period_end, warehouse_id)
            .await
    }

    pub async fn has_any_snapshot_overlap(
        &self,
        tx: &mut dyn TransactionHandle,
        report_type: &str,
        period_start: NaiveDate,
        period_end: NaiveDate,
    ) -> Result<bool, AppError> {
        self.repo
            .has_any_snapshot_overlap(tx, report_type, period_start, period_end)
            .await
    }

    pub async fn insert_snapshot(
        &self,
        tx: &mut dyn TransactionHandle,
        snapshot: &NewReportSnapshot,
    ) -> Result<ReportSnapshotRecord, AppError> {
        self.repo.insert_snapshot(tx, snapshot).await
    }

    pub async fn list_snapshots(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &SnapshotFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<ReportSnapshotRecord>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        self.repo
            .list_snapshots(tx, filter, page_size, (page - 1) * page_size)
            .await
    }

    pub async fn insert_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job: &NewExportJob,
    ) -> Result<ExportJobRecord, AppError> {
        self.repo.insert_export_job(tx, job).await
    }

    pub async fn find_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_no: &str,
    ) -> Result<Option<ExportJobRecord>, AppError> {
        self.repo.find_export_job(tx, job_no).await
    }

    pub async fn claim_next_pending_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        now: DateTime<Utc>,
        max_attempts: i32,
    ) -> Result<Option<ExportJobRecord>, AppError> {
        self.repo
            .claim_next_pending_export_job(tx, now, max_attempts)
            .await
    }

    pub async fn reclaim_next_stale_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        stale_before: DateTime<Utc>,
        max_attempts: i32,
        now: DateTime<Utc>,
    ) -> Result<Option<ExportJobRecord>, AppError> {
        self.repo
            .reclaim_next_stale_export_job(tx, stale_before, max_attempts, now)
            .await
    }

    pub async fn complete_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_no: &str,
        file_id: i64,
        row_count: i64,
        now: DateTime<Utc>,
    ) -> Result<Option<ExportJobRecord>, AppError> {
        self.repo
            .complete_export_job(tx, job_no, file_id, row_count, now)
            .await
    }

    pub async fn fail_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_no: &str,
        error: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ExportJobRecord>, AppError> {
        self.repo.fail_export_job(tx, job_no, error, now).await
    }

    pub async fn requeue_failed_export_job(
        &self,
        tx: &mut dyn TransactionHandle,
        job_no: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ExportJobRecord>, AppError> {
        self.repo.requeue_failed_export_job(tx, job_no, now).await
    }

    pub async fn list_export_jobs(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ExportJobFilter,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<ExportJobRecord>, i64), AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        self.repo
            .list_export_jobs(tx, filter, page_size, (page - 1) * page_size)
            .await
    }
}
