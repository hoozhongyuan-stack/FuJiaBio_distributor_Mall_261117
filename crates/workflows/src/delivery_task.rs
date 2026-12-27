//! 配送任务生命周期用例（M3-05，D1–D6/D8）。
//!
//! 规则（M3 §3.3.1 / §6.2 M3-05）：
//! - 发布（D2）与撤销（D3）只由后台 `delivery.manage` 触发，均写审计；
//! - 派单（D5）校验「配送员在用 + 绑定身份启用」，不可用返回 422 `COURIER_UNAVAILABLE`；
//! - 抢单（D4）只允许当前激活身份为 `courier` 且配送员在用，首个成功者生效；
//!   同一配送员重复抢同一任务返回 200 首次结果（U120），不对抗式报 409；
//! - 开始配送（D6）只允许当前责任人，非责任人 403 且不返回任务摘要（U99）；
//! - 大厅 `scope=pool` 与 `scope=mine` 分别只查「待抢单」与「本人任务」，互不串；
//!   大厅额外校验配送身份启用（T-11 / U100），行内按 C17 展示完整收件资料，
//!   但不含成本、提成与预估配送费（费用字段只在后台且 `cost.view` 双条件时输出）。
//!
//! 锁序（AGENTS.md R3）：订单（`FOR UPDATE`）→ 配送任务（`FOR UPDATE` / 条件更新）
//! → 订单状态条件更新。托盘/转单表只在同一语句内处理 pending 行，不另起锁序。
//!
//! 幂等（R7）：`task.publish` / `task.unpublish` / `task.assign` / `task.grab` /
//! `task.start` 按操作者隔离；同键同参重放首次响应，同键不同参 409。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone, TransactionHandle};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AuditEntry, AuditResult, BATCH_LEASE_SECONDS, BATCH_RENEW_INTERVAL_SECONDS, CourierRecord,
    DeliveryFacade, DeliveryTaskFilter, DeliveryTaskRecord, DocumentFacade, FinanceLiteFacade,
    IdempotencyOutcome, IdentityKind, NewOutboxEvent, PlatformFacade, SessionView, SignFacade,
    TradeFacade, TwoPhaseClaimOutcome, task_allowed_actions_for, weight_as_f64,
};
use chrono::{Months, NaiveDate, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::batch::{
    batch_audit_entry, batch_failure_reason, is_server_failure, lease_lost_error,
    release_batch_placeholder, renew_batch_placeholder_or_fail,
};
use crate::order::ensure_staff_scope;

/// 发布抢单幂等作用域（与契约一致）。
pub const PUBLISH_TASK_SCOPE: &str = "task.publish";
/// 撤销发布幂等作用域（与契约一致；契约新增端点同步登记）。
pub const UNPUBLISH_TASK_SCOPE: &str = "task.unpublish";
/// 后台派单幂等作用域（与契约一致）。
pub const ASSIGN_TASK_SCOPE: &str = "task.assign";
/// 抢单幂等作用域（与契约一致）。
pub const GRAB_TASK_SCOPE: &str = "task.grab";
/// 开始配送幂等作用域（与契约一致）。
pub const START_TASK_SCOPE: &str = "task.start";
/// 批量派单幂等作用域（S15）。
pub const BATCH_ASSIGN_TASK_SCOPE: &str = "delivery.task.batch_assign";
/// 批量派单单次上限。
pub const MAX_BATCH_ASSIGN_TASKS: usize = 200;

/// 批量派单请求（`POST /admin/delivery-tasks/batch-assign`）。
#[derive(Debug, Clone)]
pub struct BatchAssignRequest {
    pub task_nos: Vec<String>,
    pub courier_id: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 只带任务号的动作请求（发布/开始）。
#[derive(Debug, Clone)]
pub struct TaskActionRequest {
    pub task_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 撤销发布请求（D3，必填原因）。
#[derive(Debug, Clone)]
pub struct UnpublishTaskRequest {
    pub task_no: String,
    pub reason: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 后台派单请求（D5）。
#[derive(Debug, Clone)]
pub struct AssignTaskRequest {
    pub task_no: String,
    pub courier_id: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 大厅 / 我的配送请求（`GET /delivery-tasks`）。
#[derive(Debug, Clone)]
pub struct TaskListRequest {
    /// `pool`（待抢单）或 `mine`（本人任务）。
    pub scope: String,
    pub status: Option<String>,
    /// 仅异常任务（`abnormal_reason` 非空且未终态），与后台同口径。
    pub abnormal_only: bool,
    pub page: i64,
    pub page_size: i64,
}

/// 后台任务列表请求（`GET /admin/delivery-tasks`）。
#[derive(Debug, Clone, Default)]
pub struct AdminTaskListRequest {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub delivery_area_id: Option<i64>,
    pub cod_only: bool,
    pub abnormal_only: bool,
    pub page: i64,
    pub page_size: i64,
}

/// 任务动作结果：`replayed` 只影响审计与日志，成功码统一 200。
#[derive(Debug, Clone)]
pub struct TaskActionResult {
    pub replayed: bool,
    pub response: Value,
}

/// 配送任务用例。
#[derive(Clone)]
pub struct DeliveryTaskWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    delivery: Arc<DeliveryFacade>,
    documents: Arc<DocumentFacade>,
    signs: Arc<SignFacade>,
    finance: Arc<FinanceLiteFacade>,
}

impl DeliveryTaskWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        delivery: Arc<DeliveryFacade>,
        documents: Arc<DocumentFacade>,
        signs: Arc<SignFacade>,
        finance: Arc<FinanceLiteFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            delivery,
            documents,
            signs,
            finance,
        }
    }

    /// 发布抢单（D2）：`pending_assign → pending_grab`，订单同向推进。
    pub async fn publish(
        &self,
        session: Option<&SessionView>,
        request: &TaskActionRequest,
    ) -> Result<TaskActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_task_action(request.task_no.as_str(), &request.idempotency_key)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let hash = quote_version_hash(&json!({ "task_no": request.task_no }));
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    PUBLISH_TASK_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            let order = self
                .staff_task_order(&mut *tx, session, &request.task_no, now)
                .await?;
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if task.status != "pending_assign" {
                return Err(task_conflict(&task.status));
            }
            if order.status != "pending_assign" {
                return Err(order_conflict(&order.status));
            }
            if !self
                .delivery
                .publish(&mut *tx, &request.task_no, now)
                .await?
            {
                // 仍待分配却发布失败：只可能是存在待确认转单（D2 前置）。
                // 明确错误码 + 顶层动作集（M2）：此时发布被挡住，能推进的是派单
                // （派单会让待确认申请失效）。
                return Err(AppError::TransferNotAllowed {
                    current_status: task.status.clone(),
                    allowed_actions: vec!["assign".to_owned()],
                });
            }
            self.move_order(
                &mut *tx,
                session,
                &order,
                "pending_assign",
                "pending_grab",
                "grab_published",
                request.request_id.as_deref(),
            )
            .await?;

            let updated = self
                .delivery
                .find_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_task_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "delivery.task.published",
                &updated,
                json!({"from": task.status, "to": updated.status}),
            )
            .await?;
            let response = task_json(&updated, false, false);
            self.save_response(
                &mut *tx,
                session,
                PUBLISH_TASK_SCOPE,
                &request.idempotency_key,
                &response,
            )
            .await?;
            Ok(TaskActionResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 撤销发布（D3）：`pending_grab → pending_assign`，订单同向回退。
    pub async fn unpublish(
        &self,
        session: Option<&SessionView>,
        request: &UnpublishTaskRequest,
    ) -> Result<TaskActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_task_action(request.task_no.as_str(), &request.idempotency_key)?;
        validate_reason(&request.reason)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let hash = quote_version_hash(&json!({
                "task_no": request.task_no,
                "reason": request.reason,
            }));
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    UNPUBLISH_TASK_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            let order = self
                .staff_task_order(&mut *tx, session, &request.task_no, now)
                .await?;
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if task.status != "pending_grab" {
                return Err(task_conflict(&task.status));
            }
            if order.status != "pending_grab" {
                return Err(order_conflict(&order.status));
            }
            if !self.delivery.unpublish(&mut *tx, &request.task_no).await? {
                return Err(task_conflict(&task.status));
            }
            self.move_order(
                &mut *tx,
                session,
                &order,
                "pending_grab",
                "pending_assign",
                "grab_withdrawn",
                request.request_id.as_deref(),
            )
            .await?;

            let updated = self
                .delivery
                .find_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_task_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "delivery.task.unpublished",
                &updated,
                json!({"from": task.status, "to": updated.status, "reason": request.reason}),
            )
            .await?;
            let response = task_json(&updated, false, false);
            self.save_response(
                &mut *tx,
                session,
                UNPUBLISH_TASK_SCOPE,
                &request.idempotency_key,
                &response,
            )
            .await?;
            Ok(TaskActionResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 后台派单（D5）：`pending_assign → pending_delivery`，配送员必须可用。
    pub async fn assign(
        &self,
        session: Option<&SessionView>,
        request: &AssignTaskRequest,
    ) -> Result<TaskActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_task_action(request.task_no.as_str(), &request.idempotency_key)?;
        if request.courier_id <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "courier_id",
                "配送员 id 必须为正数",
            )]));
        }
        let now = self.clock.now();

        // 单条派单与批量内逐条共用批量短事务保护（lock_timeout=5s / statement_timeout=30s），
        // 撞锁或语句超时统一返回 503 DB_LOCK_TIMEOUT / DB_STATEMENT_TIMEOUT（带 Retry-After）。
        let mut tx = self.uow.begin_batch().await?;
        let result = async {
            let hash = quote_version_hash(&json!({
                "task_no": request.task_no,
                "courier_id": request.courier_id,
            }));
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    ASSIGN_TASK_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            // 先判配送员可用（只读、不加锁），不可用不占订单行锁。
            // 真正的 TOCTOU 防护在锁订单/任务之后的 `lock_available_courier`（M1）。
            let _courier = self
                .delivery
                .find_available_courier(&mut *tx, request.courier_id)
                .await?
                .ok_or(AppError::CourierUnavailable {
                    courier_id: request.courier_id,
                })?;

            let order = self
                .staff_task_order(&mut *tx, session, &request.task_no, now)
                .await?;
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 自然幂等短路：任务已由同一配送员派单成功，直接视为成功返回，
            // 不重复写审计/事件，也不让重试落入 409 failed[]（与回单已收货短路对齐）。
            if task.status == "pending_delivery" && task.courier_id == Some(request.courier_id) {
                let response = task_json(&task, false, false);
                self.save_response(
                    &mut *tx,
                    session,
                    ASSIGN_TASK_SCOPE,
                    &request.idempotency_key,
                    &response,
                )
                .await?;
                return Ok(TaskActionResult {
                    replayed: true,
                    response,
                });
            }
            if task.status != "pending_assign" {
                return Err(task_conflict(&task.status));
            }
            if order.status != "pending_assign" {
                return Err(order_conflict(&order.status));
            }
            // M1：锁订单与任务后，以 `FOR SHARE` 复读配送员与身份（R3：订单 → 任务 →
            // couriers → identities）。共享锁持有到提交，停用事务无法在校验后插队，
            // 消除「校验通过→被停用→仍派单」的 TOCTOU。
            let courier = self
                .delivery
                .lock_available_courier(&mut *tx, request.courier_id)
                .await?
                .ok_or(AppError::CourierUnavailable {
                    courier_id: request.courier_id,
                })?;
            if !self
                .delivery
                .assign(
                    &mut *tx,
                    &request.task_no,
                    courier.courier_id,
                    session.session.user_id,
                    now,
                )
                .await?
            {
                return Err(task_conflict(&task.status));
            }
            self.move_order(
                &mut *tx,
                session,
                &order,
                "pending_assign",
                "pending_delivery",
                "delivery_assigned",
                request.request_id.as_deref(),
            )
            .await?;

            let updated = self
                .delivery
                .find_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_task_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "delivery.task.assigned",
                &updated,
                json!({
                    "from": task.status,
                    "to": updated.status,
                    "courier_id": courier.courier_id,
                }),
            )
            .await?;
            let assigned_key = format!(
                "delivery.assigned:{}:{}:{}",
                updated.task_no, courier.courier_id, updated.version
            );
            self.enqueue_delivery_event(
                &mut *tx,
                "delivery.assigned",
                &updated,
                json!({
                    "task_id": updated.task_id,
                    "task_no": updated.task_no,
                    "order_id": updated.order_id,
                    "order_no": updated.order_no,
                    "customer_id": order.customer_id.get(),
                    "courier_id": updated.courier_id,
                    "courier_name": updated.courier_name,
                    "courier_phone": updated.courier_phone,
                    "assigned_at": now,
                }),
                &assigned_key,
            )
            .await?;
            let response = task_json(&updated, false, false);
            self.save_response(
                &mut *tx,
                session,
                ASSIGN_TASK_SCOPE,
                &request.idempotency_key,
                &response,
            )
            .await?;
            Ok(TaskActionResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 批量派单（S15）：两阶段短事务占位/回填、逐条独立事务、部分成功，整体 200。
    ///
    /// 外层占位用短事务提交后立即归还连接；每条使用独立短事务与内层幂等键，
    /// 5xx/池超时整批快速失败并释放占位；整批写 `delivery.task.batch_assign` 审计。
    pub async fn batch_assign(
        &self,
        session: Option<&SessionView>,
        request: &BatchAssignRequest,
    ) -> Result<TaskActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_batch_assign(request)?;
        let actor = session.session.identity_id;
        let hash = quote_version_hash(&json!({
            "task_nos": request.task_nos,
            "courier_id": request.courier_id,
        }));
        let mut claim_tx = self.uow.begin_batch().await?;
        let claim_id = match self
            .platform
            .claim_idempotency_two_phase(
                &mut *claim_tx,
                actor,
                BATCH_ASSIGN_TASK_SCOPE,
                &request.idempotency_key,
                &hash,
                BATCH_LEASE_SECONDS,
            )
            .await
        {
            Ok(TwoPhaseClaimOutcome::Replay { response_body, .. }) => {
                claim_tx.commit().await?;
                return Ok(TaskActionResult {
                    replayed: true,
                    response: response_body,
                });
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
                    warn!(error = %rollback_err, "批量派单占位失败后回滚也失败");
                }
                return Err(err);
            }
        };

        let mut succeeded = Vec::with_capacity(request.task_nos.len());
        let mut failed = Vec::new();
        let mut failed_items = Vec::new();
        let mut last_renew = Instant::now();
        for (index, task_no) in request.task_nos.iter().enumerate() {
            let single = AssignTaskRequest {
                task_no: task_no.clone(),
                courier_id: request.courier_id,
                // 内层键带外层请求哈希：同请求体重试可复放已提交条目，跨请求体不撞旧键。
                idempotency_key: format!("{}:{hash}:{index}", request.idempotency_key),
                request_id: request.request_id.clone(),
            };
            match self.assign(Some(session), &single).await {
                Ok(result) => {
                    succeeded.push(json!({
                        "task_no": task_no,
                        "status": result.response.get("status").cloned().unwrap_or(Value::Null),
                        "courier_id": request.courier_id,
                    }));
                }
                Err(err) => {
                    if is_server_failure(&err) {
                        release_batch_placeholder(
                            self.uow.as_ref(),
                            self.platform.as_ref(),
                            actor,
                            BATCH_ASSIGN_TASK_SCOPE,
                            &request.idempotency_key,
                            &hash,
                            claim_id,
                        )
                        .await;
                        return Err(err);
                    }
                    let code = err.code();
                    failed_items.push(json!({"task_no": task_no, "code": code}));
                    failed.push(json!({
                        "task_no": task_no,
                        "code": code,
                        "reason": batch_failure_reason(&err),
                    }));
                }
            }
            if index + 1 < request.task_nos.len()
                && last_renew.elapsed() >= Duration::from_secs(BATCH_RENEW_INTERVAL_SECONDS as u64)
            {
                renew_batch_placeholder_or_fail(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    BATCH_ASSIGN_TASK_SCOPE,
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
            "total": request.task_nos.len(),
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
                    BATCH_ASSIGN_TASK_SCOPE,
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
                    BATCH_ASSIGN_TASK_SCOPE,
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
                "delivery.task.batch_assign",
                "delivery_task",
                &request.idempotency_key,
                request.task_nos.len(),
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
                Ok(()) => Ok(TaskActionResult {
                    replayed: false,
                    response,
                }),
                Err(err) => {
                    release_batch_placeholder(
                        self.uow.as_ref(),
                        self.platform.as_ref(),
                        actor,
                        BATCH_ASSIGN_TASK_SCOPE,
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
                    warn!(error = %rollback_err, "批量派单回填失败后回滚也失败");
                }
                release_batch_placeholder(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    BATCH_ASSIGN_TASK_SCOPE,
                    &request.idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                Err(err)
            }
        }
    }

    /// 抢单（D4）：首个成功者生效；同一责任人重复抢返回 200 首次结果（U120）。
    pub async fn grab(
        &self,
        session: Option<&SessionView>,
        request: &TaskActionRequest,
    ) -> Result<TaskActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        validate_task_action(request.task_no.as_str(), &request.idempotency_key)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let hash = quote_version_hash(&json!({"task_no": request.task_no}));
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    GRAB_TASK_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            // 快速失败：仅对已分配/终态任务（pending_delivery 他人、delivering、completed、
            // cancelled）提前返回 409，避免 U107 的 99 个失败请求串行排队在「订单 → 任务」行锁上。
            // pending_assign 可能已被并发发布成 pending_grab 或已派给本人，必须回到原加锁路径
            // 在锁内重读后再判定；本人重复抢单（U120）也仍走加锁路径返回 200 首次结果。
            if let Some(snapshot) = self.delivery.find_task(&mut *tx, &request.task_no).await? {
                if grab_fast_fail(
                    snapshot.status.as_str(),
                    snapshot.courier_id,
                    courier.courier_id,
                ) {
                    tracing::debug!(
                        task_no = %request.task_no,
                        status = %snapshot.status,
                        path = "fast_fail",
                        "抢单 409 快速失败"
                    );
                    return Err(task_conflict(&snapshot.status));
                }
            }

            let order = self.lock_order_for_task(&mut *tx, &request.task_no).await?;
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;

            // U120：本人已是责任人，重复抢单返回 200 首次结果，`assigned_at` 不变。
            if task.status == "pending_delivery" && task.courier_id == Some(courier.courier_id) {
                let response = task_json(&task, false, false);
                self.save_response(
                    &mut *tx,
                    session,
                    GRAB_TASK_SCOPE,
                    &request.idempotency_key,
                    &response,
                )
                .await?;
                return Ok(TaskActionResult {
                    replayed: true,
                    response,
                });
            }
            if task.status != "pending_grab" {
                tracing::debug!(
                    task_no = %request.task_no,
                    status = %task.status,
                    path = "slow_path",
                    "抢单 409 锁内判定"
                );
                return Err(task_conflict(&task.status));
            }
            if order.status != "pending_grab" && order.status != "pending_assign" {
                return Err(order_conflict(&order.status));
            }
            if !self
                .delivery
                .grab(
                    &mut *tx,
                    &request.task_no,
                    courier.courier_id,
                    session.session.user_id,
                    now,
                )
                .await?
            {
                return Err(task_conflict(&task.status));
            }
            self.move_order(
                &mut *tx,
                session,
                &order,
                order.status.as_str(),
                "pending_delivery",
                "delivery_assigned",
                request.request_id.as_deref(),
            )
            .await?;

            let updated = self
                .delivery
                .find_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_task_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "delivery.task.grabbed",
                &updated,
                json!({
                    "from": task.status,
                    "to": updated.status,
                    "courier_id": courier.courier_id,
                }),
            )
            .await?;
            let assigned_key = format!(
                "delivery.assigned:{}:{}:{}",
                updated.task_no, courier.courier_id, updated.version
            );
            self.enqueue_delivery_event(
                &mut *tx,
                "delivery.assigned",
                &updated,
                json!({
                    "task_id": updated.task_id,
                    "task_no": updated.task_no,
                    "order_id": updated.order_id,
                    "order_no": updated.order_no,
                    "customer_id": order.customer_id.get(),
                    "courier_id": updated.courier_id,
                    "courier_name": updated.courier_name,
                    "courier_phone": updated.courier_phone,
                    "assigned_at": now,
                }),
                &assigned_key,
            )
            .await?;
            let response = task_json(&updated, false, false);
            self.save_response(
                &mut *tx,
                session,
                GRAB_TASK_SCOPE,
                &request.idempotency_key,
                &response,
            )
            .await?;
            Ok(TaskActionResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 开始配送（D6）：只有当前责任人可以推进，非责任人 403（U99）。
    pub async fn start(
        &self,
        session: Option<&SessionView>,
        request: &TaskActionRequest,
    ) -> Result<TaskActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        validate_task_action(request.task_no.as_str(), &request.idempotency_key)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let hash = quote_version_hash(&json!({"task_no": request.task_no}));
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    START_TASK_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            let order = self.lock_order_for_task(&mut *tx, &request.task_no).await?;
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if task.courier_id != Some(courier.courier_id) {
                // 非责任人：403 且不返回任务摘要（U99）。
                return Err(AppError::Forbidden);
            }
            // 重复开始按幂等处理：已配送中直接返回当前事实。
            if task.status == "delivering" {
                let response = task_json(&task, false, false);
                self.save_response(
                    &mut *tx,
                    session,
                    START_TASK_SCOPE,
                    &request.idempotency_key,
                    &response,
                )
                .await?;
                return Ok(TaskActionResult {
                    replayed: true,
                    response,
                });
            }
            if task.status != "pending_delivery" {
                return Err(task_conflict(&task.status));
            }
            if order.status != "pending_delivery" {
                return Err(order_conflict(&order.status));
            }
            // R2（M4-09）：`pending_delivery` 订单已全额退款时同样禁止开始配送——
            // 钱已退、货不能再送（否则货到门口才在签收处 409）。命中返回 409 顶层
            // `current_status` + 空 `allowed_actions`，不开始配送、不改任务状态。
            if crate::order::order_is_fully_refunded(&order) {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if !self.delivery.start(&mut *tx, &request.task_no, now).await? {
                return Err(task_conflict(&task.status));
            }
            self.move_order(
                &mut *tx,
                session,
                &order,
                "pending_delivery",
                "delivering",
                "delivery_started",
                request.request_id.as_deref(),
            )
            .await?;

            let updated = self
                .delivery
                .find_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_task_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "delivery.task.started",
                &updated,
                json!({"from": task.status, "to": updated.status}),
            )
            .await?;
            let started_key = format!("delivery.started:{}", updated.task_no);
            self.enqueue_delivery_event(
                &mut *tx,
                "delivery.started",
                &updated,
                json!({
                    "task_id": updated.task_id,
                    "task_no": updated.task_no,
                    "order_id": updated.order_id,
                    "order_no": updated.order_no,
                    "customer_id": order.customer_id.get(),
                    "courier_id": updated.courier_id,
                    "courier_name": updated.courier_name,
                    "courier_phone": updated.courier_phone,
                    "started_at": updated.started_at.unwrap_or(now),
                }),
                &started_key,
            )
            .await?;
            let response = task_json(&updated, false, false);
            self.save_response(
                &mut *tx,
                session,
                START_TASK_SCOPE,
                &request.idempotency_key,
                &response,
            )
            .await?;
            Ok(TaskActionResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 大厅 / 我的配送：`pool` 只看待抢单，`mine` 只看本人任务，互不串。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &TaskListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        let scope = request.scope.as_str();
        if scope != "pool" && scope != "mine" {
            return Err(AppError::Validation(vec![FieldError::new(
                "scope",
                "scope 只能是 pool 或 mine",
            )]));
        }
        if let Some(status) = request.status.as_deref() {
            validate_task_status(status)?;
        }
        let (page, page_size) = normalize_task_page(request.page, request.page_size);

        let mut tx = self.uow.begin().await?;
        let result = async {
            // T-11：配送身份停用（身份层已拦）与配送员档案停用都在这里拒绝进厅。
            let courier = self.current_courier(&mut *tx, session).await?;
            let filter = if scope == "pool" {
                // 大厅固定只查待抢单；传其他状态视为空集，不放开成「全部任务」。
                if request
                    .status
                    .as_deref()
                    .is_some_and(|status| status != "pending_grab")
                {
                    return Ok(json!({
                        "items": [],
                        "meta": {"page": page, "page_size": page_size, "total": 0},
                    }));
                }
                DeliveryTaskFilter {
                    status: Some("pending_grab".to_owned()),
                    abnormal_only: request.abnormal_only,
                    abnormal_exclude_terminal: request.abnormal_only,
                    page,
                    page_size,
                    ..DeliveryTaskFilter::default()
                }
            } else {
                DeliveryTaskFilter {
                    status: request.status.clone(),
                    courier_id: Some(courier.courier_id),
                    abnormal_only: request.abnormal_only,
                    abnormal_exclude_terminal: request.abnormal_only,
                    page,
                    page_size,
                    ..DeliveryTaskFilter::default()
                }
            };
            let (tasks, total) = self.delivery.list_tasks(&mut *tx, &filter).await?;
            // 配送员端：成本/预估配送费字段仍按 R12 裁剪（include_fee=false），
            // 仅下发收益口径的单笔配送费 `courier_fee_cent`。
            // N1：大厅列表（scope=pool）领取前同样隐藏客户手机号（receiver_phone=null）；
            // 抢单后任务进入 mine / 详情（责任人校验）才可见，其余范围既有口径不变。
            let items = tasks
                .iter()
                .map(|task| {
                    let mut value = task_json(task, false, true);
                    if scope == "pool" {
                        value["receiver_phone"] = Value::Null;
                    }
                    value
                })
                .collect::<Vec<_>>();
            Ok(json!({
                "items": items,
                "meta": {"page": page, "page_size": page_size, "total": total},
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 配送员任务详情（`GET /delivery-tasks/{task_no}`，M3-14）。
    ///
    /// 只读：当前责任人（`courier` 身份 + 档案启用）查看本人任务概要、订单行、
    /// 交接历史、签收明细与可转单对象；不含成本与预估配送费，非责任人 403（U104）。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        task_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        if task_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "task_no",
                "任务号不能为空",
            )]));
        }

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let task = self
                .delivery
                .find_task(&mut *tx, task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if task.courier_id != Some(courier.courier_id) {
                // 非责任人 403，不返回任务摘要（U104）。
                return Err(AppError::Forbidden);
            }
            let detail = self
                .trade
                .find_order_detail(&mut *tx, &task.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let transfers = self
                .delivery
                .list_transfers_for_task(&mut *tx, task_no)
                .await?;
            let sign = self.signs.find_sign_by_task(&mut *tx, task.task_id).await?;
            let couriers = self
                .delivery
                .list_couriers(&mut *tx, Some("active"))
                .await?;
            let transfer_candidates = couriers
                .iter()
                .filter(|item| {
                    item.identity_status == "active" && item.courier_id != courier.courier_id
                })
                .map(|item| json!({"courier_id": item.courier_id, "name": item.name}))
                .collect::<Vec<_>>();

            let mut body = task_json(&task, false, true);
            body["remark"] = json!(detail.remark);
            body["recovery_cent"] = json!(task.recovery_cent);
            body["collected_cent"] = json!(task.collected_cent);
            body["grab_published_at"] = json!(task.grab_published_at);
            body["started_at"] = json!(task.started_at);
            body["signed_at"] = json!(task.signed_at);
            body["allowed_actions"] = json!(task_allowed_actions_for(&task.status));
            body["items"] = Value::Array(
                detail
                    .items
                    .iter()
                    .map(|item| {
                        json!({
                            "order_item_id": item.order_item_id,
                            "product_name": item.product_name,
                            "spec_text": item.spec_text,
                            "unit_name": item.unit_name,
                            "qty": item.qty,
                            "image_key": item.image_key,
                        })
                    })
                    .collect(),
            );
            // B-16：状态变更历史（仅配送相关事件，按时间倒序；operator 按审计真实身份）。
            let history = self
                .trade
                .find_delivery_history(&mut *tx, detail.order_id)
                .await?;
            body["history"] = Value::Array(
                history
                    .iter()
                    .map(|entry| {
                        json!({
                            "at": entry.at,
                            "event": entry.event,
                            "result": entry.result,
                            "operator": entry.operator,
                        })
                    })
                    .collect(),
            );
            body["transfers"] = Value::Array(transfers.iter().map(transfer_json).collect());
            body["sign"] = match &sign {
                Some(record) => sign_json(record),
                None => Value::Null,
            };
            body["transfer_candidates"] = Value::Array(transfer_candidates);
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }

    /// 抢单大厅池内任务详情（B-07 / C17 裁决）：任何在用配送员可读**待抢单**任务，
    /// 只读复用任务详情字段（含客户/门店简称、收货人、地址、件数、金额、时段与备注），
    /// 领取前**隐藏客户手机号**（`receiver_phone` 固定为 `null`，其余收件展示字段与任务详情一致）。
    /// 非待抢单任务返回 409（带 `current_status` 与 `allowed_actions`），不存在返回 404。
    pub async fn pool_detail(
        &self,
        session: Option<&SessionView>,
        task_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        if task_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "task_no",
                "任务号不能为空",
            )]));
        }

        let mut tx = self.uow.begin().await?;
        let result = async {
            let _courier = self.current_courier(&mut *tx, session).await?;
            let task = self
                .delivery
                .find_task(&mut *tx, task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if task.status != "pending_grab" {
                return Err(AppError::StateConflict {
                    current_status: task.status.clone(),
                    allowed_actions: task_allowed_actions_for(&task.status),
                });
            }
            let detail = self
                .trade
                .find_order_detail(&mut *tx, &task.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 池内详情用显式白名单 DTO：复用任务详情展示字段，但隐藏客户手机号
            // （`receiver_phone` 恒为 null），且不输出配送员字段（courier_*）/异常原因/
            // 成本或行级费用；抢单前仍只读。
            let items = detail
                .items
                .iter()
                .map(|item| {
                    json!({
                        "order_item_id": item.order_item_id,
                        "product_name": item.product_name,
                        "spec_text": item.spec_text,
                        "unit_name": item.unit_name,
                        "qty": item.qty,
                        "image_key": item.image_key,
                    })
                })
                .collect::<Vec<_>>();
            Ok(json!({
                "task_no": task.task_no,
                "order_no": task.order_no,
                "status": task.status,
                "warehouse_name": task.warehouse_name,
                "customer_company": task.customer_company,
                "store_short_name": task.store_short_name,
                "receiver": task.receiver,
                "receiver_phone": Value::Null,
                "receiver_address": task.receiver_address,
                "delivery_area": task.delivery_area,
                "expected_slot": task.expected_slot,
                "box_count": task.box_count,
                "estimated_weight_kg": weight_as_f64(task.estimated_weight_kg),
                "receivable_cent": task.receivable_cent,
                "courier_fee_cent": courier_fee_for(&task.status, task.courier_fee_cent),
                "remark": detail.remark,
                "allowed_actions": task_allowed_actions_for(&task.status),
                "items": items,
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 配送员代收货款待上交（B-06）：仅本人名下代收行（`cash_collections`）。
    pub async fn cash_collections(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let records = self
                .finance
                .list_courier_collections(&mut *tx, courier.courier_id)
                .await?;
            let outstanding_cent: i64 = records.iter().map(|row| row.outstanding_cent()).sum();
            Ok(json!({
                "outstanding_cent": outstanding_cent,
                "items": records
                    .iter()
                    .map(|row| json!({
                        "task_no": row.task_no,
                        "order_no": row.order_no,
                        "signed_at": row.signed_at,
                        "receivable_cent": row.receivable_cent,
                        "confirmed_cent": row.confirmed_cent,
                        "outstanding_cent": row.outstanding_cent(),
                        "status": row.status,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 我的配送费（`GET /couriers/me/delivery-fees?month=YYYY-MM`，M3-14）。
    ///
    /// 按店铺时区自然月统计本人已签收任务的计提配送费；M3 只计提不结算，
    /// `settled_cent` 恒为 0（结算归 M4）。
    pub async fn delivery_fees(
        &self,
        session: Option<&SessionView>,
        month: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        let (start_date, end_date) = parse_month_range(month)?;
        let from = self
            .shop_tz
            .business_day_start_utc(start_date)
            .ok_or_else(|| AppError::Internal("月份起始日非法".to_owned()))?;
        let to = self
            .shop_tz
            .business_day_start_utc(end_date)
            .ok_or_else(|| AppError::Internal("月份结束日非法".to_owned()))?;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let records = self
                .delivery
                .list_courier_fees(&mut *tx, courier.courier_id, from, to)
                .await?;
            // 未配置收益规则（null）不计入合计；配送员端只返回收益口径字段。
            let pending = self
                .delivery
                .list_courier_pending_fees(&mut *tx, courier.courier_id)
                .await?;
            let total_cent: i64 = records
                .iter()
                .filter_map(|record| record.courier_fee_cent)
                .sum();
            let settled_cent: i64 = records
                .iter()
                .filter(|record| record.settled)
                .filter_map(|record| record.courier_fee_cent)
                .sum();
            let pending_settle_cent = total_cent - settled_cent;
            let pending_sign_cent: i64 = pending
                .iter()
                .filter_map(|record| record.courier_fee_cent)
                .sum();
            Ok(json!({
                "month": month,
                "total_cent": total_cent,
                "settled_cent": settled_cent,
                "pending_settle_cent": pending_settle_cent,
                "pending_sign_cent": pending_sign_cent,
                "pending_sign_count": pending.len(),
                "items": records
                    .iter()
                    .map(|record| json!({
                        "task_no": record.task_no,
                        "order_no": record.order_no,
                        "signed_at": record.signed_at,
                        "courier_fee_cent": record.courier_fee_cent,
                        "settled": record.settled,
                        "customer_company": record.customer_company,
                        "warehouse_name": record.warehouse_name,
                    }))
                    .collect::<Vec<_>>(),
                "pending_items": pending
                    .iter()
                    .map(|record| json!({
                        "task_no": record.task_no,
                        "order_no": record.order_no,
                        "status": record.status,
                        "courier_fee_cent": record.courier_fee_cent,
                        "customer_company": record.customer_company,
                        "warehouse_name": record.warehouse_name,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台任务列表（`GET /admin/delivery-tasks`）：授权 + 四维范围 + 分页。
    pub async fn admin_list(
        &self,
        session: Option<&SessionView>,
        request: &AdminTaskListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        if let Some(status) = request.status.as_deref() {
            validate_task_status(status)?;
        }
        let (page, page_size) = normalize_task_page(request.page, request.page_size);
        let data = &session.group.data;
        let placed_after = match data.months_limit {
            Some(months) => {
                let limit = u32::try_from(months).unwrap_or(u32::MAX);
                self.clock.now().checked_sub_months(Months::new(limit))
            }
            None => None,
        };
        let scope_warehouse_ids = data.visible_warehouses().map(|ids| ids.to_vec());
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
        let filter = DeliveryTaskFilter {
            status: request.status.clone(),
            courier_id: request.courier_id,
            warehouse_id: request.warehouse_id,
            delivery_area_id: request.delivery_area_id,
            cod_only: request.cod_only,
            abnormal_only: request.abnormal_only,
            abnormal_exclude_terminal: false,
            scope_warehouse_ids,
            scope_owner_salesperson: data
                .customer_owner_filter(session.session.identity_id)
                .map(b2b_core::IdentityId::get),
            scope_placed_after: placed_after,
            page,
            page_size,
        };
        let include_fee = session.group.cost_visible();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let (tasks, total) = self.delivery.list_tasks(&mut *tx, &filter).await?;
            let items = tasks
                .iter()
                .map(|task| {
                    let mut item = task_json(task, include_fee, false);
                    item["allowed_actions"] = json!(task_allowed_actions_for(&task.status));
                    item["can_force_transfer"] =
                        json!(task.status == "pending_delivery" && task.started_at.is_none());
                    item
                })
                .collect::<Vec<_>>();
            Ok(json!({
                "items": items,
                "meta": {"page": page, "page_size": page_size, "total": total},
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台任务详情（`GET /admin/delivery-tasks/{task_no}`）：概要 + 交接历史 + 签收 +
    /// 打印/回单/代收三轴只读角标（只展示，不改订单主状态）。
    pub async fn admin_detail(
        &self,
        session: Option<&SessionView>,
        task_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        let now = self.clock.now();
        let include_fee = session.group.cost_visible();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let task = self
                .delivery
                .find_task(&mut *tx, task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .find_order_detail(&mut *tx, &task.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "delivery.manage",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            let transfers = self
                .delivery
                .list_transfers_for_task(&mut *tx, task_no)
                .await?;
            let sign = self.signs.find_sign_by_task(&mut *tx, task.task_id).await?;
            let note = self
                .documents
                .find_note_by_order(&mut *tx, &task.order_no)
                .await?;
            let (note_no, version_no, print_status, print_count) = match &note {
                None => (None, None, None, 0),
                Some(note) => match note.active_version() {
                    Some(version) => {
                        let status = if version.print_count > 0 {
                            "printed"
                        } else if self
                            .documents
                            .has_failed_print_job(&mut *tx, &task.order_no)
                            .await?
                        {
                            "failed"
                        } else {
                            "pending"
                        };
                        (
                            Some(note.note_no.clone()),
                            Some(version.version_no),
                            Some(status),
                            version.print_count,
                        )
                    }
                    None => (Some(note.note_no.clone()), None, Some("void"), 0),
                },
            };
            let receipt = match note_no.as_deref() {
                Some(note_no) => self.finance.find_receipt_summary(&mut *tx, note_no).await?,
                None => None,
            };
            let collection = self
                .finance
                .find_collection_by_task_no(&mut *tx, task_no)
                .await?;

            let mut body = task_json(&task, include_fee, false);
            if include_fee {
                body["delivery_fee_cent"] = json!(task.delivery_fee_cent);
            }
            body["recovery_cent"] = json!(task.recovery_cent);
            body["collected_cent"] = json!(task.collected_cent);
            body["grab_published_at"] = json!(task.grab_published_at);
            body["started_at"] = json!(task.started_at);
            body["signed_at"] = json!(task.signed_at);
            body["allowed_actions"] = json!(task_allowed_actions_for(&task.status));
            body["can_force_transfer"] =
                json!(task.status == "pending_delivery" && task.started_at.is_none());
            body["transfers"] =
                Value::Array(transfers.iter().map(transfer_json).collect::<Vec<_>>());
            body["sign"] = match &sign {
                Some(record) => sign_json(record),
                None => Value::Null,
            };
            body["documents"] = json!({
                "note_no": note_no,
                "version_no": version_no,
                "print_status": print_status,
                "print_count": print_count,
                "reprint_count": print_count.saturating_sub(1),
                "receipt_status": receipt.as_ref().map(|item| item.status.clone()),
                "receipt_expected_pages": receipt.as_ref().map(|item| item.expected_pages),
                "receipt_finance_received_pages": receipt
                    .as_ref()
                    .map(|item| item.finance_received_pages),
                "receipt_returned_received_pages": receipt
                    .as_ref()
                    .map(|item| item.returned_received_pages),
                "receipt_missing": receipt.as_ref().map(|item| item
                    .missing
                    .iter()
                    .map(|page| json!({"copy_kind": page.copy_kind, "page_no": page.page_no}))
                    .collect::<Vec<_>>()),
                "collection_status": collection.as_ref().map(|item| item.status.clone()),
                "collection_receivable_cent": collection.as_ref().map(|item| item.receivable_cent),
                "collection_confirmed_cent": collection.as_ref().map(|item| item.confirmed_cent),
                "collection_outstanding_cent": collection
                    .as_ref()
                    .map(b2b_modules::CashCollectionRecord::outstanding_cent),
            });
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }

    /// 幂等占位：重放返回首次响应；同键不同参 409；首次返回 `None` 继续执行。
    async fn replay_or_claim(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        scope: &str,
        key: &str,
        hash: &str,
    ) -> Result<Option<TaskActionResult>, AppError> {
        match self
            .platform
            .claim_idempotency(tx, session.session.identity_id, scope, key, hash)
            .await?
        {
            IdempotencyOutcome::Replay { response_body, .. } => Ok(Some(TaskActionResult {
                replayed: true,
                response: response_body,
            })),
            IdempotencyOutcome::Conflict => Err(AppError::IdempotencyKeyReused),
            IdempotencyOutcome::Proceed => Ok(None),
        }
    }

    /// 只读定位任务 → 按「订单 → 任务」加锁；范围判定由调用方按入口补。
    async fn lock_order_for_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<b2b_modules::OrderSnapshot, AppError> {
        let header = self
            .delivery
            .find_task_header(tx, task_no)
            .await?
            .ok_or(AppError::NotFound)?;
        self.trade
            .lock_order_by_no(tx, &header.order_no)
            .await?
            .ok_or(AppError::NotFound)
    }

    /// 后台入口：锁订单 + 四维范围判定（仓库/客户归属/时间）。
    async fn staff_task_order(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        task_no: &str,
        now: chrono::DateTime<Utc>,
    ) -> Result<b2b_modules::OrderSnapshot, AppError> {
        let order = self.lock_order_for_task(tx, task_no).await?;
        ensure_staff_scope(
            session,
            "delivery.manage",
            order.warehouse_id.get(),
            order.customer_salesperson_id,
            order.salesperson_id,
            order.placed_at,
            now,
        )?;
        Ok(order)
    }

    /// 当前配送员：身份类型已校验，档案必须存在且在用；否则 403 `IDENTITY_DISABLED`。
    async fn current_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
    ) -> Result<CourierRecord, AppError> {
        let courier = self
            .delivery
            .find_courier_by_identity(tx, session.session.identity_id)
            .await?
            .ok_or(AppError::Forbidden)?;
        if !courier.is_available() {
            return Err(AppError::IdentityDisabled);
        }
        Ok(courier)
    }

    /// 订单状态条件迁移；0 行即 409（顶层 `current_status` + `allowed_actions`）。
    #[allow(clippy::too_many_arguments)]
    async fn move_order(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        order: &b2b_modules::OrderSnapshot,
        from_status: &str,
        to_status: &str,
        event: &str,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let affected = self
            .trade
            .mark_delivery_status(
                tx,
                order.order_id,
                from_status,
                to_status,
                event,
                Some(session.session.user_id),
                request_id,
            )
            .await?;
        if affected != 1 {
            return Err(AppError::StateConflict {
                current_status: order.status.clone(),
                allowed_actions: allowed_actions_for(&order.status),
            });
        }
        Ok(())
    }

    /// 履约事件入队（M3-12）：与业务状态同事务，`dedupe_key` 兜底重复入队。
    async fn enqueue_delivery_event(
        &self,
        tx: &mut dyn TransactionHandle,
        event_type: &str,
        task: &DeliveryTaskRecord,
        payload: Value,
        dedupe_key: &str,
    ) -> Result<(), AppError> {
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type,
                    aggregate_type: "delivery_task",
                    aggregate_id: task.task_id,
                    payload,
                    dedupe_key: Some(dedupe_key),
                },
            )
            .await?;
        Ok(())
    }

    async fn append_task_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        event: &str,
        task: &DeliveryTaskRecord,
        after: Value,
    ) -> Result<(), AppError> {
        let mut audit = AuditEntry::ok(event, "delivery_task", Some(task.task_id));
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(after);
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await
    }

    async fn save_response(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        scope: &str,
        key: &str,
        response: &Value,
    ) -> Result<(), AppError> {
        self.platform
            .save_idempotent_response(tx, session.session.identity_id, scope, key, 200, response)
            .await
    }
}

/// 后台配送操作：非客户身份且具备 `delivery.manage`（先判权限再取资源）。
pub(crate) fn ensure_manage(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("delivery.manage")
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 配送端操作：当前激活身份必须是 `courier`（身份启用由会话校验保证）。
pub(crate) fn ensure_courier_identity(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Courier {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 契约 `DeliveryTask`。
///
/// 字段级可见性（R12）：
/// - `include_fee=true`（后台且 `cost_visible()` 双条件满足）才下发成本可见性字段
///   `estimated_delivery_fee_cent`；
/// - `include_courier_fee=true`（配送员端列表/详情）才下发独立收益字段 `courier_fee_cent`
///   （可空；来源为任务上的业务规则快照，不复用成本/预估字段）；不包含成本、毛利、成本价；
/// - 两者互斥使用，配送员端永远不会拿到 `estimated_delivery_fee_cent`。
#[must_use]
pub fn task_json(task: &DeliveryTaskRecord, include_fee: bool, include_courier_fee: bool) -> Value {
    let mut value = json!({
        "task_no": task.task_no,
        "order_no": task.order_no,
        "status": task.status,
        "warehouse_name": task.warehouse_name,
        "customer_company": task.customer_company,
        "store_short_name": task.store_short_name,
        "receiver": task.receiver,
        "receiver_phone": task.receiver_phone,
        "receiver_address": task.receiver_address,
        "delivery_area": task.delivery_area,
        "expected_slot": task.expected_slot,
        "box_count": task.box_count,
        "estimated_weight_kg": weight_as_f64(task.estimated_weight_kg),
        "distance_km": Value::Null,
        "eta_minutes": Value::Null,
        "receivable_cent": task.receivable_cent,
        "courier_id": task.courier_id,
        "courier_name": task.courier_name,
        "courier_phone": task.courier_phone,
        "abnormal_reason": task.abnormal_reason,
        "version": task.version,
    });
    if include_fee {
        value["estimated_delivery_fee_cent"] = json!(task.estimated_delivery_fee_cent);
    }
    if include_courier_fee {
        value["courier_fee_cent"] = json!(courier_fee_for(&task.status, task.courier_fee_cent));
    }
    value
}

/// 配送任务列表分页归一化：`page` 最小 1；`page_size` 默认 20、上限 100（<=0 按默认）。
#[must_use]
pub fn normalize_task_page(page: i64, page_size: i64) -> (i64, i64) {
    (
        page.max(1),
        if page_size <= 0 {
            20
        } else {
            page_size.min(100)
        },
    )
}

/// 配送员单笔配送费（收益口径，独立来源）：
/// - 已取消 = 0（未履约不计收益）；
/// - 其余状态取任务上的可空业务规则快照 `courier_fee_cent`；
/// - 未配置规则时为 `None`（返回 null），不得回落成本/预估配送费字段。
#[must_use]
pub fn courier_fee_for(status: &str, configured_cent: Option<i64>) -> Option<i64> {
    if status == "cancelled" {
        Some(0)
    } else {
        configured_cent
    }
}

/// 交接历史的一条转单申请（契约 `DeliveryTaskDetail.transfers[]`）。
fn transfer_json(item: &b2b_modules::TransferRequestRecord) -> Value {
    json!({
        "request_id": item.request_id,
        "task_no": item.task_no,
        "from_courier_id": item.from_courier_id,
        "to_courier_id": item.to_courier_id,
        "initiated_by": item.initiated_by,
        "status": item.status,
        "reason": item.reason,
        "proof_file_id": item.proof_file_id,
        "created_at": item.created_at,
        "decided_at": item.decided_at,
    })
}

/// 签收明细（任务详情「查看签收明细」只读展示）。
fn sign_json(record: &b2b_modules::SignRecord) -> Value {
    json!({
        "signer_name": record.signer_name,
        "courier_id": record.courier_id,
        "pay_channel": record.pay_channel,
        "actual_collected_cent": record.actual_collected_cent,
        "proof_file_id": record.proof_file_id,
        "signed_at": record.signed_at,
        "items": record.items.iter().map(|item| json!({
            "order_item_id": item.order_item_id,
            "qty_received": item.qty_received,
        })).collect::<Vec<_>>(),
        "recovery_items": record.recovery_items.iter().map(|item| json!({
            "recovery_product_id": item.recovery_product_id,
            "product_name": item.product_name,
            "unit_price_cent": item.unit_price_cent,
            "qty": item.qty,
            "amount_cent": item.amount_cent,
        })).collect::<Vec<_>>(),
    })
}

fn task_conflict(status: &str) -> AppError {
    AppError::StateConflict {
        current_status: status.to_owned(),
        allowed_actions: task_allowed_actions_for(status),
    }
}

fn order_conflict(status: &str) -> AppError {
    AppError::StateConflict {
        current_status: status.to_owned(),
        allowed_actions: allowed_actions_for(status),
    }
}

/// 抢单快速失败谓词：仅已分配给他人的待配送、配送中与终态任务可跳过加锁直接 409。
///
/// - `pending_delivery` 且责任人是本人：返回 `false`（走加锁路径返回 U120 的 200 首次结果）；
/// - `pending_assign` / `pending_grab`：返回 `false`（并发下可能已发布或派给本人，必须锁内重读）；
/// - `delivering` / `completed` / `cancelled`：返回 `true`。
fn grab_fast_fail(status: &str, task_courier_id: Option<i64>, courier_id: i64) -> bool {
    match status {
        "pending_delivery" => task_courier_id != Some(courier_id),
        "delivering" | "completed" | "cancelled" => true,
        _ => false,
    }
}

fn validate_task_action(task_no: &str, idempotency_key: &str) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if task_no.trim().is_empty() {
        errors.push(FieldError::new("task_no", "任务号不能为空"));
    }
    if idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "配送任务操作必须携带幂等键",
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_reason(reason: &str) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "撤销发布必须填写原因"));
    }
    if reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "原因不得超过 200 字"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 解析 `YYYY-MM` 为店铺时区自然月的 `[start, next_start)` 日期区间（M3-14 配送费）。
fn parse_month_range(month: &str) -> Result<(NaiveDate, NaiveDate), AppError> {
    let invalid =
        || AppError::Validation(vec![FieldError::new("month", "month 必须是 YYYY-MM 格式")]);
    let mut parts = month.split('-');
    let year = parts.next().ok_or_else(invalid)?;
    let mon = parts.next().ok_or_else(invalid)?;
    if parts.next().is_some() || year.len() != 4 || mon.len() != 2 {
        return Err(invalid());
    }
    let year: i32 = year.parse().map_err(|_| invalid())?;
    let mon: u32 = mon.parse().map_err(|_| invalid())?;
    if !(1..=12).contains(&mon) {
        return Err(invalid());
    }
    let start = NaiveDate::from_ymd_opt(year, mon, 1).ok_or_else(invalid)?;
    let (end_year, end_mon) = if mon == 12 {
        (year + 1, 1)
    } else {
        (year, mon + 1)
    };
    let end = NaiveDate::from_ymd_opt(end_year, end_mon, 1).ok_or_else(invalid)?;
    Ok((start, end))
}

fn validate_batch_assign(request: &BatchAssignRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.task_nos.is_empty() {
        errors.push(FieldError::new("task_nos", "请选择要派单的配送任务"));
    }
    if request.task_nos.len() > MAX_BATCH_ASSIGN_TASKS {
        errors.push(FieldError::new(
            "task_nos",
            format!("一次最多派单 {MAX_BATCH_ASSIGN_TASKS} 条"),
        ));
    }
    if request
        .task_nos
        .iter()
        .any(|task_no| task_no.trim().is_empty())
    {
        errors.push(FieldError::new("task_nos", "任务号不能为空"));
    }
    let mut seen = HashSet::with_capacity(request.task_nos.len());
    if request
        .task_nos
        .iter()
        .any(|task_no| !seen.insert(task_no.trim()))
    {
        errors.push(FieldError::new("task_nos", "同一批任务号不能重复"));
    }
    if request.courier_id <= 0 {
        errors.push(FieldError::new("courier_id", "配送员 id 必须为正数"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "批量派单必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_task_status(status: &str) -> Result<(), AppError> {
    const STATUSES: [&str; 6] = [
        "pending_assign",
        "pending_grab",
        "pending_delivery",
        "delivering",
        "completed",
        "cancelled",
    ];
    if STATUSES.contains(&status) {
        Ok(())
    } else {
        Err(AppError::Validation(vec![FieldError::new(
            "status",
            "未知的配送任务状态",
        )]))
    }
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
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "配送任务用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AssignTaskRequest, BatchAssignRequest, MAX_BATCH_ASSIGN_TASKS, courier_fee_for,
        grab_fast_fail, normalize_task_page, validate_batch_assign,
    };

    #[test]
    fn batch_assign_validates_limit_and_required_fields() {
        let ok = BatchAssignRequest {
            task_nos: vec!["PS202612240001".to_owned()],
            courier_id: 3,
            idempotency_key: "key-1".to_owned(),
            request_id: None,
        };
        assert!(validate_batch_assign(&ok).is_ok());

        let mut too_many = ok.clone();
        too_many.task_nos = (0..=MAX_BATCH_ASSIGN_TASKS)
            .map(|index| format!("PS{index:012}"))
            .collect();
        let err = validate_batch_assign(&too_many).unwrap_err();
        assert!(
            err.field_errors()
                .unwrap()
                .iter()
                .any(|f| f.field == "task_nos")
        );

        let missing_key = BatchAssignRequest {
            task_nos: vec!["PS202612240001".to_owned()],
            courier_id: 3,
            idempotency_key: String::new(),
            request_id: None,
        };
        let err = validate_batch_assign(&missing_key).unwrap_err();
        assert!(
            err.field_errors()
                .unwrap()
                .iter()
                .any(|f| f.field == "Idempotency-Key")
        );

        // 单条派单请求结构保持不变（批量内复用同一契约字段）。
        let _ = AssignTaskRequest {
            task_no: "PS202612240001".to_owned(),
            courier_id: 3,
            idempotency_key: "k".to_owned(),
            request_id: None,
        };
    }

    /// 状态矩阵：pending_assign 必须回到慢路径（可被并发发布/派给本人），
    /// pending_delivery 仅他人快速失败，本人重复抢单走 U120 慢路径。
    #[test]
    fn grab_fast_fail_state_matrix() {
        let me = 7;
        let other = 8;
        assert!(!grab_fast_fail("pending_assign", None, me));
        assert!(!grab_fast_fail("pending_assign", Some(other), me));
        assert!(!grab_fast_fail("pending_assign", Some(me), me));
        assert!(!grab_fast_fail("pending_grab", None, me));
        assert!(grab_fast_fail("pending_delivery", Some(other), me));
        assert!(grab_fast_fail("pending_delivery", None, me));
        assert!(!grab_fast_fail("pending_delivery", Some(me), me));
        assert!(grab_fast_fail("delivering", Some(other), me));
        assert!(grab_fast_fail("delivering", Some(me), me));
        assert!(grab_fast_fail("completed", Some(me), me));
        assert!(grab_fast_fail("cancelled", None, me));
        assert!(!grab_fast_fail("unknown_status", Some(other), me));
    }

    #[test]
    fn normalize_task_page_clamps_zero_negative_and_cap() {
        assert_eq!(normalize_task_page(1, 20), (1, 20));
        assert_eq!(normalize_task_page(0, 0), (1, 20));
        assert_eq!(normalize_task_page(-5, -1), (1, 20));
        assert_eq!(normalize_task_page(2, 500), (2, 100));
        assert_eq!(normalize_task_page(i64::MAX, 100), (i64::MAX, 100));
    }

    #[test]
    fn courier_fee_uses_independent_snapshot_and_cancelled_zero() {
        // 未配置规则：非取消状态返回 null（不拿成本/预估字段顶替）。
        assert_eq!(courier_fee_for("pending_grab", None), None);
        assert_eq!(courier_fee_for("delivering", None), None);
        // 已配置规则：返回任务上的收益快照。
        assert_eq!(courier_fee_for("pending_grab", Some(2_000)), Some(2_000));
        assert_eq!(courier_fee_for("completed", Some(2_000)), Some(2_000));
        // 已取消：未履约收益为 0。
        assert_eq!(courier_fee_for("cancelled", Some(2_000)), Some(0));
        assert_eq!(courier_fee_for("cancelled", None), Some(0));
    }
}
