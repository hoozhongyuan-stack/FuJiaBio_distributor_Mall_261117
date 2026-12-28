//! 纸质回单用例（M3-10，§8.3.3 / §8.3.4 / U83 / U119 / U123）。
//!
//! - 应交行由打印确认（PJ2）在 `PrintWorkflow::confirm` 同事务生成：active 版本 page_total ×
//!   财务联/回单联（客户联不计应交），`UNIQUE (note_id, copy_kind, page_no)` 幂等；
//! - 登记交回：逐页 `pending → received`，重复登记同一 `receipt_id` 返回首次结果且不覆盖
//!   `received_at`（U119）；同键重放返回首次响应；
//! - 聚合列表按送货单一行：应交只看 active 版本、缺联按两联逐页计算、代收与已交独立展示；
//! - 三轴隔离：回单登记不写 `orders`、不改 `signed_at`/配送费/提成、不写状态流水（U123）。
//!
//! 锁序（AGENTS.md R3）：回单登记 = 回单行（条件更新）→ 审计（INSERT）；查询只读。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError};
use b2b_modules::{
    AuditEntry, AuditResult, BATCH_LEASE_SECONDS, BATCH_RENEW_INTERVAL_SECONDS, FinanceLiteFacade,
    IdempotencyOutcome, MissingReceiptPage, PaperReceiptFilter, PaperReceiptPageRecord,
    PaperReceiptSummaryRecord, PlatformFacade, SessionView, TwoPhaseClaimOutcome,
};
use serde_json::{Value, json};

use crate::batch::{
    batch_audit_entry, batch_failure_reason, is_server_failure, lease_lost_error,
    release_batch_placeholder, renew_batch_placeholder_or_fail,
};
use crate::collection::{
    ensure_finance_permission, ensure_finance_scope_with_order, finance_scope_of, normalize_page,
};

/// 回单登记幂等作用域（与契约一致）。
pub const RECEIVE_RECEIPT_SCOPE: &str = "receipt.receive";
/// 批量核对回单幂等作用域（S15）。
pub const BATCH_CONFIRM_RECEIPT_SCOPE: &str = "receipt.batch_confirm";
/// 批量核对回单单次上限。
pub const MAX_BATCH_CONFIRM_RECEIPTS: usize = 200;

/// 批量核对回单请求（`POST /paper-receipts/batch-confirm`）。
#[derive(Debug, Clone)]
pub struct BatchConfirmReceiptsRequest {
    pub receipt_ids: Vec<i64>,
    pub archived_location: Option<String>,
    pub remark: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 登记回单交回请求（`POST /paper-receipts/{receipt_id}/receive`）。
#[derive(Debug, Clone)]
pub struct ReceiveReceiptRequest {
    pub receipt_id: i64,
    pub archived_location: Option<String>,
    pub remark: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 回单聚合列表请求（`GET /admin/paper-receipts`）。
#[derive(Debug, Clone)]
pub struct ListPaperReceiptsRequest {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub note_no: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 纸质回单用例。
#[derive(Clone)]
pub struct ReceiptWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    finance: Arc<FinanceLiteFacade>,
    platform: Arc<PlatformFacade>,
}

impl ReceiptWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        finance: Arc<FinanceLiteFacade>,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            finance,
            platform,
        }
    }

    /// 登记某一联次某一页已交回（U83 / U119）。
    pub async fn receive(
        &self,
        session: Option<&SessionView>,
        request: &ReceiveReceiptRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_receive(request)?;
        ensure_finance_permission(session, "receipt.confirm")?;
        let now = self.clock.now();
        // 幂等摘要包含登记内容：同键改 body 必须 409，而不是静默重放（评审 P2 #6）。
        let hash = quote_version_hash(&json!({
            "receipt_id": request.receipt_id,
            "archived_location": request.archived_location,
            "remark": request.remark,
        }));

        // 单条回单与批量内逐条共用批量短事务保护（lock_timeout=5s / statement_timeout=30s），
        // 撞锁或语句超时统一返回 503 DB_LOCK_TIMEOUT / DB_STATEMENT_TIMEOUT（带 Retry-After）。
        let mut tx = self.uow.begin_batch().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    RECEIVE_RECEIPT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((true, response_body));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let receipt = self
                .finance
                .find_receipt(&mut *tx, request.receipt_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let summary_before = self
                .finance
                .find_receipt_summary(&mut *tx, &receipt.note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 财务四维数据范围：仓库 / 客户归属 / 下单时间（近 N 月）；越权 403。
            ensure_finance_scope_with_order(
                session,
                "receipt.confirm",
                summary_before.warehouse_id,
                summary_before.customer_salesperson_id,
                summary_before.order_salesperson_id,
                Some(summary_before.order_placed_at),
                now,
            )?;
            if receipt.status == "received" {
                let response = summary_json(&summary_before);
                self.platform
                    .save_idempotent_response(
                        &mut *tx,
                        actor,
                        RECEIVE_RECEIPT_SCOPE,
                        &request.idempotency_key,
                        200,
                        &response,
                    )
                    .await?;
                return Ok((true, response));
            }
            if receipt.status != "pending" {
                return Err(AppError::StateConflict {
                    current_status: receipt.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            if !self
                .finance
                .receive_receipt(
                    &mut *tx,
                    request.receipt_id,
                    session.session.user_id.get(),
                    now,
                    request.archived_location.as_deref(),
                    request.remark.as_deref(),
                )
                .await?
            {
                // 并发重复登记：条件更新 0 行时回读真实状态，409 的 current_status 不得用旧值。
                let current_status = self
                    .finance
                    .find_receipt(&mut *tx, request.receipt_id)
                    .await?
                    .map_or_else(|| receipt.status.clone(), |current| current.status);
                return Err(AppError::StateConflict {
                    current_status,
                    allowed_actions: Vec::new(),
                });
            }

            let mut audit = AuditEntry::ok(
                "receipt.received",
                "paper_receipt",
                Some(receipt.receipt_id),
            );
            audit.actor_user_id = Some(session.session.user_id);
            audit.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            audit.after_data = Some(json!({
                "note_no": receipt.note_no,
                "copy_kind": receipt.copy_kind,
                "page_no": receipt.page_no,
                "archived_location": request.archived_location,
                "remark": request.remark,
            }));
            audit.result = AuditResult::Ok;
            audit.request_id = request.request_id.clone();
            self.platform.append_audit(&mut *tx, &audit).await?;

            let summary = self
                .finance
                .find_receipt_summary(&mut *tx, &receipt.note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = summary_json(&summary);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    RECEIVE_RECEIPT_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok((false, response))
        }
        .await;
        finish(tx, result).await.map(|(_, response)| response)
    }

    /// 批量核对回单（S15）：两阶段短事务占位/回填、逐条独立事务、部分成功，整体 200。
    ///
    /// 5xx/池超时整批快速失败并释放占位；整批写 `receipt.batch_confirm` 审计，重放分支不重复写。
    pub async fn batch_confirm(
        &self,
        session: Option<&SessionView>,
        request: &BatchConfirmReceiptsRequest,
    ) -> Result<(bool, Value), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_batch_confirm(request)?;
        ensure_finance_permission(session, "receipt.confirm")?;
        let actor = session.session.identity_id;
        let hash = quote_version_hash(&json!({
            "receipt_ids": request.receipt_ids,
            "archived_location": request.archived_location,
            "remark": request.remark,
        }));
        let mut claim_tx = self.uow.begin_batch().await?;
        let claim_id = match self
            .platform
            .claim_idempotency_two_phase(
                &mut *claim_tx,
                actor,
                BATCH_CONFIRM_RECEIPT_SCOPE,
                &request.idempotency_key,
                &hash,
                BATCH_LEASE_SECONDS,
            )
            .await
        {
            Ok(TwoPhaseClaimOutcome::Replay { response_body, .. }) => {
                claim_tx.commit().await?;
                return Ok((true, response_body));
            }
            Ok(TwoPhaseClaimOutcome::Conflict) => {
                claim_tx.rollback().await?;
                return Err(AppError::IdempotencyKeyReused);
            }
            Ok(TwoPhaseClaimOutcome::InFlight) => {
                claim_tx.rollback().await?;
                return Err(AppError::StateConflict {
                    current_status: "processing".to_owned(),
                    allowed_actions: vec!["retry".to_owned()],
                });
            }
            Ok(TwoPhaseClaimOutcome::Proceed { claim_id }) => {
                claim_tx.commit().await?;
                claim_id
            }
            Err(err) => {
                if let Err(rollback_err) = claim_tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "批量核对回单占位失败后回滚也失败");
                }
                return Err(err);
            }
        };

        let mut succeeded = Vec::with_capacity(request.receipt_ids.len());
        let mut failed = Vec::new();
        let mut failed_items = Vec::new();
        let mut last_renew = Instant::now();
        for (index, receipt_id) in request.receipt_ids.iter().enumerate() {
            let single = ReceiveReceiptRequest {
                receipt_id: *receipt_id,
                archived_location: request.archived_location.clone(),
                remark: request.remark.clone(),
                // 内层键带外层请求哈希：同请求体重试可复放已提交条目，跨请求体不撞旧键。
                idempotency_key: format!("{}:{hash}:{index}", request.idempotency_key),
                request_id: request.request_id.clone(),
            };
            match self.receive(Some(session), &single).await {
                Ok(summary) => succeeded.push(json!({
                    "receipt_id": receipt_id,
                    "note_no": summary.get("note_no").cloned().unwrap_or(Value::Null),
                    "status": summary.get("status").cloned().unwrap_or(Value::Null),
                })),
                Err(err) => {
                    if is_server_failure(&err) {
                        release_batch_placeholder(
                            self.uow.as_ref(),
                            self.platform.as_ref(),
                            actor,
                            BATCH_CONFIRM_RECEIPT_SCOPE,
                            &request.idempotency_key,
                            &hash,
                            claim_id,
                        )
                        .await;
                        return Err(err);
                    }
                    let code = err.code();
                    failed_items.push(json!({"receipt_id": receipt_id, "code": code}));
                    failed.push(json!({
                        "receipt_id": receipt_id,
                        "code": code,
                        "reason": batch_failure_reason(&err),
                    }));
                }
            }
            if index + 1 < request.receipt_ids.len()
                && last_renew.elapsed() >= Duration::from_secs(BATCH_RENEW_INTERVAL_SECONDS as u64)
            {
                renew_batch_placeholder_or_fail(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    BATCH_CONFIRM_RECEIPT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                    claim_id,
                    BATCH_LEASE_SECONDS,
                )
                .await?;
                last_renew = Instant::now();
            }
        }
        let response = json!({
            "total": request.receipt_ids.len(),
            "succeeded": succeeded,
            "failed": failed,
        });

        let mut finalize_tx = match self.uow.begin_batch().await {
            Ok(tx) => tx,
            Err(err) => {
                release_batch_placeholder(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    BATCH_CONFIRM_RECEIPT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                return Err(err);
            }
        };
        let finalize = async {
            let saved = self
                .platform
                .save_idempotent_response_owned(
                    &mut *finalize_tx,
                    actor,
                    BATCH_CONFIRM_RECEIPT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                    claim_id,
                    200,
                    &response,
                )
                .await?;
            if saved == 0 {
                return Err(lease_lost_error());
            }
            let audit = batch_audit_entry(
                session,
                request.request_id.as_deref(),
                "receipt.batch_confirm",
                "paper_receipt",
                &request.idempotency_key,
                request.receipt_ids.len(),
                succeeded.len(),
                failed.len(),
                failed_items,
            );
            self.platform
                .append_audit(&mut *finalize_tx, &audit)
                .await?;
            Ok::<(), AppError>(())
        }
        .await;
        match finalize {
            Ok(()) => match finalize_tx.commit().await {
                Ok(()) => Ok((false, response)),
                Err(err) => {
                    release_batch_placeholder(
                        self.uow.as_ref(),
                        self.platform.as_ref(),
                        actor,
                        BATCH_CONFIRM_RECEIPT_SCOPE,
                        &request.idempotency_key,
                        &hash,
                        claim_id,
                    )
                    .await;
                    Err(err)
                }
            },
            Err(err) => {
                if let Err(rollback_err) = finalize_tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "批量核对回单回填失败后回滚也失败");
                }
                release_batch_placeholder(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    BATCH_CONFIRM_RECEIPT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                Err(err)
            }
        }
    }

    /// 后台聚合列表（`GET /admin/paper-receipts`）。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &ListPaperReceiptsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "receipt.confirm")?;
        validate_receipt_status(request.status.as_deref())?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        // 财务四维数据范围：仓库 / 客户归属 / 下单时间；空仓库集合 fail-closed 返回空页。
        let scope = finance_scope_of(session, self.clock.now())?;
        if scope.empty_warehouses {
            return Ok(json!({
                "items": [],
                "meta": { "page": page, "page_size": page_size, "total": 0 },
            }));
        }
        let filter = PaperReceiptFilter {
            status: request.status.clone(),
            courier_id: request.courier_id,
            note_no: request.note_no.clone(),
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_placed_after: scope.months_after,
            page,
            page_size,
        };

        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self
                .finance
                .list_receipt_summaries(&mut *tx, &filter)
                .await?;
            Ok(json!({
                "items": items.iter().map(summary_json).collect::<Vec<_>>(),
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 兼容列表（`GET /paper-receipts`）：按送货单聚合的数组，无分页。
    pub async fn list_array(
        &self,
        session: Option<&SessionView>,
        status: Option<&str>,
        courier_id: Option<i64>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "receipt.confirm")?;
        validate_receipt_status(status)?;
        let scope = finance_scope_of(session, self.clock.now())?;
        if scope.empty_warehouses {
            return Ok(Value::Array(Vec::new()));
        }
        let filter = PaperReceiptFilter {
            status: status.map(str::to_owned),
            courier_id,
            note_no: None,
            scope_warehouse_ids: scope.warehouse_ids,
            scope_owner_salesperson: scope.owner_salesperson,
            scope_placed_after: scope.months_after,
            page: 1,
            page_size: 500,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, _) = self
                .finance
                .list_receipt_summaries(&mut *tx, &filter)
                .await?;
            Ok(Value::Array(
                items.iter().map(summary_json).collect::<Vec<_>>(),
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 某送货单聚合行 + 逐页明细（`GET /paper-receipts/{note_no}`）。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        note_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_finance_permission(session, "receipt.confirm")?;
        if note_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "note_no",
                "送货单号不能为空",
            )]));
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (summary, pages) = self
                .finance
                .find_receipt_detail(&mut *tx, note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 财务四维数据范围：仓库 / 客户归属 / 下单时间（近 N 月）；越权 403。
            ensure_finance_scope_with_order(
                session,
                "receipt.confirm",
                summary.warehouse_id,
                summary.customer_salesperson_id,
                summary.order_salesperson_id,
                Some(summary.order_placed_at),
                now,
            )?;
            Ok(json!({
                "summary": summary_json(&summary),
                "pages": pages.iter().map(page_json).collect::<Vec<_>>(),
            }))
        }
        .await;
        finish(tx, result).await
    }
}

/// 回单聚合行 JSON（契约 `PaperReceiptSummary`）。
#[must_use]
pub fn summary_json(summary: &PaperReceiptSummaryRecord) -> Value {
    json!({
        "note_no": summary.note_no,
        "order_no": summary.order_no,
        "courier_name": summary.courier_name,
        "signed_at": summary.signed_at,
        "expected_pages": summary.expected_pages,
        "finance_received_pages": summary.finance_received_pages,
        "returned_received_pages": summary.returned_received_pages,
        "missing": summary.missing.iter().map(missing_json).collect::<Vec<_>>(),
        "receivable_cent": summary.receivable_cent,
        "confirmed_cent": summary.confirmed_cent,
        "diff_cent": summary.diff_cent,
        "status": summary.status,
        // P1-1：待核对行 id（active 版本 pending 行），供前端批量核对直接展平使用。
        "receipt_ids": summary.receipt_ids,
    })
}

/// 回单逐页行 JSON（契约 `PaperReceiptPage`）。
#[must_use]
pub fn page_json(page: &PaperReceiptPageRecord) -> Value {
    json!({
        "receipt_id": page.receipt_id,
        "note_version_id": page.note_version_id,
        "copy_kind": page.copy_kind,
        "page_no": page.page_no,
        "status": page.status,
        "received_at": page.received_at,
        "archived_location": page.archived_location,
        "remark": page.remark,
    })
}

fn missing_json(page: &MissingReceiptPage) -> Value {
    json!({
        "copy_kind": page.copy_kind,
        "page_no": page.page_no,
    })
}

fn validate_batch_confirm(request: &BatchConfirmReceiptsRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.receipt_ids.is_empty() {
        errors.push(FieldError::new("receipt_ids", "请选择要核对的回单"));
    }
    if request.receipt_ids.len() > MAX_BATCH_CONFIRM_RECEIPTS {
        errors.push(FieldError::new(
            "receipt_ids",
            format!("一次最多核对 {MAX_BATCH_CONFIRM_RECEIPTS} 条回单"),
        ));
    }
    if request.receipt_ids.iter().any(|id| *id <= 0) {
        errors.push(FieldError::new("receipt_ids", "回单 id 必须为正数"));
    }
    let mut seen = HashSet::with_capacity(request.receipt_ids.len());
    if request
        .receipt_ids
        .iter()
        .any(|receipt_id| !seen.insert(*receipt_id))
    {
        errors.push(FieldError::new("receipt_ids", "同一批回单 id 不能重复"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "批量核对回单必须携带幂等键",
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_receive(request: &ReceiveReceiptRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.receipt_id <= 0 {
        errors.push(FieldError::new("receipt_id", "回单 id 必须为正数"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "登记回单必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_receipt_status(status: Option<&str>) -> Result<(), AppError> {
    if let Some(status) = status {
        if !matches!(status, "pending" | "partial" | "received" | "missing") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "回单状态只能是 pending / partial / received / missing",
            )]));
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::{BatchConfirmReceiptsRequest, MAX_BATCH_CONFIRM_RECEIPTS, validate_batch_confirm};

    #[test]
    fn batch_confirm_requires_ids_limit_and_idempotency_key() {
        let ok = BatchConfirmReceiptsRequest {
            receipt_ids: vec![1, 2],
            archived_location: Some("A-1".to_owned()),
            remark: None,
            idempotency_key: "batch-1".to_owned(),
            request_id: None,
        };
        assert!(validate_batch_confirm(&ok).is_ok());

        let mut too_many = ok.clone();
        too_many.receipt_ids = (1..=(MAX_BATCH_CONFIRM_RECEIPTS as i64 + 1)).collect();
        let err = validate_batch_confirm(&too_many).unwrap_err();
        assert!(
            err.field_errors()
                .unwrap()
                .iter()
                .any(|f| f.field == "receipt_ids")
        );

        let empty = BatchConfirmReceiptsRequest {
            receipt_ids: Vec::new(),
            archived_location: None,
            remark: None,
            idempotency_key: "batch-1".to_owned(),
            request_id: None,
        };
        assert!(validate_batch_confirm(&empty).is_err());

        let missing_key = BatchConfirmReceiptsRequest {
            receipt_ids: vec![1],
            archived_location: None,
            remark: None,
            idempotency_key: " ".to_owned(),
            request_id: None,
        };
        let err = validate_batch_confirm(&missing_key).unwrap_err();
        assert!(
            err.field_errors()
                .unwrap()
                .iter()
                .any(|f| f.field == "Idempotency-Key")
        );
    }
}

async fn finish<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "回单用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
