//! 经营报表与异步导出用例（M5-04，D-M5-13/14 / U205–U207）。
//!
//! - 报表重建：`report_daily_orders` / `report_daily_stock` 按店铺时区业务日 + 仓库覆盖写；
//!   已确认快照期间不可变（重叠期间重建/确认 409 平铺）；
//! - 成本口径：金额分；成本与毛利为 `numeric(28,8)`，仅在 `cost.view` + 权限组 `can_view_cost`
//!   双条件同时满足时返回，否则字段为 `null`（导出 CSV 对应列为空）；
//! - 导出任务：`pending → running → succeeded | failed`；产物为私有文件（`files`），
//!   仅创建人且具备 `export.execute` 可下载；失败可由 retry 重置为 pending 后重试且不重复产物；
//!   B3/S17 起 `export_type` 扩为 9 类（含 `order_selected`），filters/CSV 列按来源端点原样映射，
//!   建任务校验 `export.execute` + 来源域权限，成本按任务固化 `cost_visible` 裁剪；
//!   worker 循环认领 pending 任务，先把处理超时（`processing_at` 超过 N 秒）的 `running` 任务回收
//!   （未达 `attempts` 上限回 `pending`，达到上限转 `failed` 并写终态审计），再认领 pending；
//!   事务内不发外部 IO（仅本地文件落盘，沿用上传收尾模式）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, Clock, FieldError, IdentityId, ShopTimeZone, TransactionHandle, UserId, WarehouseId,
};
use b2b_modules::{
    AdminOrderFilter, AuditEntry, AuditResult, DailyOrderRow, DailyStockRow, ExportJobFilter,
    ExportJobRecord, FinanceReadFacade, IdempotencyOutcome, IdentityFacade, IdentityKind,
    InvoiceFacade, NewExportJob, NewReportSnapshot, OrderScope, PlatformFacade, PurchaseFacade,
    ReconciliationFilter, RecoveryRecordFilter, ReportFacade, ReportFilter, ReportSnapshotRecord,
    SalesReceiptFilter, SessionView, SettlementFacade, SnapshotFilter, StaffDataScope,
    SupplierReconciliationFilter, TradeFacade, VarianceRegisterFilter,
};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Months, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};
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
/// 后台订单列表仓库层单页上限为 50，导出按同口径翻页。
const ORDER_EXPORT_PAGE_SIZE: i64 = 50;
/// 订单导出列 = `GET /admin/orders` 返回 `OrderSummary` 字段与顺序（不新造字段）。
const ORDER_CSV_COLUMNS: [&str; 25] = [
    "order_no",
    "status",
    "customer_status",
    "channel",
    "company_name",
    "customer_id",
    "salesperson_id",
    "warehouse_id",
    "warehouse_name",
    "payment_method",
    "goods_amount_cent",
    "discount_cent",
    "payable_cent",
    "paid_cent",
    "cod_overdue",
    "pay_deadline_at",
    "placed_at",
    "item_kind_count",
    "total_qty",
    "print_status",
    "note_no",
    "version_no",
    "print_count",
    "last_printed_at",
    "allowed_actions",
];
/// 客户净付款对账导出列 = `GET /admin/reconciliations/customers` 的 `ReconciliationCustomer` 字段。
const CUSTOMER_RECONCILIATION_CSV_COLUMNS: [&str; 6] = [
    "order_id",
    "order_no",
    "customer_id",
    "paid_cent",
    "refunded_cent",
    "net_paid_cent",
];
/// 供应商往来对账导出列 = `GET /admin/reconciliations/suppliers` 的 `ReconciliationSupplier` 字段。
const SUPPLIER_RECONCILIATION_CSV_COLUMNS: [&str; 8] = [
    "supplier_id",
    "code",
    "name",
    "balance_cent",
    "receipt_cent",
    "return_cent",
    "payment_cent",
    "supplier_refund_cent",
];
/// 差异核对登记导出列 = `GET /admin/finance/variance-register` 的 `VarianceRegisterRow` 字段。
const VARIANCE_REGISTER_CSV_COLUMNS: [&str; 19] = [
    "variance_id",
    "transfer_id",
    "transfer_no",
    "transfer_item_id",
    "kind",
    "qty",
    "amount",
    "reason",
    "reverse_transfer_id",
    "reverse_transfer_no",
    "outbound_id",
    "outbound_no",
    "from_warehouse_id",
    "to_warehouse_id",
    "sku_id",
    "sku_code",
    "product_name",
    "created_by",
    "created_at",
];
/// 销售收款导出列 = `GET /admin/finance/sales-receipts` 的 `SalesReceiptRow` 字段。
const SALES_RECEIPTS_CSV_COLUMNS: [&str; 14] = [
    "entry_id",
    "kind",
    "method",
    "direction",
    "amount_cent",
    "occurred_at",
    "order_id",
    "order_no",
    "customer_id",
    "customer_name",
    "task_no",
    "source_type",
    "source_no",
    "note",
];
/// 回收记录导出列 = `GET /admin/finance/recovery-records` 的 `RecoveryRecordRow` 字段。
const RECOVERY_RECORDS_CSV_COLUMNS: [&str; 16] = [
    "recovery_item_id",
    "sign_id",
    "order_id",
    "order_no",
    "order_status",
    "task_no",
    "customer_id",
    "customer_name",
    "recovery_product_id",
    "product_name",
    "unit_name",
    "unit_price_cent",
    "qty",
    "amount_cent",
    "signed_at",
    "warehouse_id",
];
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
    identity: Arc<IdentityFacade>,
    trade: Arc<TradeFacade>,
    settlements: Arc<SettlementFacade>,
    purchases: Arc<PurchaseFacade>,
    finance_read: Arc<FinanceReadFacade>,
    export_policy: ExportWorkerPolicy,
}

impl ReportWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        reports: Arc<ReportFacade>,
        invoices: Arc<InvoiceFacade>,
        identity: Arc<IdentityFacade>,
        trade: Arc<TradeFacade>,
        settlements: Arc<SettlementFacade>,
        purchases: Arc<PurchaseFacade>,
        finance_read: Arc<FinanceReadFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            reports,
            invoices,
            identity,
            trade,
            settlements,
            purchases,
            finance_read,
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
        // 来源端点域权限：建任务时用创建者会话判定；worker 无会话不重判。
        ensure_staff_permission(session, export_type_permission(export_type))?;
        if matches!(export_type, "order" | "order_selected") {
            // 订单来源端点在受限但空仓库集合上 fail-closed 403，建任务同口径。
            let _ = crate::order::scope_of(session)?;
        }
        let canonical_filters = parse_export_filters(export_type, filters)?;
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
                "cost_visible": job.cost_visible,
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
        if !validate_job_no_format(job_no) {
            return Err(AppError::NotFound);
        }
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
        if !validate_job_no_format(job_no) {
            return Err(AppError::NotFound);
        }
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
                    "cost_visible": job.cost_visible,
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
        let filters = parse_export_filters(&job.export_type, &job.filters)?;
        let mut csv = String::new();
        let mut row_count = 0_i64;
        let mut tx = self.uow.begin().await?;
        let result: Result<(), AppError> = async {
            match job.export_type.as_str() {
                "daily_orders" => {
                    let filter = ReportFilter {
                        date_from: filters["date_from"]
                            .as_str()
                            .map(|raw| parse_date(raw, "filters.date_from"))
                            .transpose()?,
                        date_to: filters["date_to"]
                            .as_str()
                            .map(|raw| parse_date(raw, "filters.date_to"))
                            .transpose()?,
                        warehouse_id: filters["warehouse_id"].as_i64(),
                    };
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
                    let filter = ReportFilter {
                        date_from: filters["date_from"]
                            .as_str()
                            .map(|raw| parse_date(raw, "filters.date_from"))
                            .transpose()?,
                        date_to: filters["date_to"]
                            .as_str()
                            .map(|raw| parse_date(raw, "filters.date_to"))
                            .transpose()?,
                        warehouse_id: filters["warehouse_id"].as_i64(),
                    };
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
                "order" | "order_selected" => {
                    let selected = job.export_type.as_str() == "order_selected";
                    let staff = self.load_staff_scope(&mut *tx, job).await?;
                    let scope = order_scope_from_staff(&staff);
                    let now = self.clock.now();
                    let cod_overdue_before = crate::order::cod_overdue_before(self.shop_tz, now)?;
                    let order_no = canonical_string(&filters, "order_no");
                    let placed_from = canonical_datetime(&filters, "placed_from")?;
                    let placed_to = canonical_datetime(&filters, "placed_to")?;
                    let company = canonical_string(&filters, "company");
                    let phone = canonical_string(&filters, "phone");
                    let salesperson_id = filters["salesperson_id"].as_i64().map(IdentityId::new);
                    let warehouse_id = filters["warehouse_id"].as_i64().map(WarehouseId::new);
                    let payment_method = canonical_string(&filters, "payment_method");
                    let status = canonical_string(&filters, "status");
                    let print_status = canonical_string(&filters, "print_status");
                    if let Some(value) = print_status.as_deref() {
                        crate::order::validate_print_status(value)?;
                    }
                    let cod_overdue = filters["cod_overdue"].as_bool().unwrap_or(false);
                    let (order_ids, order_nos) = if selected {
                        let items = filters["ids"].as_array();
                        let ids = items
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_i64)
                                    .collect::<Vec<i64>>()
                            })
                            .filter(|ids| !ids.is_empty());
                        let nos = items
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect::<Vec<String>>()
                            })
                            .filter(|nos| !nos.is_empty());
                        (ids, nos)
                    } else {
                        (None, None)
                    };
                    csv.push_str(&ORDER_CSV_COLUMNS.join(","));
                    csv.push('\n');
                    let mut page = 1_i64;
                    loop {
                        let filter = AdminOrderFilter {
                            order_no: order_no.clone(),
                            placed_from,
                            placed_to,
                            company: company.clone(),
                            phone: phone.clone(),
                            salesperson_id,
                            warehouse_id,
                            payment_method: payment_method.clone(),
                            status: status.clone(),
                            print_status: print_status.clone(),
                            cod_overdue,
                            order_ids: order_ids.clone(),
                            order_nos: order_nos.clone(),
                            cod_overdue_before,
                            scope: OrderScope {
                                warehouse_ids: scope.warehouse_ids.clone(),
                                owner_salesperson: scope.owner_salesperson.map(IdentityId::new),
                                order_salesperson: scope.order_salesperson.map(IdentityId::new),
                                months_limit: scope.months_limit,
                            },
                            page,
                            page_size: ORDER_EXPORT_PAGE_SIZE,
                        };
                        let (rows, total) =
                            self.trade.list_admin_orders(&mut *tx, &filter).await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let value = crate::order::summary_json(row);
                            csv.push_str(&csv_line(&csv_row(&ORDER_CSV_COLUMNS, &value)));
                            row_count += 1;
                        }
                        if i64::try_from(rows.len()).unwrap_or(0) < ORDER_EXPORT_PAGE_SIZE
                            || row_count >= total
                        {
                            break;
                        }
                        page += 1;
                    }
                }
                "reconciliation_customers" => {
                    let staff = self.load_staff_scope(&mut *tx, job).await?;
                    let scope = finance_scope_from_staff(&staff, self.clock.now());
                    csv.push_str(&CUSTOMER_RECONCILIATION_CSV_COLUMNS.join(","));
                    csv.push('\n');
                    if scope.empty_warehouses {
                        return Ok(());
                    }
                    let (from, to) = period_utc_range(
                        self.shop_tz,
                        canonical_date(&filters, "period_start")?,
                        canonical_date(&filters, "period_end")?,
                    )?;
                    let subject_id = filters["subject_id"].as_i64();
                    let mut page = 1_i64;
                    loop {
                        let filter = ReconciliationFilter {
                            subject_id,
                            from,
                            to,
                            scope_warehouse_ids: scope.warehouse_ids.clone(),
                            scope_owner_salesperson: scope.owner_salesperson,
                            scope_after: scope.months_after,
                            page,
                            page_size: EXPORT_PAGE_SIZE,
                        };
                        let (rows, total) = self
                            .settlements
                            .list_customer_reconciliation(&mut *tx, &filter)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let value = b2b_modules::customer_reconciliation_json(row);
                            csv.push_str(&csv_line(&csv_row(
                                &CUSTOMER_RECONCILIATION_CSV_COLUMNS,
                                &value,
                            )));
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
                "reconciliation_suppliers" => {
                    csv.push_str(&SUPPLIER_RECONCILIATION_CSV_COLUMNS.join(","));
                    csv.push('\n');
                    let supplier_id = filters["supplier_id"].as_i64();
                    let mut page = 1_i64;
                    loop {
                        let filter = SupplierReconciliationFilter {
                            supplier_id,
                            page,
                            page_size: EXPORT_PAGE_SIZE,
                        };
                        let (rows, total) = self
                            .purchases
                            .list_supplier_reconciliation(&mut *tx, &filter)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let value = b2b_modules::supplier_reconciliation_json(row);
                            csv.push_str(&csv_line(&csv_row(
                                &SUPPLIER_RECONCILIATION_CSV_COLUMNS,
                                &value,
                            )));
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
                "variance_register" => {
                    let staff = self.load_staff_scope(&mut *tx, job).await?;
                    let scope = finance_scope_from_staff(&staff, self.clock.now());
                    csv.push_str(&VARIANCE_REGISTER_CSV_COLUMNS.join(","));
                    csv.push('\n');
                    if scope.empty_warehouses {
                        return Ok(());
                    }
                    let (from, to) = period_utc_range(
                        self.shop_tz,
                        canonical_date(&filters, "from")?,
                        canonical_date(&filters, "to")?,
                    )?;
                    let warehouse_id = filters["warehouse_id"].as_i64();
                    let kind = canonical_string(&filters, "kind");
                    let transfer_no = canonical_string(&filters, "transfer_no");
                    let mut page = 1_i64;
                    loop {
                        let filter = VarianceRegisterFilter {
                            warehouse_id,
                            kind: kind.clone(),
                            transfer_no: transfer_no.clone(),
                            from,
                            to,
                            scope_warehouse_ids: scope.warehouse_ids.clone(),
                            scope_after: scope.months_after,
                            page,
                            page_size: EXPORT_PAGE_SIZE,
                        };
                        let (rows, total) = self
                            .finance_read
                            .list_variance_register(&mut *tx, &filter)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let value = json!({
                                "variance_id": row.variance_id,
                                "transfer_id": row.transfer_id,
                                "transfer_no": row.transfer_no,
                                "transfer_item_id": row.transfer_item_id,
                                "kind": row.kind,
                                "qty": row.qty,
                                "amount": if job.cost_visible { Some(row.amount.to_string()) } else { None },
                                "reason": row.reason,
                                "reverse_transfer_id": row.reverse_transfer_id,
                                "reverse_transfer_no": row.reverse_transfer_no,
                                "outbound_id": row.outbound_id,
                                "outbound_no": row.outbound_no,
                                "from_warehouse_id": row.from_warehouse_id,
                                "to_warehouse_id": row.to_warehouse_id,
                                "sku_id": row.sku_id,
                                "sku_code": row.sku_code,
                                "product_name": row.product_name,
                                "created_by": row.created_by,
                                "created_at": row.created_at,
                            });
                            csv.push_str(&csv_line(&csv_row(
                                &VARIANCE_REGISTER_CSV_COLUMNS,
                                &value,
                            )));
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
                "sales_receipts" => {
                    let staff = self.load_staff_scope(&mut *tx, job).await?;
                    let scope = finance_scope_from_staff(&staff, self.clock.now());
                    csv.push_str(&SALES_RECEIPTS_CSV_COLUMNS.join(","));
                    csv.push('\n');
                    if scope.empty_warehouses {
                        return Ok(());
                    }
                    let (from, to) = period_utc_range(
                        self.shop_tz,
                        canonical_date(&filters, "from")?,
                        canonical_date(&filters, "to")?,
                    )?;
                    let customer_id = filters["customer_id"]
                        .as_i64()
                        .or_else(|| filters["settlement_id"].as_i64());
                    let order_id = filters["order_id"].as_i64();
                    let method = canonical_string(&filters, "method");
                    let mut page = 1_i64;
                    loop {
                        let filter = SalesReceiptFilter {
                            customer_id,
                            order_id,
                            method: method.clone(),
                            from,
                            to,
                            scope_warehouse_ids: scope.warehouse_ids.clone(),
                            scope_owner_salesperson: scope.owner_salesperson,
                            scope_after: scope.months_after,
                            page,
                            page_size: EXPORT_PAGE_SIZE,
                        };
                        let (rows, total, _summary) = self
                            .finance_read
                            .list_sales_receipts(&mut *tx, &filter)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let value = json!({
                                "entry_id": row.entry_id,
                                "kind": row.kind,
                                "method": row.method,
                                "direction": row.direction,
                                "amount_cent": row.amount_cent,
                                "occurred_at": row.occurred_at,
                                "order_id": row.order_id,
                                "order_no": row.order_no,
                                "customer_id": row.customer_id,
                                "customer_name": row.customer_name,
                                "task_no": row.task_no,
                                "source_type": row.source_type,
                                "source_no": row.source_no,
                                "note": row.note,
                            });
                            csv.push_str(&csv_line(&csv_row(
                                &SALES_RECEIPTS_CSV_COLUMNS,
                                &value,
                            )));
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
                "recovery_records" => {
                    let staff = self.load_staff_scope(&mut *tx, job).await?;
                    let scope = finance_scope_from_staff(&staff, self.clock.now());
                    csv.push_str(&RECOVERY_RECORDS_CSV_COLUMNS.join(","));
                    csv.push('\n');
                    if scope.empty_warehouses {
                        return Ok(());
                    }
                    let (from, to) = period_utc_range(
                        self.shop_tz,
                        canonical_date(&filters, "from")?,
                        canonical_date(&filters, "to")?,
                    )?;
                    let customer_id = filters["customer_id"].as_i64();
                    let order_id = filters["order_id"].as_i64();
                    let recovery_product_id = filters["recovery_product_id"].as_i64();
                    let status = canonical_string(&filters, "status");
                    let mut page = 1_i64;
                    loop {
                        let filter = RecoveryRecordFilter {
                            customer_id,
                            order_id,
                            recovery_product_id,
                            status: status.clone(),
                            from,
                            to,
                            scope_warehouse_ids: scope.warehouse_ids.clone(),
                            scope_owner_salesperson: scope.owner_salesperson,
                            scope_after: scope.months_after,
                            page,
                            page_size: EXPORT_PAGE_SIZE,
                        };
                        let (rows, total) = self
                            .finance_read
                            .list_recovery_records(&mut *tx, &filter)
                            .await?;
                        if rows.is_empty() {
                            break;
                        }
                        for row in &rows {
                            let value = json!({
                                "recovery_item_id": row.recovery_item_id,
                                "sign_id": row.sign_id,
                                "order_id": row.order_id,
                                "order_no": row.order_no,
                                "order_status": row.order_status,
                                "task_no": row.task_no,
                                "customer_id": row.customer_id,
                                "customer_name": row.customer_name,
                                "recovery_product_id": row.recovery_product_id,
                                "product_name": row.product_name,
                                "unit_name": row.unit_name,
                                "unit_price_cent": row.unit_price_cent,
                                "qty": row.qty,
                                "amount_cent": row.amount_cent,
                                "signed_at": row.signed_at,
                                "warehouse_id": row.warehouse_id,
                            });
                            csv.push_str(&csv_line(&csv_row(
                                &RECOVERY_RECORDS_CSV_COLUMNS,
                                &value,
                            )));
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

    /// 异步导出无会话：按创建者 `user_id` 回读其 Staff 身份当前数据范围（只用于行过滤，
    /// 不做权限重判）。
    async fn load_staff_scope(
        &self,
        tx: &mut dyn TransactionHandle,
        job: &ExportJobRecord,
    ) -> Result<StaffDataScope, AppError> {
        let created_by = job
            .created_by
            .ok_or_else(|| AppError::Internal("导出任务缺少创建人".to_owned()))?;
        self.identity
            .load_staff_data_scope(tx, UserId::new(created_by))
            .await?
            .ok_or_else(|| AppError::Internal("导出任务创建人缺少员工数据范围".to_owned()))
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
        value @ ("daily_orders"
        | "daily_stock"
        | "order"
        | "order_selected"
        | "reconciliation_customers"
        | "reconciliation_suppliers"
        | "variance_register"
        | "sales_receipts"
        | "recovery_records") => Ok(value),
        _ => Err(AppError::Validation(vec![FieldError::new(
            "export_type",
            "导出类型只支持 daily_orders / daily_stock / order / order_selected / reconciliation_customers / reconciliation_suppliers / variance_register / sales_receipts / recovery_records",
        )])),
    }
}

/// 来源端点域权限（建任务时与 `export.execute` 同时校验）。
fn export_type_permission(export_type: &str) -> &'static str {
    match export_type {
        "daily_orders" | "daily_stock" => "report.view",
        "order" | "order_selected" => "order.view",
        _ => "finance.reconcile",
    }
}

fn parse_date(raw: &str, field: &str) -> Result<NaiveDate, AppError> {
    let date = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_err(|_| {
        AppError::Validation(vec![FieldError::new(field, "日期格式须为 YYYY-MM-DD")])
    })?;
    validate_year(date.year(), field, "日期")?;
    Ok(date)
}

fn validate_year(year: i32, field: &str, label: &str) -> Result<(), AppError> {
    if !(1..=9999).contains(&year) {
        return Err(AppError::Validation(vec![FieldError::new(
            field,
            format!("{label}年份须在 0001..9999 之间"),
        )]));
    }
    Ok(())
}

/// 导出任务号格式预检：仅 ASCII 字母/数字/`-`/`_`，长度 1..=128。
/// 非法格式（含 `%00`/NUL、控制字符、超长串）直接 404，不落 SQL。
fn validate_job_no_format(job_no: &str) -> bool {
    !job_no.is_empty()
        && job_no.len() <= 128
        && job_no
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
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

/// 导出筛选规范化：每个类型的 filters 以对应来源端点查询参数为准（忽略未知键）。
fn parse_export_filters(export_type: &str, filters: &Value) -> Result<Value, AppError> {
    let Some(object) = filters.as_object() else {
        return Err(AppError::Validation(vec![FieldError::new(
            "filters",
            "filters 必须为对象",
        )]));
    };
    match export_type {
        "daily_orders" | "daily_stock" => parse_daily_export_filters(object),
        "order" => parse_order_export_filters(object, false),
        "order_selected" => parse_order_export_filters(object, true),
        "reconciliation_customers" => parse_customer_reconciliation_filters(object),
        "reconciliation_suppliers" => parse_supplier_reconciliation_filters(object),
        "variance_register" => parse_variance_register_filters(object),
        "sales_receipts" => parse_sales_receipts_filters(object),
        "recovery_records" => parse_recovery_records_filters(object),
        other => Err(AppError::Validation(vec![FieldError::new(
            "export_type",
            format!("未知导出类型：{other}"),
        )])),
    }
}

fn parse_daily_export_filters(object: &Map<String, Value>) -> Result<Value, AppError> {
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
    let warehouse_id = optional_positive_i64(object, "warehouse_id", "filters.warehouse_id")?;
    let mut canonical = json!({
        "date_from": from.to_string(),
        "date_to": to.to_string(),
    });
    if let Some(id) = warehouse_id {
        canonical["warehouse_id"] = json!(id);
    }
    Ok(canonical)
}

fn parse_order_export_filters(
    object: &Map<String, Value>,
    selected: bool,
) -> Result<Value, AppError> {
    let mut out = Map::new();
    insert_optional_string(
        &mut out,
        "order_no",
        optional_string(object, "order_no", "filters.order_no")?,
    );
    if let Some(value) = optional_datetime(object, "placed_from", "filters.placed_from")? {
        out.insert("placed_from".to_owned(), json!(value.to_rfc3339()));
    }
    if let Some(value) = optional_datetime(object, "placed_to", "filters.placed_to")? {
        out.insert("placed_to".to_owned(), json!(value.to_rfc3339()));
    }
    insert_optional_string(
        &mut out,
        "company",
        optional_string(object, "company", "filters.company")?,
    );
    insert_optional_string(
        &mut out,
        "phone",
        optional_string(object, "phone", "filters.phone")?,
    );
    insert_optional_i64(
        &mut out,
        "salesperson_id",
        optional_positive_i64(object, "salesperson_id", "filters.salesperson_id")?,
    );
    insert_optional_i64(
        &mut out,
        "warehouse_id",
        optional_positive_i64(object, "warehouse_id", "filters.warehouse_id")?,
    );
    let payment_method = optional_string(object, "payment_method", "filters.payment_method")?;
    if let Some(value) = payment_method.as_deref() {
        if !matches!(value, "online" | "cod") {
            return Err(AppError::Validation(vec![FieldError::new(
                "filters.payment_method",
                "支付方式只能是 online / cod",
            )]));
        }
    }
    insert_optional_string(&mut out, "payment_method", payment_method);
    insert_optional_string(
        &mut out,
        "status",
        optional_string(object, "status", "filters.status")?,
    );
    let print_status = optional_string(object, "print_status", "filters.print_status")?;
    if let Some(value) = print_status.as_deref() {
        crate::order::validate_print_status(value)?;
    }
    insert_optional_string(&mut out, "print_status", print_status);
    if optional_bool(object, "cod_overdue", "filters.cod_overdue")? == Some(true) {
        out.insert("cod_overdue".to_owned(), json!(true));
    }
    if selected {
        let ids = parse_order_ids(object)?;
        out.insert("ids".to_owned(), json!(ids));
    }
    Ok(Value::Object(out))
}

fn parse_order_ids(object: &Map<String, Value>) -> Result<Vec<Value>, AppError> {
    let Some(value) = object.get("ids") else {
        return Err(AppError::Validation(vec![FieldError::new(
            "ids",
            "必须提供所选订单 id 或订单号数组",
        )]));
    };
    let Some(items) = value.as_array() else {
        return Err(AppError::Validation(vec![FieldError::new(
            "ids",
            "ids 必须为订单 id 或订单号数组",
        )]));
    };
    if items.is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "ids",
            "ids 不能为空",
        )]));
    }
    if items.len() > 200 {
        return Err(AppError::Validation(vec![FieldError::new(
            "ids",
            "单次最多选择 200 条",
        )]));
    }
    let mut ids = Vec::new();
    let mut order_nos = Vec::new();
    for item in items {
        match item {
            Value::Number(number) => {
                let Some(id) = number.as_i64().filter(|id| *id > 0) else {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "ids",
                        "ids 必须为订单 id（正整数）或非空订单号",
                    )]));
                };
                ids.push(id);
            }
            Value::String(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() || trimmed.contains('\0') {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "ids",
                        "ids 必须为订单 id（正整数）或非空订单号",
                    )]));
                }
                order_nos.push(trimmed.to_owned());
            }
            _ => {
                return Err(AppError::Validation(vec![FieldError::new(
                    "ids",
                    "ids 必须为订单 id（正整数）或非空订单号",
                )]));
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    order_nos.sort();
    order_nos.dedup();
    let mut normalized: Vec<Value> = ids.into_iter().map(|id| json!(id)).collect();
    normalized.extend(order_nos.into_iter().map(|no| json!(no)));
    Ok(normalized)
}

fn parse_customer_reconciliation_filters(object: &Map<String, Value>) -> Result<Value, AppError> {
    let mut out = Map::new();
    insert_optional_i64(
        &mut out,
        "subject_id",
        optional_positive_i64(object, "subject_id", "filters.subject_id")?,
    );
    if let Some(value) = optional_date(object, "period_start", "filters.period_start")? {
        out.insert("period_start".to_owned(), json!(value.to_string()));
    }
    if let Some(value) = optional_date(object, "period_end", "filters.period_end")? {
        out.insert("period_end".to_owned(), json!(value.to_string()));
    }
    Ok(Value::Object(out))
}

fn parse_supplier_reconciliation_filters(object: &Map<String, Value>) -> Result<Value, AppError> {
    let mut out = Map::new();
    insert_optional_i64(
        &mut out,
        "supplier_id",
        optional_positive_i64(object, "supplier_id", "filters.supplier_id")?,
    );
    Ok(Value::Object(out))
}

fn parse_variance_register_filters(object: &Map<String, Value>) -> Result<Value, AppError> {
    let mut out = Map::new();
    let from = optional_date(object, "from", "filters.from")?;
    let to = optional_date(object, "to", "filters.to")?;
    validate_optional_date_range(from, to, "filters.to")?;
    if let Some(value) = from {
        out.insert("from".to_owned(), json!(value.to_string()));
    }
    if let Some(value) = to {
        out.insert("to".to_owned(), json!(value.to_string()));
    }
    insert_optional_i64(
        &mut out,
        "warehouse_id",
        optional_positive_i64(object, "warehouse_id", "filters.warehouse_id")?,
    );
    let kind = optional_string(object, "kind", "filters.kind")?;
    if let Some(value) = kind.as_deref() {
        if !matches!(value, "loss" | "return") {
            return Err(AppError::Validation(vec![FieldError::new(
                "filters.kind",
                "差异类型只能是 loss / return",
            )]));
        }
    }
    insert_optional_string(&mut out, "kind", kind);
    insert_optional_string(
        &mut out,
        "transfer_no",
        optional_string(object, "transfer_no", "filters.transfer_no")?,
    );
    Ok(Value::Object(out))
}

fn parse_sales_receipts_filters(object: &Map<String, Value>) -> Result<Value, AppError> {
    let mut out = Map::new();
    let from = optional_date(object, "from", "filters.from")?;
    let to = optional_date(object, "to", "filters.to")?;
    validate_optional_date_range(from, to, "filters.to")?;
    if let Some(value) = from {
        out.insert("from".to_owned(), json!(value.to_string()));
    }
    if let Some(value) = to {
        out.insert("to".to_owned(), json!(value.to_string()));
    }
    insert_optional_i64(
        &mut out,
        "customer_id",
        optional_positive_i64(object, "customer_id", "filters.customer_id")?,
    );
    insert_optional_i64(
        &mut out,
        "settlement_id",
        optional_positive_i64(object, "settlement_id", "filters.settlement_id")?,
    );
    insert_optional_i64(
        &mut out,
        "order_id",
        optional_positive_i64(object, "order_id", "filters.order_id")?,
    );
    let method = optional_string(object, "method", "filters.method")?;
    if let Some(value) = method.as_deref() {
        if !matches!(value, "online" | "cod" | "refund") {
            return Err(AppError::Validation(vec![FieldError::new(
                "filters.method",
                "收款方式只能是 online / cod / refund",
            )]));
        }
    }
    insert_optional_string(&mut out, "method", method);
    Ok(Value::Object(out))
}

fn parse_recovery_records_filters(object: &Map<String, Value>) -> Result<Value, AppError> {
    let mut out = Map::new();
    let from = optional_date(object, "from", "filters.from")?;
    let to = optional_date(object, "to", "filters.to")?;
    validate_optional_date_range(from, to, "filters.to")?;
    if let Some(value) = from {
        out.insert("from".to_owned(), json!(value.to_string()));
    }
    if let Some(value) = to {
        out.insert("to".to_owned(), json!(value.to_string()));
    }
    insert_optional_i64(
        &mut out,
        "customer_id",
        optional_positive_i64(object, "customer_id", "filters.customer_id")?,
    );
    insert_optional_i64(
        &mut out,
        "order_id",
        optional_positive_i64(object, "order_id", "filters.order_id")?,
    );
    insert_optional_i64(
        &mut out,
        "recovery_product_id",
        optional_positive_i64(object, "recovery_product_id", "filters.recovery_product_id")?,
    );
    insert_optional_string(
        &mut out,
        "status",
        optional_string(object, "status", "filters.status")?,
    );
    Ok(Value::Object(out))
}

fn optional_string(
    object: &Map<String, Value>,
    key: &str,
    field: &str,
) -> Result<Option<String>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            if raw.contains('\0') {
                return Err(AppError::Validation(vec![FieldError::new(
                    field,
                    "不得包含 NUL 字符",
                )]));
            }
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            field,
            "必须为字符串",
        )])),
    }
}

fn optional_positive_i64(
    object: &Map<String, Value>,
    key: &str,
    field: &str,
) -> Result<Option<i64>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .filter(|id| *id > 0)
            .map(Some)
            .ok_or_else(|| AppError::Validation(vec![FieldError::new(field, "必须为正整数")])),
    }
}

fn optional_bool(
    object: &Map<String, Value>,
    key: &str,
    field: &str,
) -> Result<Option<bool>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            field,
            "必须为布尔值",
        )])),
    }
}

fn optional_date(
    object: &Map<String, Value>,
    key: &str,
    field: &str,
) -> Result<Option<NaiveDate>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                parse_date(trimmed, field).map(Some)
            }
        }
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            field,
            "日期格式须为 YYYY-MM-DD",
        )])),
    }
}

fn optional_datetime(
    object: &Map<String, Value>,
    key: &str,
    field: &str,
) -> Result<Option<DateTime<Utc>>, AppError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let parsed = DateTime::parse_from_rfc3339(trimmed)
                .map_err(|_| {
                    AppError::Validation(vec![FieldError::new(field, "时间格式须为 RFC3339")])
                })?
                .with_timezone(&Utc);
            validate_year(parsed.year(), field, "时间")?;
            Ok(Some(parsed))
        }
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            field,
            "时间格式须为 RFC3339",
        )])),
    }
}

fn validate_optional_date_range(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    field: &str,
) -> Result<(), AppError> {
    if let (Some(from), Some(to)) = (from, to) {
        if to < from {
            return Err(AppError::Validation(vec![FieldError::new(
                field,
                "结束日期不得早于开始日期",
            )]));
        }
    }
    Ok(())
}

fn insert_optional_string(out: &mut Map<String, Value>, key: &str, value: Option<String>) {
    if let Some(value) = value {
        out.insert(key.to_owned(), json!(value));
    }
}

fn insert_optional_i64(out: &mut Map<String, Value>, key: &str, value: Option<i64>) {
    if let Some(value) = value {
        out.insert(key.to_owned(), json!(value));
    }
}

fn canonical_string(filters: &Value, key: &str) -> Option<String> {
    filters.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn canonical_date(filters: &Value, key: &str) -> Result<Option<NaiveDate>, AppError> {
    canonical_string(filters, key)
        .map(|raw| parse_date(&raw, &format!("filters.{key}")))
        .transpose()
}

fn canonical_datetime(filters: &Value, key: &str) -> Result<Option<DateTime<Utc>>, AppError> {
    let Some(raw) = canonical_string(filters, key) else {
        return Ok(None);
    };
    let parsed = DateTime::parse_from_rfc3339(&raw)
        .map_err(|_| {
            AppError::Validation(vec![FieldError::new(
                format!("filters.{key}"),
                "时间格式须为 RFC3339",
            )])
        })?
        .with_timezone(&Utc);
    validate_year(parsed.year(), &format!("filters.{key}"), "时间")?;
    Ok(Some(parsed))
}

/// 异步导出数据范围快照（建任务时权限已判；worker 只按创建者当前数据范围过滤行）。
struct ExportScope {
    warehouse_ids: Option<Vec<i64>>,
    owner_salesperson: Option<i64>,
    /// 订单导出专用：`salesperson_scope=self/assigned` 同时约束订单归属快照 `o.salesperson_id`。
    order_salesperson: Option<i64>,
    months_limit: Option<i32>,
    months_after: Option<DateTime<Utc>>,
    empty_warehouses: bool,
}

fn finance_scope_from_staff(staff: &StaffDataScope, now: DateTime<Utc>) -> ExportScope {
    let data = &staff.data;
    let warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
    let empty_warehouses = warehouse_ids.as_ref().is_some_and(Vec::is_empty);
    let months_after = data.months_limit.and_then(|months| {
        let limit = u32::try_from(months).unwrap_or(u32::MAX);
        now.checked_sub_months(Months::new(limit))
    });
    ExportScope {
        warehouse_ids,
        owner_salesperson: data
            .customer_owner_filter(staff.identity_id)
            .map(IdentityId::get),
        order_salesperson: None,
        months_limit: data.months_limit,
        months_after,
        empty_warehouses,
    }
}

fn order_scope_from_staff(staff: &StaffDataScope) -> ExportScope {
    let data = &staff.data;
    let warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
    let empty_warehouses = warehouse_ids.as_ref().is_some_and(Vec::is_empty);
    // 与 `/orders` 的 `scope_of` 同口径：self/assigned 同时约束客户当前归属与订单快照归属。
    let salesperson_limited = !matches!(data.salesperson_scope, b2b_modules::SalespersonScope::All);
    let owner_salesperson =
        if salesperson_limited || matches!(data.customer_scope, b2b_modules::CustomerScope::Own) {
            Some(staff.identity_id.get())
        } else {
            None
        };
    ExportScope {
        warehouse_ids,
        owner_salesperson,
        order_salesperson: salesperson_limited.then(|| staff.identity_id.get()),
        months_limit: data.months_limit,
        months_after: None,
        empty_warehouses,
    }
}

/// 业务日闭区间 → 店铺时区 UTC 半开区间 `[from_start, to_next_start)`。
type UtcRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

fn period_utc_range(
    shop_tz: ShopTimeZone,
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
) -> Result<UtcRange, AppError> {
    let from = match start {
        Some(date) => Some(
            shop_tz
                .business_day_start_utc(date)
                .ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?,
        ),
        None => None,
    };
    let to = match end {
        Some(date) => {
            let next = date
                .succ_opt()
                .ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?;
            Some(
                shop_tz
                    .business_day_start_utc(next)
                    .ok_or_else(|| AppError::Internal("期间换算失败".to_owned()))?,
            )
        }
        None => None,
    };
    Ok((from, to))
}

/// 把 JSON 值转为 CSV 单元（文本走 `csv_text` 防公式注入，数字/布尔原样，数组/对象按 JSON 文本）。
fn csv_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => csv_text(text),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => csv_text(&other.to_string()),
    }
}

fn csv_row(columns: &[&str], value: &Value) -> Vec<String> {
    columns
        .iter()
        .map(|column| csv_value(value.get(*column).unwrap_or(&Value::Null)))
        .collect()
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
        let canonical = parse_export_filters(
            "daily_orders",
            &json!({
                "date_from": "2026-12-01",
                "date_to": "2026-12-31",
                "warehouse_id": 2,
                "ignored": "x"
            }),
        )
        .expect("合法筛选");
        assert_eq!(
            canonical,
            json!({"date_from": "2026-12-01", "date_to": "2026-12-31", "warehouse_id": 2})
        );
        assert!(parse_export_filters("daily_orders", &json!({"date_from": "2026-12-01"})).is_err());
        assert!(
            parse_export_filters(
                "daily_orders",
                &json!({"date_from": "2026-12-31", "date_to": "2026-12-01"})
            )
            .is_err()
        );
        assert!(
            parse_export_filters(
                "daily_orders",
                &json!({"date_from": "2026-01-01", "date_to": "2027-12-31"})
            )
            .is_err()
        );
    }

    #[test]
    fn export_filters_map_order_and_finance_params_without_new_fields() {
        let order = parse_export_filters(
            "order",
            &json!({
                "order_no": " XS1 ",
                "placed_from": "2026-12-01T00:00:00Z",
                "warehouse_id": 3,
                "cod_overdue": true,
                "print_status": "pending",
                "ignored": "x"
            }),
        )
        .expect("订单筛选");
        assert_eq!(
            order,
            json!({
                "order_no": "XS1",
                "placed_from": "2026-12-01T00:00:00+00:00",
                "warehouse_id": 3,
                "print_status": "pending",
                "cod_overdue": true
            })
        );
        let selected = parse_export_filters(
            "order_selected",
            &json!({"ids": [3, 1, 2, 1], "status": "completed"}),
        )
        .expect("所选订单筛选");
        assert_eq!(selected, json!({"ids": [1, 2, 3], "status": "completed"}));
        let selected_by_no =
            parse_export_filters("order_selected", &json!({"ids": [" XS2 ", "XS1", "XS1"]}))
                .expect("按订单号选择");
        assert_eq!(selected_by_no, json!({"ids": ["XS1", "XS2"]}));
        let receipts = parse_export_filters(
            "sales_receipts",
            &json!({"from": "2026-12-01", "to": "2026-12-31", "settlement_id": 9, "method": "online"}),
        )
        .expect("销售收款筛选");
        assert_eq!(
            receipts,
            json!({"from": "2026-12-01", "to": "2026-12-31", "settlement_id": 9, "method": "online"})
        );
        assert!(parse_export_filters("variance_register", &json!({"kind": "unknown"})).is_err());
        assert!(
            parse_export_filters(
                "sales_receipts",
                &json!({"from": "2026-12-31", "to": "2026-12-01"})
            )
            .is_err()
        );
    }

    #[test]
    fn order_selected_ids_over_limit_is_422_with_field_ids() {
        let ids: Vec<i64> = (1..=201).collect();
        let error = parse_export_filters("order_selected", &json!({ "ids": ids }))
            .expect_err("超过 200 条应拒绝");
        match error {
            AppError::Validation(details) => {
                assert_eq!(details.len(), 1);
                assert_eq!(details[0].field.as_str(), "ids");
            }
            other => panic!("期望 422 Validation，实际 {other:?}"),
        }
        let ids: Vec<i64> = (1..=200).collect();
        let canonical =
            parse_export_filters("order_selected", &json!({ "ids": ids })).expect("200 条应允许");
        assert_eq!(canonical["ids"].as_array().map(Vec::len), Some(200));
        assert!(parse_export_filters("order_selected", &json!({})).is_err());
        assert!(parse_export_filters("order_selected", &json!({"ids": []})).is_err());
        assert!(parse_export_filters("order_selected", &json!({"ids": ["  "]})).is_err());
    }

    #[test]
    fn export_type_permissions_follow_source_endpoints() {
        assert_eq!(export_type_permission("daily_orders"), "report.view");
        assert_eq!(export_type_permission("daily_stock"), "report.view");
        assert_eq!(export_type_permission("order"), "order.view");
        assert_eq!(export_type_permission("order_selected"), "order.view");
        for export_type in [
            "reconciliation_customers",
            "reconciliation_suppliers",
            "variance_register",
            "sales_receipts",
            "recovery_records",
        ] {
            assert_eq!(export_type_permission(export_type), "finance.reconcile");
        }
    }

    #[test]
    fn export_filters_reject_nul_extreme_dates_and_invalid_payment_method() {
        let cases = [
            (
                "order",
                json!({"order_no": "XS\u{0000}1"}),
                "filters.order_no",
            ),
            ("order_selected", json!({"ids": ["XS\u{0000}1"]}), "ids"),
            (
                "daily_orders",
                json!({"date_from": "+262142-12-31", "date_to": "+262142-12-31"}),
                "filters.date_from",
            ),
            (
                "order",
                json!({"placed_from": "+262142-12-31T00:00:00Z"}),
                "filters.placed_from",
            ),
            (
                "order",
                json!({"payment_method": "cash"}),
                "filters.payment_method",
            ),
        ];
        for (export_type, filters, expected_field) in cases {
            let error = parse_export_filters(export_type, &filters).expect_err("非法筛选应 422");
            match error {
                AppError::Validation(details) => {
                    assert_eq!(details.len(), 1);
                    assert_eq!(
                        details[0].field.as_str(),
                        expected_field,
                        "{export_type} 字段定位"
                    );
                }
                other => panic!("期望 422 Validation，实际 {other:?}"),
            }
        }
    }

    #[test]
    fn job_no_format_precheck_rejects_nul_and_control_chars() {
        assert!(validate_job_no_format("EX202612250001"));
        assert!(validate_job_no_format("EX-NOT-EXIST-1"));
        assert!(validate_job_no_format("EXFAIL1234"));
        assert!(!validate_job_no_format(""));
        assert!(!validate_job_no_format("EX\u{0000}1"));
        assert!(!validate_job_no_format("EX 1"));
        assert!(!validate_job_no_format(&"A".repeat(129)));
    }

    #[test]
    fn csv_value_keeps_numbers_raw_and_escapes_text_and_arrays() {
        assert_eq!(csv_value(&Value::Null), "");
        assert_eq!(csv_value(&json!(-10)), "-10");
        assert_eq!(csv_value(&json!("=1+1")), "'=1+1");
        assert_eq!(csv_value(&json!(true)), "true");
        assert_eq!(
            csv_value(&json!(["assign", "publish"])),
            "\"[\"\"assign\"\",\"\"publish\"\"]\""
        );
    }
}
