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

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, ChannelNotification, FieldError, FundsTx, PaymentId, UserId};
use b2b_modules::payment::{NewNotification, NotificationResult, PaymentRecord};
use b2b_modules::{
    AuditEntry, AuditResult, CouponFacade, FinanceLiteFacade, IdempotencyOutcome, NewOutboxEvent,
    PaymentFacade, PlatformFacade, SessionView, TradeFacade,
};
use chrono::{DateTime, Utc};
use serde_json::json;
use tracing::warn;

use crate::collection::{COLLECTION_CONFIRM_SCOPE, collection_json, ensure_finance_scope};

/// 资金用例需要的门面集合（避免逐个传参）。
#[derive(Clone, Copy)]
pub(crate) struct FundsDeps<'a> {
    pub payment: &'a PaymentFacade,
    pub trade: &'a TradeFacade,
    pub coupons: &'a CouponFacade,
    pub platform: &'a PlatformFacade,
}

/// 代收交款资金用例依赖（M3-10）。
#[derive(Clone, Copy)]
pub(crate) struct CollectionDeps<'a> {
    pub finance: &'a FinanceLiteFacade,
    pub platform: &'a PlatformFacade,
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
            ensure_finance_scope(
                session,
                "collection.confirm",
                task_scope.warehouse_id,
                task_scope.customer_salesperson_id,
                Some(task_scope.placed_at),
                now,
            )?;
            return Err(AppError::StateConflict {
                current_status: task_scope.status,
                allowed_actions: Vec::new(),
            });
        };
        // 财务四维数据范围：仓库 / 客户归属 / 签收时间（近 N 月）；越权 403。
        ensure_finance_scope(
            session,
            "collection.confirm",
            locked.warehouse_id,
            locked.customer_salesperson_id,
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

/// 商户号 / AppID / 金额一致性（P3 前置）。
fn matches_channel(
    payment: &PaymentFacade,
    record: &PaymentRecord,
    notification: &ChannelNotification,
) -> bool {
    let (mchid, appid) = payment.merchant();
    let merchant_ok = (mchid.is_empty() && appid.is_empty())
        || (notification.mchid == mchid && notification.appid == appid);
    merchant_ok && notification.amount_cent == record.amount_cent
}
