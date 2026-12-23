//! 签收用例（M3-07，D7 / O13 / §3.4 十一条）。
//!
//! 一个事务里按固定顺序完成（AGENTS.md R3，锁序登记见「M3-07 锁序登记」）：
//! 1. 只读任务头拿订单号并先判责任人（非责任人 403，U99，不占订单行锁）
//!    → 锁订单（`FOR UPDATE`）→ 锁任务（`FOR UPDATE`）→ 再次校验责任人；
//! 2. 校验任务 `delivering`；
//! 3. 校验实收数量（0 ≤ 实收 ≤ 订单量，缺行按 0；`SIGN_QTY_MISMATCH`），
//!    且至少一行实收 > 0（`SIGN_NO_RECEIVED_QTY`，整单拒收属 M3-08）；
//! 4. 回收抵扣（仅 COD，否则 `RECOVERY_NOT_ALLOWED`；停用商品 422；合计不得超原应收）；
//! 5. 实收 = 原应收 − 回收（服务端校验，不接受前端自报差额）；
//! 6. 配送费 = Σ(实收数量 × 单位配送费快照)，与 `sign-preview` 共用 [`plan_sign_lines`]；
//! 7. 写 `sign_records` / `sign_items` / `recovery_items`（`task_id` 唯一）；
//! 8. 订单 `delivering → completed`（条件更新），累加代收与回收，COD 券 `occupied → used`；
//! 9. 少货自动建 `return_inbounds(source='delivery_shortage')`（只补库存，不改订单状态）；
//! 10. 实收 > 0 建代收行（`pending`）；
//! 11. 任务置 `completed`，写三项金额与 outbox `order.signed` / `delivery.signed`。
//!
//! 幂等（R7）：`task.sign` 按操作者隔离；同键同参重放首次响应，同键不同参 409；
//! 不同键的重复签收在任务行锁上排队，后到者读到 `completed` 返回首次结果（U111/U122），
//! 不新增代收、不再计提配送费、不新增少货入库单。
//!
//! 本层不出现表名与 SQL（R1/R2）：签收单据只经 `SignFacade`。

use std::collections::BTreeMap;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, CustomerId, FieldError, OrderId, ShopTimeZone};
use b2b_modules::trade::allowed_actions_for;
use b2b_modules::{
    AuditEntry, AuditResult, CashLedgerFacade, CouponFacade, DIRECTION_IN, DeliveryFacade,
    DeliveryTaskRecord, FinanceLiteFacade, IdempotencyOutcome, KIND_COLLECTED, NewCashLedgerEntry,
    NewOutboxEvent, NewRecoveryItem, NewShortageInbound, NewShortageInboundItem, NewSignItem,
    NewSignRecord, PlatformFacade, RecoveryProductRecord, ReturnInboundFacade, SUBJECT_COURIER,
    SessionView, SignFacade, SignOrderLine, SignRecord, TradeFacade, task_allowed_actions_for,
};
use serde_json::{Value, json};
use tracing::warn;

use crate::delivery_task::courier_fee_for;
use crate::delivery_task::ensure_courier_identity;

/// 签收幂等作用域（与契约一致）。
pub const SIGN_TASK_SCOPE: &str = "task.sign";
/// 少货退货入库单前缀（PRD §2.3）。
pub const SHORTAGE_INBOUND_PREFIX: &str = "RT";

/// 一条实收明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignItemInput {
    pub order_item_id: i64,
    pub qty_received: i64,
}

/// 一条回收抵扣请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryItemInput {
    pub recovery_product_id: i64,
    pub qty: i64,
}

/// 签收试算请求（`POST /delivery-tasks/{task_no}/sign-preview`）。
///
/// `items` 是配送员在签收页按行调整后的「拟实收数量」；为空时按订单全量签收，
/// 与正式签收的「缺行按 0」口径一致（行级缺省按 0，整体缺省按全量）。
#[derive(Debug, Clone)]
pub struct SignPreviewRequest {
    pub task_no: String,
    pub items: Vec<SignItemInput>,
}

/// 签收请求（`POST /delivery-tasks/{task_no}/sign`）。
#[derive(Debug, Clone)]
pub struct SignRequest {
    pub task_no: String,
    pub signer_name: String,
    pub items: Vec<SignItemInput>,
    pub recovery_items: Vec<RecoveryItemInput>,
    pub actual_collected_cent: i64,
    pub pay_channel: Option<String>,
    pub proof_file_id: Option<i64>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 签收结果：`replayed` 只影响日志，成功码统一 200。
#[derive(Debug, Clone)]
pub struct SignResult {
    pub replayed: bool,
    pub response: Value,
}

/// 计价后的一行（试算与正式签收共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignLinePlan {
    pub order_item_id: i64,
    pub qty: i64,
    pub qty_received: i64,
    pub unit_delivery_fee_cent: i64,
    pub delivery_fee_cent: i64,
    pub shortage_qty: i64,
}

/// 签收用例。
#[derive(Clone)]
pub struct SignWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    delivery: Arc<DeliveryFacade>,
    coupons: Arc<CouponFacade>,
    signs: Arc<SignFacade>,
    returns: Arc<ReturnInboundFacade>,
    finance: Arc<FinanceLiteFacade>,
    /// M4-09 G3：签收代收同事务追加台账（`collected`）。
    ledger: Arc<CashLedgerFacade>,
}

impl SignWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        delivery: Arc<DeliveryFacade>,
        coupons: Arc<CouponFacade>,
        signs: Arc<SignFacade>,
        returns: Arc<ReturnInboundFacade>,
        finance: Arc<FinanceLiteFacade>,
        ledger: Arc<CashLedgerFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            delivery,
            coupons,
            signs,
            returns,
            finance,
            ledger,
        }
    }

    /// 签收试算：只读，不落任何单据；与正式签收共用 [`plan_sign_lines`]。
    pub async fn preview(
        &self,
        session: Option<&SessionView>,
        request: &SignPreviewRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        validate_task_no(&request.task_no)?;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = current_courier(&self.delivery, &mut *tx, session).await?;
            let task = self
                .delivery
                .find_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if task.courier_id != Some(courier.courier_id) {
                // 非责任人不返回任务摘要（U99/U104）。
                return Err(AppError::Forbidden);
            }
            if task.status != "delivering" {
                return Err(task_conflict(&task.status));
            }

            let detail = self
                .trade
                .find_order_detail(&mut *tx, &task.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let receivable = receivable_cent(
                &detail.payment_method,
                detail.payable_cent,
                detail.paid_cent,
            );
            let lines = order_lines(&detail.items);
            // 传了拟实收数量就按传入值试算（与正式签收同一口径：缺行按 0）；
            // 整体不传则按订单全量签收（签收页初始状态）。
            let received = if request.items.is_empty() {
                lines
                    .iter()
                    .map(|line| SignItemInput {
                        order_item_id: line.order_item_id,
                        qty_received: line.qty,
                    })
                    .collect::<Vec<_>>()
            } else {
                request.items.clone()
            };
            let plan = plan_sign_lines(&lines, &received)?;
            let candidates = self.signs.list_recovery_products(&mut *tx).await?;
            // 配送员收益取任务独立快照（可空；未配置 null、取消 0），不再下发成本口径字段。
            let courier_fee_cent = courier_fee_for(&task.status, task.courier_fee_cent);

            Ok(json!({
                "task_no": task.task_no,
                "order_no": task.order_no,
                "receivable_cent": receivable,
                "recovery_candidates": candidates.iter().map(recovery_product_json).collect::<Vec<_>>(),
                "billable_qty": plan.iter().map(|line| json!({
                    "order_item_id": line.order_item_id,
                    "qty": line.qty_received,
                })).collect::<Vec<_>>(),
                "courier_fee_cent": courier_fee_cent,
            }))
        }
        .await;
        finish_readonly(tx, result).await
    }

    /// 签收（D7）：见模块文档的十一条顺序。
    pub async fn sign(
        &self,
        session: Option<&SessionView>,
        request: &SignRequest,
    ) -> Result<SignResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_courier_identity(session)?;
        validate_sign_request(request)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let request_hash = sign_request_hash(request);

        let mut tx = self.uow.begin().await?;
        let result = async {
            let courier = current_courier(&self.delivery, &mut *tx, session).await?;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    SIGN_TASK_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(SignResult {
                        replayed: true,
                        response: response_body,
                    });
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            // 锁序（AGENTS.md R3）：只读任务头取订单号，先判责任人（非责任人 403，
            // 不占订单行锁），再锁订单（`FOR UPDATE`）→ 任务（`FOR UPDATE`）。
            let header = self
                .delivery
                .find_task_header(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 非责任人（任务有他人责任人）403 不占订单锁；任务已作废清空责任人时放行到
            // 加锁后的状态冲突判断（U113：取消验收胜出后签收返回 409）。
            if header.courier_id.is_some() && header.courier_id != Some(courier.courier_id) {
                return Err(AppError::Forbidden);
            }
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &header.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let task = self
                .delivery
                .lock_task(&mut *tx, &request.task_no)
                .await?
                .ok_or(AppError::NotFound)?;
            // 拿锁后以任务行上的责任人为准（读头与拿锁之间可能已有转单提交）。
            // 任务已 cancelled 且责任人已清空（取消验收/拒收作废）：按订单当前状态返回 409，
            // 与 U113「验收成功则签收 409」一致；其余非责任人仍 403（U99）。
            if task.status == "cancelled" && task.courier_id.is_none() {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }
            if task.courier_id != Some(courier.courier_id) {
                return Err(AppError::Forbidden);
            }

            // U111/U122：已签收直接返回首次结果，不再新增代收/费用/少货单。
            if task.status == "completed" {
                let existing = self
                    .signs
                    .find_sign_by_task(&mut *tx, task.task_id)
                    .await?
                    .ok_or_else(|| task_conflict(&task.status))?;
                let shortage_no = self
                    .signs
                    .find_shortage_inbound_no(&mut *tx, task.task_id)
                    .await?;
                let response = sign_response_json(
                    &task.order_no,
                    &existing,
                    courier_fee_for(&task.status, task.courier_fee_cent),
                    task.recovery_cent,
                    shortage_no.as_deref(),
                );
                self.save_response(&mut *tx, session, request, &response)
                    .await?;
                return Ok(SignResult {
                    replayed: true,
                    response,
                });
            }
            if task.status != "delivering" {
                return Err(task_conflict(&task.status));
            }
            if order.status != "delivering" {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }
            // R2（M4-04 复评门禁）：在途订单已全额退款（含 refund_only）时禁止签收——
            // 钱已退、货不能再签；命中返回 409 顶层 `current_status` + 空 `allowed_actions`，
            // 不落签收 / 代收 / 回收 / 券核销。
            if crate::order::order_is_fully_refunded(&order) {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            let lines = self
                .signs
                .load_sign_lines(&mut *tx, order.order_id.get())
                .await?;
            if lines.is_empty() {
                return Err(AppError::Internal("订单没有明细行，无法签收".to_owned()));
            }
            let receivable =
                receivable_cent(&order.payment_method, order.payable_cent, order.paid_cent);
            let plan = plan_sign_lines(&lines, &request.items)?;
            let delivery_fee_cent = delivery_fee_total(&plan);

            let recovery_items = self
                .resolve_recovery(
                    &mut *tx,
                    &order.payment_method,
                    receivable,
                    &request.recovery_items,
                )
                .await?;
            let recovery_cent = recovery_items
                .iter()
                .try_fold(0_i64, |sum, item| sum.checked_add(item.amount_cent))
                .ok_or_else(|| AppError::Internal("回收合计溢出".to_owned()))?;
            let actual_collected_cent = settle_amounts(receivable, recovery_cent)?;
            ensure_actual_collected(request.actual_collected_cent, actual_collected_cent)?;
            ensure_pay_channel(request.pay_channel.as_deref(), actual_collected_cent)?;
            self.ensure_proof_file(&mut *tx, session, request.proof_file_id)
                .await?;

            let sign = self
                .signs
                .create_sign(
                    &mut *tx,
                    &NewSignRecord {
                        task_id: task.task_id,
                        courier_id: courier.courier_id,
                        signer_name: request.signer_name.trim().to_owned(),
                        pay_channel: request.pay_channel.clone(),
                        actual_collected_cent,
                        proof_file_id: request.proof_file_id,
                        signed_at: now,
                        items: plan
                            .iter()
                            .map(|line| NewSignItem {
                                order_item_id: line.order_item_id,
                                qty_received: line.qty_received,
                            })
                            .collect(),
                        recovery_items,
                    },
                )
                .await?;

            let affected = self
                .trade
                .mark_signed(
                    &mut *tx,
                    order.order_id,
                    actual_collected_cent,
                    recovery_cent,
                    Some(session.session.user_id),
                    request.request_id.as_deref(),
                )
                .await?;
            if affected != 1 {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: allowed_actions_for(&order.status),
                });
            }
            // COD 券在签收确认收款时 occupied → used（K3）；在线已付的券已核销，0 行。
            self.coupons.consume(&mut *tx, order.order_id, now).await?;

            // 签收胜出：同事务作废该订单的有效取消单与待验收 RT
            // （锁序：订单 → 任务（已持）→ 入库单 → 取消单）。
            crate::cancellation::cancel_active_cancellation(
                &self.trade,
                &self.returns,
                &mut *tx,
                order.order_id,
                now,
            )
            .await?;

            let shortage_items = plan
                .iter()
                .filter(|line| line.shortage_qty > 0)
                .map(|line| NewShortageInboundItem {
                    order_item_id: line.order_item_id,
                    qty_expected: line.shortage_qty,
                })
                .collect::<Vec<_>>();
            let shortage_no = if shortage_items.is_empty() {
                None
            } else {
                let inbound_no = self
                    .platform
                    .next_document_no(&mut *tx, SHORTAGE_INBOUND_PREFIX, business_date)
                    .await?;
                let created = self
                    .signs
                    .create_shortage_inbound(
                        &mut *tx,
                        &NewShortageInbound {
                            inbound_no: inbound_no.as_str().to_owned(),
                            task_id: task.task_id,
                            order_id: order.order_id.get(),
                            warehouse_id: order.warehouse_id,
                            items: shortage_items,
                        },
                    )
                    .await?;
                Some(created)
            };

            if actual_collected_cent > 0 {
                let collection_id = self
                    .finance
                    .create_cash_collection(&mut *tx, task.task_id, actual_collected_cent)
                    .await?;
                // M4-09 G3：签收代收同事务追加台账（`collected`）；事件键按代收行唯一，
                // 并发/重放签收不会二次追加（`ux_cle_collected_task` 兜底）。
                let event_key = format!("collected:{collection_id}");
                self.ledger
                    .append(
                        &mut *tx,
                        &NewCashLedgerEntry {
                            subject_type: SUBJECT_COURIER,
                            courier_id: Some(courier.courier_id),
                            customer_id: Some(order.customer_id.get()),
                            salesperson_id: None,
                            order_id: Some(order.order_id.get()),
                            task_id: Some(task.task_id),
                            warehouse_id: Some(order.warehouse_id.get()),
                            business_date,
                            occurred_at: now,
                            kind: KIND_COLLECTED,
                            direction: DIRECTION_IN,
                            amount_cent: actual_collected_cent,
                            source_type: "cash_collection",
                            source_id: Some(collection_id),
                            source_no: Some(&task.task_no),
                            event_key: Some(&event_key),
                            note: "",
                            created_by: Some(session.session.user_id.get()),
                        },
                    )
                    .await?;
            }

            if !self
                .delivery
                .complete_sign(
                    &mut *tx,
                    &request.task_no,
                    now,
                    delivery_fee_cent,
                    actual_collected_cent,
                    recovery_cent,
                )
                .await?
            {
                return Err(task_conflict(&task.status));
            }

            self.append_audit(
                &mut *tx,
                session,
                request.request_id.as_deref(),
                &task,
                &sign,
                delivery_fee_cent,
                shortage_no.as_deref(),
            )
            .await?;
            self.enqueue_signed_events(
                &mut *tx,
                &order.order_no,
                order.order_id,
                order.customer_id,
                task.task_id,
                &task.task_no,
                now,
                delivery_fee_cent,
                actual_collected_cent,
                recovery_cent,
                shortage_no.as_deref(),
            )
            .await?;

            let response = sign_response_json(
                &order.order_no,
                &sign,
                courier_fee_for(&task.status, task.courier_fee_cent),
                recovery_cent,
                shortage_no.as_deref(),
            );
            self.save_response(&mut *tx, session, request, &response)
                .await?;
            Ok(SignResult {
                replayed: false,
                response,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 签收凭证校验：文件必须存在；`created_by` 非空时必须属于当前用户。
    ///
    /// 归属口径（M3-07 切片）：`files` 表由统一文件服务（C26）写入，M3 没有上传端点，
    /// 因此 `created_by IS NULL` 的历史/系统预置文件放行，非空则要求等于当前用户；
    /// 上传端点缺失导致的「上传人归属」缺口登记为 M4 文件模块补齐时收紧。
    async fn ensure_proof_file(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        proof_file_id: Option<i64>,
    ) -> Result<(), AppError> {
        let Some(file_id) = proof_file_id else {
            return Ok(());
        };
        let file = self
            .signs
            .find_proof_file(tx, file_id)
            .await?
            .ok_or_else(|| {
                AppError::Validation(vec![FieldError::new(
                    "proof_file_id",
                    format!("签收凭证文件 {file_id} 不存在"),
                )])
            })?;
        if file
            .created_by
            .is_some_and(|owner| owner != session.session.user_id.get())
        {
            return Err(AppError::Validation(vec![FieldError::new(
                "proof_file_id",
                "不得引用他人上传的签收凭证",
            )]));
        }
        Ok(())
    }

    /// 回收抵扣：仅 COD；停用 422；同商品合并；合计不得超原应收（§3.4 第 4 步）。
    async fn resolve_recovery(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        payment_method: &str,
        receivable_cent: i64,
        inputs: &[RecoveryItemInput],
    ) -> Result<Vec<NewRecoveryItem>, AppError> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        if payment_method != "cod" {
            return Err(AppError::RecoveryNotAllowed { index: 0 });
        }

        let mut merged: BTreeMap<i64, i64> = BTreeMap::new();
        let mut first_index: BTreeMap<i64, usize> = BTreeMap::new();
        for (index, item) in inputs.iter().enumerate() {
            if item.qty <= 0 {
                return Err(AppError::SignQtyMismatch {
                    details: vec![FieldError::new(
                        format!("recovery_items[{index}].qty"),
                        "回收数量必须大于 0",
                    )],
                });
            }
            *merged.entry(item.recovery_product_id).or_insert(0) += item.qty;
            first_index.entry(item.recovery_product_id).or_insert(index);
        }

        let ids = merged.keys().copied().collect::<Vec<_>>();
        let products = self.signs.find_recovery_products(tx, &ids).await?;
        let index_of = |id: i64| first_index.get(&id).copied().unwrap_or(0);
        let mut items = Vec::with_capacity(merged.len());
        for id in &ids {
            let product = products
                .iter()
                .find(|product| product.recovery_product_id == *id)
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        format!("recovery_items[{}].recovery_product_id", index_of(*id)),
                        "回收商品不存在",
                    )])
                })?;
            if !product.is_available() {
                return Err(AppError::RecoveryProductDisabled {
                    index: index_of(*id),
                    recovery_product_id: *id,
                });
            }
            let qty = merged[id];
            let amount_cent = product
                .unit_price_cent
                .checked_mul(qty)
                .ok_or_else(|| AppError::Internal("回收金额溢出".to_owned()))?;
            items.push(NewRecoveryItem {
                recovery_product_id: *id,
                product_name: product.name.clone(),
                unit_price_cent: product.unit_price_cent,
                qty,
                amount_cent,
            });
        }

        let total = items
            .iter()
            .try_fold(0_i64, |sum, item| sum.checked_add(item.amount_cent))
            .ok_or_else(|| AppError::Internal("回收合计溢出".to_owned()))?;
        if total > receivable_cent {
            return Err(AppError::RecoveryExceedsPayable {
                receivable_cent,
                recovery_cent: total,
            });
        }
        Ok(items)
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        task: &DeliveryTaskRecord,
        sign: &SignRecord,
        delivery_fee_cent: i64,
        shortage_no: Option<&str>,
    ) -> Result<(), AppError> {
        let mut audit = AuditEntry::ok("delivery.task.signed", "delivery_task", Some(task.task_id));
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "from": "delivering",
            "to": "completed",
            "delivery_fee_cent": delivery_fee_cent,
            "collected_cent": sign.actual_collected_cent,
            "shortage_inbound_no": shortage_no,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &audit).await
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    async fn enqueue_signed_events(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        order_no: &str,
        order_id: OrderId,
        customer_id: CustomerId,
        task_id: i64,
        task_no: &str,
        signed_at: chrono::DateTime<chrono::Utc>,
        delivery_fee_cent: i64,
        collected_cent: i64,
        recovery_cent: i64,
        shortage_no: Option<&str>,
    ) -> Result<(), AppError> {
        let order_dedupe = format!("order.signed:{order_no}");
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "order.signed",
                    aggregate_type: "order",
                    aggregate_id: order_id.get(),
                    payload: json!({
                        "order_id": order_id.get(),
                        "order_no": order_no,
                        "customer_id": customer_id.get(),
                        "signed_at": signed_at,
                        "delivery_fee_cent": delivery_fee_cent,
                        "collected_cent": collected_cent,
                        "recovery_cent": recovery_cent,
                        "shortage_inbound_no": shortage_no,
                    }),
                    dedupe_key: Some(&order_dedupe),
                },
            )
            .await?;
        let task_dedupe = format!("delivery.signed:{task_no}");
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "delivery.signed",
                    aggregate_type: "delivery_task",
                    aggregate_id: task_id,
                    payload: json!({
                        "task_no": task_no,
                        "order_id": order_id.get(),
                        "order_no": order_no,
                        "customer_id": customer_id.get(),
                        "signed_at": signed_at,
                        "delivery_fee_cent": delivery_fee_cent,
                        "collected_cent": collected_cent,
                        "recovery_cent": recovery_cent,
                    }),
                    dedupe_key: Some(&task_dedupe),
                },
            )
            .await?;
        Ok(())
    }

    async fn save_response(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        request: &SignRequest,
        response: &Value,
    ) -> Result<(), AppError> {
        self.platform
            .save_idempotent_response(
                tx,
                session.session.identity_id,
                SIGN_TASK_SCOPE,
                &request.idempotency_key,
                200,
                response,
            )
            .await
    }
}

/// 当前配送员：身份类型已校验，档案必须存在且可用；否则 403 `IDENTITY_DISABLED`。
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

/// 原应收：COD = 应付 − 已付（不低于 0）；在线/零元 = 0（§3.4 第 3 步）。
#[must_use]
pub fn receivable_cent(payment_method: &str, payable_cent: i64, paid_cent: i64) -> i64 {
    if payment_method == "cod" {
        (payable_cent - paid_cent).max(0)
    } else {
        0
    }
}

/// 实收 = 原应收 − 回收合计；回收超上限返回 422（试算与正式签收共用）。
pub fn settle_amounts(receivable_cent: i64, recovery_cent: i64) -> Result<i64, AppError> {
    if recovery_cent > receivable_cent {
        return Err(AppError::RecoveryExceedsPayable {
            receivable_cent,
            recovery_cent,
        });
    }
    Ok(receivable_cent - recovery_cent)
}

/// 前端上报的实收必须等于服务端算出的「原应收 − 回收」（不信自报差额）。
fn ensure_actual_collected(reported_cent: i64, expected_cent: i64) -> Result<(), AppError> {
    if reported_cent != expected_cent {
        return Err(AppError::SignQtyMismatch {
            details: vec![FieldError::new(
                "actual_collected_cent",
                format!("实收应为 {expected_cent} 分（原应收 − 回收），上报 {reported_cent} 分"),
            )],
        });
    }
    Ok(())
}

/// 实收 > 0 必须给支付渠道；渠道取值与契约一致。
fn ensure_pay_channel(
    pay_channel: Option<&str>,
    actual_collected_cent: i64,
) -> Result<(), AppError> {
    match pay_channel {
        Some("cash" | "wechat" | "bank") | None => {}
        Some(_) => {
            return Err(AppError::Validation(vec![FieldError::new(
                "pay_channel",
                "支付渠道只支持 cash / wechat / bank",
            )]));
        }
    }
    if actual_collected_cent > 0 && pay_channel.is_none() {
        return Err(AppError::Validation(vec![FieldError::new(
            "pay_channel",
            "有实收时必须选择支付渠道",
        )]));
    }
    Ok(())
}

/// 按实收数量计价（C18/D-M3-07）：行费用 = 实收 × **单位**配送费，未配置为 0。
///
/// 试算与正式签收共用本函数，不允许第二套算法（U124）。
pub fn plan_sign_lines(
    lines: &[SignOrderLine],
    received: &[SignItemInput],
) -> Result<Vec<SignLinePlan>, AppError> {
    let mut by_item: BTreeMap<i64, (usize, i64)> = BTreeMap::new();
    for (index, item) in received.iter().enumerate() {
        if item.qty_received < 0 {
            return Err(qty_mismatch(index, "实收数量不能为负数"));
        }
        if by_item
            .insert(item.order_item_id, (index, item.qty_received))
            .is_some()
        {
            return Err(qty_mismatch(index, "同一订单行不得重复上报"));
        }
    }

    let known = lines
        .iter()
        .map(|line| line.order_item_id)
        .collect::<std::collections::BTreeSet<_>>();
    for (order_item_id, (index, _)) in &by_item {
        if !known.contains(order_item_id) {
            return Err(qty_mismatch(*index, "订单行不属于本订单"));
        }
    }

    let mut plan = Vec::with_capacity(lines.len());
    for line in lines {
        let (index, qty_received) = by_item
            .get(&line.order_item_id)
            .copied()
            .unwrap_or((usize::MAX, 0));
        if qty_received > line.qty {
            return Err(qty_mismatch(index, "实收数量超过订单数量"));
        }
        let delivery_fee_cent = line
            .unit_delivery_fee_cent
            .checked_mul(qty_received)
            .ok_or_else(|| AppError::Internal("配送费溢出".to_owned()))?;
        plan.push(SignLinePlan {
            order_item_id: line.order_item_id,
            qty: line.qty,
            qty_received,
            unit_delivery_fee_cent: line.unit_delivery_fee_cent,
            delivery_fee_cent,
            shortage_qty: line.qty - qty_received,
        });
    }
    Ok(plan)
}

fn qty_mismatch(index: usize, reason: &str) -> AppError {
    AppError::SignQtyMismatch {
        details: vec![FieldError::at(
            index,
            format!("items[{index}].qty_received"),
            reason.to_owned(),
        )],
    }
}

/// 配送费总额（Σ 行费用）。
#[must_use]
pub fn delivery_fee_total(plan: &[SignLinePlan]) -> i64 {
    plan.iter().map(|line| line.delivery_fee_cent).sum()
}

fn order_lines(items: &[b2b_modules::OrderLineView]) -> Vec<SignOrderLine> {
    items
        .iter()
        .map(|item| SignOrderLine {
            order_item_id: item.order_item_id,
            qty: item.qty,
            unit_delivery_fee_cent: item.delivery_fee_cent,
        })
        .collect()
}

fn recovery_product_json(product: &RecoveryProductRecord) -> Value {
    json!({
        "recovery_product_id": product.recovery_product_id,
        "name": product.name,
        "unit_name": product.unit_name,
        "unit_price_cent": product.unit_price_cent,
        "status": product.status,
    })
}

fn sign_response_json(
    order_no: &str,
    sign: &SignRecord,
    courier_fee_cent: Option<i64>,
    recovery_cent: i64,
    shortage_inbound_no: Option<&str>,
) -> Value {
    json!({
        "order_no": order_no,
        "order_status": "completed",
        "recovery_cent": recovery_cent,
        "actual_collected_cent": sign.actual_collected_cent,
        "courier_fee_cent": courier_fee_cent,
        "billable_qty": sign.items.iter().map(|item| json!({
            "order_item_id": item.order_item_id,
            "qty": item.qty_received,
        })).collect::<Vec<_>>(),
        "shortage_inbound_no": shortage_inbound_no,
    })
}

fn sign_request_hash(request: &SignRequest) -> String {
    let mut items = request
        .items
        .iter()
        .map(|item| (item.order_item_id, item.qty_received))
        .collect::<Vec<_>>();
    items.sort_unstable();
    let mut recovery = request
        .recovery_items
        .iter()
        .map(|item| (item.recovery_product_id, item.qty))
        .collect::<Vec<_>>();
    recovery.sort_unstable();
    quote_version_hash(&json!({
        "task_no": request.task_no,
        "signer_name": request.signer_name,
        "items": items,
        "recovery_items": recovery,
        "actual_collected_cent": request.actual_collected_cent,
        "pay_channel": request.pay_channel,
    }))
}

fn validate_task_no(task_no: &str) -> Result<(), AppError> {
    if task_no.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "task_no",
            "任务号不能为空",
        )]));
    }
    Ok(())
}

fn validate_sign_request(request: &SignRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.task_no.trim().is_empty() {
        errors.push(FieldError::new("task_no", "任务号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "签收必须携带幂等键"));
    }
    if request.signer_name.trim().is_empty() {
        errors.push(FieldError::new("signer_name", "签收人不能为空"));
    }
    if request.actual_collected_cent < 0 {
        errors.push(FieldError::new(
            "actual_collected_cent",
            "实收金额不能为负数",
        ));
    }
    // 契约 `SignRequest.items` 必填：缺行可以按 0 处理，但整个 `items` 不能缺。
    if request.items.is_empty() {
        errors.push(FieldError::new("items", "实收明细不能为空"));
    } else if !request.items.iter().any(|item| item.qty_received > 0) {
        // 整单拒收（全部为 0）不属于签收，走 M3-08 的拒收登记。
        return Err(AppError::SignNoReceivedQty);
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
                warn!(error = %rollback_err, "签收用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 只读用例：无论成败都回滚（不留下未提交的空事务）。
async fn finish_readonly<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    if let Err(rollback_err) = tx.rollback().await {
        warn!(error = %rollback_err, "签收试算结束后回滚也失败");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(order_item_id: i64, qty: i64, unit_fee: i64) -> SignOrderLine {
        SignOrderLine {
            order_item_id,
            qty,
            unit_delivery_fee_cent: unit_fee,
        }
    }

    #[test]
    fn delivery_fee_is_per_unit_times_received() {
        let lines = vec![line(1, 10, 300)];
        let plan = plan_sign_lines(
            &lines,
            &[SignItemInput {
                order_item_id: 1,
                qty_received: 8,
            }],
        )
        .expect("计价");
        assert_eq!(plan[0].delivery_fee_cent, 2_400, "3 元/箱 × 8 箱 = 24 元");
        assert_eq!(delivery_fee_total(&plan), 2_400);
        assert_eq!(plan[0].shortage_qty, 2);
    }

    #[test]
    fn unconfigured_unit_fee_bills_zero_and_never_converts() {
        // 3 瓶，瓶未配置配送费：不得按箱折算（C14/U94）。
        let lines = vec![line(7, 3, 0)];
        let plan = plan_sign_lines(
            &lines,
            &[SignItemInput {
                order_item_id: 7,
                qty_received: 3,
            }],
        )
        .expect("计价");
        assert_eq!(plan[0].delivery_fee_cent, 0);
        assert_eq!(delivery_fee_total(&plan), 0);
    }

    #[test]
    fn missing_items_are_treated_as_rejected_lines() {
        let lines = vec![line(1, 10, 300), line(2, 2, 100)];
        let plan = plan_sign_lines(
            &lines,
            &[SignItemInput {
                order_item_id: 1,
                qty_received: 10,
            }],
        )
        .expect("计价");
        assert_eq!(plan[1].qty_received, 0);
        assert_eq!(plan[1].shortage_qty, 2);
        assert_eq!(delivery_fee_total(&plan), 3_000);
    }

    #[test]
    fn received_qty_above_order_qty_is_422() {
        let lines = vec![line(1, 10, 300)];
        let err = plan_sign_lines(
            &lines,
            &[SignItemInput {
                order_item_id: 1,
                qty_received: 11,
            }],
        )
        .expect_err("实收超订单量必须 422");
        assert_eq!(err.code(), "SIGN_QTY_MISMATCH");
        assert_eq!(err.http_status(), 422);
        assert_eq!(
            err.field_errors().unwrap()[0].field,
            "items[0].qty_received"
        );
    }

    #[test]
    fn recovery_settlement_never_exceeds_receivable() {
        assert_eq!(settle_amounts(48_000, 20_000).unwrap(), 28_000);
        assert_eq!(settle_amounts(48_000, 48_000).unwrap(), 0, "全额抵扣");
        let err = settle_amounts(48_000, 50_000).expect_err("回收超应收必须 422");
        assert_eq!(err.code(), "RECOVERY_EXCEEDS_PAYABLE");
    }

    #[test]
    fn reported_actual_must_match_server_side_difference() {
        assert!(ensure_actual_collected(28_000, 28_000).is_ok());
        let err = ensure_actual_collected(30_000, 28_000).expect_err("自报差额必须 422");
        assert_eq!(err.code(), "SIGN_QTY_MISMATCH");
        assert_eq!(
            err.field_errors().unwrap()[0].field,
            "actual_collected_cent"
        );
    }

    #[test]
    fn receivable_is_zero_for_online_and_non_zero_for_cod() {
        assert_eq!(receivable_cent("cod", 48_000, 0), 48_000);
        assert_eq!(receivable_cent("cod", 48_000, 20_000), 28_000);
        assert_eq!(receivable_cent("online", 48_000, 48_000), 0);
        assert_eq!(receivable_cent("online", 0, 0), 0);
    }
}
