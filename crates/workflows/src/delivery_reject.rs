//! 拒收与异常重派用例（M3-08，D10 / O14 / §3.6）。
//!
//! 入口：`POST /delivery-tasks/{task_no}/reject`（配送员责任人或后台 `delivery.manage`）：
//! - `retry` 走 D10/O16（任务与订单同向回 `pending_delivery`，清 `started_at`、
//!   写 `abnormal_reason`，不新建任务、不计配送费）；
//! - `return` 走 O14（建 `return_inbounds(source='delivery_rejected')` 并作废任务，
//!   订单等验收后才 `closed`）。
//!
//! 口径（§3.6 / C18）：
//! - 整单拒收**未收款**：不写 `collected_cent`、不建 `cash_collections`、没有配送费；
//! - 已代收（`collected_cent > 0`）任务不得重派/拒收，409 的 `allowed_actions` 剔除 `reject`；
//! - 退货验收（三类来源共用）已迁至 `return_accept.rs`（M3-09）。
//!
//! 锁序（AGENTS.md R3）：
//! - 拒收 = 只读任务头（先判责任人）→ 订单（`FOR UPDATE`）→ 任务（`FOR UPDATE`）
//!   → 退货入库单（INSERT）→ 任务条件更新。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AuditEntry, AuditResult, DeliveryFacade, IdempotencyOutcome, IdentityKind, NewRejectedInbound,
    NewRejectedInboundItem, PlatformFacade, ReturnInboundFacade, SessionView, TradeFacade,
    task_allowed_actions_for,
};
use serde_json::{Value, json};
use tracing::warn;

use crate::delivery_task::{ensure_courier_identity, ensure_manage, task_json};
use crate::order::ensure_staff_scope;

/// 拒收登记幂等作用域（与契约一致）。
pub const REJECT_TASK_SCOPE: &str = "task.reject";
/// 拒收退回单号前缀（PRD §2.3）。
pub const REJECTED_INBOUND_PREFIX: &str = "RT";

/// 拒收登记动作（契约 `action`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectAction {
    /// D10/O16：异常重派，同任务回到待配送。
    Retry,
    /// O14：整单拒收退回仓库，等验收后关单。
    Return,
}

impl RejectAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Return => "return",
        }
    }
}

/// 拒收登记请求。
#[derive(Debug, Clone)]
pub struct RejectTaskRequest {
    pub task_no: String,
    pub reason: String,
    pub action: RejectAction,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 拒收登记结果；`replayed` 只影响日志，成功码统一 200。
#[derive(Debug, Clone)]
pub struct RejectTaskResult {
    pub replayed: bool,
    pub response: Value,
}

/// 拒收与退回用例。
#[derive(Clone)]
pub struct DeliveryRejectWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    delivery: Arc<DeliveryFacade>,
    returns: Arc<ReturnInboundFacade>,
}

impl DeliveryRejectWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        delivery: Arc<DeliveryFacade>,
        returns: Arc<ReturnInboundFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            delivery,
            returns,
        }
    }

    /// 拒收登记（D10 重派 / O14 退仓）。
    pub async fn reject(
        &self,
        session: Option<&SessionView>,
        request: &RejectTaskRequest,
    ) -> Result<RejectTaskResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let is_courier = session.session.identity_kind == IdentityKind::Courier;
        if !is_courier {
            ensure_manage(session)?;
        }
        validate_reject(request)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let request_hash = quote_version_hash(&json!({
            "task_no": request.task_no,
            "reason": request.reason,
            "action": request.action.as_str(),
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            if is_courier {
                ensure_courier_identity(session)?;
            }
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    REJECT_TASK_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(RejectTaskResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序：只读任务头 → 订单（`FOR UPDATE`）→ 任务（`FOR UPDATE`）。
            let header = self
                .delivery
                .find_task_header(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let courier = if is_courier {
                let courier = current_courier(&self.delivery, &mut *tx, session).await?;
                if header.courier_id != Some(courier.courier_id) {
                    // 非责任人 403，不占订单行锁（U99 同口径）。
                    return Err(AppError::Forbidden);
                }
                Some(courier)
            } else {
                None
            };
            let order = if is_courier {
                self.trade
                    .lock_order_by_no(&mut *tx, &header.order_no)
                    .await?
                    .ok_or(AppError::NotFound)?
            } else {
                let order = self
                    .trade
                    .lock_order_by_no(&mut *tx, &header.order_no)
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
                order
            };
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if let Some(courier) = courier {
                if task.courier_id != Some(courier.courier_id) {
                    return Err(AppError::Forbidden);
                }
            }
            if task.status != "delivering" {
                return Err(task_conflict(&task.status));
            }
            if order.status != "delivering" {
                return Err(order_conflict(&order.status));
            }
            // R2（M4-04 复评门禁）：在途订单已全额退款（含 refund_only）时禁止拒收 / 重派——
            // 命中返回 409 顶层 `current_status` + 空 `allowed_actions`。
            if crate::order::order_is_fully_refunded(&order) {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            let (updated, return_inbound_no) = match request.action {
                RejectAction::Retry => {
                    if !self
                        .delivery
                        .retry_delivery(&mut *tx, &request.task_no, request.reason.as_str())
                        .await?
                    {
                        return Err(task_conflict_for(&task));
                    }
                    let affected = self
                        .trade
                        .mark_delivery_status(
                            &mut *tx,
                            order.order_id,
                            "delivering",
                            "pending_delivery",
                            "delivery_retry",
                            Some(session.session.user_id),
                            request.request_id.as_deref(),
                        )
                        .await?;
                    if affected != 1 {
                        return Err(order_conflict(&order.status));
                    }
                    let updated = self
                        .delivery
                        .find_task(&mut *tx, &request.task_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    (updated, None)
                }
                RejectAction::Return => {
                    let detail = self
                        .trade
                        .find_order_detail(&mut *tx, &order.order_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    let items = detail
                        .items
                        .iter()
                        .map(|item| NewRejectedInboundItem {
                            order_item_id: item.order_item_id,
                            qty_expected: item.qty,
                        })
                        .collect::<Vec<_>>();
                    if items.is_empty() {
                        return Err(AppError::Internal("订单没有明细行，无法拒收".to_owned()));
                    }
                    // 拒收胜出：先作废该订单的有效取消单与待验收 RT（订单 → 任务 → 入库单 → 取消单），
                    // 再建拒收退回单，保证同一订单只留一张待验收 RT（与创建取消单互斥）。
                    crate::cancellation::cancel_active_cancellation(
                        &self.trade,
                        &self.returns,
                        &mut *tx,
                        order.order_id,
                        now,
                    )
                    .await?;
                    let inbound_no = self
                        .platform
                        .next_document_no(&mut *tx, REJECTED_INBOUND_PREFIX, business_date)
                        .await?;
                    let inbound = self
                        .returns
                        .create_rejected(
                            &mut *tx,
                            &NewRejectedInbound {
                                inbound_no: inbound_no.as_str().to_owned(),
                                task_id: task.task_id,
                                order_id: order.order_id.get(),
                                warehouse_id: order.warehouse_id,
                                items,
                            },
                        )
                        .await?;
                    if !self
                        .delivery
                        .reject_to_cancelled(&mut *tx, &request.task_no, request.reason.as_str())
                        .await?
                    {
                        return Err(task_conflict_for(&task));
                    }
                    let updated = self
                        .delivery
                        .find_task(&mut *tx, &request.task_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    (updated, Some(inbound.inbound_no))
                }
            };

            self.append_task_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                &updated,
                json!({
                    "from": "delivering",
                    "to": updated.status,
                    "action": request.action.as_str(),
                    "reason": request.reason,
                    "return_inbound_no": return_inbound_no,
                }),
            )
            .await?;
            let response = json!({
                "task": task_json(&updated, false, false),
                "return_inbound_no": return_inbound_no,
            });
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    REJECT_TASK_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(RejectTaskResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    async fn append_task_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        task: &b2b_modules::DeliveryTaskRecord,
        after: Value,
    ) -> Result<(), AppError> {
        let mut audit = AuditEntry::ok(
            "delivery.task.rejected",
            "delivery_task",
            Some(task.task_id),
        );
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
}

/// 当前配送员（身份已校验为 courier；档案必须存在且可用）。
async fn current_courier(
    delivery: &DeliveryFacade,
    tx: &mut dyn b2b_core::TransactionHandle,
    session: &SessionView,
) -> Result<b2b_modules::CourierRecord, AppError> {
    let courier = delivery
        .find_courier_by_identity(tx, session.session.identity_id)
        .await?
        .ok_or(AppError::Forbidden)?;
    if !courier.is_available() {
        return Err(AppError::IdentityDisabled);
    }
    Ok(courier)
}

fn validate_reject(request: &RejectTaskRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.task_no.trim().is_empty() {
        errors.push(FieldError::new("task_no", "任务号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "拒收登记必须携带幂等键"));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "拒收原因不能为空"));
    }
    if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "拒收原因不得超过 200 字"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn task_conflict(status: &str) -> AppError {
    AppError::StateConflict {
        current_status: status.to_owned(),
        allowed_actions: task_allowed_actions_for(status),
    }
}

/// 已代收任务不得重派/拒收：`allowed_actions` 不列出 `reject`（否则会引导到必然失败的请求）。
fn task_conflict_for(task: &b2b_modules::DeliveryTaskRecord) -> AppError {
    let mut allowed_actions = task_allowed_actions_for(&task.status);
    if task.collected_cent > 0 {
        allowed_actions.retain(|action| action != "reject");
    }
    AppError::StateConflict {
        current_status: task.status.clone(),
        allowed_actions,
    }
}

fn order_conflict(status: &str) -> AppError {
    AppError::StateConflict {
        current_status: status.to_owned(),
        allowed_actions: allowed_actions_for(status),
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
                warn!(error = %rollback_err, "拒收用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
