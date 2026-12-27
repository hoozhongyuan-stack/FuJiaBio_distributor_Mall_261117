//! 转单用例（M3-06，D9 / T1–T5）。
//!
//! 规则（M3 §3.3.2 / §6.2 M3-06）：
//! - 配送员可对本人任务申请转给在用配送员；后台可强制转单；
//! - 已代收（`collected_cent > 0`）或已签收（`completed`）禁止转单，409
//!   `TRANSFER_NOT_ALLOWED`（顶层 `current_status` + `allowed_actions`）；
//! - 同一任务最多一条待确认申请（`ux_transfer_pending`），任务行锁串行化申请；
//! - 强制转单仅 `pending_delivery` 且 `started_at IS NULL`，立即生效并把原 pending
//!   申请置 `expired`；
//! - 接受时复核「申请人仍是当前责任人」与接收方身份；生效后原责任人立即失去权限；
//! - 拒绝（接收方）/撤回（申请人）用同一端点，按操作者决定终态。
//!
//! 锁序（AGENTS.md R3）：订单（仅后台 force）→ 任务（`FOR UPDATE`）→
//! `couriers`/`identities`（`FOR SHARE`）→ `transfer_requests`（`FOR UPDATE`/INSERT）。
//! 接受转单也先锁任务，避免与强制转单的「任务 → 申请」方向成环；撤回只锁申请。
//!
//! 幂等（R7）：`transfer.create` / `transfer.accept` / `transfer.reject` 按操作者隔离。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, TransactionHandle};
use b2b_modules::{
    AuditEntry, AuditResult, CourierRecord, DeliveryFacade, DeliveryTaskRecord, IdempotencyOutcome,
    NewOutboxEvent, OrderSnapshot, PlatformFacade, SessionView, TradeFacade, TransferRequestRecord,
    task_allowed_actions_for, transfer_blocked_actions_for,
};
use chrono::Utc;
use serde_json::{Value, json};
use tracing::warn;

use crate::delivery_task::{ensure_courier_identity, ensure_manage, task_json};
use crate::order::ensure_staff_scope;

/// 发起转单幂等作用域（与契约一致）。
pub const TRANSFER_CREATE_SCOPE: &str = "transfer.create";
/// 接受转单幂等作用域（与契约一致）。
pub const TRANSFER_ACCEPT_SCOPE: &str = "transfer.accept";
/// 拒绝/撤回幂等作用域（与契约一致）。
pub const TRANSFER_REJECT_SCOPE: &str = "transfer.reject";

/// 发起转单（配送员申请，或后台 `force=true` 强制转单）。
#[derive(Debug, Clone)]
pub struct CreateTransferRequest {
    pub task_no: String,
    pub to_courier_id: i64,
    pub reason: String,
    pub force: bool,
    /// 转单申请凭证图片公开 file_id（0031）；`None` = 无凭证。
    pub proof_file_id: Option<i64>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 接受/拒绝/撤回转单。
#[derive(Debug, Clone)]
pub struct TransferDecisionRequest {
    pub transfer_request_id: i64,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 转单动作结果：仅创建申请返回 201，接受/拒绝/撤回返回 200。
#[derive(Debug, Clone)]
pub struct TransferActionResult {
    pub status_code: u16,
    pub response: Value,
}

/// 转单用例。
#[derive(Clone)]
pub struct DeliveryTransferWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    delivery: Arc<DeliveryFacade>,
}

impl DeliveryTransferWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        delivery: Arc<DeliveryFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            platform,
            trade,
            delivery,
        }
    }

    /// 待我确认的转单申请（`GET /couriers/me/transfer-requests`，M3-14，只读）。
    pub async fn incoming(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let rows = self
                .delivery
                .list_pending_incoming_transfers(&mut *tx, courier.courier_id)
                .await?;
            Ok(Value::Array(
                rows.iter()
                    .map(|item| {
                        json!({
                            "request_id": item.request_id,
                            "task_no": item.task_no,
                            "from_courier_id": item.from_courier_id,
                            "from_courier_name": item.from_courier_name,
                            "reason": item.reason,
                            "status": item.status,
                            "created_at": item.created_at,
                            "customer_company": item.customer_company,
                            "store_short_name": item.store_short_name,
                            "receiver_address": item.receiver_address,
                            "box_count": item.box_count,
                            "receivable_cent": item.receivable_cent,
                        })
                    })
                    .collect(),
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// T1 / D9：配送员申请转单；`force=true` 时由后台立即生效。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        request: &CreateTransferRequest,
    ) -> Result<TransferActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if request.force {
            ensure_manage(session)?;
        } else {
            ensure_courier_identity(session)?;
        }
        validate_create(request)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let hash = quote_version_hash(&json!({
                "task_no": request.task_no,
                "to_courier_id": request.to_courier_id,
                "reason": request.reason,
                "force": request.force,
            }));
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    TRANSFER_CREATE_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            if request.force {
                self.create_forced(&mut *tx, session, request, now).await
            } else {
                self.create_by_courier(&mut *tx, session, request, now)
                    .await
            }
        }
        .await;
        finish(tx, result).await
    }

    /// T2：接收方接受转单，责任人换人（D9）。
    pub async fn accept(
        &self,
        session: Option<&SessionView>,
        request: &TransferDecisionRequest,
    ) -> Result<TransferActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        validate_decision(request)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let hash = request.transfer_request_id.to_string();
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    TRANSFER_ACCEPT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            // 锁序：任务 → 配送员 → 申请。先只读申请取任务号，再按统一顺序加锁。
            let snapshot = self
                .delivery
                .find_transfer(&mut *tx, request.transfer_request_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if snapshot.to_courier_id != courier.courier_id {
                // 非接收方：403，且不返回任务摘要（U99 同口径）。
                return Err(AppError::Forbidden);
            }
            let task = self
                .delivery
                .lock_task(&mut *tx, &snapshot.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 接收方仍须在用；与停用事务互斥（R3：任务 → 配送员 → 申请）。
            let _target = self
                .lock_available_courier(&mut *tx, courier.courier_id)
                .await?;
            let request_row = self
                .delivery
                .lock_transfer(&mut *tx, request.transfer_request_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if request_row.status != "pending" {
                return Err(state_conflict(&task));
            }
            if task.courier_id != Some(request_row.from_courier_id) {
                // 申请人已不是责任人：申请失效，不能把任务从别人手里转走。
                return Err(transfer_not_allowed(&task));
            }
            validate_task_transferable(&task)?;

            if !self
                .delivery
                .transfer_task(
                    &mut *tx,
                    &request_row.task_no,
                    request_row.from_courier_id,
                    request_row.to_courier_id,
                )
                .await?
            {
                return Err(state_conflict(&task));
            }
            if !self
                .delivery
                .mark_transfer_decided(&mut *tx, request_row.request_id, "pending", "accepted", now)
                .await?
            {
                return Err(state_conflict(&task));
            }

            let updated = self
                .delivery
                .find_task(&mut *tx, &request_row.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "delivery.transfer.accepted",
                &request_row,
                json!({
                    "from_courier_id": request_row.from_courier_id,
                    "to_courier_id": request_row.to_courier_id,
                    "reason": request_row.reason,
                }),
            )
            .await?;
            let detail = self
                .trade
                .find_order_detail(&mut *tx, &updated.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.enqueue_assigned_event(&mut *tx, &updated, detail.customer_id.get(), now)
                .await?;
            self.enqueue_transfer_event(
                &mut *tx,
                "delivery.transfer_decided",
                &request_row,
                &updated,
                json!({
                    "status": "accepted",
                    "from_courier_id": request_row.from_courier_id,
                    "to_courier_id": request_row.to_courier_id,
                    "reason": request_row.reason,
                }),
            )
            .await?;

            let response = task_json(&updated, false, false);
            self.save_response(
                &mut *tx,
                session,
                TRANSFER_ACCEPT_SCOPE,
                &request.idempotency_key,
                200,
                &response,
            )
            .await?;
            Ok(TransferActionResult {
                status_code: 200,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// T3/T4：接收方拒绝或申请人撤回；按操作者决定终态。
    pub async fn reject(
        &self,
        session: Option<&SessionView>,
        request: &TransferDecisionRequest,
    ) -> Result<TransferActionResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        validate_decision(request)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = self.current_courier(&mut *tx, session).await?;
            let hash = request.transfer_request_id.to_string();
            if let Some(replayed) = self
                .replay_or_claim(
                    &mut *tx,
                    session,
                    TRANSFER_REJECT_SCOPE,
                    &request.idempotency_key,
                    &hash,
                )
                .await?
            {
                return Ok(replayed);
            }

            let snapshot = self
                .delivery
                .find_transfer(&mut *tx, request.transfer_request_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let task = self
                .delivery
                .find_task(&mut *tx, &snapshot.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let request_row = self
                .delivery
                .lock_transfer(&mut *tx, request.transfer_request_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let to_status = if courier.courier_id == request_row.to_courier_id {
                "rejected"
            } else if courier.courier_id == request_row.from_courier_id {
                "withdrawn"
            } else {
                // 先鉴权再判状态：非接收方/申请人一律 403，不泄露转单或任务状态。
                return Err(AppError::Forbidden);
            };
            if request_row.status != "pending" {
                return Err(state_conflict(&task));
            }
            if !self
                .delivery
                .mark_transfer_decided(&mut *tx, request_row.request_id, "pending", to_status, now)
                .await?
            {
                return Err(state_conflict(&task));
            }

            let event = if to_status == "rejected" {
                "delivery.transfer.rejected"
            } else {
                "delivery.transfer.withdrawn"
            };
            self.append_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                event,
                &request_row,
                json!({
                    "from_courier_id": request_row.from_courier_id,
                    "to_courier_id": request_row.to_courier_id,
                    "reason": request_row.reason,
                    "to_status": to_status,
                }),
            )
            .await?;
            self.enqueue_transfer_event(
                &mut *tx,
                "delivery.transfer_decided",
                &request_row,
                &task,
                json!({
                    "status": to_status,
                    "from_courier_id": request_row.from_courier_id,
                    "to_courier_id": request_row.to_courier_id,
                    "reason": request_row.reason,
                }),
            )
            .await?;

            let decided = TransferRequestRecord {
                status: to_status.to_owned(),
                decided_at: Some(now),
                ..request_row
            };
            let response = transfer_json(&decided);
            self.save_response(
                &mut *tx,
                session,
                TRANSFER_REJECT_SCOPE,
                &request.idempotency_key,
                200,
                &response,
            )
            .await?;
            Ok(TransferActionResult {
                status_code: 200,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 配送员申请：本人任务 → 校验状态/接收方 → 插入 pending。
    async fn create_by_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request: &CreateTransferRequest,
        now: chrono::DateTime<Utc>,
    ) -> Result<TransferActionResult, AppError> {
        let courier = self.current_courier(tx, session).await?;
        let task = self
            .delivery
            .lock_task(tx, &request.task_no)
            .await?
            .ok_or(AppError::NotFound)?;
        if task.courier_id != Some(courier.courier_id) {
            // 非责任人：403，不返回任务摘要。
            return Err(AppError::Forbidden);
        }
        validate_task_transferable(&task)?;
        self.lock_available_courier(tx, request.to_courier_id)
            .await?;
        if request.to_courier_id == courier.courier_id {
            return Err(AppError::Validation(vec![FieldError::new(
                "to_courier_id",
                "不能转单给自己",
            )]));
        }
        if self
            .delivery
            .find_pending_transfer(tx, &request.task_no)
            .await?
            .is_some()
        {
            return Err(transfer_blocked(&task));
        }
        let created = self
            .delivery
            .create_pending_transfer(
                tx,
                task.task_id,
                &request.task_no,
                courier.courier_id,
                request.to_courier_id,
                "courier",
                &request.reason,
                request.proof_file_id,
                now,
            )
            .await?
            .ok_or_else(|| transfer_blocked(&task))?;
        self.append_audit(
            tx,
            session,
            request.request_id.as_deref(),
            "delivery.transfer.requested",
            &created,
            json!({
                "from_courier_id": created.from_courier_id,
                "to_courier_id": created.to_courier_id,
                "reason": created.reason,
            }),
        )
        .await?;
        self.enqueue_transfer_event(
            tx,
            "delivery.transfer_requested",
            &created,
            &task,
            json!({
                "from_courier_id": created.from_courier_id,
                "to_courier_id": created.to_courier_id,
                "reason": created.reason,
            }),
        )
        .await?;

        let response = transfer_json(&created);
        self.save_response(
            tx,
            session,
            TRANSFER_CREATE_SCOPE,
            &request.idempotency_key,
            201,
            &response,
        )
        .await?;
        Ok(TransferActionResult {
            status_code: 201,
            response,
        })
    }

    /// 后台强制转单：仅待配送且未开始；立即换人，原 pending 申请置 `expired`。
    async fn create_forced(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request: &CreateTransferRequest,
        now: chrono::DateTime<Utc>,
    ) -> Result<TransferActionResult, AppError> {
        let order = self
            .staff_task_order(tx, session, &request.task_no, now)
            .await?;
        let task = self
            .delivery
            .lock_task(tx, &request.task_no)
            .await?
            .ok_or(AppError::NotFound)?;
        if task.status != "pending_delivery" || task.started_at.is_some() {
            // 强制转单只允许「已分配且尚未开始配送」。
            return Err(transfer_not_allowed(&task));
        }
        validate_task_transferable(&task)?;
        let from_courier_id = task.courier_id.ok_or_else(|| transfer_not_allowed(&task))?;
        self.lock_available_courier(tx, request.to_courier_id)
            .await?;
        if request.to_courier_id == from_courier_id {
            return Err(AppError::Validation(vec![FieldError::new(
                "to_courier_id",
                "接收方不能是当前责任人",
            )]));
        }

        if !self
            .delivery
            .force_transfer_task(tx, &request.task_no, from_courier_id, request.to_courier_id)
            .await?
        {
            return Err(transfer_not_allowed(&task));
        }
        self.delivery
            .expire_pending_transfers(tx, task.task_id, now)
            .await?;
        let created = self
            .delivery
            .create_pending_transfer(
                tx,
                task.task_id,
                &request.task_no,
                from_courier_id,
                request.to_courier_id,
                "staff",
                &request.reason,
                None,
                now,
            )
            .await?
            .ok_or_else(|| state_conflict(&task))?;
        if !self
            .delivery
            .mark_transfer_decided(tx, created.request_id, "pending", "accepted", now)
            .await?
        {
            return Err(state_conflict(&task));
        }
        let decided = TransferRequestRecord {
            status: "accepted".to_owned(),
            decided_at: Some(now),
            ..created
        };
        self.append_audit(
            tx,
            session,
            request.request_id.as_deref(),
            "delivery.transfer.forced",
            &decided,
            json!({
                "from_courier_id": decided.from_courier_id,
                "to_courier_id": decided.to_courier_id,
                "reason": decided.reason,
                "force": true,
            }),
        )
        .await?;
        let updated = self
            .delivery
            .find_task(tx, &request.task_no)
            .await?
            .ok_or(AppError::NotFound)?;
        self.enqueue_assigned_event(tx, &updated, order.customer_id.get(), now)
            .await?;
        self.enqueue_transfer_event(
            tx,
            "delivery.transfer_decided",
            &decided,
            &updated,
            json!({
                "status": "accepted",
                "force": true,
                "from_courier_id": decided.from_courier_id,
                "to_courier_id": decided.to_courier_id,
                "reason": decided.reason,
            }),
        )
        .await?;

        let response = transfer_json(&decided);
        self.save_response(
            tx,
            session,
            TRANSFER_CREATE_SCOPE,
            &request.idempotency_key,
            201,
            &response,
        )
        .await?;
        Ok(TransferActionResult {
            status_code: 201,
            response,
        })
    }

    /// 后台入口：锁订单 + 四维范围（强制转单）。
    async fn staff_task_order(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        task_no: &str,
        now: chrono::DateTime<Utc>,
    ) -> Result<OrderSnapshot, AppError> {
        let header = self
            .delivery
            .find_task_header(tx, task_no)
            .await?
            .ok_or(AppError::NotFound)?;
        let order = self
            .trade
            .lock_order_by_no(tx, &header.order_no)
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
        Ok(order)
    }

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

    async fn lock_available_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<CourierRecord, AppError> {
        self.delivery
            .lock_available_courier(tx, courier_id)
            .await?
            .ok_or(AppError::CourierUnavailable { courier_id })
    }

    /// 幂等占位：重放返回首次响应；同键不同参 409；首次返回 `None`。
    async fn replay_or_claim(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        scope: &str,
        key: &str,
        hash: &str,
    ) -> Result<Option<TransferActionResult>, AppError> {
        match self
            .platform
            .claim_idempotency(tx, session.session.identity_id, scope, key, hash)
            .await?
        {
            IdempotencyOutcome::Replay {
                response_code,
                response_body,
            } => Ok(Some(TransferActionResult {
                status_code: u16::try_from(response_code).unwrap_or(200),
                response: response_body,
            })),
            IdempotencyOutcome::Conflict => Err(AppError::IdempotencyKeyReused),
            IdempotencyOutcome::Proceed => Ok(None),
        }
    }

    /// 履约事件入队：转单生效后新责任人（`delivery.assigned`）。
    async fn enqueue_assigned_event(
        &self,
        tx: &mut dyn TransactionHandle,
        task: &DeliveryTaskRecord,
        customer_id: i64,
        now: chrono::DateTime<Utc>,
    ) -> Result<(), AppError> {
        let dedupe = format!(
            "delivery.assigned:{}:{}:{}",
            task.task_no,
            task.courier_id.unwrap_or(0),
            task.version
        );
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "delivery.assigned",
                    aggregate_type: "delivery_task",
                    aggregate_id: task.task_id,
                    payload: json!({
                        "task_id": task.task_id,
                        "task_no": task.task_no,
                        "order_id": task.order_id,
                        "order_no": task.order_no,
                        "customer_id": customer_id,
                        "courier_id": task.courier_id,
                        "courier_name": task.courier_name,
                        "courier_phone": task.courier_phone,
                        "assigned_at": now,
                    }),
                    dedupe_key: Some(&dedupe),
                },
            )
            .await?;
        Ok(())
    }

    /// 转单事件入队（申请 / 决定）：只落 outbox 供后续触达，不写站内通知节点。
    async fn enqueue_transfer_event(
        &self,
        tx: &mut dyn TransactionHandle,
        event_type: &str,
        request: &TransferRequestRecord,
        task: &DeliveryTaskRecord,
        extra: Value,
    ) -> Result<(), AppError> {
        let mut payload = json!({
            "request_id": request.request_id,
            "task_id": task.task_id,
            "task_no": task.task_no,
            "order_id": task.order_id,
            "order_no": task.order_no,
            "from_courier_id": request.from_courier_id,
            "to_courier_id": request.to_courier_id,
            "initiated_by": request.initiated_by,
            "reason": request.reason,
        });
        if let (Some(target), Some(extra_obj)) = (payload.as_object_mut(), extra.as_object()) {
            for (key, value) in extra_obj {
                target.insert(key.clone(), value.clone());
            }
        }
        let dedupe = format!("{event_type}:{}", request.request_id);
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type,
                    aggregate_type: "transfer_request",
                    aggregate_id: request.request_id,
                    payload,
                    dedupe_key: Some(&dedupe),
                },
            )
            .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        event: &str,
        transfer: &TransferRequestRecord,
        after: Value,
    ) -> Result<(), AppError> {
        let mut audit = AuditEntry::ok(event, "transfer_request", Some(transfer.request_id));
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
        status_code: u16,
        response: &Value,
    ) -> Result<(), AppError> {
        self.platform
            .save_idempotent_response(
                tx,
                session.session.identity_id,
                scope,
                key,
                i32::from(status_code),
                response,
            )
            .await
    }
}

fn validate_create(request: &CreateTransferRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.task_no.trim().is_empty() {
        errors.push(FieldError::new("task_no", "任务号不能为空"));
    }
    if request.to_courier_id <= 0 {
        errors.push(FieldError::new("to_courier_id", "接收配送员 id 必须为正数"));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "转单必须填写原因"));
    }
    if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "原因不得超过 200 字"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "转单必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_decision(request: &TransferDecisionRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.transfer_request_id <= 0 {
        errors.push(FieldError::new("request_id", "转单申请 id 必须为正数"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "转单操作必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// D9 前置：未代收、未签收、任务处于待配送或配送中。
fn validate_task_transferable(task: &DeliveryTaskRecord) -> Result<(), AppError> {
    if task.collected_cent > 0 {
        return Err(transfer_not_allowed(task));
    }
    match task.status.as_str() {
        "pending_delivery" | "delivering" => Ok(()),
        _ => Err(transfer_not_allowed(task)),
    }
}

fn transfer_json(request: &TransferRequestRecord) -> Value {
    json!({
        "request_id": request.request_id,
        "task_no": request.task_no,
        "from_courier_id": request.from_courier_id,
        "to_courier_id": request.to_courier_id,
        "status": request.status,
        "reason": request.reason,
        "proof_file_id": request.proof_file_id,
    })
}

fn transfer_not_allowed(task: &DeliveryTaskRecord) -> AppError {
    AppError::TransferNotAllowed {
        current_status: task.status.clone(),
        allowed_actions: task_allowed_actions_for(&task.status),
    }
}

fn transfer_blocked(task: &DeliveryTaskRecord) -> AppError {
    AppError::TransferNotAllowed {
        current_status: task.status.clone(),
        allowed_actions: transfer_blocked_actions_for(&task.status),
    }
}

fn state_conflict(task: &DeliveryTaskRecord) -> AppError {
    AppError::StateConflict {
        current_status: task.status.clone(),
        allowed_actions: task_allowed_actions_for(&task.status),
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
                warn!(error = %rollback_err, "转单用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
