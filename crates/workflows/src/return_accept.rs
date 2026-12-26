//! 退货入库验收用例（M3-08 拒收退回 / M3-09 出库后取消与签收少货）。
//!
//! 入口：
//! - `GET /return-inbounds/{inbound_no}`：后台 `order.view` + 数据范围；
//! - `POST /return-inbounds/{inbound_no}/accept`：仓库 `outbound.confirm` + 仓库范围；
//!   一次性回补库存（按原出库成本），破损不计，同 SKU 只回补一次
//!   （`ux_movements_return_in (ref_id, sku_id)` 兜底）。
//!
//! 三类来源（`source`）：
//! - `cancel_after_outbound`：流水 `cancel_return_in`；同事务把订单置 `closed`
//!   （`closed_reason='cancelled_after_outbound'`）、取消单 `completed`、任务 `cancelled`、纸单作废；
//! - `delivery_shortage`：流水 `shortage_return_in`；**只补库存，不改订单主状态、配送费、
//!   完成时间与任务**（Q12 / C18）；
//! - `delivery_rejected`：流水 `delivery_rejected_in`；同事务把订单置 `closed`
//!   （`closed_reason='rejected'`）、任务作废、纸单作废（M3-08 口径，整单退回）。
//!
//! 数量口径（state-machines §1.4.3 R2）：
//! - 取消/少货：`qty_restock + qty_damaged <= qty_received <= qty_expected`；
//! - 整单拒收：`qty_received == qty_expected` 且 `qty_restock + qty_damaged == qty_expected`；
//! - 违者 422 `RETURN_QTY_EXCEEDS`。
//!
//! 锁序（AGENTS.md R3）：
//! - 验收（取消/拒收来源）= 订单（`FOR UPDATE`）→ 退货入库单（`FOR UPDATE`）→ 库存行（`sku_id` 升序）
//!   → 流水（INSERT，按 SKU 各一条）→ 订单条件更新 → 退款待办 → 取消单 → 送货单/版本/打印任务 → 配送任务；
//! - 少货验收只走「退货入库单 → 库存行 → 流水」，不锁订单，与签收（订单 → 任务）不成环；
//! - 签收/拒收胜出时在同事务内作废有效取消单与待验收 RT（订单 → 任务 → 入库单 → 取消单），
//!   因此取消/拒收验收统一改为**订单优先**（M3-09 评审修订，原「入库单 → 订单」与签收清理成环）。
//!
//! 退款待办：验收关闭已实付订单（`paid_cent > refunded_cent`）时同事务落一条
//! `refunds(status='pending', channel='wechat')` 与 `refund.pending` 审计，执行归 M4。
//!
//! 幂等（R7）：`return.accept` 按操作者隔离；已验收时不同键也返回首次结果，不再回补（U97/U117）。

use std::collections::BTreeMap;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone, TransactionHandle};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AcceptedReturnItem, AuditEntry, AuditResult, DeliveryFacade, DocumentFacade,
    IdempotencyOutcome, InventoryFacade, NewPendingRefund, OrderSnapshot, PlatformFacade,
    ReturnInboundFacade, ReturnInboundRecord, ReturnRestockLine, SessionView, TradeFacade,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tracing::warn;

use crate::cancellation::is_post_outbound;
use crate::order::ensure_staff_scope;

/// 退货验收幂等作用域（与契约一致）。
pub const ACCEPT_RETURN_SCOPE: &str = "return.accept";
/// 整单拒收验收回补的库存流水 kind（0007）。
pub const REJECTED_MOVEMENT_KIND: &str = "delivery_rejected_in";
/// 出库后取消验收回补的库存流水 kind。
pub const CANCEL_MOVEMENT_KIND: &str = "cancel_return_in";
/// 签收少货验收回补的库存流水 kind。
pub const SHORTAGE_MOVEMENT_KIND: &str = "shortage_return_in";
/// 退款单号前缀（PRD §2.3）。
pub const REFUND_PREFIX: &str = "TK";

/// 验收逐行上报（销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptReturnItemInput {
    pub order_item_id: i64,
    pub qty_received: i64,
    pub qty_restock: i64,
    pub qty_damaged: i64,
}

/// 退货验收请求（三类来源共用）。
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

/// 退货验收用例。
#[derive(Clone)]
pub struct ReturnAcceptWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    delivery: Arc<DeliveryFacade>,
    returns: Arc<ReturnInboundFacade>,
    inventory: Arc<InventoryFacade>,
    documents: Arc<DocumentFacade>,
}

impl ReturnAcceptWorkflow {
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
        inventory: Arc<InventoryFacade>,
        documents: Arc<DocumentFacade>,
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
            documents,
        }
    }

    /// 查询退货入库单（应退/实收/可回库/破损）。
    pub async fn get(
        &self,
        session: Option<&SessionView>,
        inbound_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        if inbound_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "inbound_no",
                "入库单号不能为空",
            )]));
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let inbound = self
                .returns
                .find_by_no(&mut *tx, inbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_staff_scope(
                session,
                "order.view",
                inbound.warehouse_id.get(),
                inbound.order_customer_salesperson_id,
                inbound.order_salesperson_id,
                inbound.order_placed_at,
                now,
            )?;
            Ok(return_inbound_json(&inbound))
        }
        .await;
        finish(tx, result).await
    }

    /// 仓库验收（唯一回补点）：三类来源分别落库存流水并推进各自的状态。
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

            // 只读投影：用于权限/仓库范围判定与来源分流，不持有行锁。
            let probe = self
                .returns
                .find_by_no(&mut *tx, &request.inbound_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 权限与仓库范围先于任何结果回放校验，避免越权读到他人单据。
            ensure_staff_scope(
                session,
                "outbound.confirm",
                probe.warehouse_id.get(),
                probe.order_customer_salesperson_id,
                probe.order_salesperson_id,
                probe.order_placed_at,
                now,
            )?;

            match probe.source.as_str() {
                "delivery_rejected" | "cancel_after_outbound" => {
                    // 锁序（R3）：订单（FOR UPDATE）→ 退货入库单（FOR UPDATE）→ 库存行 → 流水。
                    let order = self
                        .trade
                        .lock_order_by_no(&mut *tx, &probe.order_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    let inbound = self
                        .returns
                        .lock_by_no(&mut *tx, &request.inbound_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    if let Some(replayed) = self
                        .replay_if_accepted(&mut *tx, &inbound, session, request)
                        .await?
                    {
                        return Ok(replayed);
                    }
                    if inbound.status != "pending" {
                        return Err(AppError::StateConflict {
                            current_status: inbound.status.clone(),
                            allowed_actions: Vec::new(),
                        });
                    }

                    if inbound.source == "delivery_rejected" {
                        if order.status != "delivering" {
                            return Err(order_conflict(&order.status));
                        }
                        let (accepted_items, restock_lines) =
                            validate_accept_items(&inbound, &request.items)?;
                        self.mark_accepted(
                            &mut *tx,
                            &inbound,
                            session,
                            now,
                            &accepted_items,
                            request.remark.as_deref(),
                        )
                        .await?;
                        self.restock(&mut *tx, &inbound, REJECTED_MOVEMENT_KIND, &restock_lines)
                            .await?;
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
                        self.create_pending_refund(
                            &mut *tx,
                            session,
                            &order,
                            "delivery_rejected",
                            "rejected",
                            request.request_id.as_deref(),
                            now,
                        )
                        .await?;
                        // 纸单作废先于任务作废（订单 → 送货单/版本/打印任务 → 任务）。
                        self.documents
                            .void_note_for_order(&mut *tx, &order.order_no, "rejected")
                            .await?;
                        // 拒收登记时已作废任务；这里幂等兜底（0 行为正常）。
                        self.delivery
                            .cancel_for_order(&mut *tx, &order.order_no, "整单拒收退回验收")
                            .await?;
                        self.append_return_audit(
                            &mut *tx,
                            session,
                            request.request_id.as_deref(),
                            &inbound,
                            "delivering",
                            "closed",
                            Some("rejected"),
                            request.remark.as_deref(),
                        )
                        .await?;
                    } else {
                        if !is_post_outbound(&order.status) {
                            return Err(order_conflict(&order.status));
                        }
                        let (accepted_items, restock_lines) =
                            validate_accept_items(&inbound, &request.items)?;
                        self.mark_accepted(
                            &mut *tx,
                            &inbound,
                            session,
                            now,
                            &accepted_items,
                            request.remark.as_deref(),
                        )
                        .await?;
                        self.restock(&mut *tx, &inbound, CANCEL_MOVEMENT_KIND, &restock_lines)
                            .await?;
                        // 订单主状态唯一回写点（state-machines §1.4.4）：
                        // closed + cancelled_after_outbound。
                        let affected = self
                            .trade
                            .close_after_cancellation(
                                &mut *tx,
                                order.order_id,
                                &order.status,
                                "cancelled_after_outbound",
                                Some(session.session.user_id),
                                request.request_id.as_deref(),
                            )
                            .await?;
                        if affected != 1 {
                            return Err(order_conflict(&order.status));
                        }
                        self.create_pending_refund(
                            &mut *tx,
                            session,
                            &order,
                            "cancel_after_outbound",
                            "cancelled_after_outbound",
                            request.request_id.as_deref(),
                            now,
                        )
                        .await?;
                        let cancellation_id = inbound.cancellation_id.ok_or_else(|| {
                            AppError::Internal(format!(
                                "取消来源退货入库单缺少取消单：{}",
                                inbound.inbound_no
                            ))
                        })?;
                        if self
                            .trade
                            .complete_cancellation(&mut *tx, cancellation_id, now)
                            .await?
                            != 1
                        {
                            return Err(AppError::StateConflict {
                                current_status: "completed".to_owned(),
                                allowed_actions: Vec::new(),
                            });
                        }
                        self.documents
                            .void_note_for_order(
                                &mut *tx,
                                &order.order_no,
                                "cancelled_after_outbound",
                            )
                            .await?;
                        self.delivery
                            .cancel_for_order(&mut *tx, &order.order_no, "出库后取消验收")
                            .await?;
                        self.append_return_audit(
                            &mut *tx,
                            session,
                            request.request_id.as_deref(),
                            &inbound,
                            &order.status,
                            "closed",
                            Some("cancelled_after_outbound"),
                            request.remark.as_deref(),
                        )
                        .await?;
                    }
                }
                "delivery_shortage" => {
                    // Q12：只补库存，不改订单主状态、配送费、完成时间与任务；
                    // 不锁订单，只走「入库单 → 库存行 → 流水」。
                    let inbound = self
                        .returns
                        .lock_by_no(&mut *tx, &request.inbound_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    if let Some(replayed) = self
                        .replay_if_accepted(&mut *tx, &inbound, session, request)
                        .await?
                    {
                        return Ok(replayed);
                    }
                    if inbound.status != "pending" {
                        return Err(AppError::StateConflict {
                            current_status: inbound.status.clone(),
                            allowed_actions: Vec::new(),
                        });
                    }
                    let (accepted_items, restock_lines) =
                        validate_accept_items(&inbound, &request.items)?;
                    self.mark_accepted(
                        &mut *tx,
                        &inbound,
                        session,
                        now,
                        &accepted_items,
                        request.remark.as_deref(),
                    )
                    .await?;
                    self.restock(&mut *tx, &inbound, SHORTAGE_MOVEMENT_KIND, &restock_lines)
                        .await?;
                    let status = inbound.order_status.clone();
                    self.append_return_audit(
                        &mut *tx,
                        session,
                        request.request_id.as_deref(),
                        &inbound,
                        &status,
                        &status,
                        None,
                        request.remark.as_deref(),
                    )
                    .await?;
                }
                other => {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "source",
                        format!("不支持的退货来源：{other}"),
                    )]));
                }
            }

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

    async fn replay_if_accepted(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound: &ReturnInboundRecord,
        session: &SessionView,
        request: &AcceptReturnRequest,
    ) -> Result<Option<ReturnAcceptResult>, AppError> {
        if inbound.status != "accepted" {
            return Ok(None);
        }
        let response = return_inbound_json(inbound);
        self.platform
            .save_idempotent_response(
                tx,
                session.session.identity_id,
                ACCEPT_RETURN_SCOPE,
                &request.idempotency_key,
                200,
                &response,
            )
            .await?;
        Ok(Some(ReturnAcceptResult {
            replayed: true,
            response,
        }))
    }

    /// 验收关闭已实付订单时落 `refunds(status='pending')` 退款待办与审计（执行归 M4）。
    #[allow(clippy::too_many_arguments)]
    async fn create_pending_refund(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        order: &OrderSnapshot,
        source: &str,
        reason: &str,
        request_id: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let refundable = order.paid_cent - order.refunded_cent;
        if refundable <= 0 {
            return Ok(());
        }
        let business_date = self.shop_tz.business_date(now);
        let refund_no = self
            .platform
            .next_document_no(tx, REFUND_PREFIX, business_date)
            .await?;
        let refund_no_text = refund_no.as_str().to_owned();
        let out_refund_no = format!("B2B{refund_no_text}");
        let refund_id = self
            .trade
            .create_pending_refund(
                tx,
                &NewPendingRefund {
                    refund_no: refund_no_text.clone(),
                    out_refund_no,
                    order_id: order.order_id,
                    amount_cent: refundable,
                    channel: "wechat".to_owned(),
                },
            )
            .await?;
        let mut audit = AuditEntry::ok("refund.pending", "refund", Some(refund_id));
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "order_no": order.order_no,
            "refund_no": refund_no_text,
            "amount_cent": refundable,
            "channel": "wechat",
            "source": source,
            "reason": reason,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn mark_accepted(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound: &ReturnInboundRecord,
        session: &SessionView,
        now: DateTime<Utc>,
        items: &[AcceptedReturnItem],
        remark: Option<&str>,
    ) -> Result<(), AppError> {
        if !self
            .returns
            .accept(
                tx,
                inbound.inbound_id,
                session.session.user_id,
                now,
                items,
                remark,
            )
            .await?
        {
            return Err(AppError::StateConflict {
                current_status: inbound.status.clone(),
                allowed_actions: Vec::new(),
            });
        }
        Ok(())
    }

    async fn restock(
        &self,
        tx: &mut dyn TransactionHandle,
        inbound: &ReturnInboundRecord,
        movement_kind: &str,
        lines: &[ReturnRestockLine],
    ) -> Result<(), AppError> {
        if lines.is_empty() {
            return Ok(());
        }
        self.inventory
            .restock_return(
                tx,
                inbound.warehouse_id,
                inbound.inbound_id,
                movement_kind,
                lines,
            )
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_return_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        inbound: &ReturnInboundRecord,
        order_from: &str,
        order_to: &str,
        closed_reason: Option<&str>,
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
            "order_no": inbound.order_no,
            "source": inbound.source,
            "cancel_no": inbound.cancellation_no,
            "from": "pending",
            "to": "accepted",
            "order_from": order_from,
            "order_to": order_to,
            "closed_reason": closed_reason,
            "remark": remark,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await
    }
}

/// 校验验收上报并生成回补计划（按 SKU 聚合，`sku_id` 升序）。
///
/// 整单拒收走严格等式（M3-08）；取消/少货走 `可回库+破损 ≤ 实收 ≤ 应退`（R2）。
pub(crate) fn validate_accept_items(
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

    let strict = inbound.source == "delivery_rejected";
    let mut accepted = Vec::with_capacity(inbound.items.len());
    let mut by_sku: BTreeMap<i64, (Decimal, i64, Decimal)> = BTreeMap::new();
    for line in &inbound.items {
        let (qty_received, qty_restock, qty_damaged) = match by_input.get(&line.order_item_id) {
            Some((_, input)) => (input.qty_received, input.qty_restock, input.qty_damaged),
            None => (0, 0, 0),
        };
        let sum = qty_restock
            .checked_add(qty_damaged)
            .ok_or_else(|| AppError::Internal("退货数量溢出".to_owned()))?;
        if strict {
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
        } else {
            // 取消/少货：可回库 + 破损 ≤ 实收 ≤ 应退（state-machines §1.4.3 R2）。
            if qty_received > line.qty_expected {
                return Err(AppError::ReturnQtyExceeds {
                    details: vec![FieldError::new(
                        format!("items[{}].qty_received", line.order_item_id),
                        format!(
                            "实收 {qty_received} 不能超过应退 {}（订单行 {}）",
                            line.qty_expected, line.order_item_id
                        ),
                    )],
                });
            }
            if sum > qty_received {
                return Err(AppError::ReturnQtyExceeds {
                    details: vec![FieldError::new(
                        format!("items[{}].qty_restock", line.order_item_id),
                        format!(
                            "可回库 {qty_restock} + 破损 {qty_damaged} 不能超过实收 {qty_received}（订单行 {}）",
                            line.order_item_id
                        ),
                    )],
                });
            }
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

/// 退货入库单 JSON（契约 `ReturnInbound`）。
#[must_use]
pub fn return_inbound_json(inbound: &ReturnInboundRecord) -> Value {
    json!({
        "inbound_no": inbound.inbound_no,
        "source": inbound.source,
        "cancel_no": inbound.cancellation_no,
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

fn order_conflict(status: &str) -> AppError {
    AppError::StateConflict {
        current_status: status.to_owned(),
        allowed_actions: allowed_actions_for(status),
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
                warn!(error = %rollback_err, "退货验收用例失败后回滚也失败");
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

    fn inbound_with_source(
        source: &str,
        items: Vec<b2b_modules::ReturnInboundItemRecord>,
    ) -> ReturnInboundRecord {
        ReturnInboundRecord {
            inbound_id: 1,
            inbound_no: "RT1".to_owned(),
            source: source.to_owned(),
            cancellation_id: (source == "cancel_after_outbound").then_some(1),
            cancellation_no: (source == "cancel_after_outbound").then(|| "QX1".to_owned()),
            order_id: 1,
            order_no: "XS1".to_owned(),
            order_status: "delivering".to_owned(),
            order_customer_salesperson_id: None,
            order_salesperson_id: None,
            order_placed_at: Utc.with_ymd_and_hms(2026, 12, 19, 1, 0, 0).unwrap(),
            warehouse_id: WarehouseId::new(1),
            delivery_task_id: (source != "cancel_after_outbound").then_some(1),
            delivery_task_no: (source != "cancel_after_outbound").then(|| "PS1".to_owned()),
            status: "pending".to_owned(),
            accepted_by: None,
            accepted_at: None,
            remark: None,
            items,
        }
    }

    fn inbound(items: Vec<b2b_modules::ReturnInboundItemRecord>) -> ReturnInboundRecord {
        inbound_with_source("delivery_rejected", items)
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

    #[test]
    fn cancel_source_allows_partial_receipt_and_damage() {
        let record = inbound_with_source("cancel_after_outbound", vec![line(1, 10, 12, 325)]);
        let (accepted, restock) = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 8,
                qty_restock: 6,
                qty_damaged: 2,
            }],
        )
        .expect("取消来源允许实收少于应退");
        assert_eq!(accepted[0].qty_received, 8);
        assert_eq!(restock[0].qty_base, 72, "只回补可回库 6 箱");
    }

    #[test]
    fn cancel_source_rejects_received_above_expected_and_over_damage() {
        let record = inbound_with_source("cancel_after_outbound", vec![line(1, 10, 12, 325)]);
        let err = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 11,
                qty_restock: 11,
                qty_damaged: 0,
            }],
        )
        .expect_err("实收超应退必须 422");
        assert_eq!(err.code(), "RETURN_QTY_EXCEEDS");

        let err = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 10,
                qty_restock: 9,
                qty_damaged: 2,
            }],
        )
        .expect_err("可回库+破损超实收必须 422");
        assert_eq!(err.code(), "RETURN_QTY_EXCEEDS");
    }

    #[test]
    fn shortage_source_restocks_only_restock_qty() {
        let record = inbound_with_source("delivery_shortage", vec![line(1, 2, 12, 325)]);
        let (_, restock) = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 2,
                qty_restock: 1,
                qty_damaged: 1,
            }],
        )
        .expect("少货验收计划");
        assert_eq!(restock.len(), 1);
        assert_eq!(restock[0].qty_base, 12, "破损 1 箱不回库");
        assert_eq!(restock[0].amount, Decimal::new(3900, 2));
    }

    #[test]
    fn shortage_source_allows_partial_receipt() {
        let record = inbound_with_source("delivery_shortage", vec![line(1, 2, 12, 325)]);
        let (accepted, restock) = validate_accept_items(
            &record,
            &[AcceptReturnItemInput {
                order_item_id: 1,
                qty_received: 1,
                qty_restock: 1,
                qty_damaged: 0,
            }],
        )
        .expect("实收少于应退允许");
        assert_eq!(accepted[0].qty_received, 1);
        assert_eq!(restock[0].qty_base, 12);
    }
}
