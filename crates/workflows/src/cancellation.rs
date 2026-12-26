//! 出库后取消用例（M3-09，Q01 / state-machines §1.4）。
//!
//! 三个入口：
//! - `POST /orders/{order_no}/cancellations`：后台 `order.edit` + 数据范围；仅允许已出库订单
//!   （`pending_assign`/`pending_grab`/`pending_delivery`/`delivering`），建取消单（`QX`）与
//!   随单退货入库单（`RT`）；**不改订单主状态、不动库存**。
//! - `GET /cancellations/{cancel_no}`：后台 `order.view` + 数据范围。
//! - `POST /cancellations/{cancel_no}/withdraw`：后台 `order.edit` + 数据范围；取消单与退货入库单
//!   均置 `cancelled`，订单主状态、库存与配送任务均不变（U96）。
//!
//! 口径（§1.4.4）：取消单的创建/撤销都不回写 `orders.status`，订单主状态的唯一变更点是
//! 退货入库单验收完成（见 `return_accept.rs`）。同一订单同时只允许一张有效取消单
//! （`ux_cancellations_active` 兜底）。
//!
//! 锁序（AGENTS.md R3）：
//! - 创建 = 订单（`FOR UPDATE`）→ 取消单（INSERT）→ 退货入库单（INSERT）；
//! - 撤销 = 退货入库单（`FOR UPDATE`）→ 取消单（`FOR UPDATE`），不锁订单。
//!
//! 幂等（R7）：`cancellation.create` 摘要 = `order_no + reason + items[] + collected_handling`；
//! `cancellation.withdraw` 摘要 = `cancel_no`；唯一键按操作者隔离。

use std::collections::BTreeSet;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, OrderId, ShopTimeZone, TransactionHandle};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AuditEntry, AuditResult, CancellationRecord, IdempotencyOutcome, NewCancellation,
    NewCancellationInbound, NewCancellationInboundItem, PlatformFacade, ReturnInboundFacade,
    SessionView, TradeFacade,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::order::ensure_staff_scope;

/// 出库后取消创建幂等作用域（与契约一致）。
pub const CREATE_CANCELLATION_SCOPE: &str = "cancellation.create";
/// 撤销取消幂等作用域（与契约一致）。
pub const WITHDRAW_CANCELLATION_SCOPE: &str = "cancellation.withdraw";
/// 取消单号前缀（PRD §2.3）。
pub const CANCELLATION_PREFIX: &str = "QX";
/// 随单退货入库单号前缀（PRD §2.3）。
pub const CANCELLATION_INBOUND_PREFIX: &str = "RT";

/// 取消单应退明细（销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancellationItemInput {
    pub order_item_id: i64,
    pub qty: i64,
}

/// 创建出库后取消请求（`POST /orders/{order_no}/cancellations`）。
#[derive(Debug, Clone)]
pub struct CreateCancellationRequest {
    pub order_no: String,
    pub reason: String,
    pub items: Vec<CancellationItemInput>,
    pub collected_handling: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 撤销取消请求（`POST /cancellations/{cancel_no}/withdraw`）。
#[derive(Debug, Clone)]
pub struct WithdrawCancellationRequest {
    pub cancel_no: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 用例结果：`created` 决定 201/200，`replayed` 表示同键重放。
#[derive(Debug, Clone)]
pub struct CancellationResult {
    pub replayed: bool,
    pub created: bool,
    pub response: Value,
}

/// 出库后取消用例。
#[derive(Clone)]
pub struct CancellationWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    returns: Arc<ReturnInboundFacade>,
}

impl CancellationWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        returns: Arc<ReturnInboundFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            returns,
        }
    }

    /// 创建取消单与随单退货入库单（U84）。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        request: &CreateCancellationRequest,
    ) -> Result<CancellationResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_create(request)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let request_hash = create_request_hash(request);
        let mut items = request.items.clone();
        items.sort_by_key(|item| item.order_item_id);

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    CREATE_CANCELLATION_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(CancellationResult {
                        replayed: true,
                        created: false,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序（R3）：订单（FOR UPDATE）→ 取消单（INSERT）→ 退货入库单（INSERT）。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "order.edit",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                order.placed_at,
                now,
            )?;

            if !is_post_outbound(&order.status) {
                let allowed_actions = if is_pre_outbound(&order.status) {
                    vec!["cancel".to_owned()]
                } else {
                    allowed_actions_for(&order.status)
                };
                return Err(AppError::CancellationNotAllowed {
                    current_status: order.status.clone(),
                    allowed_actions,
                });
            }
            if self
                .trade
                .find_active_cancellation(&mut *tx, order.order_id)
                .await?
                .is_some()
            {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: vec![
                        "withdraw_cancellation".to_owned(),
                        "accept_return".to_owned(),
                    ],
                });
            }
            // 拒收退回等 pending 入库单与取消单互斥：同一订单只能留一张待验收 RT。
            if self
                .returns
                .has_pending_for_order(&mut *tx, order.order_id.get())
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: vec!["accept_return".to_owned()],
                });
            }

            let detail = self
                .trade
                .find_order_detail(&mut *tx, &request.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order_qty = detail
                .items
                .iter()
                .map(|item| (item.order_item_id, item.qty))
                .collect::<std::collections::BTreeMap<_, _>>();
            for (index, item) in request.items.iter().enumerate() {
                match order_qty.get(&item.order_item_id) {
                    None => {
                        return Err(AppError::Validation(vec![FieldError::at(
                            index,
                            format!("items[{index}].order_item_id"),
                            "订单行不属于该订单",
                        )]));
                    }
                    Some(&qty) if item.qty != qty => {
                        return Err(AppError::Validation(vec![FieldError::at(
                            index,
                            format!("items[{index}].qty"),
                            format!("出库后取消必须整单，应退数量必须等于订单数量 {qty}"),
                        )]));
                    }
                    Some(_) => {}
                }
            }
            let requested_ids = request
                .items
                .iter()
                .map(|item| item.order_item_id)
                .collect::<BTreeSet<_>>();
            let missing = detail
                .items
                .iter()
                .filter(|line| !requested_ids.contains(&line.order_item_id))
                .map(|line| line.order_item_id.to_string())
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "items",
                    format!("出库后取消必须整单，缺少订单行：{}", missing.join(",")),
                )]));
            }
            if order.collected_cent > 0 && request.collected_handling.is_none() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "collected_handling",
                    "订单已有代收金额，必须登记处置方式",
                )]));
            }

            let cancel_no = self
                .platform
                .next_document_no(&mut *tx, CANCELLATION_PREFIX, business_date)
                .await?;
            let inbound_no = self
                .platform
                .next_document_no(&mut *tx, CANCELLATION_INBOUND_PREFIX, business_date)
                .await?;

            let cancellation_id = self
                .trade
                .create_cancellation(
                    &mut *tx,
                    &NewCancellation {
                        cancel_no: cancel_no.as_str().to_owned(),
                        order_id: order.order_id,
                        reason: request.reason.clone(),
                        collected_handling: request.collected_handling.clone(),
                        initiated_by: Some(session.session.user_id),
                    },
                )
                .await?;
            let inbound = self
                .returns
                .create_cancellation(
                    &mut *tx,
                    &NewCancellationInbound {
                        inbound_no: inbound_no.as_str().to_owned(),
                        cancellation_id,
                        order_id: order.order_id.get(),
                        warehouse_id: order.warehouse_id,
                        items: items
                            .iter()
                            .map(|item| NewCancellationInboundItem {
                                order_item_id: item.order_item_id,
                                qty_expected: item.qty,
                            })
                            .collect(),
                    },
                )
                .await?;

            self.append_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "cancellation.created",
                cancellation_id,
                json!({
                    "order_no": order.order_no,
                    "cancel_no": cancel_no.as_str(),
                    "reason": request.reason,
                    "items": items.iter().map(|item| json!({
                        "order_item_id": item.order_item_id,
                        "qty": item.qty,
                    })).collect::<Vec<_>>(),
                    "collected_handling": request.collected_handling,
                    "return_inbound_no": inbound.inbound_no,
                    "order_status": order.status,
                }),
            )
            .await?;

            let record = self
                .trade
                .find_cancellation_by_no(&mut *tx, cancel_no.as_str())
                .await?
                .ok_or_else(|| AppError::Internal("取消单落库后读不到".to_owned()))?;
            let response = cancellation_json(&record);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    CREATE_CANCELLATION_SCOPE,
                    &request.idempotency_key,
                    201,
                    &response,
                )
                .await?;
            Ok(CancellationResult {
                replayed: false,
                created: true,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 查询取消单（含入库单进度）。
    pub async fn get(
        &self,
        session: Option<&SessionView>,
        cancel_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if cancel_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "cancel_no",
                "取消单号不能为空",
            )]));
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .trade
                .find_cancellation_by_no(&mut *tx, cancel_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "order.view",
                record.order_warehouse_id.get(),
                record.order_customer_salesperson_id,
                record.order_salesperson_id,
                record.order_placed_at,
                now,
            )?;
            Ok(cancellation_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    /// 撤销取消（U96）：取消单与退货入库单均置 `cancelled`，订单/库存/任务不变。
    pub async fn withdraw(
        &self,
        session: Option<&SessionView>,
        request: &WithdrawCancellationRequest,
    ) -> Result<CancellationResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_withdraw(request)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({"cancel_no": request.cancel_no}));

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    WITHDRAW_CANCELLATION_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(CancellationResult {
                        replayed: true,
                        created: false,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let found = self
                .trade
                .find_cancellation_by_no(&mut *tx, &request.cancel_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "order.edit",
                found.order_warehouse_id.get(),
                found.order_customer_salesperson_id,
                found.order_salesperson_id,
                found.order_placed_at,
                now,
            )?;
            if found.status != "awaiting_return" {
                return Err(AppError::StateConflict {
                    current_status: found.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            let inbound_no = found.return_inbound_no.clone().ok_or_else(|| {
                AppError::Internal(format!("取消单 {} 缺少随单退货入库单", found.cancel_no))
            })?;

            // 锁序（R3）：退货入库单（FOR UPDATE）→ 取消单（FOR UPDATE）。
            let inbound = self
                .returns
                .lock_by_no(&mut *tx, &inbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if inbound.status != "pending" {
                return Err(AppError::StateConflict {
                    current_status: inbound.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            let cancellation = self
                .trade
                .lock_cancellation_by_no(&mut *tx, &request.cancel_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if cancellation.status != "awaiting_return" {
                return Err(AppError::StateConflict {
                    current_status: cancellation.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if self
                .trade
                .cancel_cancellation(&mut *tx, cancellation.cancellation_id, now)
                .await?
                != 1
            {
                return Err(AppError::StateConflict {
                    current_status: cancellation.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if !self
                .returns
                .mark_cancelled(&mut *tx, inbound.inbound_id)
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: inbound.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            self.append_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                "cancellation.withdrawn",
                cancellation.cancellation_id,
                json!({
                    "order_no": cancellation.order_no,
                    "cancel_no": cancellation.cancel_no,
                    "return_inbound_no": inbound.inbound_no,
                    "from": "awaiting_return",
                    "to": "cancelled",
                }),
            )
            .await?;

            let record = self
                .trade
                .find_cancellation_by_no(&mut *tx, &request.cancel_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = cancellation_json(&record);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    WITHDRAW_CANCELLATION_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(CancellationResult {
                replayed: false,
                created: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        action: &str,
        cancellation_id: i64,
        after: Value,
    ) -> Result<(), AppError> {
        let mut audit = AuditEntry::ok(action, "cancellation", Some(cancellation_id));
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

/// 出库后（可创建取消单）的订单状态。
#[must_use]
pub fn is_post_outbound(status: &str) -> bool {
    matches!(
        status,
        "pending_assign" | "pending_grab" | "pending_delivery" | "delivering"
    )
}

/// 签收/拒收胜出后作废该订单的有效取消单与其待验收入库单（同事务，锁序 RT → 取消单）。
///
/// 调用方必须已持有订单行锁（签收/拒收均已先锁订单与任务），
/// 保证与创建取消单（订单 → 取消单 → RT）互斥。
pub(crate) async fn cancel_active_cancellation(
    trade: &TradeFacade,
    returns: &ReturnInboundFacade,
    tx: &mut dyn TransactionHandle,
    order_id: OrderId,
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    let Some(active) = trade.find_active_cancellation(tx, order_id).await? else {
        return Ok(());
    };
    if active.status != "awaiting_return" {
        return Ok(());
    }
    if let Some(inbound_no) = active.return_inbound_no.as_deref() {
        if let Some(inbound) = returns.lock_by_no(tx, inbound_no).await? {
            if inbound.status == "pending" {
                returns.mark_cancelled(tx, inbound.inbound_id).await?;
            }
        }
    }
    trade
        .cancel_cancellation(tx, active.cancellation_id, now)
        .await?;
    Ok(())
}

fn is_pre_outbound(status: &str) -> bool {
    matches!(
        status,
        "pending_payment" | "pending_print" | "pending_outbound"
    )
}

/// 取消单 JSON（契约 `Cancellation`）。
#[must_use]
pub fn cancellation_json(record: &CancellationRecord) -> Value {
    json!({
        "cancel_no": record.cancel_no,
        "order_no": record.order_no,
        "status": record.status,
        "reason": record.reason,
        "items": record.items.iter().map(|item| json!({
            "order_item_id": item.order_item_id,
            "qty": item.qty,
        })).collect::<Vec<_>>(),
        "collected_handling": record.collected_handling,
        "return_inbound_no": record.return_inbound_no,
        "order_status": record.order_status,
        "created_at": record.created_at,
        "completed_at": record.completed_at,
    })
}

fn validate_create(request: &CreateCancellationRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.order_no.trim().is_empty() {
        errors.push(FieldError::new("order_no", "订单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "出库后取消必须携带幂等键",
        ));
    }
    if request.reason.trim().is_empty() {
        errors.push(FieldError::new("reason", "取消原因不能为空"));
    }
    if request.reason.chars().count() > 200 {
        errors.push(FieldError::new("reason", "取消原因不能超过 200 字"));
    }
    if request.items.is_empty() {
        errors.push(FieldError::new("items", "应退明细不能为空"));
    }
    let mut seen = BTreeSet::new();
    for (index, item) in request.items.iter().enumerate() {
        if item.qty < 1 {
            errors.push(FieldError::at(
                index,
                format!("items[{index}].qty"),
                "应退数量必须大于 0",
            ));
        }
        if !seen.insert(item.order_item_id) {
            errors.push(FieldError::at(
                index,
                format!("items[{index}].order_item_id"),
                "同一订单行不得重复上报",
            ));
        }
    }
    if let Some(handling) = &request.collected_handling {
        if !matches!(handling.as_str(), "none" | "refund_to_customer" | "keep") {
            errors.push(FieldError::new(
                "collected_handling",
                "代收处置方式只能是 none / refund_to_customer / keep",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_withdraw(request: &WithdrawCancellationRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.cancel_no.trim().is_empty() {
        errors.push(FieldError::new("cancel_no", "取消单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "撤销取消必须携带幂等键"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn create_request_hash(request: &CreateCancellationRequest) -> String {
    let mut items = request
        .items
        .iter()
        .map(|item| (item.order_item_id, item.qty))
        .collect::<Vec<_>>();
    items.sort_unstable();
    quote_version_hash(&json!({
        "order_no": request.order_no,
        "reason": request.reason,
        "items": items,
        "collected_handling": request.collected_handling,
    }))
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
                warn!(error = %rollback_err, "取消单用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(items: Vec<CancellationItemInput>) -> CreateCancellationRequest {
        CreateCancellationRequest {
            order_no: "XS202612190001".to_owned(),
            reason: "客户临时取消".to_owned(),
            items,
            collected_handling: None,
            idempotency_key: "key-1".to_owned(),
            request_id: None,
        }
    }

    #[test]
    fn create_validation_rejects_empty_items_and_bad_qty() {
        let err = validate_create(&request(Vec::new())).expect_err("空明细必须 422");
        assert_eq!(err.code(), "VALIDATION_FAILED");

        let err = validate_create(&request(vec![CancellationItemInput {
            order_item_id: 1,
            qty: 0,
        }]))
        .expect_err("数量 0 必须 422");
        assert_eq!(err.code(), "VALIDATION_FAILED");
    }

    #[test]
    fn create_validation_rejects_duplicate_lines_and_bad_handling() {
        let err = validate_create(&request(vec![
            CancellationItemInput {
                order_item_id: 1,
                qty: 1,
            },
            CancellationItemInput {
                order_item_id: 1,
                qty: 2,
            },
        ]))
        .expect_err("重复订单行必须 422");
        assert_eq!(err.code(), "VALIDATION_FAILED");

        let mut bad = request(vec![CancellationItemInput {
            order_item_id: 1,
            qty: 1,
        }]);
        bad.collected_handling = Some("refund".to_owned());
        let err = validate_create(&bad).expect_err("非法处置方式必须 422");
        assert_eq!(err.code(), "VALIDATION_FAILED");
    }

    #[test]
    fn request_hash_is_order_independent_for_items() {
        let first = create_request_hash(&request(vec![
            CancellationItemInput {
                order_item_id: 2,
                qty: 3,
            },
            CancellationItemInput {
                order_item_id: 1,
                qty: 5,
            },
        ]));
        let second = create_request_hash(&request(vec![
            CancellationItemInput {
                order_item_id: 1,
                qty: 5,
            },
            CancellationItemInput {
                order_item_id: 2,
                qty: 3,
            },
        ]));
        assert_eq!(first, second);
    }
}
