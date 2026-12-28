//! 资金入账用例（M2-09 查单入账 / 回调入账）。
//!
//! 安全复核 L10 的落点：**资金事务只在这里开**。
//! - 本文件只调用 `begin_funds()`，不开普通事务（`SET LOCAL synchronous_commit = on`
//!   必须在第一条写语句之前，AGENTS.md R5）；
//! - 资金写入一律调用只接受 [`FundsTx`] 的门面方法
//!   （`PaymentFacade::mark_succeeded_in_funds` / `TradeFacade::mark_paid` /
//!   `CouponFacade::consume_in_funds`），普通事务句柄在类型上就写不了钱。
//!
//! 其余约束：
//! - 外部 IO（渠道下单 / 查单 / 验签）由调用方在事务外完成后再进来；
//! - 锁序（AGENTS.md R3「支付回调入账」）：支付单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）
//!   → 券实例（`id` 升序）；
//! - 迟到到账（订单已 `closed`/`cancelled`）不写任何订单/券事实，只回 `Anomaly`。

use b2b_core::ports::{ChannelRefundNotification, UnitOfWork};
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, ChannelNotification, FieldError, FundsTx, PaymentId, ShopTimeZone, UserId,
};
use b2b_modules::payment::{NewNotification, NotificationResult, PaymentRecord};
use b2b_modules::{
    AfterSaleFacade, AfterSaleRecord, AuditEntry, AuditResult, CashLedgerFacade, CouponFacade,
    DIRECTION_IN, DIRECTION_OUT, DeliveryFacade, DocumentFacade, FinanceLiteFacade,
    IdempotencyOutcome, InventoryFacade, InvoiceFacade, KIND_PAYMENT, KIND_REFUND_OFFSET,
    KIND_REMITTED, KIND_SETTLEMENT_PAID, NewCashLedgerEntry, NewDocStatusLog, NewLedgerEntry,
    NewOutboxEvent, NewRefundNotification, NewRefundRecord, NewSettlementPayment, PaymentFacade,
    PlatformFacade, PurchaseFacade, RefundExecutionFacade, RefundLineSettlement, RefundRecord,
    SUBJECT_COURIER, SUBJECT_CUSTOMER, SUBJECT_SALESPERSON, SessionView, SettlementFacade,
    TradeFacade, after_sale_allowed_actions, commission_settlement_json,
    delivery_fee_settlement_json, refund_allowed_actions, settlement_allowed_actions,
    supplier_payment_allowed_actions, supplier_payment_json_with_hints,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::json;
use tracing::warn;

use crate::collection::{
    COLLECTION_CONFIRM_SCOPE, collection_json, ensure_finance_scope_with_order, finance_scope_of,
};

/// 资金用例需要的门面集合（避免逐个传参）。
#[derive(Clone, Copy)]
pub(crate) struct FundsDeps<'a> {
    pub payment: &'a PaymentFacade,
    pub trade: &'a TradeFacade,
    pub coupons: &'a CouponFacade,
    pub platform: &'a PlatformFacade,
    /// M4-09 G3：在线收款同事务追加台账。
    pub ledger: &'a CashLedgerFacade,
    pub shop_tz: ShopTimeZone,
}

/// 代收交款资金用例依赖（M3-10）。
#[derive(Clone, Copy)]
pub(crate) struct CollectionDeps<'a> {
    pub finance: &'a FinanceLiteFacade,
    pub platform: &'a PlatformFacade,
    /// M4-09 G3：交款确认同事务追加台账（`remitted`）。
    pub ledger: &'a CashLedgerFacade,
    pub shop_tz: ShopTimeZone,
}

/// 退款资金用例依赖（M4-04）。
#[derive(Clone, Copy)]
pub(crate) struct RefundFundsDeps<'a> {
    pub refunds: &'a RefundExecutionFacade,
    pub trade: &'a TradeFacade,
    pub after_sales: &'a AfterSaleFacade,
    pub coupons: &'a CouponFacade,
    pub platform: &'a PlatformFacade,
    /// B2 / D-05：未出库全额退款时释放预留。
    pub inventory: &'a InventoryFacade,
    /// B2 / D-05：未出库全额退款时作废纸单/打印任务。
    pub documents: &'a DocumentFacade,
    /// B2 / D-05：未出库全额退款时取消配送任务。
    pub delivery: &'a DeliveryFacade,
    /// U139：退款归档时核对订单是否已开票，标记售后 `invoice_check_required=true`。
    pub invoices: &'a InvoiceFacade,
    /// M4-09 G3：退款成功同事务追加台账（`refund_offset`）。
    pub ledger: &'a CashLedgerFacade,
    /// 退款凭证文件校验（存在性 + 上传人）。
    pub finance: &'a FinanceLiteFacade,
    pub shop_tz: ShopTimeZone,
}

/// 登记代收交款（M3-10，D-M3-06：必须走 `begin_funds()`）。
///
/// 锁序（AGENTS.md R3）：代收行（`FOR UPDATE`）→ 配送任务（读，随 join）→ 审计（INSERT）。
/// 只更新 `cash_collections` 与审计/幂等响应，**不写 `orders`、不新增 `payments`**（U82/U123）。
/// 返回 `(replayed, response)`；同键重放返回首次结果，不重复累加（U118）。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn confirm_collection(
    uow: &dyn UnitOfWork,
    deps: CollectionDeps<'_>,
    session: &SessionView,
    task_no: &str,
    amount_cent: i64,
    voucher_file_id: Option<i64>,
    idempotency_key: &str,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(bool, serde_json::Value), AppError> {
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let hash = quote_version_hash(&json!({
            "task_no": task_no,
            "amount_cent": amount_cent,
            "voucher_file_id": voucher_file_id,
        }));
        match deps
            .platform
            .claim_idempotency(
                tx.handle(),
                session.session.identity_id,
                COLLECTION_CONFIRM_SCOPE,
                idempotency_key,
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

        if let Some(file_id) = voucher_file_id {
            let file = deps
                .finance
                .find_voucher_file(tx.handle(), file_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "voucher_file_id",
                        format!("交款凭证文件 {file_id} 不存在"),
                    )])
                })?;
            if file
                .created_by
                .is_some_and(|owner| owner != session.session.user_id.get())
            {
                return Err(AppError::Forbidden);
            }
        }

        let locked = deps
            .finance
            .lock_collection_by_task_no(tx.handle(), task_no)
            .await?;
        let Some(locked) = locked else {
            let Some(task_scope) = deps.finance.find_task_scope(tx.handle(), task_no).await? else {
                return Err(AppError::NotFound);
            };
            ensure_finance_scope_with_order(
                session,
                "collection.confirm",
                task_scope.warehouse_id,
                task_scope.customer_salesperson_id,
                task_scope.order_salesperson_id,
                Some(task_scope.placed_at),
                now,
            )?;
            return Err(AppError::StateConflict {
                current_status: task_scope.status,
                allowed_actions: Vec::new(),
            });
        };
        // 财务四维数据范围：仓库 / 客户归属 / 签收时间（近 N 月）；越权 403。
        ensure_finance_scope_with_order(
            session,
            "collection.confirm",
            locked.warehouse_id,
            locked.customer_salesperson_id,
            locked.order_salesperson_id,
            locked.signed_at,
            now,
        )?;
        if amount_cent > locked.outstanding_cent() {
            return Err(AppError::CollectionExceedsReceivable {
                receivable_cent: locked.receivable_cent,
                confirmed_cent: locked.confirmed_cent,
                amount_cent,
            });
        }

        let updated = deps
            .finance
            .confirm_collection_in_funds(
                &mut tx,
                locked.collection_id,
                amount_cent,
                session.session.user_id.get(),
                now,
                &locked.status,
            )
            .await?;
        if !updated {
            return Err(AppError::StateConflict {
                current_status: locked.status.clone(),
                allowed_actions: Vec::new(),
            });
        }
        let record = deps
            .finance
            .find_collection_by_task_no(tx.handle(), task_no)
            .await?
            .ok_or_else(|| AppError::Internal("代收行更新后读不到".to_owned()))?;

        // M4-09 G3：交款确认同事务追加台账（`remitted`，负金额）；事件键含幂等键，
        // 重复确认由幂等占位与唯一索引双重兜底，不会二次追加。
        if amount_cent > 0 {
            let event_key = format!("collection:{}:{}", record.collection_id, idempotency_key);
            deps.ledger
                .append_in_funds(
                    &mut tx,
                    &NewCashLedgerEntry {
                        subject_type: SUBJECT_COURIER,
                        courier_id: record.courier_id,
                        customer_id: Some(record.customer_id),
                        salesperson_id: None,
                        order_id: Some(record.order_id),
                        task_id: Some(record.task_id),
                        warehouse_id: Some(record.warehouse_id),
                        business_date: deps.shop_tz.business_date(now),
                        occurred_at: now,
                        kind: KIND_REMITTED,
                        direction: DIRECTION_OUT,
                        amount_cent: -amount_cent,
                        source_type: "cash_collection",
                        source_id: Some(record.collection_id),
                        source_no: Some(&record.task_no),
                        event_key: Some(&event_key),
                        note: "",
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
        }

        let mut audit = AuditEntry::ok(
            "collection.confirmed",
            "cash_collection",
            Some(locked.collection_id),
        );
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "task_no": record.task_no,
            "order_no": record.order_no,
            "amount_cent": amount_cent,
            "voucher_file_id": voucher_file_id,
            "receivable_cent": record.receivable_cent,
            "confirmed_cent": record.confirmed_cent,
            "status": record.status,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        deps.platform.append_audit(tx.handle(), &audit).await?;

        let response = collection_json(&record);
        deps.platform
            .save_idempotent_response(
                tx.handle(),
                session.session.identity_id,
                COLLECTION_CONFIRM_SCOPE,
                idempotency_key,
                200,
                &response,
            )
            .await?;
        Ok((false, response))
    }
    .await;

    match result {
        Ok((replayed, response)) => {
            tx.commit().await?;
            Ok((replayed, response))
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "代收交款失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 查单确认渠道已支付：在资金事务里锁支付单 → 校验金额 → 入账 → 回读最新支付单。
///
/// 返回最新的支付单记录；调用方在事务外把它渲染成响应。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_channel_success(
    uow: &dyn UnitOfWork,
    deps: FundsDeps<'_>,
    out_trade_no: &str,
    channel_amount_cent: Option<i64>,
    transaction_id: Option<&str>,
    paid_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<PaymentRecord, AppError> {
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let locked = deps
            .payment
            .lock_by_out_trade_no(tx.handle(), out_trade_no)
            .await?
            .ok_or(AppError::NotFound)?;
        if let Some(amount) = channel_amount_cent {
            if amount != locked.amount_cent {
                return Err(AppError::PaymentAmountMismatch {
                    expected_cent: locked.amount_cent,
                    actual_cent: amount,
                });
            }
        }
        if locked.status != "succeeded" {
            settle(
                &mut tx,
                &deps,
                &locked,
                transaction_id,
                paid_at,
                now,
                None,
                request_id,
            )
            .await?;
        }
        deps.payment
            .find_by_no(tx.handle(), &locked.payment_no)
            .await?
            .ok_or(AppError::NotFound)
    }
    .await;

    match result {
        Ok(record) => {
            tx.commit().await?;
            Ok(record)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "查单入账失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 处理一条渠道回调：先插通知唯一键 → 锁支付单 → 锁订单 → 入账 → 回填通知结论。
pub(crate) async fn apply_notification(
    uow: &dyn UnitOfWork,
    deps: FundsDeps<'_>,
    notification: &ChannelNotification,
    payload_sha256: String,
    now: DateTime<Utc>,
) -> Result<NotificationResult, AppError> {
    let mut tx = uow.begin_funds().await?;
    let mut payment_id: Option<PaymentId> = None;
    let result = async {
        let inserted = deps
            .payment
            .insert_notification(
                tx.handle(),
                &NewNotification {
                    notification_key: notification.notification_key.clone(),
                    out_trade_no: notification.out_trade_no.clone(),
                    payment_id: None,
                    verified: true,
                    payload_sha256,
                },
            )
            .await?;
        if !inserted {
            // 重复通知：只留一行，不再入账（U64）。
            deps.payment
                .finish_notification(
                    tx.handle(),
                    &notification.notification_key,
                    None,
                    NotificationResult::Duplicate,
                )
                .await?;
            return Ok(NotificationResult::Duplicate);
        }

        let Some(locked) = deps
            .payment
            .lock_by_out_trade_no(tx.handle(), &notification.out_trade_no)
            .await?
        else {
            return Ok(NotificationResult::Anomaly);
        };
        payment_id = Some(locked.payment_id);

        if !notification.success || !matches_channel(deps.payment, &locked, notification) {
            return Ok(NotificationResult::Anomaly);
        }
        if locked.status == "succeeded" {
            return Ok(NotificationResult::Duplicate);
        }

        let settled = settle(
            &mut tx,
            &deps,
            &locked,
            notification.transaction_id.as_deref(),
            notification.paid_at,
            now,
            None,
            None,
        )
        .await?;
        Ok(if settled {
            NotificationResult::Applied
        } else {
            // 迟到到账：订单已关闭/取消，只进异常清单，不重开订单（U56）。
            NotificationResult::Anomaly
        })
    }
    .await;

    match result {
        Ok(outcome) => {
            deps.payment
                .finish_notification(
                    tx.handle(),
                    &notification.notification_key,
                    payment_id,
                    outcome,
                )
                .await?;
            tx.commit().await?;
            Ok(outcome)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "回调入账失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 入账（支付单 → 订单 → 券），必须在资金事务内调用。
///
/// 返回 `false` 表示订单已不是待付款（迟到到账），此时**不写任何订单/券事实**。
#[allow(clippy::too_many_arguments)]
async fn settle(
    tx: &mut FundsTx,
    deps: &FundsDeps<'_>,
    record: &PaymentRecord,
    transaction_id: Option<&str>,
    paid_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    operator_user_id: Option<UserId>,
    request_id: Option<&str>,
) -> Result<bool, AppError> {
    // 锁序（AGENTS.md R3）：支付单已由调用方 `lock_by_out_trade_no` 锁定，
    // 这里接着锁订单，然后才是券实例（`id` 升序，由 `consume_in_funds` 保证）。
    // 关单「订单 → 券实例 → 预留 → 库存行」只锁订单、不申请支付单锁，
    // 因此与回调不构成环。
    let order = deps
        .trade
        .lock_order_by_id(tx.handle(), record.order_id)
        .await?
        .ok_or_else(|| AppError::Internal("支付单关联的订单不存在".to_owned()))?;
    if order.status != "pending_payment" {
        return Ok(false);
    }

    let affected = deps
        .payment
        .mark_succeeded_in_funds(&mut *tx, record.payment_id, transaction_id, paid_at)
        .await?;
    if affected != 1 {
        return Err(AppError::Internal(
            "支付单状态已变化（重复入账或并发回调）".to_owned(),
        ));
    }

    let paid = deps
        .trade
        .mark_paid(
            &mut *tx,
            order.order_id,
            record.amount_cent,
            operator_user_id,
            request_id,
        )
        .await?;
    if paid != 1 {
        return Err(AppError::Internal("订单入账条件更新失败".to_owned()));
    }

    // K3：在线支付成功即核销该单全部券（COD 保持 occupied，等 M3 签收收款）。
    deps.coupons
        .consume_in_funds(&mut *tx, order.order_id, now)
        .await?;

    // M4-09 G3：在线收款同事务追加台账（主体=客户；事件键按支付单号唯一）。
    if record.amount_cent > 0 {
        let occurred_at = paid_at.unwrap_or(now);
        let event_key = format!("payment:{}", record.payment_no);
        deps.ledger
            .append_in_funds(
                tx,
                &NewCashLedgerEntry {
                    subject_type: SUBJECT_CUSTOMER,
                    courier_id: None,
                    customer_id: Some(order.customer_id.get()),
                    salesperson_id: None,
                    order_id: Some(order.order_id.get()),
                    task_id: None,
                    warehouse_id: Some(order.warehouse_id.get()),
                    business_date: deps.shop_tz.business_date(occurred_at),
                    occurred_at,
                    kind: KIND_PAYMENT,
                    direction: DIRECTION_IN,
                    amount_cent: record.amount_cent,
                    source_type: "payment",
                    source_id: Some(record.payment_id.get()),
                    source_no: Some(&record.payment_no),
                    event_key: Some(&event_key),
                    note: "",
                    created_by: operator_user_id.map(|id| id.get()),
                },
            )
            .await?;
    }

    let dedupe_key = format!("payment:{}:succeeded", record.payment_id.get());
    deps.platform
        .enqueue_event(
            tx.handle(),
            NewOutboxEvent {
                event_type: "payment.succeeded",
                aggregate_type: "payment",
                aggregate_id: record.payment_id.get(),
                payload: json!({
                    "payment_no": record.payment_no,
                    "order_no": record.order_no,
                    "order_id": order.order_id.get(),
                    "customer_id": record.customer_id.get(),
                    "amount_cent": record.amount_cent,
                }),
                dedupe_key: Some(&dedupe_key),
            },
        )
        .await?;
    Ok(true)
}

/// 退款成功入账核心（M4-04 / P3-9 / D-M4-06）：必须在资金事务内调用。
///
/// 调用前已持退款单锁；本函数按锁序继续：订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）
/// → 券实例（id 升序）→ `order_coupons` 更新 → 订单行/订单/售后单条件更新。
#[allow(clippy::too_many_arguments)]
async fn settle_refund_success_in_tx(
    tx: &mut FundsTx,
    deps: &RefundFundsDeps<'_>,
    refund: &RefundRecord,
    channel_refund_id: Option<&str>,
    confirmed_by: Option<i64>,
    operator_user_id: Option<i64>,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(RefundRecord, i64), AppError> {
    if !matches!(refund.status.as_str(), "pending" | "processing" | "unknown") {
        return Err(AppError::StateConflict {
            current_status: refund.status.clone(),
            allowed_actions: refund_allowed_actions(&refund.status),
        });
    }

    let order = deps
        .trade
        .lock_order_by_id(tx.handle(), refund.order_id)
        .await?
        .ok_or_else(|| AppError::Internal("退款单关联订单不存在".to_owned()))?;
    let paid_basis = if order.payment_method == "cod" {
        order.collected_cent
    } else {
        order.paid_cent
    };
    let available = (paid_basis - order.refunded_cent).max(0);
    if refund.amount_cent > available {
        return Err(AppError::RefundAmountExceeds {
            details: vec![FieldError::new(
                "amount_cent",
                format!(
                    "退款金额 {} 分超过订单可退金额 {} 分",
                    refund.amount_cent, available
                ),
            )],
        });
    }

    let mut lines: Vec<RefundLineSettlement> = Vec::new();
    let mut after_sale: Option<AfterSaleRecord> = None;
    if let Some(after_sale_id) = refund.after_sale_id {
        let after_sale_no = refund
            .after_sale_no
            .as_deref()
            .ok_or_else(|| AppError::Internal("退款单缺少关联售后单号".to_owned()))?;
        let locked = deps
            .after_sales
            .lock_by_no(tx.handle(), after_sale_no)
            .await?
            .ok_or_else(|| AppError::Internal("退款单关联售后单不存在".to_owned()))?;
        if locked.after_sale_id != after_sale_id || locked.customer_id != order.customer_id {
            return Err(AppError::Internal("退款单与售后单/订单不一致".to_owned()));
        }
        if locked.status != "refunding" {
            return Err(AppError::StateConflict {
                current_status: locked.status.clone(),
                allowed_actions: after_sale_allowed_actions(&locked.status),
            });
        }
        let item_total = locked.items.iter().try_fold(0_i64, |sum, item| {
            sum.checked_add(item.refund_cent)
                .ok_or_else(|| AppError::Internal("售后退款金额溢出".to_owned()))
        })?;
        if item_total != refund.amount_cent {
            return Err(AppError::RefundAmountExceeds {
                details: vec![FieldError::new(
                    "amount_cent",
                    format!(
                        "退款金额 {} 分与售后明细合计 {} 分不一致",
                        refund.amount_cent, item_total
                    ),
                )],
            });
        }
        let detail = deps
            .trade
            .find_order_detail(tx.handle(), &order.order_no)
            .await?
            .ok_or_else(|| AppError::Internal("退款单关联订单明细缺失".to_owned()))?;
        for item in &locked.items {
            let Some(line) = detail
                .items
                .iter()
                .find(|line| line.order_item_id == item.order_item_id)
            else {
                return Err(AppError::Internal(format!(
                    "订单明细缺失售后关联行：{}",
                    item.order_item_id
                )));
            };
            let returned_qty = if locked.kind == "return_refund" {
                item.qty
            } else {
                0
            };
            if returned_qty > 0 && line.returned_qty + returned_qty > line.qty {
                return Err(AppError::AfterSaleQtyExceeds {
                    details: vec![FieldError::new(
                        format!("order_item_id={}", item.order_item_id),
                        format!("退货数量超过订单行可退数量（行 {}）", item.order_item_id),
                    )],
                });
            }
            if line.refunded_cent + item.refund_cent > line.net_amount_cent {
                return Err(AppError::RefundAmountExceeds {
                    details: vec![FieldError::new(
                        format!("order_item_id={}", item.order_item_id),
                        format!("退款金额超过订单行可退净额（行 {}）", item.order_item_id),
                    )],
                });
            }
            lines.push(RefundLineSettlement {
                order_item_id: item.order_item_id,
                returned_qty,
                refund_cent: item.refund_cent,
            });
        }
        after_sale = Some(locked);
    }

    let marked = deps
        .refunds
        .mark_succeeded_in_funds(tx, refund.refund_id, channel_refund_id, confirmed_by, now)
        .await?;
    if marked != 1 {
        return Err(AppError::StateConflict {
            current_status: refund.status.clone(),
            allowed_actions: refund_allowed_actions(&refund.status),
        });
    }

    let updated = deps
        .trade
        .apply_refund_success_in_funds(
            tx,
            order.order_id,
            refund.amount_cent,
            &lines,
            operator_user_id.map(UserId::new),
            now,
            request_id,
        )
        .await?;
    if updated != 1 {
        return Err(AppError::RefundAmountExceeds {
            details: vec![FieldError::new(
                "amount_cent",
                "退款金额超过订单可退金额（并发）",
            )],
        });
    }

    // M4-09 G3：退款成功同事务追加台账（`refund_offset`）；COD 已代收的订单同时挂配送员
    // （抵扣待上交），其余只挂客户主体。事件键按退款单号唯一，回调重放不会二次追加。
    {
        let task = deps
            .delivery
            .find_task_by_order(tx.handle(), &order.order_no)
            .await?;
        let (task_id, courier_id) = match &task {
            Some(task) if task.collected_cent > 0 => (Some(task.task_id), task.courier_id),
            _ => (None, None),
        };
        let event_key = format!("refund:{}", refund.refund_no);
        deps.ledger
            .append_in_funds(
                tx,
                &NewCashLedgerEntry {
                    subject_type: if courier_id.is_some() {
                        SUBJECT_COURIER
                    } else {
                        SUBJECT_CUSTOMER
                    },
                    courier_id,
                    customer_id: Some(order.customer_id.get()),
                    salesperson_id: None,
                    order_id: Some(order.order_id.get()),
                    task_id,
                    warehouse_id: Some(order.warehouse_id.get()),
                    business_date: deps.shop_tz.business_date(now),
                    occurred_at: now,
                    kind: KIND_REFUND_OFFSET,
                    direction: DIRECTION_OUT,
                    amount_cent: -refund.amount_cent,
                    source_type: "refund",
                    source_id: Some(refund.refund_id),
                    source_no: Some(&refund.refund_no),
                    event_key: Some(&event_key),
                    note: "",
                    created_by: operator_user_id,
                },
            )
            .await?;
    }

    let coupon_outcome = deps
        .coupons
        .restore_on_refund(
            tx.handle(),
            order.order_id,
            order.payable_cent,
            refund.amount_cent,
            now,
        )
        .await?;
    let restored_cent = coupon_outcome.restored_cent;

    // B1：绑定已转到其它订单的券不改实例事实，逐张落 coupon.restore_skipped 审计。
    for skip in &coupon_outcome.skipped {
        let mut skip_audit = AuditEntry::ok(
            "coupon.restore_skipped",
            "coupon_instance",
            Some(skip.coupon_instance_id),
        );
        skip_audit.actor_user_id = operator_user_id.map(UserId::new);
        skip_audit.after_data = Some(json!({
            "refund_no": refund.refund_no,
            "order_no": refund.order_no,
            "coupon_id": skip.coupon_id,
            "skipped_cent": skip.skipped_cent,
            "reason": skip.reason,
        }));
        skip_audit.result = AuditResult::Ok;
        skip_audit.request_id = request_id.map(str::to_owned);
        deps.platform.append_audit(tx.handle(), &skip_audit).await?;
    }

    // B2 / D-05 / U138：已付款未出库订单全额退款成功，同资金事务落订单终态、
    // 释放预留、作废纸单/打印任务与配送任务，阻断后续打印/出库。
    let mut before_outbound_close: Option<(Option<String>, u64)> = None;
    let full_refund = refund.amount_cent > 0
        && order.refunded_cent.saturating_add(refund.amount_cent) >= paid_basis;
    if full_refund && matches!(order.status.as_str(), "pending_print" | "pending_outbound") {
        let affected = deps
            .trade
            .close_refunded_before_outbound(
                tx.handle(),
                order.order_id,
                &order.status,
                "refunded_before_outbound",
                operator_user_id.map(UserId::new),
                request_id,
            )
            .await?;
        if affected != 1 {
            return Err(AppError::StateConflict {
                current_status: order.status.clone(),
                allowed_actions: Vec::new(),
            });
        }
        deps.inventory.release(tx.handle(), order.order_id).await?;
        let note = deps
            .documents
            .void_note_for_order(tx.handle(), &order.order_no, "refunded_before_outbound")
            .await?;
        let tasks = deps
            .delivery
            .cancel_for_order(tx.handle(), &order.order_no, "refunded_before_outbound")
            .await?;
        before_outbound_close = Some((note, tasks));
    }

    let mut commission_reversal_cent = 0_i64;
    if let Some(record) = &after_sale {
        // B1 / U156：退款成功同事务写提成冲减（固定按退回数量、比例按退款额占行净额比例），
        // 同一订单行累计不超过原提成；按行覆盖为确定性值，重复回调/重试不重复冲减。
        commission_reversal_cent = deps
            .after_sales
            .apply_commission_reversal(tx.handle(), record.after_sale_id)
            .await?;
        let moved = deps
            .after_sales
            .transition(
                tx.handle(),
                record.after_sale_id,
                "refunding",
                "refunded",
                "refund_succeeded",
                None,
                operator_user_id,
                now,
                request_id,
            )
            .await?;
        if !moved {
            return Err(AppError::StateConflict {
                current_status: "refunding".to_owned(),
                allowed_actions: after_sale_allowed_actions("refunding"),
            });
        }
        let closed = deps
            .after_sales
            .transition(
                tx.handle(),
                record.after_sale_id,
                "refunded",
                "closed",
                "closed",
                Some("refund_succeeded"),
                operator_user_id,
                now,
                request_id,
            )
            .await?;
        if !closed {
            return Err(AppError::StateConflict {
                current_status: "refunded".to_owned(),
                allowed_actions: Vec::new(),
            });
        }
        // M4-05 / U139：已开票订单退款归档时标记售后需核对发票，原票与附件保留。
        if deps
            .invoices
            .has_invoice_for_order(tx.handle(), order.order_id)
            .await?
        {
            deps.after_sales
                .mark_invoice_check_required(tx.handle(), record.after_sale_id)
                .await?;
        }
    }

    let mut audit = AuditEntry::ok("refund.succeeded", "refund", Some(refund.refund_id));
    audit.actor_user_id = operator_user_id.map(UserId::new);
    audit.after_data = Some(json!({
        "refund_no": refund.refund_no,
        "order_no": refund.order_no,
        "after_sale_no": refund.after_sale_no,
        "amount_cent": refund.amount_cent,
        "channel": refund.channel,
        "commission_reversal_cent": commission_reversal_cent,
        "coupon_restored_cent": restored_cent,
        "coupon_restore_skipped": coupon_outcome.skipped.len(),
        "closed_before_outbound": before_outbound_close.is_some(),
        "void_note_no": before_outbound_close
            .as_ref()
            .and_then(|(note, _)| note.clone()),
        "cancelled_tasks": before_outbound_close
            .as_ref()
            .map(|(_, tasks)| *tasks)
            .unwrap_or(0),
    }));
    audit.result = AuditResult::Ok;
    audit.request_id = request_id.map(str::to_owned);
    deps.platform.append_audit(tx.handle(), &audit).await?;

    // M5-03：退款成功同事务入队 `refund.succeeded`（通知节点 `refund_result`）。
    let refund_event_key = format!("refund.succeeded:{}", refund.refund_no);
    deps.platform
        .enqueue_event(
            tx.handle(),
            NewOutboxEvent {
                event_type: "refund.succeeded",
                aggregate_type: "refund",
                aggregate_id: refund.refund_id,
                payload: json!({
                    "refund_no": refund.refund_no,
                    "refund_id": refund.refund_id,
                    "order_id": order.order_id.get(),
                    "order_no": refund.order_no,
                    "customer_id": order.customer_id.get(),
                    "amount_cent": refund.amount_cent,
                    "after_sale_no": refund.after_sale_no,
                }),
                dedupe_key: Some(&refund_event_key),
            },
        )
        .await?;

    let fresh = deps
        .refunds
        .find_by_no(tx.handle(), &refund.refund_no)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok((fresh, restored_cent))
}

/// 线下退款确认（M4-04 U134）：`begin_funds()` 内锁退款单 → 校验线下渠道与四维范围
/// → 入账（拼接订单/行/券/售后状态）→ 回填幂等响应。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn confirm_refund(
    uow: &dyn UnitOfWork,
    deps: RefundFundsDeps<'_>,
    session: &SessionView,
    refund_no: &str,
    idempotency_key: &str,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(bool, serde_json::Value), AppError> {
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let hash = quote_version_hash(&json!({ "refund_no": refund_no }));
        match deps
            .platform
            .claim_idempotency(
                tx.handle(),
                session.session.identity_id,
                crate::refund::REFUND_CONFIRM_SCOPE,
                idempotency_key,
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

        let locked = deps
            .refunds
            .lock_by_no(tx.handle(), refund_no)
            .await?
            .ok_or(AppError::NotFound)?;
        crate::collection::ensure_finance_scope_with_order(
            session,
            "refund.execute",
            locked.scope_warehouse_id,
            locked.customer_salesperson_id,
            locked.order_salesperson_id,
            Some(locked.order_placed_at),
            now,
        )?;
        if locked.channel != "offline" {
            return Err(AppError::StateConflict {
                current_status: locked.status.clone(),
                allowed_actions: refund_allowed_actions(&locked.status),
            });
        }
        let (fresh, _) = settle_refund_success_in_tx(
            &mut tx,
            &deps,
            &locked,
            None,
            Some(session.session.user_id.get()),
            Some(session.session.user_id.get()),
            now,
            request_id,
        )
        .await?;
        let response = b2b_modules::refund_json(&fresh);
        deps.platform
            .save_idempotent_response(
                tx.handle(),
                session.session.identity_id,
                crate::refund::REFUND_CONFIRM_SCOPE,
                idempotency_key,
                200,
                &response,
            )
            .await?;
        Ok((false, response))
    }
    .await;

    match result {
        Ok((replayed, response)) => {
            tx.commit().await?;
            Ok((replayed, response))
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "退款确认失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 查单确认渠道退款成功（M4-04 U140）：在资金事务内锁退款单并入账。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_refund_success_by_no(
    uow: &dyn UnitOfWork,
    deps: RefundFundsDeps<'_>,
    refund_no: &str,
    channel_refund_id: Option<&str>,
    operator_user_id: Option<i64>,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(RefundRecord, i64), AppError> {
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let locked = deps
            .refunds
            .lock_by_no(tx.handle(), refund_no)
            .await?
            .ok_or(AppError::NotFound)?;
        settle_refund_success_in_tx(
            &mut tx,
            &deps,
            &locked,
            channel_refund_id,
            None,
            operator_user_id,
            now,
            request_id,
        )
        .await
    }
    .await;

    match result {
        Ok(outcome) => {
            tx.commit().await?;
            Ok(outcome)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "退款查单入账失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 处理一条退款回调（M4-04 U142）：先插通知唯一键 → 锁退款单 → 入账 → 回填通知结论。
pub(crate) async fn apply_refund_notification(
    uow: &dyn UnitOfWork,
    deps: RefundFundsDeps<'_>,
    notification: &ChannelRefundNotification,
    payload_sha256: String,
    now: DateTime<Utc>,
) -> Result<NotificationResult, AppError> {
    let mut tx = uow.begin_funds().await?;
    let mut refund_id: Option<i64> = None;
    let result = async {
        let inserted = deps
            .refunds
            .insert_notification(
                tx.handle(),
                &NewRefundNotification {
                    notification_key: notification.notification_key.clone(),
                    out_refund_no: notification.out_refund_no.clone(),
                    refund_id: None,
                    verified: true,
                    payload_sha256,
                },
            )
            .await?;
        if !inserted {
            return Ok(NotificationResult::Duplicate);
        }
        let Some(locked) = deps
            .refunds
            .lock_by_out_refund_no(tx.handle(), &notification.out_refund_no)
            .await?
        else {
            return Ok(NotificationResult::Anomaly);
        };
        refund_id = Some(locked.refund_id);
        if let Some(amount) = notification.amount_cent {
            if amount != locked.amount_cent {
                return Ok(NotificationResult::Anomaly);
            }
        }
        if notification.failed {
            let updated = deps
                .refunds
                .mark_channel_result(
                    tx.handle(),
                    locked.refund_id,
                    &["pending", "processing", "unknown"],
                    "failed",
                    notification.channel_refund_id.as_deref(),
                    Some(
                        notification
                            .fail_reason
                            .as_deref()
                            .unwrap_or("渠道退款失败"),
                    ),
                    now,
                )
                .await?;
            return Ok(if updated == 1 {
                NotificationResult::Applied
            } else {
                NotificationResult::Duplicate
            });
        }
        if !notification.success {
            return Ok(NotificationResult::Anomaly);
        }
        if locked.status == "succeeded" {
            return Ok(NotificationResult::Duplicate);
        }
        if locked.status == "failed" {
            return Ok(NotificationResult::Anomaly);
        }
        let _ = settle_refund_success_in_tx(
            &mut tx,
            &deps,
            &locked,
            notification.channel_refund_id.as_deref(),
            None,
            locked.initiated_by,
            now,
            None,
        )
        .await?;
        Ok(NotificationResult::Applied)
    }
    .await;

    match result {
        Ok(outcome) => {
            deps.refunds
                .finish_notification(
                    tx.handle(),
                    &notification.notification_key,
                    refund_id,
                    outcome,
                )
                .await?;
            tx.commit().await?;
            Ok(outcome)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "退款回调入账失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 商户号 / AppID / 金额一致性（P3 前置）。
fn matches_channel(
    payment: &PaymentFacade,
    record: &PaymentRecord,
    notification: &ChannelNotification,
) -> bool {
    let (mchid, appid) = payment.current_merchant();
    let merchant_ok = (mchid.is_empty() && appid.is_empty())
        || (notification.mchid == mchid && notification.appid == appid);
    merchant_ok && notification.amount_cent == record.amount_cent
}

/// 供应商付款资金用例依赖（M4-07）。
#[derive(Clone, Copy)]
pub(crate) struct PurchaseFundsDeps<'a> {
    pub purchases: &'a PurchaseFacade,
    pub platform: &'a PlatformFacade,
}

/// 确认供应商付款 / 收回退款（M4-07，评审 P1-1：必须走资金事务）。
///
/// 锁序（AGENTS.md R3 / M4-07）：付款单（`FOR UPDATE`）→ 封账判定（读）→ 付款单条件更新
/// → 往来台账（INSERT）→ 状态流水（INSERT）。付款凭证（单据终态）、应付（往来）与流水
/// **同事务**提交，任一步失败整体回滚；`synchronous_commit=on` 由资金事务保证。
///
/// 返回 `(replayed, response)`；同键重放返回首次结果，不重复入账。
pub(crate) async fn confirm_supplier_payment(
    uow: &dyn UnitOfWork,
    deps: PurchaseFundsDeps<'_>,
    session: &SessionView,
    payment_no: &str,
    idempotency_key: &str,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(bool, serde_json::Value), AppError> {
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let hash = quote_version_hash(&json!({
            "payment_no": payment_no,
            "action": "confirm",
        }));
        match deps
            .platform
            .claim_idempotency(
                tx.handle(),
                session.session.identity_id,
                crate::purchase::SUPPLIER_PAYMENT_CONFIRM_SCOPE,
                idempotency_key,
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

        let record = deps
            .purchases
            .lock_supplier_payment_by_no(tx.handle(), payment_no)
            .await?
            .ok_or(AppError::NotFound)?;
        if record.status != "draft" {
            return Err(AppError::StateConflict {
                current_status: record.status.clone(),
                allowed_actions: supplier_payment_allowed_actions(&record.status),
            });
        }
        // B2：与「对账单确认」互斥——确认侧持供应商共享锁（生成/确认持排他锁）。
        deps.purchases
            .lock_supplier_shared(tx.handle(), record.supplier_id)
            .await?
            .ok_or_else(|| AppError::Internal("付款单关联的供应商不存在".to_owned()))?;
        // 封账：业务日落在已确认对账单期间内 → 409（平铺 current_status + allowed_actions）。
        crate::purchase::ensure_not_frozen(
            deps.purchases,
            tx.handle(),
            record.supplier_id,
            record.business_date,
        )
        .await?;

        let confirmed = deps
            .purchases
            .mark_supplier_payment_confirmed_in_funds(
                &mut tx,
                record.id,
                session.session.user_id.get(),
                now,
            )
            .await?;
        if !confirmed {
            return Err(AppError::StateConflict {
                current_status: "confirmed".to_owned(),
                allowed_actions: Vec::new(),
            });
        }

        // 往来带符号：付款负向、收回退款正向（§6.1 / U169）。
        let (kind, amount_cent) = if record.kind == "supplier_refund" {
            ("supplier_refund", record.amount_cent)
        } else {
            ("payment", -record.amount_cent)
        };
        deps.purchases
            .insert_ledger_entry_in_funds(
                &mut tx,
                &NewLedgerEntry {
                    supplier_id: record.supplier_id,
                    entry_date: record.business_date,
                    kind,
                    amount_cent,
                    source_type: "supplier_payment",
                    source_id: Some(record.id),
                    source_no: Some(&record.payment_no),
                    note: "",
                    created_by: Some(session.session.user_id.get()),
                },
            )
            .await?;
        deps.purchases
            .insert_doc_status_log(
                tx.handle(),
                &NewDocStatusLog {
                    doc_type: "supplier_payment",
                    doc_id: record.id,
                    from_status: Some("draft"),
                    to_status: "confirmed",
                    event: "confirm",
                    operator_id: Some(session.session.user_id.get()),
                    reason: None,
                    request_id,
                },
            )
            .await?;

        // 提示字段：确认后余额、超付（负应付 = 预付）、疑似重复付款。
        let balance_after_cent = deps
            .purchases
            .supplier_balance(tx.handle(), record.supplier_id)
            .await?;
        let overpaid = balance_after_cent < 0;
        let duplicate_suspect = deps
            .purchases
            .has_duplicate_confirmed_payment(
                tx.handle(),
                record.supplier_id,
                &record.kind,
                record.amount_cent,
                record.business_date,
                &record.method,
                Some(record.id),
            )
            .await?;
        let updated = deps
            .purchases
            .find_supplier_payment_by_no(tx.handle(), &record.payment_no)
            .await?
            .ok_or_else(|| AppError::Internal("付款单确认后读不到".to_owned()))?;
        let response = supplier_payment_json_with_hints(
            &updated,
            balance_after_cent,
            Some(balance_after_cent),
            overpaid,
            duplicate_suspect,
        );

        let mut audit = AuditEntry::ok(
            "supplier_payment.confirmed",
            "supplier_payment",
            Some(record.id),
        );
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "payment_no": record.payment_no,
            "kind": record.kind,
            "amount_cent": record.amount_cent,
            "ledger_kind": kind,
            "balance_after_cent": balance_after_cent,
            "overpaid": overpaid,
            "duplicate_suspect": duplicate_suspect,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        deps.platform.append_audit(tx.handle(), &audit).await?;

        if overpaid {
            let mut marker = AuditEntry::ok(
                "supplier_payment.overpaid",
                "supplier_payment",
                Some(record.id),
            );
            marker.actor_user_id = Some(session.session.user_id);
            marker.actor_identity = audit.actor_identity.clone();
            marker.after_data = Some(json!({
                "payment_no": record.payment_no,
                "balance_after_cent": balance_after_cent,
            }));
            marker.result = AuditResult::Ok;
            marker.request_id = request_id.map(str::to_owned);
            deps.platform.append_audit(tx.handle(), &marker).await?;
        }
        if duplicate_suspect {
            let mut marker = AuditEntry::ok(
                "supplier_payment.duplicate_suspect",
                "supplier_payment",
                Some(record.id),
            );
            marker.actor_user_id = Some(session.session.user_id);
            marker.actor_identity = audit.actor_identity.clone();
            marker.after_data = Some(json!({
                "payment_no": record.payment_no,
                "kind": record.kind,
                "amount_cent": record.amount_cent,
                "business_date": record.business_date.format("%Y-%m-%d").to_string(),
                "method": record.method,
            }));
            marker.result = AuditResult::Ok;
            marker.request_id = request_id.map(str::to_owned);
            deps.platform.append_audit(tx.handle(), &marker).await?;
        }

        deps.platform
            .save_idempotent_response(
                tx.handle(),
                session.session.identity_id,
                crate::purchase::SUPPLIER_PAYMENT_CONFIRM_SCOPE,
                idempotency_key,
                200,
                &response,
            )
            .await?;
        Ok((false, response))
    }
    .await;

    match result {
        Ok((replayed, response)) => {
            tx.commit().await?;
            Ok((replayed, response))
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "供应商付款确认失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 结算付款资金用例依赖（M4-09 G2/G4）。
#[derive(Clone, Copy)]
pub(crate) struct SettlementFundsDeps<'a> {
    pub settlements: &'a SettlementFacade,
    pub platform: &'a PlatformFacade,
    /// 付款凭证文件校验（存在性 + 上传人）。
    pub finance: &'a FinanceLiteFacade,
    /// M4-09 G3：结算付款同事务追加台账（`settlement_paid`）。
    pub ledger: &'a CashLedgerFacade,
    pub shop_tz: ShopTimeZone,
}

/// 结算付款记录取号前缀（`settlement_payments.payment_no`）。
pub(crate) const SETTLEMENT_PAYMENT_PREFIX: &str = "JF";

/// 结算付款（M4-06 U155 / M4-09 G2+G4）：**必须走资金事务**——结算付款是外部已发生的
/// 资金动作，`synchronous_commit=off` 下普通事务可能「钱已付、单回 confirmed」。
///
/// 同一资金事务内：幂等占位 → 结算单（`FOR UPDATE`）→ 四维范围 → 状态/金额/方式校验 →
/// 取号 → 条件更新累加 `paid_cent` → 追加 `settlement_payments`（方式/账户/凭证/幂等键）→
/// 追加台账 `settlement_paid` → 审计 → 幂等响应。
/// 锁序（AGENTS.md R3，M4-06 登记）：结算单（`FOR UPDATE`）→ 取号 → 付款记录 → 审计。
/// 返回 `(replayed, response)`；同键重放返回首次结果，不产生第二笔付款。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pay_settlement(
    uow: &dyn UnitOfWork,
    deps: SettlementFundsDeps<'_>,
    session: &SessionView,
    kind: crate::settlement::Kind,
    settlement_no: &str,
    amount_cent: Option<i64>,
    method: &str,
    account: &str,
    voucher_file_id: Option<i64>,
    note: &str,
    idempotency_key: &str,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(bool, serde_json::Value), AppError> {
    // B1：空仓库范围 fail-closed，在开资金事务/写库前直接 404 拒绝。
    let scope = finance_scope_of(session, now)?;
    if scope.empty_warehouses {
        return Err(AppError::NotFound);
    }
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let hash = quote_version_hash(&json!({
            "settlement_no": settlement_no,
            "action": "pay",
            "amount_cent": amount_cent,
            "method": method,
            "account": account,
            "voucher_file_id": voucher_file_id,
        }));
        match deps
            .platform
            .claim_idempotency(
                tx.handle(),
                session.session.identity_id,
                kind.pay_scope(),
                idempotency_key,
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

        // G2：付款方式闭集 + 凭证文件存在性/上传人校验（他人凭证 403）。
        if !matches!(method, "bank" | "cash" | "wechat" | "alipay" | "other") {
            return Err(AppError::Validation(vec![FieldError::new(
                "method",
                "付款方式只能是 bank / cash / wechat / alipay / other",
            )]));
        }
        if account.chars().count() > 64 {
            return Err(AppError::Validation(vec![FieldError::new(
                "account",
                "付款账户不超过 64 个字符",
            )]));
        }
        if let Some(file_id) = voucher_file_id {
            let file = deps
                .finance
                .find_voucher_file(tx.handle(), file_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "voucher_file_id",
                        format!("付款凭证文件 {file_id} 不存在"),
                    )])
                })?;
            if file
                .created_by
                .is_some_and(|owner| owner != session.session.user_id.get())
            {
                return Err(AppError::Forbidden);
            }
        }

        let (settlement_id, subject_id, period_end, status, closing, item_count) = match kind {
            crate::settlement::Kind::Commission => {
                let record = deps
                    .settlements
                    .lock_commission_by_no(tx.handle(), settlement_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                (
                    record.settlement_id,
                    record.salesperson_id.get(),
                    record.period_end,
                    record.status,
                    record.closing_unpaid_cent,
                    record.items.len(),
                )
            }
            crate::settlement::Kind::DeliveryFee => {
                let record = deps
                    .settlements
                    .lock_delivery_fee_by_no(tx.handle(), settlement_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                (
                    record.settlement_id,
                    record.courier_id,
                    record.period_end,
                    record.status,
                    record.closing_unpaid_cent,
                    record.items.len(),
                )
            }
        };
        // R-1（裁决）：写路径要求结算单全部明细都落在允许范围内；跨仓混合/空范围一律 404，
        // 不改状态、不写资金、不写付款/台账。
        match kind {
            crate::settlement::Kind::Commission => {
                if scope.warehouse_ids.is_some() {
                    let scoped = deps
                        .settlements
                        .find_commission_by_no_scoped(
                            tx.handle(),
                            settlement_no,
                            scope.warehouse_ids.as_deref(),
                        )
                        .await?;
                    if !matches!(scoped, Some(record) if record.items.len() == item_count) {
                        return Err(AppError::NotFound);
                    }
                }
            }
            crate::settlement::Kind::DeliveryFee => {
                if scope.warehouse_ids.is_some() || scope.owner_salesperson.is_some() {
                    let scoped = deps
                        .settlements
                        .find_delivery_fee_by_no_scoped(
                            tx.handle(),
                            settlement_no,
                            scope.warehouse_ids.as_deref(),
                            scope.owner_salesperson,
                        )
                        .await?;
                    if !matches!(scoped, Some(record) if record.items.len() == item_count) {
                        return Err(AppError::NotFound);
                    }
                }
            }
        }
        crate::settlement::ensure_settlement_subject_scope(
            session,
            deps.shop_tz,
            kind,
            subject_id,
            period_end,
            now,
        )?;
        let closing = closing.ok_or_else(|| AppError::Internal("结算单待付金额缺失".to_owned()))?;
        if status != "confirmed" {
            // 已付款/未确认都不允许再登记付款：重复付款不生成第二笔（U155）。
            let allowed_actions = settlement_allowed_actions(&status);
            return Err(AppError::StateConflict {
                current_status: status,
                allowed_actions,
            });
        }
        // 复评 P2：付款金额必须 > 0（接口 422 + 库层 CHECK `amount_cent > 0` 同步）；
        // 负向/零待付不支持付款结清（结转下期抵扣由人工处理，审计留痕）。
        let amount = match amount_cent {
            Some(value) => value,
            None if closing > 0 => closing,
            None => 0,
        };
        if closing <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "amount_cent",
                format!("待付为 {closing} 分（负向或已结清），不支持付款结清，请人工结转"),
            )]));
        }
        if amount <= 0 || amount > closing {
            return Err(AppError::Validation(vec![FieldError::new(
                "amount_cent",
                format!("付款金额必须大于 0 且不超过待付 {closing} 分"),
            )]));
        }

        // G2：重复付款提示——同结算单 + 同方式 + 同金额 + 同业务日已有记录时，
        // 不阻断（部分付款合法），但响应与审计标记 `duplicate_suspect=true` 供人工复核。
        let business_date = deps.shop_tz.business_date(now);
        let day_from = deps
            .shop_tz
            .business_day_start_utc(business_date)
            .ok_or_else(|| AppError::Internal("业务日换算失败".to_owned()))?;
        let day_to = deps
            .shop_tz
            .business_day_start_utc(
                business_date
                    .succ_opt()
                    .ok_or_else(|| AppError::Internal("业务日换算失败".to_owned()))?,
            )
            .ok_or_else(|| AppError::Internal("业务日换算失败".to_owned()))?;
        let duplicate_suspect = deps
            .settlements
            .has_duplicate_settlement_payment(
                tx.handle(),
                kind.object_type(),
                settlement_id,
                method,
                amount,
                day_from,
                day_to,
            )
            .await?;

        let payment_no = deps
            .platform
            .next_document_no(tx.handle(), SETTLEMENT_PAYMENT_PREFIX, business_date)
            .await?
            .as_str()
            .to_owned();

        let updated = match kind {
            crate::settlement::Kind::Commission => {
                deps.settlements
                    .mark_commission_paid_in_funds(&mut tx, settlement_id, amount, now)
                    .await?
            }
            crate::settlement::Kind::DeliveryFee => {
                deps.settlements
                    .mark_delivery_fee_paid_in_funds(&mut tx, settlement_id, amount, now)
                    .await?
            }
        };
        if !updated {
            return Err(AppError::StateConflict {
                current_status: "confirmed".to_owned(),
                allowed_actions: vec!["pay_settlement".to_owned()],
            });
        }

        deps.settlements
            .insert_settlement_payment_in_funds(
                &mut tx,
                &NewSettlementPayment {
                    payment_no: &payment_no,
                    object_type: kind.object_type(),
                    settlement_id,
                    settlement_no,
                    amount_cent: amount,
                    method,
                    account,
                    voucher_file_id,
                    paid_at: now,
                    paid_by: Some(session.session.user_id.get()),
                    idempotency_key: Some(idempotency_key),
                    note,
                },
            )
            .await?;

        // G3：结算付款同事务追加台账（`settlement_paid`，负金额；主体=结算对象）。
        {
            let event_key = format!("settlement_payment:{payment_no}");
            let (subject_type, courier_id, salesperson_id) = match kind {
                crate::settlement::Kind::Commission => {
                    (SUBJECT_SALESPERSON, None, Some(subject_id))
                }
                crate::settlement::Kind::DeliveryFee => (SUBJECT_COURIER, Some(subject_id), None),
            };
            deps.ledger
                .append_in_funds(
                    &mut tx,
                    &NewCashLedgerEntry {
                        subject_type,
                        courier_id,
                        customer_id: None,
                        salesperson_id,
                        order_id: None,
                        task_id: None,
                        warehouse_id: None,
                        business_date,
                        occurred_at: now,
                        kind: KIND_SETTLEMENT_PAID,
                        direction: DIRECTION_OUT,
                        amount_cent: -amount,
                        source_type: kind.object_type(),
                        source_id: Some(settlement_id),
                        source_no: Some(settlement_no),
                        event_key: Some(&event_key),
                        note,
                        created_by: Some(session.session.user_id.get()),
                    },
                )
                .await?;
        }

        let mut response = match kind {
            crate::settlement::Kind::Commission => {
                let record = deps
                    .settlements
                    .find_commission_by_no_scoped(
                        tx.handle(),
                        settlement_no,
                        scope.warehouse_ids.as_deref(),
                    )
                    .await?
                    .ok_or(AppError::NotFound)?;
                if record.items.len() != item_count {
                    return Err(AppError::NotFound);
                }
                commission_settlement_json(&record)
            }
            crate::settlement::Kind::DeliveryFee => {
                let record = deps
                    .settlements
                    .find_delivery_fee_by_no_scoped(
                        tx.handle(),
                        settlement_no,
                        scope.warehouse_ids.as_deref(),
                        scope.owner_salesperson,
                    )
                    .await?
                    .ok_or(AppError::NotFound)?;
                if record.items.len() != item_count {
                    return Err(AppError::NotFound);
                }
                delivery_fee_settlement_json(&record)
            }
        };
        response["payment"] = json!({
            "payment_no": payment_no,
            "amount_cent": amount,
            "method": method,
            "account": account,
            "voucher_file_id": voucher_file_id,
            "paid_at": now,
            "duplicate_suspect": duplicate_suspect,
        });

        let mut audit = AuditEntry::ok("settlement.paid", kind.object_type(), Some(settlement_id));
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "settlement_no": settlement_no,
            "amount_cent": amount,
            "closing_before_cent": closing,
            "payment_no": payment_no,
            "method": method,
            "account": account,
            "voucher_file_id": voucher_file_id,
            "duplicate_suspect": duplicate_suspect,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        deps.platform.append_audit(tx.handle(), &audit).await?;

        if duplicate_suspect {
            let mut marker = AuditEntry::ok(
                "settlement.payment_duplicate_suspect",
                kind.object_type(),
                Some(settlement_id),
            );
            marker.actor_user_id = Some(session.session.user_id);
            marker.actor_identity = audit.actor_identity.clone();
            marker.after_data = Some(json!({
                "settlement_no": settlement_no,
                "payment_no": payment_no,
                "amount_cent": amount,
                "method": method,
            }));
            marker.result = AuditResult::Ok;
            marker.request_id = request_id.map(str::to_owned);
            deps.platform.append_audit(tx.handle(), &marker).await?;
        }

        deps.platform
            .save_idempotent_response(
                tx.handle(),
                session.session.identity_id,
                kind.pay_scope(),
                idempotency_key,
                200,
                &response,
            )
            .await?;
        Ok((false, response))
    }
    .await;

    match result {
        Ok((replayed, response)) => {
            tx.commit().await?;
            Ok((replayed, response))
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "结算付款失败后回滚也失败");
            }
            Err(err)
        }
    }
}

/// 「退款并关单」（M4-09 R3 出口）：未出库订单发生任何退款后不得出库，本动作把**剩余可退
/// 金额一次性补退**（线下）并**整单关闭**（释放预留、作废纸单/打印任务、取消配送任务），
/// 保证订单不悬空。全程一个资金事务：幂等占位 → 订单（`FOR UPDATE`）→ 四维范围 → 状态校验
/// → 取号 → 退款单（INSERT）→ 退款成功入账（含台账 `refund_offset`）→ 整单关闭 → 审计。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn refund_and_close_order(
    uow: &dyn UnitOfWork,
    deps: RefundFundsDeps<'_>,
    session: &SessionView,
    order_no: &str,
    refund_person: &str,
    payee: &str,
    voucher_file_id: i64,
    offline_paid_date: Option<NaiveDate>,
    remark: &str,
    idempotency_key: &str,
    now: DateTime<Utc>,
    request_id: Option<&str>,
) -> Result<(bool, serde_json::Value), AppError> {
    let mut tx = uow.begin_funds().await?;
    let result = async {
        let hash = quote_version_hash(&json!({
            "order_no": order_no,
            "action": "refund_and_close",
            "refund_person": refund_person,
            "payee": payee,
            "voucher_file_id": voucher_file_id,
            "offline_paid_date": offline_paid_date.map(|date| date.format("%Y-%m-%d").to_string()),
            "remark": remark,
        }));
        match deps
            .platform
            .claim_idempotency(
                tx.handle(),
                session.session.identity_id,
                crate::refund::REFUND_AND_CLOSE_SCOPE,
                idempotency_key,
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

        // 线下退款三要素（与 U134 同口径）。
        let mut errors = Vec::new();
        if refund_person.trim().is_empty() {
            errors.push(FieldError::new("refund_person", "线下退款必须填写退款人"));
        }
        if payee.trim().is_empty() {
            errors.push(FieldError::new("payee", "线下退款必须填写收款方"));
        }
        if voucher_file_id <= 0 {
            errors.push(FieldError::new(
                "voucher_file_id",
                "线下退款必须上传凭证文件",
            ));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let file = deps
            .finance
            .find_voucher_file(tx.handle(), voucher_file_id)
            .await?
            .ok_or_else(|| {
                AppError::Validation(vec![FieldError::new(
                    "voucher_file_id",
                    format!("退款凭证文件 {voucher_file_id} 不存在"),
                )])
            })?;
        if file
            .created_by
            .is_some_and(|owner| owner != session.session.user_id.get())
        {
            return Err(AppError::Forbidden);
        }

        let order = deps
            .trade
            .lock_order_by_no(tx.handle(), order_no)
            .await?
            .ok_or(AppError::NotFound)?;
        crate::collection::ensure_finance_scope_with_order(
            session,
            "refund.execute",
            order.warehouse_id.get(),
            order.customer_salesperson_id,
            order.salesperson_id,
            Some(order.placed_at),
            now,
        )?;
        // 只允许未出库（待付款已收款 / 待打印 / 待出库）；其余状态返回真实可执行动作。
        if !matches!(
            order.status.as_str(),
            "pending_payment" | "pending_print" | "pending_outbound"
        ) {
            return Err(AppError::StateConflict {
                current_status: order.status.clone(),
                allowed_actions: b2b_modules::trade::allowed_actions_for(&order.status),
            });
        }

        let basis = if order.payment_method == "cod" {
            order.collected_cent
        } else {
            order.paid_cent
        };
        let remaining = (basis - order.refunded_cent).max(0);

        let mut refund_no: Option<String> = None;
        if remaining > 0 {
            let no = deps
                .platform
                .next_document_no(
                    tx.handle(),
                    crate::return_accept::REFUND_PREFIX,
                    deps.shop_tz.business_date(now),
                )
                .await?
                .as_str()
                .to_owned();
            let out_refund_no = format!("B2B{no}");
            let record = deps
                .refunds
                .create(
                    tx.handle(),
                    &NewRefundRecord {
                        refund_no: no.clone(),
                        out_refund_no,
                        order_id: order.order_id,
                        after_sale_id: None,
                        amount_cent: remaining,
                        channel: "offline".to_owned(),
                        attempt_no: 1,
                        previous_refund_id: None,
                        initiated_by: Some(session.session.user_id.get()),
                        refund_person: Some(refund_person.trim().to_owned()),
                        payee: Some(payee.trim().to_owned()),
                        voucher_file_id: Some(voucher_file_id),
                        offline_paid_date,
                        remark: remark.trim().to_owned(),
                    },
                )
                .await?;
            let (fresh, _) = settle_refund_success_in_tx(
                &mut tx,
                &deps,
                &record,
                None,
                Some(session.session.user_id.get()),
                Some(session.session.user_id.get()),
                now,
                request_id,
            )
            .await?;
            refund_no = Some(fresh.refund_no);
        }

        // 整单关闭（与 D-05 同口径）：全额退款已由入账流程关闭，这里兜底剩余场景
        // （如已退满但订单仍未关闭），保证订单不悬空。
        let current = deps
            .trade
            .lock_order_by_id(tx.handle(), order.order_id)
            .await?
            .ok_or_else(|| AppError::Internal("退款并关单后读不到订单".to_owned()))?;
        let mut closed_reason: Option<&'static str> = None;
        if matches!(
            current.status.as_str(),
            "pending_print" | "pending_outbound"
        ) {
            let affected = deps
                .trade
                .close_refunded_before_outbound(
                    tx.handle(),
                    order.order_id,
                    &current.status,
                    "refund_and_close",
                    Some(session.session.user_id),
                    request_id,
                )
                .await?;
            if affected != 1 {
                return Err(AppError::StateConflict {
                    current_status: current.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            deps.inventory.release(tx.handle(), order.order_id).await?;
            deps.documents
                .void_note_for_order(tx.handle(), &order.order_no, "refund_and_close")
                .await?;
            deps.delivery
                .cancel_for_order(tx.handle(), &order.order_no, "refund_and_close")
                .await?;
            closed_reason = Some("refund_and_close");
        } else if current.status == "closed" {
            // 全额退款入账时已由 D-05 收口（closed_reason=refunded_before_outbound）。
            closed_reason = Some("refunded_before_outbound");
        } else if current.status == "cancelled" {
            closed_reason = Some("cancelled");
        }

        let response = json!({
            "order_no": order.order_no,
            "status": if closed_reason.is_some() { "closed" } else { current.status.as_str() },
            "closed_reason": closed_reason,
            "refund_no": refund_no,
            "refunded_cent": remaining,
            "order_refunded_cent": current.refunded_cent,
            "order_paid_cent": current.paid_cent,
        });

        let mut audit = AuditEntry::ok(
            "order.refund_and_close",
            "order",
            Some(order.order_id.get()),
        );
        audit.actor_user_id = Some(session.session.user_id);
        audit.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        audit.after_data = Some(json!({
            "order_no": order.order_no,
            "refund_no": refund_no,
            "refunded_cent": remaining,
            "status": response["status"],
            "closed_reason": closed_reason,
        }));
        audit.result = AuditResult::Ok;
        audit.request_id = request_id.map(str::to_owned);
        deps.platform.append_audit(tx.handle(), &audit).await?;

        deps.platform
            .save_idempotent_response(
                tx.handle(),
                session.session.identity_id,
                crate::refund::REFUND_AND_CLOSE_SCOPE,
                idempotency_key,
                200,
                &response,
            )
            .await?;
        Ok((false, response))
    }
    .await;

    match result {
        Ok((replayed, response)) => {
            tx.commit().await?;
            Ok((replayed, response))
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "退款并关单失败后回滚也失败");
            }
            Err(err)
        }
    }
}
