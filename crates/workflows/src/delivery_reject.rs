//! 拒收与退回用例（M3-08，D10 / O14 / §3.6）。
//!
//! 两个入口共用本文件：
//! - `POST /delivery-tasks/{task_no}/reject`：配送员（责任人）或后台 `delivery.manage` 登记；
//!   `retry` 走 D10/O16（任务与订单同向回 `pending_delivery`，清 `started_at`、
//!   写 `abnormal_reason`，不新建任务、不计配送费）；`return` 走 O14
//!   （建 `return_inbounds(source='delivery_rejected')` 并作废任务，订单等验收后才 `closed`）。
//! - `POST /return-inbounds/{inbound_no}/accept`：仓库 `outbound.confirm` + 仓库范围；
//!   一次性回补库存（按原出库成本）、同事务置订单 `closed`（`closed_reason='rejected'`）。
//!
//! 口径（§3.6 / C18）：
//! - 整单拒收**未收款**：不写 `collected_cent`、不建 `cash_collections`、没有配送费；
//! - 验收是整单退回语义：每行 `qty_received == qty_expected` 且
//!   `qty_restock + qty_damaged == qty_expected`，否则 422 `RETURN_QTY_EXCEEDS`；
//! - 拒收退回单与少货/取消单共用一张表，三类来源由 `source` 与关联字段隔离；
//! - 重复验收同键重放首次结果，不同键在已验收时也返回首次结果（不再回补）。
//!
//! 锁序（AGENTS.md R3）：
//! - 拒收 = 订单（`FOR UPDATE`）→ 任务（`FOR UPDATE`）→ 退货入库单（INSERT）→ 任务条件更新；
//! - 验收 = 退货入库单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 库存行（`sku_id` 升序）
//!   → 流水（INSERT）→ 订单条件更新。签收只走「订单 → 任务」，不触碰入库单，二者不成环。

use std::collections::BTreeMap;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AcceptedReturnItem, AuditEntry, AuditResult, DeliveryFacade, IdempotencyOutcome, IdentityKind,
    NewRejectedInbound, NewRejectedInboundItem, PlatformFacade, ReturnInboundFacade,
    ReturnInboundRecord, ReturnRestockLine, SessionView, TradeFacade, task_allowed_actions_for,
};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tracing::warn;

use crate::delivery_task::{ensure_courier_identity, ensure_manage, task_json};
use crate::order::ensure_staff_scope;

/// 拒收登记幂等作用域（与契约一致）。
pub const REJECT_TASK_SCOPE: &str = "task.reject";
/// 退货验收幂等作用域（与契约一致）。
pub const ACCEPT_RETURN_SCOPE: &str = "return.accept";
/// 拒收退回单号前缀（PRD §2.3）。
pub const REJECTED_INBOUND_PREFIX: &str = "RT";
/// 拒收退回验收回补的库存流水 kind（0007，与取消/少货来源隔离）。
pub const REJECTED_MOVEMENT_KIND: &str = "delivery_rejected_in";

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

/// 验收逐行上报（销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptReturnItemInput {
    pub order_item_id: i64,
    pub qty_received: i64,
    pub qty_restock: i64,
    pub qty_damaged: i64,
}

/// 退货验收请求（M3-08 只接受 `delivery_rejected` 来源）。
#[derive(Debug, Clone)]
pub struct AcceptReturnRequest {
    pub inbound_no: String,
    pub items: Vec<AcceptReturnItemInput>,
    pub remark: Option<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 退货验收结果。
#[derive(Debug, Clone)]
pub struct ReturnAcceptResult {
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
    inventory: Arc<b2b_modules::InventoryFacade>,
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
        inventory: Arc<b2b_modules::InventoryFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            delivery,
            returns,
            inventory,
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
                "task": task_json(&updated, false),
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

    /// 退货验收（M3-08 只接 `delivery_rejected`；M3-09 在同一入口扩展其他来源）。
    pub async fn accept(
        &self,
        session: Option<&SessionView>,
        request: &AcceptReturnRequest,
    ) -> Result<ReturnAcceptResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_accept(request)?;
        let now = self.clock.now();
        let request_hash = accept_request_hash(request);

        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    ACCEPT_RETURN_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(ReturnAcceptResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序：退货入库单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）。
            let inbound = self
                .returns
                .lock_by_no(&mut *tx, &request.inbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 权限与仓库范围先于任何结果回放校验，避免越权读到他人单据。
            ensure_staff_scope(
                session,
                "outbound.confirm",
                inbound.warehouse_id.get(),
                inbound.order_customer_salesperson_id,
                inbound.order_placed_at,
                now,
            )?;
            if inbound.status == "accepted" {
                let response = return_inbound_json(&inbound);
                self.platform
                    .save_idempotent_response(
                        &mut *tx,
                        session.session.identity_id,
                        ACCEPT_RETURN_SCOPE,
                        &request.idempotency_key,
                        200,
                        &response,
                    )
                    .await?;
                return Ok(ReturnAcceptResult {
                    replayed: true,
                    response,
                });
            }
            if inbound.status != "pending" {
                return Err(AppError::StateConflict {
                    current_status: inbound.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if inbound.source != "delivery_rejected" {
                return Err(AppError::Validation(vec![FieldError::new(
                    "source",
                    "该来源的退货验收将在 M3-09 接入",
                )]));
            }

            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &inbound.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if order.status != "delivering" {
                return Err(order_conflict(&order.status));
            }

            let (accepted_items, restock_lines) = validate_accept_items(&inbound, &request.items)?;

            if !self
                .returns
                .accept_rejected(
                    &mut *tx,
                    inbound.inbound_id,
                    session.session.user_id,
                    now,
                    &accepted_items,
                    request.remark.as_deref(),
                )
                .await?
            {
                return Err(AppError::StateConflict {
                    current_status: inbound.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            if !restock_lines.is_empty() {
                self.inventory
                    .restock_return(
                        &mut *tx,
                        inbound.warehouse_id,
                        inbound.inbound_id,
                        REJECTED_MOVEMENT_KIND,
                        &restock_lines,
                    )
                    .await?;
            }
            let affected = self
                .trade
                .close_after_rejection(
                    &mut *tx,
                    order.order_id,
                    "rejected",
                    Some(session.session.user_id),
                    request.request_id.as_deref(),
                )
                .await?;
            if affected != 1 {
                return Err(order_conflict(&order.status));
            }
            // 拒收登记时已作废任务；这里幂等兜底（0 行为正常）。
            self.delivery
                .cancel_for_order(&mut *tx, &order.order_no, "整单拒收退回验收")
                .await?;

            self.append_return_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                &inbound,
                &order,
                request.remark.as_deref(),
            )
            .await?;

            let accepted = self
                .returns
                .find_by_no(&mut *tx, &request.inbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = return_inbound_json(&accepted);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    ACCEPT_RETURN_SCOPE,
                    &request.idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(ReturnAcceptResult {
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

    #[allow(clippy::too_many_arguments)]
    async fn append_return_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        inbound: &ReturnInboundRecord,
        order: &b2b_modules::OrderSnapshot,
        remark: Option<&str>,
    ) -> Result<(), AppError> {
        let mut audit = AuditEntry::ok(
            "return.accepted",
            "return_inbound",
            Some(inbound.inbound_id),
        );
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "order_no": order.order_no,
            "source": inbound.source,
            "from": "pending",
            "to": "accepted",
            "order_from": "delivering",
            "order_to": "closed",
            "closed_reason": "rejected",
            "remark": remark,
        }));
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

/// 校验验收上报并生成回补计划（按 sku 聚合）。
fn validate_accept_items(
    inbound: &ReturnInboundRecord,
    inputs: &[AcceptReturnItemInput],
) -> Result<(Vec<AcceptedReturnItem>, Vec<ReturnRestockLine>), AppError> {
    let mut by_input: BTreeMap<i64, (usize, &AcceptReturnItemInput)> = BTreeMap::new();
    for (index, item) in inputs.iter().enumerate() {
        if item.qty_received < 0 || item.qty_restock < 0 || item.qty_damaged < 0 {
            return Err(AppError::Validation(vec![FieldError::at(
                index,
                format!("items[{index}]"),
                "实收/可回库/破损数量不能为负数",
            )]));
        }
        if by_input.insert(item.order_item_id, (index, item)).is_some() {
            return Err(AppError::Validation(vec![FieldError::at(
                index,
                format!("items[{index}].order_item_id"),
                "同一订单行不得重复上报",
            )]));
        }
    }
    let known = inbound
        .items
        .iter()
        .map(|item| item.order_item_id)
        .collect::<std::collections::BTreeSet<_>>();
    for (order_item_id, (index, _)) in &by_input {
        if !known.contains(order_item_id) {
            return Err(AppError::Validation(vec![FieldError::at(
                *index,
                format!("items[{index}].order_item_id"),
                "订单行不属于该退货入库单",
            )]));
        }
    }

    let mut accepted = Vec::with_capacity(inbound.items.len());
    let mut by_sku: BTreeMap<i64, (Decimal, i64, Decimal)> = BTreeMap::new();
    for line in &inbound.items {
        let (qty_received, qty_restock, qty_damaged) = match by_input.get(&line.order_item_id) {
            Some((_, input)) => (input.qty_received, input.qty_restock, input.qty_damaged),
            None => (0, 0, 0),
        };
        // 整单拒收语义：退回的是整单全部数量，实收必须等于应退。
        if qty_received != line.qty_expected {
            return Err(AppError::ReturnQtyExceeds {
                details: vec![FieldError::new(
                    format!("items[{}].qty_received", line.order_item_id),
                    format!(
                        "实收 {qty_received} 必须等于应退 {}（订单行 {}）",
                        line.qty_expected, line.order_item_id
                    ),
                )],
            });
        }
        let sum = qty_restock
            .checked_add(qty_damaged)
            .ok_or_else(|| AppError::Internal("退货数量溢出".to_owned()))?;
        if sum != line.qty_expected {
            return Err(AppError::ReturnQtyExceeds {
                details: vec![FieldError::new(
                    format!("items[{}].qty_restock", line.order_item_id),
                    format!(
                        "可回库 {qty_restock} + 破损 {qty_damaged} 必须等于应退 {}（订单行 {}）",
                        line.qty_expected, line.order_item_id
                    ),
                )],
            });
        }
        accepted.push(AcceptedReturnItem {
            order_item_id: line.order_item_id,
            qty_received,
            qty_restock,
            qty_damaged,
        });

        if qty_restock == 0 {
            continue;
        }
        let unit_cost = line.unit_cost.ok_or_else(|| {
            AppError::Internal(format!(
                "退货入库单缺少原出库成本：inbound={} order_item={}",
                inbound.inbound_no, line.order_item_id
            ))
        })?;
        let qty_base = qty_restock
            .checked_mul(line.factor_to_base)
            .ok_or_else(|| AppError::Internal("退货回补数量溢出".to_owned()))?;
        let amount = unit_cost
            .checked_mul(Decimal::from(qty_base))
            .ok_or_else(|| AppError::Internal("退货回补金额溢出".to_owned()))?;
        let entry = by_sku
            .entry(line.sku_id.get())
            .or_insert((unit_cost, 0, Decimal::ZERO));
        entry.1 = entry
            .1
            .checked_add(qty_base)
            .ok_or_else(|| AppError::Internal("退货回补数量溢出".to_owned()))?;
        entry.2 += amount;
    }

    let restock = by_sku
        .into_iter()
        .map(
            |(sku_id, (unit_cost, qty_base, amount))| ReturnRestockLine {
                sku_id: b2b_core::SkuId::new(sku_id),
                qty_base,
                unit_cost,
                amount,
            },
        )
        .collect();

    Ok((accepted, restock))
}

fn return_inbound_json(inbound: &ReturnInboundRecord) -> Value {
    json!({
        "inbound_no": inbound.inbound_no,
        "source": inbound.source,
        "cancel_no": Value::Null,
        "delivery_task_no": inbound.delivery_task_no,
        "order_no": inbound.order_no,
        "warehouse_id": inbound.warehouse_id.get(),
        "status": inbound.status,
        "items": inbound.items.iter().map(|item| json!({
            "order_item_id": item.order_item_id,
            "qty_expected": item.qty_expected,
            "qty_received": item.qty_received,
            "qty_restock": item.qty_restock,
            "qty_damaged": item.qty_damaged,
        })).collect::<Vec<_>>(),
        "accepted_by": inbound.accepted_by,
        "accepted_at": inbound.accepted_at,
        "order_status": inbound.order_status,
        "remark": inbound.remark,
    })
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

fn validate_accept(request: &AcceptReturnRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.inbound_no.trim().is_empty() {
        errors.push(FieldError::new("inbound_no", "入库单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "退货验收必须携带幂等键"));
    }
    if request.items.is_empty() {
        errors.push(FieldError::new("items", "验收明细不能为空"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn accept_request_hash(request: &AcceptReturnRequest) -> String {
    let mut items = request
        .items
        .iter()
        .map(|item| {
            (
                item.order_item_id,
                item.qty_received,
                item.qty_restock,
                item.qty_damaged,
            )
        })
        .collect::<Vec<_>>();
    items.sort_unstable();
    quote_version_hash(&json!({
        "inbound_no": request.inbound_no,
        "items": items,
        "remark": request.remark,
    }))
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

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::{SkuId, WarehouseId};
    use chrono::{TimeZone, Utc};

    fn inbound(items: Vec<b2b_modules::ReturnInboundItemRecord>) -> ReturnInboundRecord {
        ReturnInboundRecord {
            inbound_id: 1,
            inbound_no: "RT1".to_owned(),
            source: "delivery_rejected".to_owned(),
            order_id: 1,
            order_no: "XS1".to_owned(),
            order_status: "delivering".to_owned(),
            order_customer_salesperson_id: None,
            order_placed_at: Utc.with_ymd_and_hms(2026, 12, 19, 1, 0, 0).unwrap(),
            warehouse_id: WarehouseId::new(1),
            delivery_task_id: Some(1),
            delivery_task_no: Some("PS1".to_owned()),
            status: "pending".to_owned(),
            accepted_by: None,
            accepted_at: None,
            remark: None,
            items,
        }
    }

    fn line(
        order_item_id: i64,
        qty: i64,
        factor: i64,
        cost: i64,
    ) -> b2b_modules::ReturnInboundItemRecord {
        line_with_sku(order_item_id, 1, qty, factor, cost)
    }

    fn line_with_sku(
        order_item_id: i64,
        sku_id: i64,
        qty: i64,
        factor: i64,
        cost: i64,
    ) -> b2b_modules::ReturnInboundItemRecord {
        b2b_modules::ReturnInboundItemRecord {
            order_item_id,
            sku_id: SkuId::new(sku_id),
            qty_expected: qty,
            qty_received: 0,
            qty_restock: 0,
            qty_damaged: 0,
            factor_to_base: factor,
            unit_cost: Some(Decimal::new(cost, 2)),
        }
    }

    #[test]
    fn full_rejection_restocks_at_original_cost() {
        let record = inbound(vec![line(1, 10, 12, 325)]);
        let (accepted, restock) = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 10,
                qty_restock: 10,
                qty_damaged: 0,
            }],
        )
        .expect("验收计划");
        assert_eq!(accepted[0].qty_restock, 10);
        assert_eq!(restock[0].qty_base, 120);
        assert_eq!(
            restock[0].amount,
            Decimal::new(39000, 2),
            "3.25 元 × 120 瓶 = 390 元"
        );
    }

    #[test]
    fn damaged_qty_never_restocks() {
        let record = inbound(vec![line(1, 10, 12, 325)]);
        let (_, restock) = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 10,
                qty_restock: 8,
                qty_damaged: 2,
            }],
        )
        .expect("验收计划");
        assert_eq!(restock[0].qty_base, 96, "破损 2 箱不回库");
    }

    #[test]
    fn received_not_equal_expected_is_422() {
        let record = inbound(vec![line(1, 10, 12, 325)]);
        for (received, restock, damaged) in [(11, 11, 0), (9, 9, 0), (0, 0, 0)] {
            let err = validate_accept_items(
                &record,
                &[AcceptReturnItemInput {
                    order_item_id: 1,
                    qty_received: received,
                    qty_restock: restock,
                    qty_damaged: damaged,
                }],
            )
            .expect_err("实收不等于应退必须 422");
            assert_eq!(err.code(), "RETURN_QTY_EXCEEDS");
            assert_eq!(err.http_status(), 422);
        }
    }

    #[test]
    fn restock_plus_damaged_must_equal_expected() {
        let record = inbound(vec![line(1, 10, 12, 325)]);
        let err = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 10,
                qty_restock: 8,
                qty_damaged: 1,
            }],
        )
        .expect_err("可回库+破损不足应退必须 422");
        assert_eq!(err.code(), "RETURN_QTY_EXCEEDS");
        assert_eq!(err.http_status(), 422);
    }

    #[test]
    fn all_damaged_no_restock_is_allowed() {
        let record = inbound(vec![line(1, 10, 12, 325)]);
        let (accepted, restock) = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 10,
                qty_restock: 0,
                qty_damaged: 10,
            }],
        )
        .expect("全破损可验收");
        assert_eq!(accepted[0].qty_damaged, 10);
        assert!(restock.is_empty(), "全破损不回库");
    }

    #[test]
    fn multi_sku_plans_one_restock_per_sku() {
        let record = inbound(vec![
            line_with_sku(1, 1, 10, 12, 325),
            line_with_sku(2, 2, 5, 6, 200),
        ]);
        let (_, restock) = validate_accept_items(
            &record,
            &[
                AcceptReturnItemInput {
                    order_item_id: 1,
                    qty_received: 10,
                    qty_restock: 10,
                    qty_damaged: 0,
                },
                AcceptReturnItemInput {
                    order_item_id: 2,
                    qty_received: 5,
                    qty_restock: 5,
                    qty_damaged: 0,
                },
            ],
        )
        .expect("多 SKU 验收计划");
        assert_eq!(restock.len(), 2, "每个 SKU 一行回补");
        assert_eq!(restock[0].sku_id.get(), 1);
        assert_eq!(restock[0].qty_base, 120);
        assert_eq!(restock[1].sku_id.get(), 2);
        assert_eq!(restock[1].qty_base, 30);
    }

    #[test]
    fn omitted_line_is_422() {
        let record = inbound(vec![line(1, 10, 12, 325)]);
        let err = validate_accept_items(&record, &[]).expect_err("缺行实收为 0，不等于应退");
        assert_eq!(err.code(), "RETURN_QTY_EXCEEDS");
        assert_eq!(err.http_status(), 422);
    }
}
