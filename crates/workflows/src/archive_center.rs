//! 归档中心用例（M5-05，D-M5-15 / U208）。
//!
//! - 批次：`pending → running → completed | failed`；订单保留 24 个月、库存流水保留 12 个月；
//!   同一 archive_type 同时仅允许一个活跃批次（pending/running）；写必填幂等键 `archive.batch.create`；
//! - worker 认领 pending 后在独立事务内复制冷表并逐字段/行数/金额校验，全部一致才置 `completed`；
//!   任一步失败整体回滚冷表写入并在新事务置 `failed`（失败批次不半写）；冷表与批次均只追加、不删热表；
//! - 冷表查询（`archive.view`）：必须显式给出 `from`/`to`（YYYY-MM-DD 闭区间，最大 366 天），
//!   库存流水冷表的成本字段 `unit_cost`/`amount_delta` 按 `cost.view` + `can_view_cost` 双条件返回；
//! - 恢复/回滚只做演练脚本与断言，不做自动删除。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone, TransactionHandle};
use b2b_modules::archive_center::{
    ArchiveBatchFilter, ArchiveBatchRecord, ArchiveFacade, ArchivedOrderFilter,
    ArchivedStockFilter, NewArchiveBatch, archive_batch_json,
};
use b2b_modules::{
    AuditEntry, AuditResult, IdempotencyOutcome, IdentityKind, PlatformFacade, SessionView,
};
use chrono::{Duration as ChronoDuration, Months, NaiveDate};
use serde_json::{Value, json};
use tracing::warn;

/// 幂等作用域（M5-05）。
pub const ARCHIVE_CREATE_SCOPE: &str = "archive.batch.create";
/// 手工取消归档批次幂等作用域（M5-05 P2-1）。
pub const ARCHIVE_CANCEL_SCOPE: &str = "archive.batch.cancel";
/// 归档批次号前缀。
pub const ARCHIVE_BATCH_PREFIX: &str = "AR";
/// 保留期（月）：订单 24 个月、库存流水 12 个月。
pub const ARCHIVE_ORDERS_RETENTION_MONTHS: i32 = 24;
pub const ARCHIVE_STOCK_RETENTION_MONTHS: i32 = 12;
/// 归档 worker 默认 `running` 超时回收阈值（秒，环境变量 `ARCHIVE_JOB_STALE_SECONDS` 可覆盖）。
pub const ARCHIVE_STALE_SECONDS_DEFAULT: i64 = 600;
/// 归档超时回收写入的错误摘要。
const ARCHIVE_STALE_ERROR: &str = "归档处理超时，已自动回收为失败";
/// 冷表查询最大日期跨度（含首尾）。
const MAX_QUERY_DAYS: i64 = 366;

/// 归档 worker 策略（M5-05 P2-1：`running` 超时回收阈值可配）。
#[derive(Debug, Clone, Copy)]
pub struct ArchiveWorkerPolicy {
    /// `running` 批次 `processing_at` 超过该秒数视为卡死并回收为 `failed`（默认 600 秒）。
    pub stale_seconds: i64,
}

impl Default for ArchiveWorkerPolicy {
    fn default() -> Self {
        Self {
            stale_seconds: ARCHIVE_STALE_SECONDS_DEFAULT,
        }
    }
}

/// 归档中心用例。
#[derive(Clone)]
pub struct ArchiveCenterWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    archive: Arc<ArchiveFacade>,
    archive_policy: ArchiveWorkerPolicy,
}

impl ArchiveCenterWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        archive: Arc<ArchiveFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            archive,
            archive_policy: ArchiveWorkerPolicy::default(),
        }
    }

    /// 覆盖归档 worker 策略（`stale_seconds` 下限为 1）。
    #[must_use]
    pub fn with_archive_policy(mut self, stale_seconds: i64) -> Self {
        self.archive_policy = ArchiveWorkerPolicy {
            stale_seconds: stale_seconds.max(1),
        };
        self
    }

    /// 创建归档批次（`archive.manage`；写必填幂等键 `archive.batch.create`）：
    /// 批次落 `pending`，由后台 worker 认领执行。
    pub async fn create_batch(
        &self,
        session: Option<&SessionView>,
        archive_type: &str,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "archive.manage")?;
        let archive_type = validate_archive_type(archive_type)?;
        let retention_months = match archive_type {
            "orders" => ARCHIVE_ORDERS_RETENTION_MONTHS,
            _ => ARCHIVE_STOCK_RETENTION_MONTHS,
        };
        let now = self.clock.now();
        let cutoff_at = now
            .checked_sub_months(Months::new(u32::try_from(retention_months).unwrap_or(0)))
            .ok_or_else(|| AppError::Internal("无法计算归档保留截止时间".to_owned()))?;
        let request_hash = quote_version_hash(&json!({ "archive_type": archive_type }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    ARCHIVE_CREATE_SCOPE,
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
            if let Some(active) = self
                .archive
                .find_active_archive_batch(&mut *tx, archive_type)
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: active.status,
                    allowed_actions: Vec::new(),
                });
            }
            let business_date = self.shop_tz.business_date(now);
            let batch_no = self
                .platform
                .next_document_no(&mut *tx, ARCHIVE_BATCH_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let batch = self
                .archive
                .insert_archive_batch(
                    &mut *tx,
                    &NewArchiveBatch {
                        batch_no,
                        archive_type: archive_type.to_owned(),
                        retention_months,
                        cutoff_at,
                        created_by: Some(session.session.user_id.get()),
                        now,
                    },
                )
                .await?;
            let body = archive_batch_json(&batch, cost_visible(session));
            let mut entry = AuditEntry::ok(
                "archive.batch_created",
                "archive_batch",
                Some(batch.batch_id),
            );
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(actor_label(session));
            entry.after_data = Some(json!({
                "batch_no": batch.batch_no,
                "archive_type": batch.archive_type,
                "retention_months": batch.retention_months,
                "cutoff_at": batch.cutoff_at.to_rfc3339(),
            }));
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    ARCHIVE_CREATE_SCOPE,
                    idempotency_key,
                    201,
                    &body,
                )
                .await?;
            Ok::<(Value, bool), AppError>((body, false))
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

    /// 归档批次列表（`archive.manage`）。
    pub async fn list_batches(
        &self,
        session: Option<&SessionView>,
        archive_type: Option<&str>,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "archive.manage")?;
        let archive_type = archive_type
            .filter(|value| !value.trim().is_empty())
            .map(validate_archive_type)
            .transpose()?
            .map(str::to_owned);
        let status = status
            .filter(|value| !value.trim().is_empty())
            .map(|value| match value.trim() {
                value @ ("pending" | "running" | "completed" | "failed") => Ok(value.to_owned()),
                _ => Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "状态只支持 pending / running / completed / failed",
                )])),
            })
            .transpose()?;
        let filter = ArchiveBatchFilter {
            archive_type,
            status,
        };
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let mut tx = self.uow.begin().await?;
        let result = self
            .archive
            .list_archive_batches(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        let visible = cost_visible(session);
        Ok(json!({
            "items": rows.iter().map(|row| archive_batch_json(row, visible)).collect::<Vec<_>>(),
            "page": {"page": page, "page_size": page_size, "total": total},
        }))
    }

    /// 归档批次详情（`archive.manage`）。
    pub async fn get_batch(
        &self,
        session: Option<&SessionView>,
        batch_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "archive.manage")?;
        let mut tx = self.uow.begin().await?;
        let result = self.archive.find_archive_batch(&mut *tx, batch_no).await;
        finish(tx, Ok(())).await?;
        let batch = result?.ok_or(AppError::NotFound)?;
        Ok(archive_batch_json(&batch, cost_visible(session)))
    }

    /// 手工取消/置失败（`archive.manage`；写必填幂等键 `archive.batch.cancel`）：
    /// `pending`/`running` → `failed`（写非空 error + `finished_at` + 审计 `archive.batch_cancelled`），
    /// 释放活跃唯一槽位；已 `completed`/`failed` 或不存在时 409/404。
    pub async fn cancel_batch(
        &self,
        session: Option<&SessionView>,
        batch_no: &str,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "archive.manage")?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({ "batch_no": batch_no }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    ARCHIVE_CANCEL_SCOPE,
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
            let batch = self
                .archive
                .find_archive_batch(&mut *tx, batch_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if !matches!(batch.status.as_str(), "pending" | "running") {
                return Err(AppError::StateConflict {
                    current_status: batch.status,
                    allowed_actions: Vec::new(),
                });
            }
            let updated = self
                .archive
                .fail_archive_batch(&mut *tx, batch.batch_id, "手工取消归档批次", now)
                .await?
                .ok_or(AppError::StateConflict {
                    current_status: batch.status,
                    allowed_actions: Vec::new(),
                })?;
            let body = archive_batch_json(&updated, cost_visible(session));
            let mut entry = AuditEntry::ok(
                "archive.batch_cancelled",
                "archive_batch",
                Some(updated.batch_id),
            );
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(actor_label(session));
            entry.after_data = Some(json!({
                "batch_no": updated.batch_no,
                "archive_type": updated.archive_type,
                "error": updated.error,
            }));
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    ARCHIVE_CANCEL_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok::<(Value, bool), AppError>((body, false))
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

    /// 回收超时的 `running` 归档批次为 `failed`（`processing_at` 超过策略阈值；审计 `archive.reclaimed`）。
    /// 回收后不再占用活跃唯一槽位，可立即创建同类型新批次。
    pub async fn reclaim_stale_archive_batches(&self, limit: usize) -> Result<usize, AppError> {
        let now = self.clock.now();
        let stale_before = now - ChronoDuration::seconds(self.archive_policy.stale_seconds);
        let mut reclaimed = 0_usize;
        for _ in 0..limit.max(1) {
            let mut tx = self.uow.begin().await?;
            let result: Result<Vec<ArchiveBatchRecord>, AppError> = async {
                let batches = self
                    .archive
                    .reclaim_stale_running_archive_batches(
                        &mut *tx,
                        stale_before,
                        ARCHIVE_STALE_ERROR,
                        now,
                    )
                    .await?;
                for batch in &batches {
                    let mut entry =
                        AuditEntry::ok("archive.reclaimed", "archive_batch", Some(batch.batch_id));
                    entry.actor_user_id = batch.created_by.map(b2b_core::UserId::new);
                    entry.actor_identity = Some("system:archive-worker".to_owned());
                    entry.after_data = Some(json!({
                        "batch_no": batch.batch_no,
                        "archive_type": batch.archive_type,
                        "status": batch.status,
                        "error": batch.error,
                        "reason": "stale_timeout",
                    }));
                    entry.result = AuditResult::Ok;
                    self.platform.append_audit(&mut *tx, &entry).await?;
                }
                Ok(batches)
            }
            .await;
            match result {
                Ok(batches) if batches.is_empty() => {
                    tx.commit().await?;
                    break;
                }
                Ok(batches) => {
                    tx.commit().await?;
                    reclaimed += batches.len();
                    for batch in &batches {
                        warn!(
                            signal = "archive.batch.reclaimed",
                            batch_no = %batch.batch_no,
                            archive_type = %batch.archive_type,
                            "归档批次处理超时，已回收为 failed"
                        );
                    }
                }
                Err(error) => {
                    let _ = tx.rollback().await;
                    return Err(error);
                }
            }
        }
        Ok(reclaimed)
    }

    /// worker：先回收超时 `running` 批次，再认领并执行至多 `limit` 个 `pending` 归档批次；返回本轮处理数量。
    pub async fn run_pending_archive_batches_once(&self, limit: usize) -> Result<usize, AppError> {
        let _ = self.reclaim_stale_archive_batches(limit.max(1)).await?;
        let mut processed = 0_usize;
        for _ in 0..limit {
            let now = self.clock.now();
            let mut tx = self.uow.begin().await?;
            let claimed = self
                .archive
                .claim_next_pending_archive_batch(&mut *tx, now)
                .await;
            match claimed {
                Ok(Some(batch)) => {
                    tx.commit().await?;
                    self.process_archive_batch(&batch).await;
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

    /// 执行单个已认领（running）批次：复制冷表并校验，一致才 completed；失败整体回滚冷表并置 failed。
    async fn process_archive_batch(&self, batch: &ArchiveBatchRecord) {
        let now = self.clock.now();
        let processing_at = batch.processing_at.unwrap_or(now);
        let executed = async {
            // P2-3：复制 + 校验在 REPEATABLE READ 一致性快照事务内完成，避免并发改单造成误报。
            let mut tx = self.uow.begin_repeatable_read().await?;
            let result: Result<ArchiveBatchRecord, AppError> = async {
                let updated = match batch.archive_type.as_str() {
                    "orders" => {
                        let _ = self
                            .archive
                            .copy_archived_orders(
                                &mut *tx,
                                batch.batch_id,
                                batch.cutoff_at,
                                now,
                            )
                            .await?;
                        let summary = self
                            .archive
                            .verify_archived_orders(&mut *tx, batch.batch_id)
                            .await?;
                        if summary.source_count != summary.matched_count
                            || summary.source_count != summary.cold_count
                            || summary.source_paid_cent != summary.cold_paid_cent
                        {
                            return Err(AppError::Internal(format!(
                                "归档校验失败（orders）：热表 {} 行/{} 分，冷表 {} 行/{} 分，逐字段一致 {} 行",
                                summary.source_count,
                                summary.source_paid_cent,
                                summary.cold_count,
                                summary.cold_paid_cent,
                                summary.matched_count
                            )));
                        }
                        self.archive
                            .complete_archive_orders_batch(
                                &mut *tx,
                                batch.batch_id,
                                processing_at,
                                summary.source_count,
                                summary.source_paid_cent,
                                now,
                            )
                            .await?
                            .ok_or_else(|| AppError::StateConflict {
                                current_status: "running".to_owned(),
                                allowed_actions: Vec::new(),
                            })?
                    }
                    "stock" => {
                        let _ = self
                            .archive
                            .copy_archived_stock(&mut *tx, batch.batch_id, batch.cutoff_at, now)
                            .await?;
                        let summary = self
                            .archive
                            .verify_archived_stock(&mut *tx, batch.batch_id)
                            .await?;
                        if summary.source_count != summary.matched_count
                            || summary.source_count != summary.cold_count
                            || summary.source_qty != summary.cold_qty
                            || summary.source_amount != summary.cold_amount
                        {
                            return Err(AppError::Internal(format!(
                                "归档校验失败（stock）：热表 {} 行/{} 件/{} 元，冷表 {} 行/{} 件/{} 元，逐字段一致 {} 行",
                                summary.source_count,
                                summary.source_qty,
                                summary.source_amount,
                                summary.cold_count,
                                summary.cold_qty,
                                summary.cold_amount,
                                summary.matched_count
                            )));
                        }
                        self.archive
                            .complete_archive_stock_batch(
                                &mut *tx,
                                batch.batch_id,
                                processing_at,
                                summary.source_count,
                                summary.source_qty,
                                summary.source_amount,
                                now,
                            )
                            .await?
                            .ok_or_else(|| AppError::StateConflict {
                                current_status: "running".to_owned(),
                                allowed_actions: Vec::new(),
                            })?
                    }
                    other => {
                        return Err(AppError::Internal(format!("未知归档类型：{other}")));
                    }
                };
                let mut entry = AuditEntry::ok(
                    "archive.batch_completed",
                    "archive_batch",
                    Some(updated.batch_id),
                );
                entry.actor_user_id = updated.created_by.map(b2b_core::UserId::new);
                entry.actor_identity = Some("system:archive-worker".to_owned());
                entry.after_data = Some(json!({
                    "batch_no": updated.batch_no,
                    "archive_type": updated.archive_type,
                    "row_count": updated.row_count,
                    "amount_cent": updated.amount_cent,
                    "qty_total": updated.qty_total,
                    "cost_total": updated.cost_total.to_string(),
                }));
                entry.result = AuditResult::Ok;
                self.platform.append_audit(&mut *tx, &entry).await?;
                Ok(updated)
            }
            .await;
            match result {
                Ok(updated) => {
                    tx.commit().await?;
                    Ok(updated)
                }
                Err(error) => {
                    let _ = tx.rollback().await;
                    Err(error)
                }
            }
        }
        .await;
        if let Err(error) = executed {
            let summary = sanitize_failure(&error);
            warn!(
                signal = "archive.batch.failed",
                batch_no = %batch.batch_no,
                archive_type = %batch.archive_type,
                error = %summary,
                "归档批次失败"
            );
            if let Ok(mut tx) = self.uow.begin().await {
                let failed = self
                    .archive
                    .fail_archive_batch(&mut *tx, batch.batch_id, &summary, now)
                    .await;
                if let Ok(Some(updated)) = failed {
                    let mut entry = AuditEntry::ok(
                        "archive.batch_failed",
                        "archive_batch",
                        Some(updated.batch_id),
                    );
                    entry.actor_user_id = updated.created_by.map(b2b_core::UserId::new);
                    entry.actor_identity = Some("system:archive-worker".to_owned());
                    entry.after_data = Some(json!({
                        "batch_no": updated.batch_no,
                        "archive_type": updated.archive_type,
                        "error": summary,
                    }));
                    entry.result = AuditResult::Ok;
                    let _ = self.platform.append_audit(&mut *tx, &entry).await;
                }
                let _ = tx.commit().await;
            }
        }
    }

    /// 订单冷表查询（`archive.view`；显式 `from`/`to` 必填闭区间，按店铺时区业务日转 UTC 半开区间）。
    #[allow(clippy::too_many_arguments)]
    pub async fn list_archived_orders(
        &self,
        session: Option<&SessionView>,
        from: Option<&str>,
        to: Option<&str>,
        warehouse_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "archive.view")?;
        let (start, end) = self.parse_query_range(from, to)?;
        if warehouse_id.is_some_and(|id| id <= 0) {
            return Err(AppError::Validation(vec![FieldError::new(
                "warehouse_id",
                "仓库 id 必须为正整数",
            )]));
        }
        let filter = ArchivedOrderFilter {
            placed_from: start,
            placed_before: end,
            warehouse_id,
        };
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        let mut tx = self.uow.begin().await?;
        let result = self
            .archive
            .list_archived_orders(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        let items = rows
            .iter()
            .map(|row| {
                json!({
                    "order_id": row.order_id,
                    "order_no": row.order_no,
                    "customer_id": row.customer_id,
                    "customer_name": row.customer_name,
                    "salesperson_id": row.salesperson_id,
                    "warehouse_id": row.warehouse_id,
                    "warehouse_code": row.warehouse_code,
                    "warehouse_name": row.warehouse_name,
                    "status": row.status,
                    "payment_method": row.payment_method,
                    "goods_amount_cent": row.goods_amount_cent,
                    "discount_cent": row.discount_cent,
                    "payable_cent": row.payable_cent,
                    "paid_cent": row.paid_cent,
                    "collected_cent": row.collected_cent,
                    "refunded_cent": row.refunded_cent,
                    "placed_at": row.placed_at.to_rfc3339(),
                    "closed_reason": row.closed_reason,
                    "batch_id": row.batch_id,
                    "archived_at": row.archived_at.to_rfc3339(),
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "items": items,
            "page": {"page": page, "page_size": page_size, "total": total},
        }))
    }

    /// 库存流水冷表查询（`archive.view`；显式 `from`/`to` 必填；成本字段按双条件过滤）。
    #[allow(clippy::too_many_arguments)]
    pub async fn list_archived_stock(
        &self,
        session: Option<&SessionView>,
        from: Option<&str>,
        to: Option<&str>,
        warehouse_id: Option<i64>,
        sku_id: Option<i64>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_staff_permission(session, "archive.view")?;
        let (start, end) = self.parse_query_range(from, to)?;
        if warehouse_id.is_some_and(|id| id <= 0) {
            return Err(AppError::Validation(vec![FieldError::new(
                "warehouse_id",
                "仓库 id 必须为正整数",
            )]));
        }
        if sku_id.is_some_and(|id| id <= 0) {
            return Err(AppError::Validation(vec![FieldError::new(
                "sku_id",
                "规格 id 必须为正整数",
            )]));
        }
        let filter = ArchivedStockFilter {
            created_from: start,
            created_before: end,
            warehouse_id,
            sku_id,
        };
        let page = page.max(1);
        let page_size = page_size.clamp(1, 200);
        let mut tx = self.uow.begin().await?;
        let result = self
            .archive
            .list_archived_stock(&mut *tx, &filter, page, page_size)
            .await;
        finish(tx, Ok(())).await?;
        let (rows, total) = result?;
        let visible = cost_visible(session);
        let items = rows
            .iter()
            .map(|row| {
                json!({
                    "movement_id": row.movement_id,
                    "warehouse_id": row.warehouse_id,
                    "warehouse_code": row.warehouse_code,
                    "warehouse_name": row.warehouse_name,
                    "sku_id": row.sku_id,
                    "sku_code": row.sku_code,
                    "product_name": row.product_name,
                    "kind": row.kind,
                    "qty_delta": row.qty_delta,
                    "reserved_delta": row.reserved_delta,
                    "unit_cost": if visible { row.unit_cost.map(|value| value.to_string()) } else { None },
                    "amount_delta": if visible { row.amount_delta.map(|value| value.to_string()) } else { None },
                    "ref_type": row.ref_type,
                    "ref_id": row.ref_id,
                    "ref_no": row.ref_no,
                    "reason": row.reason,
                    "created_at": row.created_at.to_rfc3339(),
                    "batch_id": row.batch_id,
                    "archived_at": row.archived_at.to_rfc3339(),
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "items": items,
            "page": {"page": page, "page_size": page_size, "total": total},
            "cost_visible": visible,
        }))
    }

    fn parse_query_range(
        &self,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<(chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>), AppError> {
        let from = parse_date(
            from.filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("from", "冷表查询必须提供开始日期")])
                })?,
            "from",
        )?;
        let to = parse_date(
            to.filter(|value| !value.trim().is_empty()).ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("to", "冷表查询必须提供结束日期")])
            })?,
            "to",
        )?;
        if to < from {
            return Err(AppError::Validation(vec![FieldError::new(
                "to",
                "结束日期不得早于开始日期",
            )]));
        }
        if (to - from).num_days() + 1 > MAX_QUERY_DAYS {
            return Err(AppError::Validation(vec![FieldError::new(
                "to",
                format!("日期区间不超过 {MAX_QUERY_DAYS} 天"),
            )]));
        }
        let start = self
            .shop_tz
            .business_day_start_utc(from)
            .ok_or_else(|| AppError::Internal("无法计算业务日起点".to_owned()))?;
        let end = self
            .shop_tz
            .business_day_start_utc(to + ChronoDuration::days(1))
            .ok_or_else(|| AppError::Internal("无法计算业务日终点".to_owned()))?;
        Ok((start, end))
    }
}

/// worker 循环辅助：`run_archive_jobs_once`（测试与后台任务共用）。
pub async fn run_archive_jobs_once(workflow: &ArchiveCenterWorkflow, limit: usize) {
    match workflow.run_pending_archive_batches_once(limit).await {
        Ok(processed) if processed > 0 => {
            tracing::info!(processed, "归档批次处理完成");
        }
        Ok(_) => {}
        Err(error) => {
            warn!(
                signal = "archive.worker.failed",
                error = %error,
                "归档批次 worker 轮次失败，下一轮重试"
            );
        }
    }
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

fn validate_archive_type(value: &str) -> Result<&str, AppError> {
    match value.trim() {
        valid @ ("orders" | "stock") => Ok(valid),
        _ => Err(AppError::Validation(vec![FieldError::new(
            "archive_type",
            "归档类型只支持 orders / stock",
        )])),
    }
}

fn parse_date(raw: &str, field: &str) -> Result<NaiveDate, AppError> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::Validation(vec![FieldError::new(field, "日期格式须为 YYYY-MM-DD")]))
}

fn sanitize_failure(error: &AppError) -> String {
    let summary = match error {
        AppError::Validation(details) => details
            .iter()
            .map(|detail| format!("{}:{}", detail.field, detail.reason))
            .collect::<Vec<_>>()
            .join("; "),
        AppError::Internal(_) => "归档执行失败（内部校验未通过）".to_owned(),
        other => format!("归档失败（{other:?}）"),
    };
    let mut text = summary.trim().to_owned();
    if text.is_empty() {
        text = "归档失败".to_owned();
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
                warn!(error = %rollback_error, "归档事务回滚失败");
            }
            Err(error)
        }
    }
}
