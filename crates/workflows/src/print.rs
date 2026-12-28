//! 打印任务用例（M3-04，PJ1–PJ5）。
//!
//! 规则（M3 §3.2.2 / §6.2 M3-04）：
//! - 建任务：版本必须 `active`，订单不能已取消/关闭；同版本仅一个 `pending`
//!   （`ux_print_jobs_inflight` 兜底，冲突返回 409 `PRINT_JOB_INFLIGHT`）；
//! - 补打：新任务 `is_reprint=true`、必填原因、`attempt_no` 递增，**不升版次**；
//! - 确认出纸：唯一成功迁移 `pending → printed`；同事务把 `pending_print` 的订单推进到
//!   `pending_outbound`（PJ2），不扣库存、不收款、不签收；
//! - 失败：`pending → failed`，订单停留 `pending_print`（PJ3）；
//! - 批量：按 `order_nos` 逐单独立事务建任务，已打印跳过，单项失败单列，互不影响。
//!
//! 锁序（AGENTS.md R3）：建任务 = 订单（`FOR UPDATE`）→ 送货单/版本 → 打印任务；
//! 确认 = 打印任务条件更新 → 版本读（不加锁）→ 订单条件更新。
//!
//! 授权（评审 D）：所有入口先判 `print.execute`（不取资源、不加锁），
//! 再按订单事实做仓库/归属/时间四维范围判定；未授权请求因此拿不到 404/403 枚举差异。
//!
//! 幂等（R7）：`print.create` / `print.confirm` / `print.fail` / `print.batch`
//! 请求级幂等键按操作者隔离；单据级兜底是 `ux_print_jobs_inflight`。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AuditEntry, AuditResult, DocumentFacade, FinanceLiteFacade, IdempotencyOutcome,
    NewDeliveryNote, NewPrintJob, PlatformFacade, PrintJobFilter, PrintJobRecord, SessionView,
    TradeFacade,
};
use chrono::{Months, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::delivery_note::{DELIVERY_NOTE_PREFIX, build_snapshot};
use crate::order::{ensure_print_permission, ensure_staff_scope, order_is_fully_refunded};

/// 幂等作用域（与契约一致）。
pub const CREATE_JOB_SCOPE: &str = "print.create";
/// 幂等作用域（与契约一致）。
pub const CONFIRM_JOB_SCOPE: &str = "print.confirm";
/// 幂等作用域（与契约一致）。
pub const FAIL_JOB_SCOPE: &str = "print.fail";
/// 幂等作用域（与契约一致）。
pub const BATCH_JOB_SCOPE: &str = "print.batch";

/// 建打印任务请求（`POST /delivery-notes/{note_no}/print-jobs`）。
#[derive(Debug, Clone)]
pub struct CreatePrintJobRequest {
    pub note_no: String,
    pub pages: i32,
    pub is_reprint: bool,
    pub reprint_reason: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 确认出纸请求（`POST /print-jobs/{job_id}/confirm`）。
#[derive(Debug, Clone)]
pub struct ConfirmPrintJobRequest {
    pub job_id: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 登记打印失败请求（`POST /print-jobs/{job_id}/fail`）。
#[derive(Debug, Clone)]
pub struct FailPrintJobRequest {
    pub job_id: i64,
    pub reason: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 批量打印请求（`POST /print-jobs/batch`）。
#[derive(Debug, Clone)]
pub struct BatchPrintRequest {
    pub order_nos: Vec<String>,
    pub skip_printed: bool,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 打印队列请求（`GET /admin/print-jobs`）。
#[derive(Debug, Clone)]
pub struct ListPrintJobsRequest {
    pub status: Option<String>,
    pub warehouse_id: Option<i64>,
    pub is_reprint: Option<bool>,
    pub page: i64,
    pub page_size: i64,
}

/// 用例结果：`replayed` 表示同键重放，`created` 决定 201/200。
#[derive(Debug, Clone)]
pub struct PrintJobResult {
    pub replayed: bool,
    pub created: bool,
    pub response: Value,
}

/// 打印用例。
#[derive(Clone)]
pub struct PrintWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    documents: Arc<DocumentFacade>,
    finance: Arc<FinanceLiteFacade>,
}

impl PrintWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        documents: Arc<DocumentFacade>,
        finance: Arc<FinanceLiteFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            documents,
            finance,
        }
    }

    /// 建打印任务（首次或补打，U72/U88/U90/U112/U116）。
    pub async fn create_job(
        &self,
        session: Option<&SessionView>,
        request: &CreatePrintJobRequest,
    ) -> Result<PrintJobResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_create(request)?;
        ensure_print_permission(session)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            let hash = quote_version_hash(&json!({
                "note_no": request.note_no,
                "pages": request.pages,
                "is_reprint": request.is_reprint,
                "reprint_reason": request.reprint_reason,
            }));
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    CREATE_JOB_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PrintJobResult {
                        replayed: true,
                        created: false,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // P0-2：先按单号定位订单并持锁，再读版本/插任务（锁序 订单 → 版本 → 打印任务）。
            let order_no = self
                .documents
                .find_note_order_no(&mut *tx, &request.note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            // 已取消/关闭或已全额退款的订单不再出纸；补打允许订单已出库及以后（PJ5）。
            if matches!(order.status.as_str(), "cancelled" | "closed")
                || order_is_fully_refunded(&order)
            {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            // 订单锁已持有：此时读到的 active 版本与并发升版互斥。
            let note = self
                .documents
                .find_note(&mut *tx, &request.note_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let version = note
                .active_version()
                .ok_or_else(AppError::note_version_void)?
                .clone();
            if request.pages > version.page_total {
                return Err(AppError::Validation(vec![FieldError::new(
                    "pages",
                    format!("页数不能超过本版页数 {}", version.page_total),
                )]));
            }

            // 服务端自证补打：版本已确认出纸时，再次建任务一定是补打，
            // 客户端传 `is_reprint=false` 不能伪装成首次打印，且必须给原因。
            let forced_reprint = version.print_count > 0 && !request.is_reprint;
            let is_reprint = request.is_reprint || forced_reprint;
            if is_reprint && request.reprint_reason.as_deref().is_none_or(str::is_empty) {
                return Err(AppError::Validation(vec![FieldError::new(
                    "reprint_reason",
                    "该版本已确认出纸，再次创建任务必须按补打填写原因",
                )]));
            }

            let job = self
                .documents
                .create_job(
                    &mut *tx,
                    &NewPrintJob {
                        note_version_id: version.version_id,
                        pages: request.pages,
                        is_reprint,
                        reprint_reason: request.reprint_reason.clone(),
                    },
                )
                .await?;

            if forced_reprint {
                let mut audit =
                    AuditEntry::ok("print.job.reprint_forced", "print_job", Some(job.job_id));
                audit.actor_user_id = Some(session.session.user_id);
                audit.actor_identity = Some(format!(
                    "{}:{}",
                    session.session.identity_kind.as_str(),
                    session.session.identity_code
                ));
                audit.after_data = Some(json!({
                    "note_no": job.note_no,
                    "version_no": version.version_no,
                    "print_count": version.print_count,
                    "client_is_reprint": request.is_reprint,
                    "attempt_no": job.attempt_no,
                }));
                audit.result = AuditResult::Ok;
                audit.request_id = request.request_id.clone();
                self.platform.append_audit(&mut *tx, &audit).await?;
            }
            let response = job_json(&job);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    CREATE_JOB_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(PrintJobResult {
                replayed: false,
                created: true,
                response,
            })
        }
        .await;

        finish(tx, result).await
    }

    /// 人工确认出纸（PJ2）：`pending → printed`，同事务推进订单到 `pending_outbound`。
    pub async fn confirm(
        &self,
        session: Option<&SessionView>,
        request: &ConfirmPrintJobRequest,
    ) -> Result<PrintJobResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if request.job_id <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "job_id",
                "打印任务 id 必须为正数",
            )]));
        }
        if request.idempotency_key.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "Idempotency-Key",
                "确认出纸必须携带幂等键",
            )]));
        }
        // 评审 D：先判权限，再取任务与订单（不加锁）。
        ensure_print_permission(session)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            let hash = quote_version_hash(&json!({"job_id": request.job_id}));
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    CONFIRM_JOB_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PrintJobResult {
                        replayed: true,
                        created: false,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let pending = self
                .documents
                .find_job(&mut *tx, request.job_id)
                .await?
                .ok_or(AppError::NotFound)?;
            // 高风险修正：锁序与取消/关单同向——订单（FOR UPDATE）→ 打印任务条件更新。
            // 订单锁拿到后再确认任务，M3-09 接入「取消作废待打任务」时不会形成环。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &pending.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;
            // M4-04 B2：已终态/已全额退款的订单不得再确认出纸（U138）。
            if matches!(order.status.as_str(), "cancelled" | "closed")
                || order_is_fully_refunded(&order)
            {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            let job = self
                .documents
                .confirm_job(&mut *tx, request.job_id, session.session.user_id.get(), now)
                .await?;

            // PJ2（M3-10）：确认出纸同事务按 active 版本页数幂等生成回单应交行
            // （财务联 + 回单联，客户联不计应交；补打不增加应交页数）。
            self.finance
                .generate_receipts(&mut *tx, job.note_version_id, job.page_total)
                .await?;

            // PJ2：只有订单还在待打印才推进；已推进（并发/补打确认）时保持原状。
            if order.status == "pending_print" {
                let affected = self
                    .trade
                    .mark_printed(
                        &mut *tx,
                        order.order_id,
                        Some(session.session.user_id),
                        request.request_id.as_deref(),
                    )
                    .await?;
                if affected == 0 {
                    return Err(AppError::StateConflict {
                        current_status: order.status.clone(),
                        allowed_actions: allowed_actions_for(&order.status),
                    });
                }
            }

            let response = job_json(&job);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    CONFIRM_JOB_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PrintJobResult {
                replayed: false,
                created: false,
                response,
            })
        }
        .await;

        finish(tx, result).await
    }

    /// 登记打印失败/卡纸（PJ3）：不推进订单，原因落审计（`print_jobs` 无原因列，
    /// DDL 已在 M3-00 冻结，作废原因统一记在版本表，失败原因记审计）。
    pub async fn fail(
        &self,
        session: Option<&SessionView>,
        request: &FailPrintJobRequest,
    ) -> Result<PrintJobResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_fail(request)?;
        ensure_print_permission(session)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            let hash = quote_version_hash(&json!({
                "job_id": request.job_id,
                "reason": request.reason,
            }));
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    FAIL_JOB_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(PrintJobResult {
                        replayed: true,
                        created: false,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let pending = self
                .documents
                .find_job(&mut *tx, request.job_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .find_order_detail(&mut *tx, &pending.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            let job = self.documents.fail_job(&mut *tx, request.job_id).await?;
            let mut audit = AuditEntry::ok("print.job.failed", "print_job", Some(job.job_id));
            audit.actor_user_id = Some(session.session.user_id);
            audit.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            audit.before_data = Some(json!({"status": pending.status}));
            audit.after_data = Some(json!({
                "status": job.status,
                "reason": request.reason,
                "note_no": job.note_no,
                "attempt_no": job.attempt_no,
            }));
            audit.result = AuditResult::Ok;
            audit.request_id = request.request_id.clone();
            self.platform.append_audit(&mut *tx, &audit).await?;

            let response = job_json(&job);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    FAIL_JOB_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PrintJobResult {
                replayed: false,
                created: false,
                response,
            })
        }
        .await;

        finish(tx, result).await
    }

    /// 批量打印（缺口 #4）：逐单独立事务，单项失败不影响其他项；已打印跳过。
    ///
    /// **幂等前置（P0-1）**：先占位（同键改参 409、同键同参回放首次响应）再执行任何
    /// `batch_one`；占位失败时没有任何任务副作用。占位事务一直持有到批量结束，
    /// 并发同键请求在唯一索引上排队，后到者读到重放响应。
    pub async fn batch(
        &self,
        session: Option<&SessionView>,
        request: &BatchPrintRequest,
    ) -> Result<PrintJobResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_batch(request)?;
        ensure_print_permission(session)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let actor = session.session.identity_id;

        // 占位事务：与单笔建任务同一顺序（先 claim，再做事）。
        let mut tx = self.uow.begin().await?;
        let hash = quote_version_hash(&json!({
            "order_nos": request.order_nos,
            "skip_printed": request.skip_printed,
        }));
        match self
            .platform
            .claim_idempotency(
                &mut *tx,
                actor,
                BATCH_JOB_SCOPE,
                &request.idempotency_key,
                &hash,
            )
            .await?
        {
            IdempotencyOutcome::Replay { response_body, .. } => {
                tx.commit().await?;
                return Ok(PrintJobResult {
                    replayed: true,
                    created: false,
                    response: response_body,
                });
            }
            IdempotencyOutcome::Conflict => {
                tx.rollback().await?;
                return Err(AppError::IdempotencyKeyReused);
            }
            IdempotencyOutcome::Proceed => {}
        }

        let mut results = Vec::with_capacity(request.order_nos.len());
        for order_no in &request.order_nos {
            results.push(
                self.batch_one(session, order_no, request.skip_printed, now, business_date)
                    .await,
            );
        }
        let response = json!({ "results": results });

        // 回填首次响应（与占位同一事务）；失败则回滚，连占位一起撤销。
        let saved = self
            .platform
            .save_idempotent_response(
                &mut *tx,
                actor,
                BATCH_JOB_SCOPE,
                &request.idempotency_key,
                200,
                &response,
            )
            .await;
        if let Err(err) = saved {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "批量打印回填幂等响应失败后回滚也失败");
            }
            return Err(err);
        }
        tx.commit().await?;
        Ok(PrintJobResult {
            replayed: false,
            created: false,
            response,
        })
    }

    /// 打印队列（后台清单）：授权 + 数据范围 + 分页。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &ListPrintJobsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_print_permission(session)?;
        let (page, page_size) =
            b2b_core::pagination::normalize_page(request.page, request.page_size);
        let data = &session.group.data;
        let placed_after = match data.months_limit {
            Some(months) => {
                let limit = u32::try_from(months).unwrap_or(u32::MAX);
                self.clock.now().checked_sub_months(Months::new(limit))
            }
            None => None,
        };
        let scope_warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
        // fail-closed：受限但仓库集合为空时直接返回空页，不下发条件放宽的查询。
        if scope_warehouse_ids
            .as_ref()
            .is_some_and(|ids| ids.is_empty())
        {
            return Ok(json!({
                "items": [],
                "meta": {"page": page, "page_size": page_size, "total": 0},
            }));
        }
        let filter = PrintJobFilter {
            status: request.status.clone(),
            warehouse_id: request.warehouse_id,
            is_reprint: request.is_reprint,
            scope_warehouse_ids,
            scope_owner_salesperson: data
                .customer_owner_filter(session.session.identity_id)
                .map(b2b_core::IdentityId::get),
            scope_placed_after: placed_after,
            page,
            page_size,
        };

        let mut tx = self.uow.begin().await?;
        let (jobs, total) = self.documents.list_jobs(&mut *tx, &filter).await?;
        tx.commit().await?;
        Ok(json!({
            "items": jobs.iter().map(job_json).collect::<Vec<_>>(),
            "meta": {"page": page, "page_size": page_size, "total": total},
        }))
    }

    /// 批量中的一单：独立事务，失败只影响本项。
    async fn batch_one(
        &self,
        session: &SessionView,
        order_no: &str,
        skip_printed: bool,
        now: chrono::DateTime<Utc>,
        business_date: chrono::NaiveDate,
    ) -> Value {
        let mut tx = match self.uow.begin().await {
            Ok(tx) => tx,
            Err(err) => return batch_error(order_no, &err),
        };
        let result = async {
            // 锁序：订单 → 送货单/版本 → 打印任务；批量与单笔建任务同序。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "print.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;
            if matches!(order.status.as_str(), "cancelled" | "closed")
                || order_is_fully_refunded(&order)
            {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            let (note_no, version) = match self
                .documents
                .find_note_by_order(&mut *tx, order_no)
                .await?
            {
                Some(note) => {
                    let version = note
                        .active_version()
                        .ok_or_else(AppError::note_version_void)?
                        .clone();
                    (note.note_no, version)
                }
                None => {
                    // 批量首次打印：与单笔建单同一前置（订单已锁，订单须待打印）。
                    if order.status != "pending_print" {
                        return Err(AppError::StateConflict {
                            current_status: order.status.clone(),
                            allowed_actions: allowed_actions_for(&order.status),
                        });
                    }
                    let detail = self
                        .trade
                        .find_order_detail(&mut *tx, order_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    let context = self
                        .documents
                        .print_context(&mut *tx, order.warehouse_id)
                        .await?;
                    let snapshot = build_snapshot(&detail, &context);
                    let note_no = self
                        .platform
                        .next_document_no(&mut *tx, DELIVERY_NOTE_PREFIX, business_date)
                        .await?;
                    let (record, _created) = self
                        .documents
                        .ensure_note(
                            &mut *tx,
                            &NewDeliveryNote {
                                order_id: order.order_id,
                                order_no: order.order_no.clone(),
                                note_no,
                                snapshot,
                            },
                        )
                        .await?;
                    let version = record
                        .active_version()
                        .ok_or_else(AppError::note_version_void)?
                        .clone();
                    (record.note_no, version)
                }
            };

            if skip_printed && version.print_count > 0 {
                return Ok(json!({
                    "order_no": order_no,
                    "note_no": note_no,
                    "job_id": Value::Null,
                    "skipped": true,
                    "error": Value::Null,
                }));
            }

            // 服务端自证补打：已确认出纸的版本再次建任务必为补打，批量没有原因入参，
            // 由服务端写明确原因并落审计（不允许伪装成首次打印）。
            let forced_reprint = version.print_count > 0;
            let reprint_reason = forced_reprint
                .then(|| format!("批量补打：版本 v{} 已确认出纸", version.version_no));
            match self
                .documents
                .create_job(
                    &mut *tx,
                    &NewPrintJob {
                        note_version_id: version.version_id,
                        pages: version.page_total,
                        is_reprint: forced_reprint,
                        reprint_reason: reprint_reason.clone(),
                    },
                )
                .await
            {
                Ok(job) => {
                    if forced_reprint {
                        let mut audit = AuditEntry::ok(
                            "print.job.reprint_forced",
                            "print_job",
                            Some(job.job_id),
                        );
                        audit.actor_user_id = Some(session.session.user_id);
                        audit.actor_identity = Some(format!(
                            "{}:{}",
                            session.session.identity_kind.as_str(),
                            session.session.identity_code
                        ));
                        audit.after_data = Some(json!({
                            "note_no": job.note_no,
                            "version_no": version.version_no,
                            "print_count": version.print_count,
                            "batch": true,
                            "attempt_no": job.attempt_no,
                        }));
                        audit.result = AuditResult::Ok;
                        self.platform.append_audit(&mut *tx, &audit).await?;
                    }
                    Ok(json!({
                        "order_no": order_no,
                        "note_no": note_no,
                        "job_id": job.job_id,
                        "skipped": false,
                        "error": Value::Null,
                    }))
                }
                // 已有进行中任务：批量口径是「跳过」而不是失败（契约 `skipped`）。
                Err(AppError::PrintJobInflight { .. }) => Ok(json!({
                    "order_no": order_no,
                    "note_no": note_no,
                    "job_id": Value::Null,
                    "skipped": true,
                    "error": Value::Null,
                })),
                Err(err) => Err(err),
            }
        }
        .await;

        match result {
            Ok(value) => {
                if let Err(err) = tx.commit().await {
                    return batch_error(order_no, &err);
                }
                value
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, order_no, "批量打印单项失败后回滚也失败");
                }
                batch_error(order_no, &err)
            }
        }
    }

    /// 打印设置（`GET /admin/print-settings`）：全店只读，权限 `print.execute`。
    pub async fn get_settings(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_print_permission(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let settings = self.documents.find_print_settings(&mut *tx).await?;
            Ok(print_settings_json(&settings))
        }
        .await;
        finish_value(tx, result).await
    }

    /// 保存打印设置（`PUT /admin/print-settings`）：下一次打印生效，不影响已打印版本。
    pub async fn update_settings(
        &self,
        session: Option<&SessionView>,
        request: &UpdatePrintSettingsRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_print_permission(session)?;
        validate_settings(request)?;
        let shop_name = request.shop_name.trim();
        let shop_phone = request.shop_phone.trim();
        let footer_note = request.footer_note.trim();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let current = self.documents.find_print_settings(&mut *tx).await?;
            // 连续保存同值：不改库、不写 `print.settings.updated` 审计（无变化不写）。
            if current.shop_name.as_str() == shop_name
                && current.shop_phone.as_str() == shop_phone
                && current.lines_per_page == request.lines_per_page
                && current.margin_mm == request.margin_mm
                && current.footer_note.as_str() == footer_note
            {
                return Ok(print_settings_json(&current));
            }
            let settings = self
                .documents
                .update_print_settings(
                    &mut *tx,
                    shop_name,
                    shop_phone,
                    request.lines_per_page,
                    request.margin_mm,
                    footer_note,
                )
                .await?;
            let mut audit = AuditEntry::ok("print.settings.updated", "print_settings", Some(1));
            audit.actor_user_id = Some(session.session.user_id);
            audit.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            audit.after_data = Some(print_settings_json(&settings));
            audit.result = AuditResult::Ok;
            audit.request_id = request.request_id.clone();
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(print_settings_json(&settings))
        }
        .await;
        finish_value(tx, result).await
    }

    /// 版式校准样张（`POST /admin/print-settings/test`）：不落任何单据，不推进订单。
    pub async fn test_print(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_print_permission(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let settings = self.documents.find_print_settings(&mut *tx).await?;
            Ok(sample_print_view(&settings, self.clock.now()))
        }
        .await;
        finish_value(tx, result).await
    }
}

/// 保存打印设置请求（`PUT /admin/print-settings`）。
#[derive(Debug, Clone)]
pub struct UpdatePrintSettingsRequest {
    pub shop_name: String,
    pub shop_phone: String,
    pub lines_per_page: i32,
    pub margin_mm: i32,
    pub footer_note: String,
    pub request_id: Option<String>,
}

async fn finish_value<T>(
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
                warn!(error = %rollback_err, "打印设置用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

fn print_settings_json(settings: &b2b_modules::PrintSettingsRecord) -> Value {
    json!({
        "shop_name": settings.shop_name,
        "shop_phone": settings.shop_phone,
        "lines_per_page": settings.lines_per_page,
        "margin_mm": settings.margin_mm,
        "footer_note": settings.footer_note,
        "paper_size": "A4",
    })
}

fn validate_settings(request: &UpdatePrintSettingsRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.shop_name.trim().is_empty() {
        errors.push(FieldError::new("shop_name", "抬头名称不能为空"));
    }
    if request.shop_phone.trim().is_empty() {
        errors.push(FieldError::new("shop_phone", "联系电话不能为空"));
    }
    if !(1..=40).contains(&request.lines_per_page) {
        errors.push(FieldError::new(
            "lines_per_page",
            "单页明细行数必须在 1 到 40 之间",
        ));
    }
    if !(0..=30).contains(&request.margin_mm) {
        errors.push(FieldError::new(
            "margin_mm",
            "页边距必须在 0 到 30 毫米之间",
        ));
    }
    if request.footer_note.chars().count() > 200 {
        errors.push(FieldError::new("footer_note", "页脚说明不得超过 200 字"));
    }
    finish_validation(errors)
}

fn sample_print_view(
    settings: &b2b_modules::PrintSettingsRecord,
    now: chrono::DateTime<Utc>,
) -> Value {
    let lines = (1..=3)
        .map(|index| {
            json!({
                "product_name": format!("版式校准样张商品 {index}"),
                "spec_text": "500ml×12",
                "packing_text": "12瓶/箱",
                "unit_name": "箱",
                "qty": 1,
                "unit_price_cent": 4800,
                "line_amount_cent": 4800,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "note_no": "SH-TEST",
        "order_no": "",
        "outbound_no": Value::Null,
        "version_no": 0,
        "copies": [
            {"copy_kind": "finance", "label": "财务联"},
            {"copy_kind": "returned", "label": "回单联"},
            {"copy_kind": "customer", "label": "客户联"},
        ],
        "page_no": 1,
        "page_total": 1,
        "lines_per_page": settings.lines_per_page,
        "printed": false,
        "shop_name": settings.shop_name,
        "shop_phone": settings.shop_phone,
        "warehouse_name": "版式校准样张",
        "customer_company": "版式校准（不绑定订单）",
        "receiver": "—",
        "receiver_phone": "—",
        "receiver_address": "—",
        "printed_at": now,
        "lines": lines,
        "goods_amount_cent": 14400,
        "discount_cent": 0,
        "payable_cent": 14400,
        "paid_cent": 0,
        "receivable_cent": 14400,
        "payment_method": "cod",
        "continuation_note": "续页，不单独收款",
    })
}

/// 统一的提交/回滚收尾。
async fn finish(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<PrintJobResult, AppError>,
) -> Result<PrintJobResult, AppError> {
    match result {
        Ok(outcome) => {
            tx.commit().await?;
            Ok(outcome)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "打印用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 契约 `PrintJob`（作废原因只在版本表，任务不重复承载）。
fn job_json(job: &PrintJobRecord) -> Value {
    json!({
        "job_id": job.job_id,
        "note_no": job.note_no,
        "order_no": job.order_no,
        "note_version_id": job.note_version_id,
        "status": job.status,
        "pages": job.pages,
        "attempt_no": job.attempt_no,
        "is_reprint": job.is_reprint,
        "reprint_reason": job.reprint_reason,
        "created_at": job.created_at,
        "printed_at": job.printed_at,
    })
}

fn batch_error(order_no: &str, err: &AppError) -> Value {
    json!({
        "order_no": order_no,
        "note_no": Value::Null,
        "job_id": Value::Null,
        "skipped": false,
        "error": err.code(),
    })
}

fn validate_create(request: &CreatePrintJobRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.note_no.trim().is_empty() {
        errors.push(FieldError::new("note_no", "送货单号不能为空"));
    }
    if request.pages < 1 {
        errors.push(FieldError::new("pages", "页数必须大于 0"));
    }
    if request.is_reprint {
        match request.reprint_reason.as_deref() {
            Some(reason) if !reason.trim().is_empty() => {
                if reason.chars().count() > 200 {
                    errors.push(FieldError::new("reprint_reason", "补打原因不得超过 200 字"));
                }
            }
            _ => errors.push(FieldError::new("reprint_reason", "补打必须填写原因")),
        }
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "创建打印任务必须携带幂等键",
        ));
    }
    finish_validation(errors)
}

fn validate_fail(request: &FailPrintJobRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.job_id <= 0 {
        errors.push(FieldError::new("job_id", "打印任务 id 必须为正数"));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "失败原因不能为空"));
    }
    if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "失败原因不得超过 200 字"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "登记打印失败必须携带幂等键",
        ));
    }
    finish_validation(errors)
}

fn validate_batch(request: &BatchPrintRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.order_nos.is_empty() {
        errors.push(FieldError::new("order_nos", "请选择要打印的订单"));
    }
    if request.order_nos.len() > 50 {
        errors.push(FieldError::new("order_nos", "一次最多打印 50 单"));
    }
    if request.order_nos.iter().any(|no| no.trim().is_empty()) {
        errors.push(FieldError::new("order_nos", "订单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "批量打印必须携带幂等键"));
    }
    finish_validation(errors)
}

fn finish_validation(errors: Vec<FieldError>) -> Result<(), AppError> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}
