//! 支付发起 / 查单 / 回调入账用例（M2-09）。
//!
//! 三条硬约束：
//! 1. 入账只走 `UnitOfWork::begin_funds()`（`SET LOCAL synchronous_commit=on` 在第一条写语句前，
//!    AGENTS.md R5）；发起支付与查单不改资金，走普通事务。
//! 2. 外部 IO（渠道下单 / 查单 / 验签）一律在事务之外完成：事务内不发外部请求。
//! 3. 锁序（AGENTS.md R3）：支付单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 券实例。
//!
//! 迟到到账（订单已 `closed`/`cancelled`）只登记 `payment_notifications.result='anomaly'`，
//! 不重开订单、不恢复库存、不核销券（U56）；关单与回调并发时以「订单锁 + 状态复查」定胜负，
//! 不会出现既 `closed` 又入账（U09）。

use std::sync::Arc;

use b2b_core::auth::request_digest;
use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, ChannelNotification, ChannelNotificationHeaders, ChannelPaymentState, Clock,
    CustomerId, PaymentId, PrepayRequest, ShopTimeZone, TransactionHandle,
};
use b2b_modules::payment::{NewNotification, NotificationResult, PaymentRecord};
use b2b_modules::{
    CouponFacade, CustomerFacade, IdempotencyOutcome, NewOutboxEvent, PaymentFacade,
    PlatformFacade, SessionView, TradeFacade,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::viewer::ViewerResolver;

/// 幂等作用域（与契约 `payment.create` 一致）。
pub const CREATE_PAYMENT_SCOPE: &str = "payment.create";

/// 发起支付结果。
#[derive(Debug, Clone)]
pub struct PaymentPrepayResult {
    pub replayed: bool,
    pub response: Value,
}

/// 支付用例。
#[derive(Clone)]
pub struct PaymentWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    payment: Arc<PaymentFacade>,
    trade: Arc<TradeFacade>,
    coupons: Arc<CouponFacade>,
    customer: Arc<CustomerFacade>,
}

impl PaymentWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        payment: Arc<PaymentFacade>,
        trade: Arc<TradeFacade>,
        coupons: Arc<CouponFacade>,
        customer: Arc<CustomerFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            payment,
            trade,
            coupons,
            customer,
        }
    }

    fn viewer(&self) -> ViewerResolver {
        ViewerResolver::new(Arc::clone(&self.customer))
    }

    /// 发起支付（P1/P2/P5）。
    ///
    /// 两段事务：先落本地支付单并占幂等（`created`），再调渠道（事务外），
    /// 最后把渠道结果写回（`pending` / `unknown`）。中途失败留下的是可复用的在途支付单，
    /// 不会出现「钱扣了本地没单」的窗口。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        order_no: &str,
        idempotency_key: &str,
    ) -> Result<PaymentPrepayResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;

        // --- 第一段：锁订单 → 授权 → 幂等 → 复用或新建支付单 ---
        let mut tx = self.uow.begin().await?;
        let opened = async {
            let viewer = self
                .viewer()
                .resolve(&mut *tx, Some(session), acting_customer_id)
                .await?;
            let customer_id = viewer.customer_id().ok_or(AppError::Forbidden)?;

            // COD 与券后 0 元没有在线支付：返回 `prepay=null`，不建支付单（契约 `PaymentPrepay`）。
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if order.customer_id != customer_id {
                return Err(AppError::Forbidden);
            }

            let request_hash = create_request_hash(order_no, order.payable_cent);
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    CREATE_PAYMENT_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok(Opened::Replayed(response_body));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            if order.payment_method == "cod" || order.payable_cent == 0 {
                return Ok(Opened::NoPrepay);
            }
            if order.status != "pending_payment" {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: b2b_modules::allowed_actions_for(&order.status),
                });
            }

            let payment = match self.payment.find_inflight(&mut *tx, order.order_id).await? {
                Some(existing) => existing,
                None => {
                    let business_date = self.shop_tz.business_date(self.clock.now());
                    let payment_no = self
                        .platform
                        .next_document_no(&mut *tx, "ZF", business_date)
                        .await?
                        .as_str()
                        .to_owned();
                    let out_trade_no = format!("B2B{payment_no}");
                    self.payment
                        .create(
                            &mut *tx,
                            &b2b_modules::NewPayment {
                                payment_no,
                                order_id: order.order_id,
                                order_no: order.order_no.clone(),
                                customer_id: order.customer_id,
                                channel: self.payment.channel().to_owned(),
                                amount_cent: order.payable_cent,
                                out_trade_no,
                            },
                        )
                        .await?
                }
            };
            Ok(Opened::Ready(Box::new(payment)))
        }
        .await;

        let opened = match opened {
            Ok(opened) => {
                tx.commit().await?;
                opened
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "发起支付失败后回滚也失败");
                }
                return Err(err);
            }
        };

        let payment = match opened {
            Opened::Replayed(response) => {
                return Ok(PaymentPrepayResult {
                    replayed: true,
                    response,
                });
            }
            Opened::NoPrepay => {
                return Ok(PaymentPrepayResult {
                    replayed: false,
                    response: json!({"payment": Value::Null, "prepay": Value::Null}),
                });
            }
            Opened::Ready(payment) => payment,
        };

        // `unknown` 禁止换键重付：前端显示「支付确认中」，不再向渠道要调起参数（P5）。
        if payment.status == "unknown" {
            return Ok(PaymentPrepayResult {
                replayed: false,
                response: json!({"payment": payment_json(&payment), "prepay": Value::Null}),
            });
        }

        // --- 第二段：渠道下单（事务外）→ 回写状态与幂等响应 ---
        let prepay_request = PrepayRequest {
            payment_no: payment.payment_no.clone(),
            out_trade_no: payment.out_trade_no.clone(),
            amount_cent: payment.amount_cent,
            description: format!("订单 {}", payment.order_no),
        };
        let prepay = self.payment.prepay(&prepay_request).await;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let (status, prepay_json) = match &prepay {
                Ok(params) => (
                    "pending",
                    json!({
                        "timeStamp": params.time_stamp,
                        "nonceStr": params.nonce_str,
                        "package": params.package,
                        "signType": params.sign_type,
                        "paySign": params.pay_sign,
                    }),
                ),
                Err(err) => {
                    // P5：渠道超时/响应不可解析 → `unknown`，不谎报失败。
                    warn!(error = %err, payment_no = %payment.payment_no, "渠道下单失败，支付单置 unknown");
                    ("unknown", Value::Null)
                }
            };
            self.payment
                .transition(
                    &mut *tx,
                    payment.payment_id,
                    &["created"],
                    status,
                    None,
                    None,
                )
                .await?;

            let updated = PaymentRecord {
                status: status.to_owned(),
                ..(*payment).clone()
            };
            let response = json!({"payment": payment_json(&updated), "prepay": prepay_json});
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    CREATE_PAYMENT_SCOPE,
                    idempotency_key,
                    200,
                    &response,
                )
                .await?;
            Ok(PaymentPrepayResult {
                replayed: false,
                response,
            })
        }
        .await;

        match result {
            Ok(outcome) => {
                tx.commit().await?;
                Ok(outcome)
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "回写支付状态失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 查询支付单（仅客户本人订单）。
    pub async fn get(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        payment_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let viewer = self
                .viewer()
                .resolve(&mut *tx, Some(session), acting_customer_id)
                .await?;
            let customer_id = viewer.customer_id().ok_or(AppError::Forbidden)?;
            let payment = self
                .payment
                .find_by_no(&mut *tx, payment_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if payment.customer_id != customer_id {
                return Err(AppError::Forbidden);
            }
            Ok(payment_json(&payment))
        }
        .await;
        finish(tx, result).await
    }

    /// 主动查单（P6）：渠道明确已支付时按资金事务入账，其余只更新支付单状态。
    pub async fn sync(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        payment_no: &str,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let payment = async {
            let viewer = self
                .viewer()
                .resolve(&mut *tx, Some(session), acting_customer_id)
                .await?;
            let customer_id = viewer.customer_id().ok_or(AppError::Forbidden)?;
            let payment = self
                .payment
                .find_by_no(&mut *tx, payment_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if payment.customer_id != customer_id {
                return Err(AppError::Forbidden);
            }
            Ok(payment)
        }
        .await;
        tx.commit().await?;
        let payment = payment?;

        // 渠道查单在事务外完成。
        let channel = self.payment.query(&payment.out_trade_no).await?;

        if channel.state == ChannelPaymentState::Success {
            let mut tx = self.uow.begin_funds().await?;
            let result = async {
                let locked = self
                    .payment
                    .lock_by_out_trade_no(&mut *tx, &payment.out_trade_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                if let Some(amount) = channel.amount_cent {
                    if amount != locked.amount_cent {
                        return Err(AppError::PaymentAmountMismatch {
                            expected_cent: locked.amount_cent,
                            actual_cent: amount,
                        });
                    }
                }
                if locked.status != "succeeded" {
                    settle(
                        &mut *tx,
                        self.payment.as_ref(),
                        self.trade.as_ref(),
                        self.coupons.as_ref(),
                        self.platform.as_ref(),
                        &locked,
                        channel.transaction_id.as_deref(),
                        channel.paid_at,
                        now,
                        None,
                        request_id,
                    )
                    .await?;
                }
                let fresh = self
                    .payment
                    .find_by_no(&mut *tx, payment_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                Ok(payment_json(&fresh))
            }
            .await;
            return match result {
                Ok(value) => {
                    tx.commit().await?;
                    Ok(value)
                }
                Err(err) => {
                    if let Err(rollback_err) = tx.rollback().await {
                        warn!(error = %rollback_err, "查单入账失败后回滚也失败");
                    }
                    Err(err)
                }
            };
        }

        let mut tx = self.uow.begin().await?;
        let result = async {
            if channel.state == ChannelPaymentState::Closed {
                self.payment
                    .transition(
                        &mut *tx,
                        payment.payment_id,
                        &["created", "pending", "unknown"],
                        "closed",
                        None,
                        None,
                    )
                    .await?;
            }
            let fresh = self
                .payment
                .find_by_no(&mut *tx, payment_no)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(payment_json(&fresh))
        }
        .await;
        finish(tx, result).await
    }
}

/// 回调入账用例（M2-09）：验签 → 先插通知唯一键 → 锁支付单 → 锁订单 → 入账。
#[derive(Clone)]
pub struct PaymentNotifyWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    platform: Arc<PlatformFacade>,
    payment: Arc<PaymentFacade>,
    trade: Arc<TradeFacade>,
    coupons: Arc<CouponFacade>,
}

impl PaymentNotifyWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        platform: Arc<PlatformFacade>,
        payment: Arc<PaymentFacade>,
        trade: Arc<TradeFacade>,
        coupons: Arc<CouponFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            platform,
            payment,
            trade,
            coupons,
        }
    }

    /// 处理一条渠道通知。返回处理结论（路由按渠道协议回 200，验签失败在调用前 401）。
    pub async fn handle(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<NotificationResult, AppError> {
        let notification = self.payment.verify_and_decrypt(headers, raw_body).await?;
        let now = self.clock.now();
        let payload_sha256 = request_digest(&[&String::from_utf8_lossy(raw_body)]);

        let mut tx = self.uow.begin_funds().await?;
        let mut payment_id: Option<PaymentId> = None;
        let result = async {
            let inserted = self
                .payment
                .insert_notification(
                    &mut *tx,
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
                self.payment
                    .finish_notification(
                        &mut *tx,
                        &notification.notification_key,
                        None,
                        NotificationResult::Duplicate,
                    )
                    .await?;
                return Ok(NotificationResult::Duplicate);
            }

            let Some(locked) = self
                .payment
                .lock_by_out_trade_no(&mut *tx, &notification.out_trade_no)
                .await?
            else {
                return Ok(NotificationResult::Anomaly);
            };
            payment_id = Some(locked.payment_id);

            if !notification.success || !self.matches_channel(&locked, &notification) {
                return Ok(NotificationResult::Anomaly);
            }
            if locked.status == "succeeded" {
                return Ok(NotificationResult::Duplicate);
            }

            let settled = settle(
                &mut *tx,
                self.payment.as_ref(),
                self.trade.as_ref(),
                self.coupons.as_ref(),
                self.platform.as_ref(),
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
                self.payment
                    .finish_notification(
                        &mut *tx,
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

    /// 商户号 / AppID / 金额 / 渠道单号一致性（P3 前置）。
    fn matches_channel(&self, payment: &PaymentRecord, notification: &ChannelNotification) -> bool {
        let (mchid, appid) = self.payment.merchant();
        let merchant_ok = (mchid.is_empty() && appid.is_empty())
            || (notification.mchid == mchid && notification.appid == appid);
        merchant_ok && notification.amount_cent == payment.amount_cent
    }
}

/// 入账（支付单 → 订单 → 券），必须在资金事务内调用。
///
/// 返回 `false` 表示订单已不是待付款（迟到到账），此时**不写任何订单/券事实**。
#[allow(clippy::too_many_arguments)]
async fn settle(
    tx: &mut dyn TransactionHandle,
    payment: &PaymentFacade,
    trade: &TradeFacade,
    coupons: &CouponFacade,
    platform: &PlatformFacade,
    record: &PaymentRecord,
    transaction_id: Option<&str>,
    paid_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    operator_user_id: Option<b2b_core::UserId>,
    request_id: Option<&str>,
) -> Result<bool, AppError> {
    // 先锁订单再改支付单：关单只锁订单、不锁支付单，顺序一致即无死锁（AGENTS.md R3）。
    let order = trade
        .lock_order_by_id(tx, record.order_id)
        .await?
        .ok_or_else(|| AppError::Internal("支付单关联的订单不存在".to_owned()))?;
    if order.status != "pending_payment" {
        return Ok(false);
    }

    let affected = payment
        .transition(
            tx,
            record.payment_id,
            &["created", "pending", "unknown"],
            "succeeded",
            transaction_id,
            paid_at,
        )
        .await?;
    if affected != 1 {
        return Err(AppError::Internal(
            "支付单状态已变化（重复入账或并发回调）".to_owned(),
        ));
    }

    let paid = trade
        .mark_paid(
            tx,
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
    coupons.consume(tx, order.order_id, now).await?;

    let dedupe_key = format!("payment:{}:succeeded", record.payment_id.get());
    platform
        .enqueue_event(
            tx,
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

enum Opened {
    Ready(Box<PaymentRecord>),
    Replayed(Value),
    NoPrepay,
}

fn payment_json(record: &PaymentRecord) -> Value {
    json!({
        "payment_no": record.payment_no,
        "order_no": record.order_no,
        "channel": record.channel,
        "amount_cent": record.amount_cent,
        "status": record.status,
        "paid_at": record.paid_at,
    })
}

fn create_request_hash(order_no: &str, amount_cent: i64) -> String {
    quote_version_hash(&json!({"order_no": order_no, "amount_cent": amount_cent}))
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
                warn!(error = %rollback_err, "支付查询回滚失败");
            }
            Err(err)
        }
    }
}
