//! 经营报表与异步导出用例（M5-04，D-M5-13/14 / U205–U207）。
//!
//! - 报表重建：`report_daily_orders` / `report_daily_stock` 按店铺时区业务日 + 仓库覆盖写；
//!   已确认快照期间不可变（重叠期间重建/确认 409 平铺）；
//! - 成本口径：金额分；成本与毛利为 `numeric(28,8)`，仅在 `cost.view` + 权限组 `can_view_cost`
//!   双条件同时满足时返回，否则字段为 `null`（导出 CSV 对应列为空）；
//! - 导出任务：`pending → running → succeeded | failed`；产物为私有文件（`files`），
//!   仅创建人且具备 `export.execute` 可下载；失败可由 retry 重置为 pending 后重试且不重复产物；
//!   worker 循环认领 pending 任务，先把处理超时（`processing_at` 超过 N 秒）的 `running` 任务回收
//!   （未达 `attempts` 上限回 `pending`，达到上限转 `failed` 并写终态审计），再认领 pending；
//!   事务内不发外部 IO（仅本地文件落盘，沿用上传收尾模式）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone, TransactionHandle, UserId};
use b2b_modules::{
    AuditEntry, AuditResult, DailyOrderRow, DailyStockRow, ExportJobFilter, ExportJobRecord,
    IdempotencyOutcome, IdentityKind, InvoiceFacade, NewExportJob, NewReportSnapshot,
    PlatformFacade, ReportFacade, ReportFilter, ReportSnapshotRecord, SessionView, SnapshotFilter,
};
use chrono::{Duration as ChronoDuration, NaiveDate};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::csv::csv_text;

/// 幂等作用域（M5-04）。
pub const REPORT_REBUILD_SCOPE: &str = "report.rebuild";
pub const REPORT_SNAPSHOT_SCOPE: &str = "report.snapshot.confirm";
pub const EXPORT_CREATE_SCOPE: &str = "export.job.create";
pub const EXPORT_RETRY_SCOPE: &str = "export.job.retry";
/// 导出任务号前缀（PRD 两位大写前缀规则）。
pub const EXPORT_JOB_PREFIX: &str = "EX";
/// 导出 CSV 分页拉取大小。
const EXPORT_PAGE_SIZE: i64 = 500;
/// 单次重建/查询最大日期跨度（含首尾）。
const MAX_RANGE_DAYS: i64 = 366;
/// 导出 worker 默认 `running` 超时回收阈值（秒）与最大尝试次数（环境变量可覆盖）。
pub const EXPORT_STALE_SECONDS_DEFAULT: i64 = 600;
pub const EXPORT_MAX_ATTEMPTS_DEFAULT: i32 = 3;

/// 导出 worker 策略（M5-04 复评 P2-3：超时回收阈值与 attempts 上限均可配）。
#[derive(Debug, Clone, Copy)]
pub struct ExportWorkerPolicy {
    /// `running` 任务 `processing_at` 超过该秒数视为处理超时（默认 600 秒）。
    pub stale_seconds: i64,
    /// 单任务最多被认领处理的次数（含首次）；达到上限后超时回收直接转 `failed`（默认 3）。
    pub max_attempts: i32,
}

impl Default for ExportWorkerPolicy {
    fn default() -> Self {
        Self {
            stale_seconds: EXPORT_STALE_SECONDS_DEFAULT,
            max_attempts: EXPORT_MAX_ATTEMPTS_DEFAULT,
        }
    }
}

/// 报表/导出用例。
#[derive(Clone)]
pub struct ReportWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    reports: Arc<ReportFacade>,
    invoices: Arc<InvoiceFacade>,
    export_policy: ExportWorkerPolicy,
}

impl ReportWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        reports: Arc<ReportFacade>,
        invoices: Arc<InvoiceFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            reports,
            invoices,
            export_policy: ExportWorkerPolicy::default(),
        }
    }

    /// 覆盖导出 worker 策略（`stale_seconds` / `max_attempts` 下限均为 1）。
    #[must_use]
    pub fn with_export_policy(mut self, stale_seconds: i64, max_attempts: i32) -> Self {
        self.export_policy = ExportWorkerPolicy {
            stale_seconds: stale_seconds.max(1),
            max_attempts: max_attempts.max(1),
        };
        self
    }

    /// 报表重建（日订单/日库存）：`report.manage`；幂等 `report.rebuild`；审计 `report.rebuilt`。
    pub async fn rebuild(
        &self,
        session: Option<&SessionView>,
        report_type: &str,
        date_from: &str,
        date_to: &str,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "report.manage")?;
        let report_type = validate_report_type(report_type)?;
        let date_from = parse_date(date_from, "date_from")?;
        let date_to = parse_date(date_to, "date_to")?;
        validate_range(date_from, date_to)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "report_type": report_type,
            "date_from": date_from.to_string(),
            "date_to": date_to.to_string(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    REPORT_REBUILD_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            // 区间重建会覆盖该期间内所有仓库的日聚合行：只要区间内存在任意仓库（含全店）
            // 的已确认快照即拒绝（409 平铺），已确认期间不可变。
            if self
                .reports
                .has_any_snapshot_overlap(&mut *tx, report_type, date_from, date_to)
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            let row_count = if report_type == "daily_orders" {
                self.reports
                    .rebuild_daily_orders(&mut *tx, date_from, date_to, now)
                    .await?
            } else {
                self.reports
                    .rebuild_daily_stock(&mut *tx, date_from, date_to, now)
                    .await?
            };
            let body = json!({
                "report_type": report_type,
                "date_from": date_from.to_string(),
                "date_to": date_to.to_string(),
                "row_count": row_count,
                "rebuilt_at": now.to_rfc3339(),
            });
            let mut entry = AuditEntry::ok("report.rebuilt", "report", None);
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(actor_label(session));
            entry.after_data = Some(body.clone());
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    REPORT_REBUILD_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        if let Err(error) = &result {
            let summary = sanitize_failure(error, "报表重算失败");
            if is_expected_rebuild_rejection(error) {
                // 幂等键冲突 / 已确认快照期间 409 属正常业务拒绝，不计入故障指标，避免误报 critical。
                info!(
                    signal = "report.rebuild.rejected",
                    report_type,
                    date_from = %date_from,
                    date_to = %date_to,
                    reason = %summary,
                    "报表重算被业务规则拒绝（不计入故障）"
                );
            } else {
                b2b_core::observability::record_report_rebuild_failure();
                warn!(
                    signal = "report.rebuild.failed",
                    report_type,
                    date_from = %date_from,
                    date_to = %date_to,
                    error = %summary,
                    "报表重算失败"
                );
            }
        }
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 日订单报表查询（`report.view`；成本按双条件返回）。
    pub async fn list_daily_orders(
        &self,
        session: Option<&SessionView>,
        date_from: Option<&str>,
        date_to: Option<&str>,
        warehouse_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "report.view")?;
        let filter = parse_filter(date_from, date_to, warehouse_id)?;
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        let mut tx = self.uow.begin().await?;
        let result = self
            .reports
            .list_daily_orders(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        let cost_visible = cost_visible(session);
        Ok(json!({
            "items": rows
                .iter()
                .map(|row| daily_order_json(row, cost_visible))
                .collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
            "cost_visible": cost_visible,
        }))
    }

    /// 日库存报表查询（`report.view`；成本金额按双条件返回）。
    pub async fn list_daily_stock(
        &self,
        session: Option<&SessionView>,
        date_from: Option<&str>,
        date_to: Option<&str>,
        warehouse_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "report.view")?;
        let filter = parse_filter(date_from, date_to, warehouse_id)?;
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        let mut tx = self.uow.begin().await?;
        let result = self
            .reports
            .list_daily_stock(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        let cost_visible = cost_visible(session);
        Ok(json!({
            "items": rows
                .iter()
                .map(|row| daily_stock_json(row, cost_visible))
                .collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
            "cost_visible": cost_visible,
        }))
    }

    /// 确认报表快照（`report.manage`；只追加；已确认期间不可变 409；幂等 `report.snapshot.confirm`）。
    #[allow(clippy::too_many_arguments)]
    pub async fn confirm_snapshot(
        &self,
        session: Option<&SessionView>,
        report_type: &str,
        period_start: &str,
        period_end: &str,
        warehouse_id: Option<i64>,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "report.manage")?;
        let report_type = validate_report_type(report_type)?;
        let period_start = parse_date(period_start, "period_start")?;
        let period_end = parse_date(period_end, "period_end")?;
        validate_range(period_start, period_end)?;
        if warehouse_id.is_some_and(|id| id <= 0) {
            return Err(AppError::Validation(vec![FieldError::new(
                "warehouse_id",
                "仓库 id 必须为正整数",
            )]));
        }
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "report_type": report_type,
            "period_start": period_start.to_string(),
            "period_end": period_end.to_string(),
            "warehouse_id": warehouse_id,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    REPORT_SNAPSHOT_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            // 与唯一索引同一维度：同报表类型 + 同仓库（NULL 为全店独立维度）+ 重叠期间才 409；
            // 不同仓库同期间可各自确认快照。
            if self
                .reports
                .has_snapshot_overlap(
                    &mut *tx,
                    report_type,
                    period_start,
                    period_end,
                    warehouse_id,
                )
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: "confirmed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            let filter = ReportFilter {
                date_from: Some(period_start),
                date_to: Some(period_end),
                warehouse_id,
            };
            let (payload_rows, row_count, total_net, total_cost, total_profit) =
                if report_type == "daily_orders" {
                    let rows = collect_all_orders(&self.reports, &mut *tx, &filter).await?;
                    let row_count = rows.len() as i64;
                    let mut net = 0_i64;
                    let mut cost = Decimal::ZERO;
                    let mut profit = Decimal::ZERO;
                    let mut payload = Vec::with_capacity(rows.len());
                    for row in &rows {
                        net += row.net_received_cent;
                        cost += row.sale_cost;
                        profit += row.gross_profit;
                        payload.push(daily_order_internal_json(row));
                    }
                    (Value::Array(payload), row_count, net, cost, profit)
                } else {
                    let rows = collect_all_stocks(&self.reports, &mut *tx, &filter).await?;
                    let row_count = rows.len() as i64;
                    let mut cost = Decimal::ZERO;
                    let mut payload = Vec::with_capacity(rows.len());
                    for row in &rows {
                        cost += row.closing_cost_value;
                        payload.push(daily_stock_internal_json(row));
                    }
                    (Value::Array(payload), row_count, 0, cost, Decimal::ZERO)
                };
            let snapshot = self
                .reports
                .insert_snapshot(
                    &mut *tx,
                    &NewReportSnapshot {
                        report_type: report_type.to_owned(),
                        period_start,
                        period_end,
                        warehouse_id,
                        row_count,
                        total_net_received_cent: total_net,
                        total_sale_cost: total_cost,
                        total_gross_profit: total_profit,
                        payload: payload_rows,
                        confirmed_by: Some(session.session.user_id.get()),
                        now,
                    },
                )
                .await?;
            let body = snapshot_json(&snapshot, cost_visible(session));
            let mut entry = AuditEntry::ok(
                "report.snapshot_confirmed",
                "report_snapshot",
                Some(snapshot.snapshot_id),
            );
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(actor_label(session));
            entry.after_data = Some(json!({
                "report_type": snapshot.report_type,
                "period_start": snapshot.period_start.to_string(),
                "period_end": snapshot.period_end.to_string(),
                "warehouse_id": snapshot.warehouse_id,
                "row_count": snapshot.row_count,
            }));
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    REPORT_SNAPSHOT_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 快照列表（`report.view`；只读）。
    pub async fn list_snapshots(
        &self,
        session: Option<&SessionView>,
        report_type: Option<&str>,
        date_from: Option<&str>,
        date_to: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "report.view")?;
        let report_type = report_type
            .map(validate_report_type)
            .transpose()?
            .map(str::to_owned);
        let date_from = date_from
            .map(|raw| parse_date(raw, "date_from"))
            .transpose()?;
        let date_to = date_to.map(|raw| parse_date(raw, "date_to")).transpose()?;
        if let (Some(from), Some(to)) = (date_from, date_to) {
            validate_range(from, to)?;
        }
        let filter = SnapshotFilter {
            report_type,
            date_from,
            date_to,
        };
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let mut tx = self.uow.begin().await?;
        let result = self
            .reports
            .list_snapshots(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        let visible = cost_visible(session);
        Ok(json!({
            "items": rows
                .iter()
                .map(|row| snapshot_json(row, visible))
                .collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
        }))
    }

    /// 创建导出任务（`export.execute`；写必填幂等键；返回 pending 任务，由 worker 异步执行）。
    pub async fn create_export(
        &self,
        session: Option<&SessionView>,
        export_type: &str,
        filters: &Value,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "export.execute")?;
        let export_type = validate_export_type(export_type)?;
        let canonical_filters = parse_export_filters(filters)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "export_type": export_type,
            "filters": canonical_filters,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    EXPORT_CREATE_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let business_date = self.shop_tz.business_date(now);
            let job_no = self
                .platform
                .next_document_no(&mut *tx, EXPORT_JOB_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let job = self
                .reports
                .insert_export_job(
                    &mut *tx,
                    &NewExportJob {
                        job_no,
                        export_type: export_type.to_owned(),
                        filters: canonical_filters.clone(),
                        cost_visible: cost_visible(session),
                        created_by: Some(session.session.user_id.get()),
                        now,
                    },
                )
                .await?;
            let body = export_job_json(&job);
            let mut entry = AuditEntry::ok("export.created", "export_job", Some(job.job_id));
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(actor_label(session));
            entry.after_data = Some(json!({
                "job_no": job.job_no,
                "export_type": job.export_type,
                "filters": job.filters,
            }));
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    EXPORT_CREATE_SCOPE,
                    idempotency_key,
                    201,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 导出任务列表（`export.execute`；仅本人创建的任务）。
    pub async fn list_exports(
        &self,
        session: Option<&SessionView>,
        export_type: Option<&str>,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "export.execute")?;
        let export_type = export_type
            .filter(|value| !value.trim().is_empty())
            .map(validate_export_type)
            .transpose()?
            .map(str::to_owned);
        let status = status
            .filter(|value| !value.trim().is_empty())
            .map(|value| match value.trim() {
                value @ ("pending" | "running" | "succeeded" | "failed") => Ok(value.to_owned()),
                _ => Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "状态只支持 pending / running / succeeded / failed",
                )])),
            })
            .transpose()?;
        let filter = ExportJobFilter {
            export_type,
            status,
            created_by: Some(session.session.user_id.get()),
        };
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let mut tx = self.uow.begin().await?;
        let result = self
            .reports
            .list_export_jobs(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        Ok(json!({
            "items": rows.iter().map(export_job_json).collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
        }))
    }

    /// 导出任务详情（`export.execute`；仅创建人可读）。
    pub async fn get_export(
        &self,
        session: Option<&SessionView>,
        job_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "export.execute")?;
        let mut tx = self.uow.begin().await?;
        let result = self.reports.find_export_job(&mut *tx, job_no).await;
        finish(tx, Ok(())).await?;
        let job = result?.ok_or(AppError::NotFound)?;
        if job.created_by != Some(session.session.user_id.get()) {
            return Err(AppError::Forbidden);
        }
        Ok(export_job_json(&job))
    }

    /// 重试失败导出任务（`export.execute`；仅 failed 可重试；幂等 `export.job.retry`）。
    pub async fn retry_export(
        &self,
        session: Option<&SessionView>,
        job_no: &str,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "export.execute")?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({ "job_no": job_no }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    EXPORT_RETRY_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let job = self
                .reports
                .find_export_job(&mut *tx, job_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if job.created_by != Some(session.session.user_id.get()) {
                return Err(AppError::Forbidden);
            }
            if job.status != "failed" {
                return Err(AppError::StateConflict {
                    current_status: job.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if job.attempts >= self.export_policy.max_attempts {
                return Err(AppError::StateConflict {
                    current_status: "failed".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }
            let requeued = self
                .reports
                .requeue_failed_export_job(&mut *tx, job_no, now)
                .await?
                .ok_or_else(|| AppError::StateConflict {
                    current_status: job.status.clone(),
                    allowed_actions: Vec::new(),
                })?;
            let body = export_job_json(&requeued);
            let mut entry = AuditEntry::ok("export.retried", "export_job", Some(requeued.job_id));
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(actor_label(session));
            entry.after_data = Some(json!({ "job_no": job_no }));
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    EXPORT_RETRY_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 回收处理超时的 `running` 导出任务（至多 `limit` 个）：未达 `attempts` 上限回 `pending`
    /// 并写审计 `export.reclaimed`；达到上限转 `failed`（写非空 error + 终态审计 `export.failed`）。
    /// 每次回收单独短事务；`processing_at` 超过策略阈值（默认 600 秒，可配）才视为超时。
    pub async fn reclaim_stale_export_jobs(&self, limit: usize) -> Result<usize, AppError> {
        let now = self.clock.now();
        let stale_before = now - ChronoDuration::seconds(self.export_policy.stale_seconds);
        let mut reclaimed = 0_usize;
        for _ in 0..limit {
            let mut tx = self.uow.begin().await?;
            let result: Result<Option<ExportJobRecord>, AppError> = async {
                let Some(job) = self
                    .reports
                    .reclaim_next_stale_export_job(
                        &mut *tx,
                        stale_before,
                        self.export_policy.max_attempts,
                        now,
                    )
                    .await?
                else {
                    return Ok(None);
                };
                let action = if job.status == "failed" {
                    "export.failed"
                } else {
                    "export.reclaimed"
                };
                let mut entry = AuditEntry::ok(action, "export_job", Some(job.job_id));
                entry.actor_user_id = job.created_by.map(UserId::new);
                entry.actor_identity = Some("system:export-worker".to_owned());
                entry.after_data = Some(json!({
                    "job_no": job.job_no,
                    "export_type": job.export_type,
                    "status": job.status,
                    "attempts": job.attempts,
                    "error": job.error,
                    "reason": "stale_timeout",
                }));
                entry.result = AuditResult::Ok;
                self.platform.append_audit(&mut *tx, &entry).await?;
                Ok(Some(job))
            }
            .await;
            match result {
                Ok(Some(job)) => {
                    tx.commit().await?;
                    reclaimed += 1;
                    if job.status == "failed" {
                        warn!(
                            signal = "export.job.retry_exhausted",
                            job_no = %job.job_no,
                            attempts = job.attempts,
                            "导出任务处理超时且达到最大尝试次数，已转 failed"
                        );
                    } else {
                        info!(
                            signal = "export.job.reclaimed",
                            job_no = %job.job_no,
                            attempts = job.attempts,
                            "导出任务处理超时，已回收为 pending"
                        );
                    }
                }
                Ok(None) => {
                    tx.commit().await?;
                    break;
                }
                Err(error) => {
                    let _ = tx.rollback().await;
                    return Err(error);
                }
            }
        }
        Ok(reclaimed)
    }

    /// worker：先回收超时的 `running` 任务，再认领并处理至多 `limit` 个 pending 导出任务；
    /// 返回本轮处理数量（不含仅回收未处理的任务）。
    pub async fn run_pending_export_jobs_once(&self, limit: usize) -> Result<usize, AppError> {
        let _ = self.reclaim_stale_export_jobs(limit.max(1)).await?;
        let mut processed = 0_usize;
        for _ in 0..limit {
            let now = self.clock.now();
            let mut tx = self.uow.begin().await?;
            let claimed = self
                .reports
                .claim_next_pending_export_job(&mut *tx, now, self.export_policy.max_attempts)
                .await;
            match claimed {
                Ok(Some(job)) => {
                    tx.commit().await?;
                    self.process_export_job(&job).await;
                    processed += 1;
                }
                Ok(None) => {
                    tx.commit().await?;
                    break;
                }
                Err(error) => {
                    let _ = tx.rollback().await;
                    return Err(error);
                }
            }
        }
        Ok(processed)
    }

    /// 处理一个已认领（running）的导出任务：生成 CSV → 私有文件 → succeeded；失败标记 failed。
    async fn process_export_job(&self, job: &ExportJobRecord) {
        let now = self.clock.now();
        let storage_key = format!("export/{}.csv", job.job_no);
        let temp_key = format!("upload/tmp/export-{}.tmp", job.job_no);
        let generated = async {
            let (bytes, row_count) = self.generate_export_csv(job).await?;
            crate::invoice::write_stored_file(&temp_key, &bytes)?;
            let sha256 = b2b_core::auth::sha256_hex(&bytes);
            let created_by = job
                .created_by
                .ok_or_else(|| AppError::Internal("导出任务缺少创建人".to_owned()))?;
            let mut tx = self.uow.begin().await?;
            let result = async {
                let file_id = self
                    .invoices
                    .insert_file(
                        &mut *tx,
                        &storage_key,
                        "text/csv",
                        bytes.len() as i64,
                        &sha256,
                        created_by,
                    )
                    .await?;
                let updated = self
                    .reports
                    .complete_export_job(&mut *tx, &job.job_no, file_id, row_count, now)
                    .await?
                    .ok_or_else(|| AppError::StateConflict {
                        current_status: "running".to_owned(),
                        allowed_actions: Vec::new(),
                    })?;
                let mut entry = AuditEntry::ok("export.succeeded", "export_job", Some(job.job_id));
                entry.actor_user_id = Some(UserId::new(created_by));
                entry.after_data = Some(json!({
                    "job_no": job.job_no,
                    "export_type": job.export_type,
                    "file_id": file_id,
                    "row_count": row_count,
                }));
                entry.result = AuditResult::Ok;
                self.platform.append_audit(&mut *tx, &entry).await?;
                crate::invoice::promote_stored_file(&temp_key, &storage_key)?;
                Ok::<ExportJobRecord, AppError>(updated)
            }
            .await;
            match result {
                Ok(updated) => {
                    if let Err(error) = tx.commit().await {
                        crate::invoice::remove_stored_file(&storage_key);
                        crate::invoice::remove_stored_file(&temp_key);
                        return Err(error);
                    }
                    Ok(updated)
                }
                Err(error) => {
                    let _ = tx.rollback().await;
                    crate::invoice::remove_stored_file(&temp_key);
                    crate::invoice::remove_stored_file(&storage_key);
                    Err(error)
                }
            }
        }
        .await;
        if let Err(error) = generated {
            crate::invoice::remove_stored_file(&temp_key);
            crate::invoice::remove_stored_file(&storage_key);
            let summary = sanitize_failure(&error, "生成导出文件失败");
            warn!(
                signal = "export.job.failed",
                job_no = %job.job_no,
                attempts = job.attempts,
                error = %summary,
                "导出任务失败"
            );
            if let Ok(mut tx) = self.uow.begin().await {
                let failed = self
                    .reports
                    .fail_export_job(&mut *tx, &job.job_no, &summary, now)
                    .await;
                if let Ok(Some(updated)) = failed {
                    let mut entry = AuditEntry::ok("export.failed", "export_job", Some(job.job_id));
                    entry.actor_user_id = job.created_by.map(UserId::new);
                    entry.after_data = Some(json!({
                        "job_no": job.job_no,
                        "export_type": job.export_type,
                        "error": summary,
                    }));
                    entry.result = AuditResult::Ok;
                    let _ = self.platform.append_audit(&mut *tx, &entry).await;
                    let _ = updated;
                }
                let _ = tx.commit().await;
            }
        }
    }

    /// 生成导出 CSV（分页拉取；成本列按任务创建时 `cost_visible` 决定是否填充）。
    async fn generate_export_csv(&self, job: &ExportJobRecord) -> Result<(Vec<u8>, i64), AppError> {
        let filters = parse_export_filters(&job.filters)?;
        let filter = ReportFilter {
            date_from: filters["date_from"]
                .as_str()
                .map(|raw| parse_date(raw, "date_from"))
                .transpose()?,
            date_to: filters["date_to"]
                .as_str()
                .map(|raw| parse_date(raw, "date_to"))
                .transpose()?,
            warehouse_id: filters["warehouse_id"].as_i64(),
        };
        let mut csv = String::new();
        let mut row_count = 0_i64;
        let mut tx = self.uow.begin().await?;
        let result: Result<(), AppError> = async {
            match job.export_type.as_str() {
                "daily_orders" => {
                    csv.push_str(
                        "business_date,warehouse_code,warehouse_name,order_count,gross_amount_cent,discount_cent,net_received_cent,refund_cent,sale_cost,gross_profit\n",
                    );
                    let mut page = 1_i64;
                    loop {
                        let (rows, total) = self
                            .reports
                            .list_daily_orders(&mut *tx, &filter, page, EXPORT_PAGE_SIZE)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let cost = if job.cost_visible {
                                row.sale_cost.to_string()
                            } else {
                                String::new()
                            };
                            let profit = if job.cost_visible {
                                row.gross_profit.to_string()
                            } else {
                                String::new()
                            };
                            csv.push_str(&csv_line(&[
                                row.business_date.to_string(),
                                csv_text(&row.warehouse_code),
                                csv_text(&row.warehouse_name),
                                row.order_count.to_string(),
                                row.gross_amount_cent.to_string(),
                                row.discount_cent.to_string(),
                                row.net_received_cent.to_string(),
                                row.refund_cent.to_string(),
                                cost,
                                profit,
                            ]));
                            row_count += 1;
                        }
                        if i64::try_from(rows.len()).unwrap_or(0) < EXPORT_PAGE_SIZE
                            || row_count >= total
                        {
                            break;
                        }
                        page += 1;
                    }
                }
                "daily_stock" => {
                    csv.push_str(
                        "business_date,warehouse_code,warehouse_name,in_qty,out_qty,net_qty,closing_qty,closing_cost_value\n",
                    );
                    let mut page = 1_i64;
                    loop {
                        let (rows, total) = self
                            .reports
                            .list_daily_stock(&mut *tx, &filter, page, EXPORT_PAGE_SIZE)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let cost = if job.cost_visible {
                                row.closing_cost_value.to_string()
                            } else {
                                String::new()
                            };
                            csv.push_str(&csv_line(&[
                                row.business_date.to_string(),
                                csv_text(&row.warehouse_code),
                                csv_text(&row.warehouse_name),
                                row.in_qty.to_string(),
                                row.out_qty.to_string(),
                                row.net_qty.to_string(),
                                row.closing_qty.to_string(),
                                cost,
                            ]));
                            row_count += 1;
                        }
                        if i64::try_from(rows.len()).unwrap_or(0) < EXPORT_PAGE_SIZE
                            || row_count >= total
                        {
                            break;
                        }
                        page += 1;
                    }
                }
                other => {
                    return Err(AppError::Internal(format!("未知导出类型：{other}")));
                }
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                tx.commit().await?;
                Ok((csv.into_bytes(), row_count))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }
}

/// worker 循环辅助：`run_export_jobs_once`（测试与后台任务共用）。
pub async fn run_export_jobs_once(workflow: &ReportWorkflow, limit: usize) {
    match workflow.run_pending_export_jobs_once(limit).await {
        Ok(processed) if processed > 0 => {
            tracing::info!(processed, "导出任务批次完成");
        }
        Ok(_) => {}
        Err(error) => {
            warn!(
                signal = "export.job.worker.failed",
                error = %error,
                "导出任务批次失败，下一轮重试"
            );
        }
    }
}

async fn collect_all_orders(
    reports: &ReportFacade,
    tx: &mut dyn TransactionHandle,
    filter: &ReportFilter,
) -> Result<Vec<DailyOrderRow>, AppError> {
    let mut rows = Vec::new();
    let mut page = 1_i64;
    loop {
        let (batch, _total) = reports.list_daily_orders(tx, filter, page, 500).await?;
        if batch.is_empty() {
            break;
        }
        let len = batch.len();
        rows.extend(batch);
        if len < 500 {
            break;
        }
        page += 1;
    }
    Ok(rows)
}

async fn collect_all_stocks(
    reports: &ReportFacade,
    tx: &mut dyn TransactionHandle,
    filter: &ReportFilter,
) -> Result<Vec<DailyStockRow>, AppError> {
    let mut rows = Vec::new();
    let mut page = 1_i64;
    loop {
        let (batch, _total) = reports.list_daily_stock(tx, filter, page, 500).await?;
        if batch.is_empty() {
            break;
        }
        let len = batch.len();
        rows.extend(batch);
        if len < 500 {
            break;
        }
        page += 1;
    }
    Ok(rows)
}

fn ensure_staff_permission(session: &SessionView, permission: &str) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn cost_visible(session: &SessionView) -> bool {
    session.session.identity_kind != IdentityKind::Customer && session.group.cost_visible()
}

fn actor_label(session: &SessionView) -> String {
    format!(
        "{}:{}",
        session.session.identity_kind.as_str(),
        session.session.identity_code
    )
}

fn validate_report_type(report_type: &str) -> Result<&str, AppError> {
    match report_type.trim() {
        value @ ("daily_orders" | "daily_stock") => Ok(value),
        _ => Err(AppError::Validation(vec![FieldError::new(
            "report_type",
            "报表类型只支持 daily_orders / daily_stock",
        )])),
    }
}

fn validate_export_type(export_type: &str) -> Result<&str, AppError> {
    match export_type.trim() {
        value @ ("daily_orders" | "daily_stock") => Ok(value),
        _ => Err(AppError::Validation(vec![FieldError::new(
            "export_type",
            "导出类型只支持 daily_orders / daily_stock",
        )])),
    }
}

fn parse_date(raw: &str, field: &str) -> Result<NaiveDate, AppError> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::Validation(vec![FieldError::new(field, "日期格式须为 YYYY-MM-DD")]))
}

fn validate_range(from: NaiveDate, to: NaiveDate) -> Result<(), AppError> {
    if to < from {
        return Err(AppError::Validation(vec![FieldError::new(
            "date_to",
            "结束日期不得早于开始日期",
        )]));
    }
    if (to - from).num_days() + 1 > MAX_RANGE_DAYS {
        return Err(AppError::Validation(vec![FieldError::new(
            "date_to",
            format!("日期区间不超过 {MAX_RANGE_DAYS} 天"),
        )]));
    }
    Ok(())
}

fn parse_filter(
    date_from: Option<&str>,
    date_to: Option<&str>,
    warehouse_id: Option<i64>,
) -> Result<ReportFilter, AppError> {
    let date_from = date_from
        .filter(|value| !value.trim().is_empty())
        .map(|value| parse_date(value, "date_from"))
        .transpose()?;
    let date_to = date_to
        .filter(|value| !value.trim().is_empty())
        .map(|value| parse_date(value, "date_to"))
        .transpose()?;
    if let (Some(from), Some(to)) = (date_from, date_to) {
        validate_range(from, to)?;
    }
    if warehouse_id.is_some_and(|id| id <= 0) {
        return Err(AppError::Validation(vec![FieldError::new(
            "warehouse_id",
            "仓库 id 必须为正整数",
        )]));
    }
    Ok(ReportFilter {
        date_from,
        date_to,
        warehouse_id,
    })
}

/// 导出筛选规范化：必须给出 date_from/date_to（闭区间）；warehouse_id 可选。
fn parse_export_filters(filters: &Value) -> Result<Value, AppError> {
    let Some(object) = filters.as_object() else {
        return Err(AppError::Validation(vec![FieldError::new(
            "filters",
            "filters 必须为对象",
        )]));
    };
    let date_from = object
        .get("date_from")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            AppError::Validation(vec![FieldError::new(
                "filters.date_from",
                "必须提供开始日期",
            )])
        })?;
    let date_to = object
        .get("date_to")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            AppError::Validation(vec![FieldError::new("filters.date_to", "必须提供结束日期")])
        })?;
    let from = parse_date(date_from, "filters.date_from")?;
    let to = parse_date(date_to, "filters.date_to")?;
    validate_range(from, to)?;
    let warehouse_id = match object.get("warehouse_id") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_i64().filter(|id| *id > 0).ok_or_else(|| {
            AppError::Validation(vec![FieldError::new(
                "filters.warehouse_id",
                "仓库 id 必须为正整数",
            )])
        })?),
    };
    let mut canonical = json!({
        "date_from": from.to_string(),
        "date_to": to.to_string(),
    });
    if let Some(id) = warehouse_id {
        canonical["warehouse_id"] = json!(id);
    }
    Ok(canonical)
}

fn daily_order_json(row: &DailyOrderRow, visible: bool) -> Value {
    json!({
        "business_date": row.business_date.to_string(),
        "warehouse_id": row.warehouse_id,
        "warehouse_code": row.warehouse_code,
        "warehouse_name": row.warehouse_name,
        "order_count": row.order_count,
        "gross_amount_cent": row.gross_amount_cent,
        "discount_cent": row.discount_cent,
        "net_received_cent": row.net_received_cent,
        "refund_cent": row.refund_cent,
        "sale_cost": if visible { Some(row.sale_cost.to_string()) } else { None },
        "gross_profit": if visible { Some(row.gross_profit.to_string()) } else { None },
        "rebuilt_at": row.rebuilt_at.to_rfc3339(),
    })
}

fn daily_order_internal_json(row: &DailyOrderRow) -> Value {
    daily_order_json(row, true)
}

fn daily_stock_json(row: &DailyStockRow, visible: bool) -> Value {
    json!({
        "business_date": row.business_date.to_string(),
        "warehouse_id": row.warehouse_id,
        "warehouse_code": row.warehouse_code,
        "warehouse_name": row.warehouse_name,
        "in_qty": row.in_qty,
        "out_qty": row.out_qty,
        "net_qty": row.net_qty,
        "closing_qty": row.closing_qty,
        "closing_cost_value": if visible { Some(row.closing_cost_value.to_string()) } else { None },
        "rebuilt_at": row.rebuilt_at.to_rfc3339(),
    })
}

fn daily_stock_internal_json(row: &DailyStockRow) -> Value {
    daily_stock_json(row, true)
}

fn snapshot_json(snapshot: &ReportSnapshotRecord, visible: bool) -> Value {
    let payload = if visible {
        snapshot.payload.clone()
    } else {
        filter_payload_cost(&snapshot.payload)
    };
    json!({
        "snapshot_id": snapshot.snapshot_id,
        "report_type": snapshot.report_type,
        "period_start": snapshot.period_start.to_string(),
        "period_end": snapshot.period_end.to_string(),
        "warehouse_id": snapshot.warehouse_id,
        "row_count": snapshot.row_count,
        "total_net_received_cent": snapshot.total_net_received_cent,
        "total_sale_cost": if visible { Some(snapshot.total_sale_cost.to_string()) } else { None },
        "total_gross_profit": if visible { Some(snapshot.total_gross_profit.to_string()) } else { None },
        "payload": payload,
        "confirmed_by": snapshot.confirmed_by,
        "created_at": snapshot.created_at.to_rfc3339(),
    })
}

/// 非成本可见时，把快照 payload 内成本字段置 null（不显示成本/毛利）。
fn filter_payload_cost(payload: &Value) -> Value {
    let Some(rows) = payload.as_array() else {
        return payload.clone();
    };
    Value::Array(
        rows.iter()
            .map(|row| {
                let mut row = row.clone();
                if let Some(object) = row.as_object_mut() {
                    for key in ["sale_cost", "gross_profit", "closing_cost_value"] {
                        if object.contains_key(key) {
                            object.insert(key.to_owned(), Value::Null);
                        }
                    }
                }
                row
            })
            .collect(),
    )
}

fn export_job_json(job: &ExportJobRecord) -> Value {
    json!({
        "job_no": job.job_no,
        "export_type": job.export_type,
        "filters": job.filters,
        "status": job.status,
        "file_id": job.file_id,
        "row_count": job.row_count,
        "error": job.error,
        "attempts": job.attempts,
        "created_at": job.created_at.to_rfc3339(),
        "started_at": job.started_at.map(|value| value.to_rfc3339()),
        "finished_at": job.finished_at.map(|value| value.to_rfc3339()),
        "updated_at": job.updated_at.to_rfc3339(),
    })
}

/// 拼接一行 CSV：文本列由调用方先经 [`csv_text`] 转义，数字列原样输出（如 `net_qty=-10` 不得前置 `'`）。
fn csv_line(fields: &[String]) -> String {
    let mut line = fields.join(",");
    line.push('\n');
    line
}

/// 幂等键冲突 / 已确认快照期间 409 是预期业务结果，不进入 `report.rebuild.failed` 故障指标。
fn is_expected_rebuild_rejection(error: &AppError) -> bool {
    matches!(
        error,
        AppError::IdempotencyKeyReused | AppError::StateConflict { .. }
    )
}

/// 复用导出失败已有的脱敏摘要：只保留校验字段/安全错误类别，不落 `Internal` 原文。
fn sanitize_failure(error: &AppError, context: &str) -> String {
    let summary = match error {
        AppError::Validation(details) => details
            .iter()
            .map(|detail| format!("{}:{}", detail.field, detail.reason))
            .collect::<Vec<_>>()
            .join("; "),
        AppError::Internal(_) => format!("{context}（内部错误）"),
        other => format!("{context}（{other:?}）"),
    };
    let mut text = summary.trim().to_owned();
    if text.is_empty() {
        text = context.to_owned();
    }
    if text.chars().count() > 500 {
        text = text.chars().take(500).collect();
    }
    text
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            if let Err(rollback_error) = tx.rollback().await {
                warn!(error = %rollback_error, "报表事务回滚失败");
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_rebuild_rejections_are_not_failures() {
        assert!(is_expected_rebuild_rejection(
            &AppError::IdempotencyKeyReused
        ));
        assert!(is_expected_rebuild_rejection(&AppError::StateConflict {
            current_status: "confirmed".to_owned(),
            allowed_actions: Vec::new(),
        }));
        assert!(!is_expected_rebuild_rejection(&AppError::Internal(
            "db down".to_owned()
        )));
        assert!(!is_expected_rebuild_rejection(&AppError::Validation(vec![
            FieldError::new("date_from", "invalid")
        ])));
    }

    #[test]
    fn sanitize_failure_reuses_redacted_summary_and_context() {
        assert_eq!(
            sanitize_failure(
                &AppError::Internal("secret detail".to_owned()),
                "报表重算失败"
            ),
            "报表重算失败（内部错误）"
        );
        assert_eq!(
            sanitize_failure(&AppError::IdempotencyKeyReused, "报表重算失败"),
            "报表重算失败（IdempotencyKeyReused）"
        );
        assert_eq!(
            sanitize_failure(
                &AppError::Validation(vec![FieldError::new("date_from", "invalid")]),
                "报表重算失败"
            ),
            "date_from:invalid"
        );
    }

    #[test]
    fn csv_line_uses_csv_text_for_text_columns_and_keeps_numbers_raw() {
        assert_eq!(
            csv_line(&[
                "2026-12-20".to_owned(),
                csv_text("=1+1"),
                csv_text("+A1,东区"),
                "-10".to_owned(),
            ]),
            "2026-12-20,'=1+1,\"'+A1,东区\",-10\n"
        );
        assert_eq!(
            csv_line(&[
                csv_text("@cmd"),
                csv_text("-1"),
                csv_text("\tfoo"),
                csv_text("a\"b"),
            ]),
            "'@cmd,'-1,\"'\tfoo\",\"a\"\"b\"\n"
        );
    }

    #[test]
    fn export_filters_require_range_and_canonicalize_warehouse() {
        let canonical = parse_export_filters(&json!({
            "date_from": "2026-12-01",
            "date_to": "2026-12-31",
            "warehouse_id": 2,
            "ignored": "x"
        }))
        .expect("合法筛选");
        assert_eq!(
            canonical,
            json!({"date_from": "2026-12-01", "date_to": "2026-12-31", "warehouse_id": 2})
        );
        assert!(parse_export_filters(&json!({"date_from": "2026-12-01"})).is_err());
        assert!(
            parse_export_filters(&json!({
                "date_from": "2026-12-31",
                "date_to": "2026-12-01"
            }))
            .is_err()
        );
        assert!(
            parse_export_filters(&json!({
                "date_from": "2026-01-01",
                "date_to": "2027-12-31"
            }))
            .is_err()
        );
    }
}
