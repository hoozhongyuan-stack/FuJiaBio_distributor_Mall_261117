//! 退款执行用例（M4-04）：发起/线下确认/未知态查单/失败重试/回调/详情/列表。
//!
//! 硬前置（M4-03 P2-2）：
//! - `received_mismatch=true`（部分/零实收、破损）禁止自动退款，不得按 `refund_cent` 直退；
//!   本用例在锁内同时复核标志与行级实收/破损，命中返回 409 `STATE_CONFLICT`（空 allowed_actions）。
//!
//! 资金事务（AGENTS.md R5 / D-M4-07）：
//! - 仅线下确认、查单成功入账、回调入账调用 `funds.rs` 的 `begin_funds()`；
//! - 退款成功同事务更新：退款单 succeeded、订单 `refunded_cent`、订单行
//!   `refunded_cent/returned_qty`、售后 `refunding → refunded → closed`、券回退与审计（P3-9）。
//!
//! 锁序（AGENTS.md R3，M4-04 登记）：
//! 发起 = 订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）→ 取号 → `refunds`（INSERT）；
//! 成功入账/确认/回调 = 退款单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）
//! → 券实例（`coupon_instance_id` 升序）→ `order_coupons` 更新 → 行/订单/售后单条件更新。

use std::sync::Arc;

use crate::batch::lease_lost_error;
use b2b_core::auth::request_digest;
use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, ChannelNotificationHeaders, ChannelRefundResult, ChannelRefundState, Clock,
    FieldError, IdentityId, ShopTimeZone,
};
use b2b_modules::payment::NotificationResult;
use b2b_modules::{
    AfterSaleFacade, AfterSaleRecord, AuditEntry, AuditResult, CashLedgerFacade, CustomerFacade,
    DeliveryFacade, DocumentFacade, FinanceLiteFacade, IdentityKind, InventoryFacade,
    InvoiceFacade, NewRefundRecord, OrderSnapshot, PaymentFacade, PlatformFacade,
    REFUND_LEASE_SECONDS, RefundExecutionFacade, RefundListFilter, RefundRecord, SessionView,
    TradeFacade, TwoPhaseClaimOutcome, after_sale_allowed_actions, refund_allowed_actions,
    refund_json,
};
use chrono::{DateTime, Months, NaiveDate, Utc};
use serde_json::{Value, json};
use tracing::warn;

/// 幂等作用域（与契约一致）。
pub const REFUND_CREATE_SCOPE: &str = "refund.create";
pub const REFUND_CONFIRM_SCOPE: &str = "refund.confirm";
pub const REFUND_QUERY_SCOPE: &str = "refund.query";
pub const REFUND_RETRY_SCOPE: &str = "refund.retry";
/// 「退款并关单」幂等作用域（M4-09 R3）。
pub const REFUND_AND_CLOSE_SCOPE: &str = "order.refund_and_close";
use crate::return_accept::REFUND_PREFIX;

/// 发起/登记退款请求（`POST /after-sales/{after_sale_no}/refund`）。
#[derive(Debug, Clone)]
pub struct CreateRefundRequest {
    pub after_sale_no: String,
    pub channel: Option<String>,
    pub amount_cent: Option<i64>,
    pub refund_person: Option<String>,
    pub payee: Option<String>,
    pub voucher_file_id: Option<i64>,
    pub offline_paid_date: Option<String>,
    pub remark: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 「退款并关单」请求（`POST /orders/{order_no}/refund-and-close`，M4-09 R3）。
#[derive(Debug, Clone)]
pub struct RefundAndCloseRequest {
    pub order_no: String,
    pub refund_person: String,
    pub payee: String,
    pub voucher_file_id: i64,
    pub offline_paid_date: Option<String>,
    pub remark: String,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 后台退款列表查询（`GET /admin/refunds`）。
#[derive(Debug, Clone, Default)]
pub struct RefundListRequest {
    pub status: Option<String>,
    pub channel: Option<String>,
    pub order_no: Option<String>,
    pub after_sale_no: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 退款结果：`replayed` 区分首次与幂等重放。
#[derive(Debug, Clone)]
pub struct RefundResult {
    pub replayed: bool,
    pub response: Value,
}

/// 退款用例。
#[derive(Clone)]
pub struct RefundWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    trade: Arc<TradeFacade>,
    after_sales: Arc<AfterSaleFacade>,
    coupons: Arc<b2b_modules::CouponFacade>,
    refunds: Arc<RefundExecutionFacade>,
    payment: Arc<PaymentFacade>,
    customer: Arc<CustomerFacade>,
    finance: Arc<FinanceLiteFacade>,
    inventory: Arc<InventoryFacade>,
    documents: Arc<DocumentFacade>,
    delivery: Arc<DeliveryFacade>,
    invoices: Arc<InvoiceFacade>,
    /// M4-09 G3：退款成功同事务追加台账。
    ledger: Arc<CashLedgerFacade>,
    snapshot_sync: Option<Arc<dyn b2b_core::settings_config::SnapshotSync>>,
}

impl RefundWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        trade: Arc<TradeFacade>,
        after_sales: Arc<AfterSaleFacade>,
        coupons: Arc<b2b_modules::CouponFacade>,
        refunds: Arc<RefundExecutionFacade>,
        payment: Arc<PaymentFacade>,
        customer: Arc<CustomerFacade>,
        finance: Arc<FinanceLiteFacade>,
        inventory: Arc<InventoryFacade>,
        documents: Arc<DocumentFacade>,
        delivery: Arc<DeliveryFacade>,
        invoices: Arc<InvoiceFacade>,
        ledger: Arc<CashLedgerFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            trade,
            after_sales,
            coupons,
            refunds,
            payment,
            customer,
            finance,
            inventory,
            documents,
            delivery,
            invoices,
            ledger,
            snapshot_sync: None,
        }
    }

    /// 注入配置快照源：开启后在线退款（发起/重试）在写事务前检查出站熔断。
    #[must_use]
    pub fn with_snapshot_sync(
        mut self,
        sync: Arc<dyn b2b_core::settings_config::SnapshotSync>,
    ) -> Self {
        self.snapshot_sync = Some(sync);
        self
    }

    async fn ensure_refund_breaker_allowed(&self) -> Result<(), AppError> {
        if let Some(sync) = self.snapshot_sync.as_ref() {
            let snap = sync.sync_throttled().await?;
            if snap.gateway_disabled {
                return Err(AppError::PaymentCapabilityNotReady {
                    details: vec![FieldError::new("gateway", "breaker_on")],
                });
            }
        }
        Ok(())
    }

    fn funds_deps(&self) -> crate::funds::RefundFundsDeps<'_> {
        crate::funds::RefundFundsDeps {
            refunds: self.refunds.as_ref(),
            trade: self.trade.as_ref(),
            after_sales: self.after_sales.as_ref(),
            coupons: self.coupons.as_ref(),
            platform: self.platform.as_ref(),
            inventory: self.inventory.as_ref(),
            documents: self.documents.as_ref(),
            delivery: self.delivery.as_ref(),
            invoices: self.invoices.as_ref(),
            ledger: self.ledger.as_ref(),
            finance: self.finance.as_ref(),
            shop_tz: self.shop_tz,
        }
    }

    /// 「退款并关单」（M4-09 R3）：未出库订单补退剩余金额并整单关闭，订单不悬空。
    pub async fn refund_and_close(
        &self,
        session: Option<&SessionView>,
        request: &RefundAndCloseRequest,
    ) -> Result<RefundResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_refund_permission(session)?;
        validate_idem(&request.idempotency_key, "退款并关单")?;
        if request.order_no.trim().is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "order_no",
                "订单号不能为空",
            )]));
        }
        if request.remark.chars().count() > 500 {
            return Err(AppError::Validation(vec![FieldError::new(
                "remark",
                "退款备注不能超过 500 字",
            )]));
        }
        let now = self.clock.now();
        let offline_paid_date = parse_offline_date(request.offline_paid_date.as_deref())?;
        let (replayed, response) = crate::funds::refund_and_close_order(
            self.uow.as_ref(),
            self.funds_deps(),
            session,
            &request.order_no,
            &request.refund_person,
            &request.payee,
            request.voucher_file_id,
            offline_paid_date,
            &request.remark,
            &request.idempotency_key,
            now,
            request.request_id.as_deref(),
        )
        .await?;
        Ok(RefundResult { replayed, response })
    }

    /// 发起/登记退款（`POST /after-sales/{after_sale_no}/refund`）。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        request: &CreateRefundRequest,
    ) -> Result<RefundResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        validate_create(request)?;
        ensure_refund_permission(session)?;
        // 出站熔断只拦在线退款且必须在写事务/幂等占位之前；纯线下退款不检查。
        if self.snapshot_sync.is_some() {
            let is_online = match request.channel.as_deref() {
                Some("offline") => false,
                Some("wechat") => true,
                _ => {
                    let mut probe = self.uow.begin().await?;
                    let payment_method = async {
                        let Some(after_sale) = self
                            .after_sales
                            .find_by_no(&mut *probe, &request.after_sale_no)
                            .await?
                        else {
                            return Ok::<_, AppError>(None);
                        };
                        Ok(self
                            .trade
                            .find_order_detail(&mut *probe, &after_sale.order_no)
                            .await?
                            .map(|detail| detail.payment_method))
                    }
                    .await;
                    if let Err(err) = probe.rollback().await {
                        warn!(error = %err, "退款熔断渠道探测回滚失败");
                    }
                    payment_method?
                        .is_some_and(|method| resolve_channel(None, &method).ok() == Some("wechat"))
                }
            };
            if is_online {
                self.ensure_refund_breaker_allowed().await?;
            }
        }
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "after_sale_no": request.after_sale_no,
            "channel": request.channel,
            "amount_cent": request.amount_cent,
            "refund_person": request.refund_person,
            "payee": request.payee,
            "voucher_file_id": request.voucher_file_id,
            "offline_paid_date": request.offline_paid_date,
            "remark": request.remark,
        }));

        let mut tx = self.uow.begin().await?;
        let prepared = async {
            let claim_id = match self
                .platform
                .claim_idempotency_two_phase(
                    &mut *tx,
                    session.session.identity_id,
                    REFUND_CREATE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                    REFUND_LEASE_SECONDS,
                )
                .await?
            {
                TwoPhaseClaimOutcome::Replay { response_body, .. } => {
                    return Ok(CreatePrepared::Replayed(response_body));
                }
                TwoPhaseClaimOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                TwoPhaseClaimOutcome::InFlight => {
                    // P2-1：跨事务窗口（首次事务已落单，渠道 IO/回填尚未完成）——
                    // 同键同参返回已存在的退款单（200），不得 500。
                    let found = self
                        .after_sales
                        .find_by_no(&mut *tx, &request.after_sale_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    let existing = self
                        .refunds
                        .latest_for_after_sale(&mut *tx, found.after_sale_id)
                        .await?
                        .ok_or_else(|| AppError::StateConflict {
                            current_status: found.status.clone(),
                            allowed_actions: after_sale_allowed_actions(&found.status),
                        })?;
                    crate::collection::ensure_finance_scope_with_order(
                        session,
                        "refund.execute",
                        existing.scope_warehouse_id,
                        existing.customer_salesperson_id,
                        existing.order_salesperson_id,
                        Some(existing.order_placed_at),
                        now,
                    )?;
                    return Ok(CreatePrepared::Replayed(refund_json(&existing)));
                }
                TwoPhaseClaimOutcome::Proceed { claim_id } => claim_id,
            };

            let found = self
                .after_sales
                .find_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let order = self
                .trade
                .lock_order_by_no(&mut *tx, &found.order_no)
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

            let locked = self
                .after_sales
                .lock_by_no(&mut *tx, &request.after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked.order_id != order.order_id.get() || locked.customer_id != order.customer_id {
                return Err(AppError::Internal("售后单与订单不一致".to_owned()));
            }
            if !matches!(locked.status.as_str(), "approved" | "refund_pending") {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&locked.status),
                });
            }
            // 硬门禁（P2-2）：实收不符/零实收/破损禁止自动退款。
            if refund_blocked_by_receipt(&locked) {
                return Err(AppError::StateConflict {
                    current_status: locked.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }

            let detail = self
                .trade
                .find_order_detail(&mut *tx, &order.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let total_refund =
                validate_refund_items(&order, &locked, &detail.items, request.amount_cent)?;

            let channel = resolve_channel(request.channel.as_deref(), &order.payment_method)?;
            if channel == "wechat" {
                // 渠道未就绪时在落单前 422 短路，不留下永远调不起来的退款单。
                self.payment.ensure_ready()?;
            }
            let offline_paid_date = parse_offline_date(request.offline_paid_date.as_deref())?;
            let refund_person = request
                .refund_person
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            let payee = request
                .payee
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if channel == "offline" {
                let mut errors = Vec::new();
                if refund_person.is_none() {
                    errors.push(FieldError::new("refund_person", "线下退款必须填写退款人"));
                }
                if payee.is_none() {
                    errors.push(FieldError::new("payee", "线下退款必须填写收款方"));
                }
                let Some(voucher_file_id) = request.voucher_file_id.filter(|id| *id > 0) else {
                    errors.push(FieldError::new(
                        "voucher_file_id",
                        "线下退款必须上传凭证文件",
                    ));
                    return Err(AppError::Validation(errors));
                };
                if !errors.is_empty() {
                    return Err(AppError::Validation(errors));
                }
                let Some(file) = self
                    .finance
                    .find_voucher_file(&mut *tx, voucher_file_id)
                    .await?
                else {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "voucher_file_id",
                        format!("退款凭证文件 {voucher_file_id} 不存在"),
                    )]));
                };
                if file
                    .created_by
                    .is_some_and(|owner| owner != session.session.user_id.get())
                {
                    return Err(AppError::Forbidden);
                }
            }

            let online_payment = if channel == "wechat" {
                let record = self
                    .payment
                    .find_succeeded_by_order(&mut *tx, order.order_id)
                    .await?
                    .ok_or_else(|| {
                        AppError::Validation(vec![FieldError::new(
                            "channel",
                            "订单缺少成功支付记录，无法在线原路退款",
                        )])
                    })?;
                Some(OnlinePayment {
                    out_trade_no: record.out_trade_no,
                    transaction_id: record.transaction_id,
                })
            } else {
                None
            };

            let refund_no = self
                .platform
                .next_document_no(&mut *tx, REFUND_PREFIX, self.shop_tz.business_date(now))
                .await?
                .as_str()
                .to_owned();
            let out_refund_no = format!("B2B{refund_no}");
            let remark = request.remark.trim().to_owned();
            let record = self
                .refunds
                .create(
                    &mut *tx,
                    &NewRefundRecord {
                        refund_no,
                        out_refund_no,
                        order_id: order.order_id,
                        after_sale_id: Some(locked.after_sale_id),
                        amount_cent: total_refund,
                        channel: channel.to_owned(),
                        attempt_no: 1,
                        previous_refund_id: None,
                        initiated_by: Some(session.session.user_id.get()),
                        refund_person: if channel == "offline" {
                            refund_person
                        } else {
                            None
                        },
                        payee: if channel == "offline" { payee } else { None },
                        voucher_file_id: if channel == "offline" {
                            request.voucher_file_id
                        } else {
                            None
                        },
                        offline_paid_date: if channel == "offline" {
                            offline_paid_date
                        } else {
                            None
                        },
                        remark,
                    },
                )
                .await?;
            let moved = self
                .after_sales
                .transition(
                    &mut *tx,
                    locked.after_sale_id,
                    &locked.status,
                    "refunding",
                    "refund_initiated",
                    None,
                    Some(session.session.user_id.get()),
                    now,
                    request.request_id.as_deref(),
                )
                .await?;
            if !moved {
                let current = self
                    .after_sales
                    .find_by_no(&mut *tx, &request.after_sale_no)
                    .await?
                    .ok_or(AppError::NotFound)?;
                return Err(AppError::StateConflict {
                    current_status: current.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&current.status),
                });
            }
            self.append_audit(
                &mut *tx,
                session,
                "refund.created",
                record.refund_id,
                json!({
                    "refund_no": record.refund_no,
                    "order_no": record.order_no,
                    "after_sale_no": record.after_sale_no,
                    "amount_cent": record.amount_cent,
                    "channel": record.channel,
                    "attempt_no": record.attempt_no,
                }),
                request.request_id.as_deref(),
            )
            .await?;

            if channel == "offline" {
                let response = refund_json(&record);
                let saved = self
                    .platform
                    .save_idempotent_response_owned(
                        &mut *tx,
                        session.session.identity_id,
                        REFUND_CREATE_SCOPE,
                        &request.idempotency_key,
                        &request_hash,
                        claim_id,
                        200,
                        &response,
                    )
                    .await?;
                if saved == 0 {
                    return Err(lease_lost_error());
                }
                Ok(CreatePrepared::Done(RefundResult {
                    replayed: false,
                    response,
                }))
            } else {
                Ok(CreatePrepared::Online {
                    record: Box::new(record),
                    payment: Box::new(online_payment.unwrap_or(OnlinePayment {
                        out_trade_no: String::new(),
                        transaction_id: None,
                    })),
                    total_cent: if order.payment_method == "cod" {
                        order.collected_cent
                    } else {
                        order.paid_cent
                    },
                    claim_id,
                })
            }
        }
        .await;

        let prepared = match prepared {
            Ok(value) => {
                tx.commit().await?;
                value
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "发起退款失败后回滚也失败");
                }
                return Err(err);
            }
        };

        match prepared {
            CreatePrepared::Replayed(response) => Ok(RefundResult {
                replayed: true,
                response,
            }),
            CreatePrepared::Done(result) => Ok(result),
            CreatePrepared::Online {
                record,
                payment,
                total_cent,
                claim_id,
            } => {
                let outcome = self
                    .submit_online_refund(&record, &payment, total_cent)
                    .await;
                self.finish_online_refund(
                    session,
                    REFUND_CREATE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                    claim_id,
                    200,
                    &record,
                    outcome,
                    now,
                )
                .await
            }
        }
    }

    /// 线下退款确认（`POST /refunds/{refund_no}/confirm`；资金事务）。
    pub async fn confirm(
        &self,
        session: Option<&SessionView>,
        refund_no: &str,
        idempotency_key: &str,
        request_id: Option<&str>,
    ) -> Result<RefundResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_refund_permission(session)?;
        validate_refund_no(refund_no)?;
        validate_idem(idempotency_key, "确认退款")?;
        let now = self.clock.now();
        let (replayed, response) = crate::funds::confirm_refund(
            self.uow.as_ref(),
            self.funds_deps(),
            session,
            refund_no,
            idempotency_key,
            now,
            request_id,
        )
        .await?;
        Ok(RefundResult { replayed, response })
    }

    /// 未知态查单收敛（`POST /refunds/{refund_no}/query`）。
    pub async fn query(
        &self,
        session: Option<&SessionView>,
        refund_no: &str,
        idempotency_key: &str,
        request_id: Option<&str>,
    ) -> Result<RefundResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_refund_permission(session)?;
        validate_refund_no(refund_no)?;
        validate_idem(idempotency_key, "查询退款")?;
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({ "refund_no": refund_no }));

        let mut tx = self.uow.begin().await?;
        let prepared = async {
            let claim_id = match self
                .platform
                .claim_idempotency_two_phase(
                    &mut *tx,
                    session.session.identity_id,
                    REFUND_QUERY_SCOPE,
                    idempotency_key,
                    &hash,
                    REFUND_LEASE_SECONDS,
                )
                .await?
            {
                TwoPhaseClaimOutcome::Replay { response_body, .. } => {
                    return Ok(QueryPrepared::Replayed(response_body));
                }
                TwoPhaseClaimOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                TwoPhaseClaimOutcome::InFlight => {
                    // R1：跨事务窗口（首次事务已占位、渠道查单/回填尚未完成）——
                    // 同键同参回读当前退款单返回 200，不得 500。
                    let record = self
                        .refunds
                        .find_by_no(&mut *tx, refund_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    crate::collection::ensure_finance_scope_with_order(
                        session,
                        "refund.execute",
                        record.scope_warehouse_id,
                        record.customer_salesperson_id,
                        record.order_salesperson_id,
                        Some(record.order_placed_at),
                        now,
                    )?;
                    return Ok(QueryPrepared::Replayed(refund_json(&record)));
                }
                TwoPhaseClaimOutcome::Proceed { claim_id } => claim_id,
            };
            let record = self
                .refunds
                .find_by_no(&mut *tx, refund_no)
                .await?
                .ok_or(AppError::NotFound)?;
            crate::collection::ensure_finance_scope_with_order(
                session,
                "refund.execute",
                record.scope_warehouse_id,
                record.customer_salesperson_id,
                record.order_salesperson_id,
                Some(record.order_placed_at),
                now,
            )?;
            if record.status == "succeeded" {
                let response = refund_json(&record);
                let saved = self
                    .platform
                    .save_idempotent_response_owned(
                        &mut *tx,
                        session.session.identity_id,
                        REFUND_QUERY_SCOPE,
                        idempotency_key,
                        &hash,
                        claim_id,
                        200,
                        &response,
                    )
                    .await?;
                if saved == 0 {
                    return Err(lease_lost_error());
                }
                return Ok(QueryPrepared::Done(RefundResult {
                    replayed: false,
                    response,
                }));
            }
            if record.channel != "wechat"
                || !matches!(record.status.as_str(), "pending" | "processing" | "unknown")
            {
                self.release_idempotency_best_effort(
                    session.session.identity_id,
                    REFUND_QUERY_SCOPE,
                    idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                return Err(AppError::StateConflict {
                    current_status: record.status.clone(),
                    allowed_actions: refund_allowed_actions(&record.status),
                });
            }
            Ok(QueryPrepared::Query(Box::new(record), claim_id))
        }
        .await;

        let prepared = match prepared {
            Ok(value) => {
                tx.commit().await?;
                value
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "退款查单准备失败后回滚也失败");
                }
                return Err(err);
            }
        };

        let (record, claim_id) = match prepared {
            QueryPrepared::Replayed(response) => {
                return Ok(RefundResult {
                    replayed: true,
                    response,
                });
            }
            QueryPrepared::Done(result) => return Ok(result),
            QueryPrepared::Query(record, claim_id) => (record, claim_id),
        };

        let channel = match self.payment.query_refund(&record.out_refund_no).await {
            Ok(result) => result,
            Err(err) => {
                self.release_idempotency_best_effort(
                    session.session.identity_id,
                    REFUND_QUERY_SCOPE,
                    idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                return Err(err);
            }
        };
        match channel.state {
            ChannelRefundState::Success => {
                let settled = crate::funds::apply_refund_success_by_no(
                    self.uow.as_ref(),
                    self.funds_deps(),
                    refund_no,
                    channel.channel_refund_id.as_deref(),
                    Some(session.session.user_id.get()),
                    now,
                    request_id,
                )
                .await;
                let (fresh, _) = match settled {
                    Ok(value) => value,
                    Err(err) => {
                        // R1：不同键并发查单——败者入账时退款单已被胜者推进到 succeeded，
                        // 幂等收敛回读返回 200，不得 409。
                        if let Some(converged) = self.converged_succeeded_refund(refund_no).await? {
                            let response = refund_json(&converged);
                            self.save_idempotent_response(
                                session.session.identity_id,
                                REFUND_QUERY_SCOPE,
                                idempotency_key,
                                &hash,
                                claim_id,
                                200,
                                &response,
                            )
                            .await?;
                            return Ok(RefundResult {
                                replayed: true,
                                response,
                            });
                        }
                        self.release_idempotency_best_effort(
                            session.session.identity_id,
                            REFUND_QUERY_SCOPE,
                            idempotency_key,
                            &hash,
                            claim_id,
                        )
                        .await;
                        return Err(err);
                    }
                };
                let response = refund_json(&fresh);
                self.save_idempotent_response(
                    session.session.identity_id,
                    REFUND_QUERY_SCOPE,
                    idempotency_key,
                    &hash,
                    claim_id,
                    200,
                    &response,
                )
                .await?;
                Ok(RefundResult {
                    replayed: false,
                    response,
                })
            }
            ChannelRefundState::Failed
            | ChannelRefundState::Processing
            | ChannelRefundState::Unknown => {
                let mut tx = self.uow.begin().await?;
                let result = async {
                    let locked = self
                        .refunds
                        .lock_by_no(&mut *tx, refund_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    if channel.state == ChannelRefundState::Failed
                        && matches!(locked.status.as_str(), "pending" | "processing" | "unknown")
                    {
                        self.refunds
                            .mark_channel_result(
                                &mut *tx,
                                locked.refund_id,
                                &["pending", "processing", "unknown"],
                                "failed",
                                channel.channel_refund_id.as_deref(),
                                Some(channel.fail_reason.as_deref().unwrap_or("渠道退款失败")),
                                now,
                            )
                            .await?;
                    } else if channel.state == ChannelRefundState::Processing
                        && matches!(locked.status.as_str(), "pending" | "unknown")
                    {
                        self.refunds
                            .mark_channel_result(
                                &mut *tx,
                                locked.refund_id,
                                &["pending", "unknown"],
                                "processing",
                                channel.channel_refund_id.as_deref(),
                                None,
                                now,
                            )
                            .await?;
                    } else if channel.state == ChannelRefundState::Unknown
                        && locked.status == "pending"
                    {
                        self.refunds
                            .mark_channel_result(
                                &mut *tx,
                                locked.refund_id,
                                &["pending"],
                                "unknown",
                                channel.channel_refund_id.as_deref(),
                                None,
                                now,
                            )
                            .await?;
                    }
                    let fresh = self
                        .refunds
                        .find_by_no(&mut *tx, refund_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    let response = refund_json(&fresh);
                    let saved = self
                        .platform
                        .save_idempotent_response_owned(
                            &mut *tx,
                            session.session.identity_id,
                            REFUND_QUERY_SCOPE,
                            idempotency_key,
                            &hash,
                            claim_id,
                            200,
                            &response,
                        )
                        .await?;
                    if saved == 0 {
                        return Err(lease_lost_error());
                    }
                    Ok(RefundResult {
                        replayed: false,
                        response,
                    })
                }
                .await;
                finish(tx, result).await
            }
        }
    }

    /// 失败退款核实后重试（`POST /refunds/{refund_no}/retry`；生成新单，旧单保留）。
    pub async fn retry(
        &self,
        session: Option<&SessionView>,
        refund_no: &str,
        idempotency_key: &str,
        request_id: Option<&str>,
    ) -> Result<RefundResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_refund_permission(session)?;
        validate_refund_no(refund_no)?;
        validate_idem(idempotency_key, "重试退款")?;
        // 重试仅限线上渠道（old.channel == wechat），在写事务/幂等占位前拦熔断。
        if self.snapshot_sync.is_some() {
            let is_wechat = {
                let mut probe = self.uow.begin().await?;
                let found = self.refunds.find_by_no(&mut *probe, refund_no).await;
                if let Err(err) = probe.rollback().await {
                    warn!(error = %err, "退款重试熔断探测回滚失败");
                }
                found?.is_some_and(|record| record.channel == "wechat")
            };
            if is_wechat {
                self.ensure_refund_breaker_allowed().await?;
            }
        }
        let now = self.clock.now();
        let hash = quote_version_hash(&json!({ "refund_no": refund_no }));

        let mut tx = self.uow.begin().await?;
        let prepared = async {
            let claim_id = match self
                .platform
                .claim_idempotency_two_phase(
                    &mut *tx,
                    session.session.identity_id,
                    REFUND_RETRY_SCOPE,
                    idempotency_key,
                    &hash,
                    REFUND_LEASE_SECONDS,
                )
                .await?
            {
                TwoPhaseClaimOutcome::Replay { response_body, .. } => {
                    return Ok(RetryPrepared::Replayed(response_body));
                }
                TwoPhaseClaimOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                TwoPhaseClaimOutcome::InFlight => {
                    // P2-1：重试跨事务窗口同键返回已生成的新退款单（200）。
                    let old = self
                        .refunds
                        .find_by_no(&mut *tx, refund_no)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    crate::collection::ensure_finance_scope_with_order(
                        session,
                        "refund.execute",
                        old.scope_warehouse_id,
                        old.customer_salesperson_id,
                        old.order_salesperson_id,
                        Some(old.order_placed_at),
                        now,
                    )?;
                    if let Some(after_sale_id) = old.after_sale_id {
                        if let Some(existing) = self
                            .refunds
                            .latest_for_after_sale(&mut *tx, after_sale_id)
                            .await?
                        {
                            if existing.previous_refund_id == Some(old.refund_id)
                                && matches!(
                                    existing.status.as_str(),
                                    "pending" | "processing" | "unknown" | "succeeded"
                                )
                            {
                                return Ok(RetryPrepared::Replayed(refund_json(&existing)));
                            }
                        }
                    }
                    return Err(AppError::StateConflict {
                        current_status: old.status.clone(),
                        allowed_actions: refund_allowed_actions(&old.status),
                    });
                }
                TwoPhaseClaimOutcome::Proceed { claim_id } => claim_id,
            };
            let probe = self
                .refunds
                .find_by_no(&mut *tx, refund_no)
                .await?
                .ok_or(AppError::NotFound)?;
            crate::collection::ensure_finance_scope_with_order(
                session,
                "refund.execute",
                probe.scope_warehouse_id,
                probe.customer_salesperson_id,
                probe.order_salesperson_id,
                Some(probe.order_placed_at),
                now,
            )?;

            let old = self
                .refunds
                .lock_by_no(&mut *tx, refund_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if old.status != "failed" {
                return Err(AppError::StateConflict {
                    current_status: old.status.clone(),
                    allowed_actions: refund_allowed_actions(&old.status),
                });
            }
            if old.channel != "wechat" {
                return Err(AppError::StateConflict {
                    current_status: old.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            let after_sale_id = old.after_sale_id.ok_or_else(|| {
                AppError::Validation(vec![FieldError::new(
                    "refund_no",
                    "该退款单未关联售后单，不能按售后退款重试",
                )])
            })?;
            let after_sale_no = old
                .after_sale_no
                .as_deref()
                .ok_or_else(|| AppError::Internal("退款单缺少售后单号".to_owned()))?;
            let order = self
                .trade
                .lock_order_by_id(&mut *tx, old.order_id)
                .await?
                .ok_or_else(|| AppError::Internal("退款单关联订单不存在".to_owned()))?;
            crate::collection::ensure_finance_scope_with_order(
                session,
                "refund.execute",
                order.warehouse_id.get(),
                order.customer_salesperson_id,
                order.salesperson_id,
                Some(order.placed_at),
                now,
            )?;
            let locked_as = self
                .after_sales
                .lock_by_no(&mut *tx, after_sale_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if locked_as.status != "refunding" {
                return Err(AppError::StateConflict {
                    current_status: locked_as.status.clone(),
                    allowed_actions: after_sale_allowed_actions(&locked_as.status),
                });
            }
            if refund_blocked_by_receipt(&locked_as) {
                return Err(AppError::StateConflict {
                    current_status: locked_as.status.clone(),
                    allowed_actions: Vec::new(),
                });
            }
            let detail = self
                .trade
                .find_order_detail(&mut *tx, &order.order_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let total_refund =
                validate_refund_items(&order, &locked_as, &detail.items, Some(old.amount_cent))?;
            let latest = self
                .refunds
                .latest_for_after_sale(&mut *tx, after_sale_id)
                .await?;
            let attempt_no = latest
                .map(|record| record.attempt_no.max(old.attempt_no))
                .unwrap_or(old.attempt_no)
                + 1;
            let payment = self
                .payment
                .find_succeeded_by_order(&mut *tx, order.order_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "refund_no",
                        "订单缺少成功支付记录，无法在线原路退款",
                    )])
                })?;
            let new_no = self
                .platform
                .next_document_no(&mut *tx, REFUND_PREFIX, self.shop_tz.business_date(now))
                .await?
                .as_str()
                .to_owned();
            let out_refund_no = format!("B2B{new_no}");
            let record = self
                .refunds
                .create(
                    &mut *tx,
                    &NewRefundRecord {
                        refund_no: new_no,
                        out_refund_no,
                        order_id: order.order_id,
                        after_sale_id: Some(after_sale_id),
                        amount_cent: total_refund,
                        channel: "wechat".to_owned(),
                        attempt_no,
                        previous_refund_id: Some(old.refund_id),
                        initiated_by: Some(session.session.user_id.get()),
                        refund_person: None,
                        payee: None,
                        voucher_file_id: None,
                        offline_paid_date: None,
                        remark: old.remark.clone(),
                    },
                )
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                "refund.retried",
                record.refund_id,
                json!({
                    "refund_no": record.refund_no,
                    "previous_refund_no": old.refund_no,
                    "attempt_no": record.attempt_no,
                    "amount_cent": record.amount_cent,
                }),
                request_id,
            )
            .await?;
            Ok(RetryPrepared::Online {
                record: Box::new(record),
                payment: Box::new(OnlinePayment {
                    out_trade_no: payment.out_trade_no,
                    transaction_id: payment.transaction_id,
                }),
                total_cent: if order.payment_method == "cod" {
                    order.collected_cent
                } else {
                    order.paid_cent
                },
                claim_id,
            })
        }
        .await;

        let prepared = match prepared {
            Ok(value) => {
                tx.commit().await?;
                value
            }
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "重试退款失败后回滚也失败");
                }
                return Err(err);
            }
        };

        match prepared {
            RetryPrepared::Replayed(response) => Ok(RefundResult {
                replayed: true,
                response,
            }),
            RetryPrepared::Online {
                record,
                payment,
                total_cent,
                claim_id,
            } => {
                let outcome = self
                    .submit_online_refund(&record, &payment, total_cent)
                    .await;
                self.finish_online_refund(
                    session,
                    REFUND_RETRY_SCOPE,
                    idempotency_key,
                    &hash,
                    claim_id,
                    201,
                    &record,
                    outcome,
                    now,
                )
                .await
            }
        }
    }

    /// 退款详情（`GET /refunds/{refund_no}`；客户本人或后台 `refund.execute` + 四维范围）。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        refund_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .refunds
                .find_by_no(&mut *tx, refund_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if session.session.identity_kind == IdentityKind::Customer {
                let profile = self
                    .customer
                    .find_by_identity(&mut *tx, session.session.identity_id)
                    .await?
                    .ok_or(AppError::Forbidden)?;
                if profile.customer_id != record.customer_id {
                    return Err(AppError::Forbidden);
                }
            } else {
                crate::collection::ensure_finance_scope_with_order(
                    session,
                    "refund.execute",
                    record.scope_warehouse_id,
                    record.customer_salesperson_id,
                    record.order_salesperson_id,
                    Some(record.order_placed_at),
                    now,
                )?;
            }
            Ok(refund_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台退款列表（`GET /admin/refunds`；`refund.execute` + 四维范围 SQL 注入）。
    pub async fn admin_list(
        &self,
        session: Option<&SessionView>,
        request: &RefundListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_refund_permission(session)?;
        validate_list_request(request)?;
        let (page, page_size) = normalize_page(request.page, request.page_size);
        let now = self.clock.now();
        let data = &session.group.data;
        let scope_warehouse_ids = data.visible_warehouses().map(<[i64]>::to_vec);
        let owner_salesperson = data
            .customer_owner_filter(session.session.identity_id)
            .map(IdentityId::get);
        let placed_after = match data.months_limit {
            Some(months) => {
                let limit = u32::try_from(months).unwrap_or(u32::MAX);
                now.checked_sub_months(Months::new(limit))
            }
            None => None,
        };
        let filter = RefundListFilter {
            status: request.status.clone(),
            channel: request.channel.clone(),
            order_no: request
                .order_no
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            after_sale_no: request
                .after_sale_no
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            scope_warehouse_ids,
            owner_salesperson,
            placed_after,
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.refunds.list(&mut *tx, &filter).await?;
            Ok(json!({
                "items": items.iter().map(refund_json).collect::<Vec<_>>(),
                "page": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    async fn submit_online_refund(
        &self,
        record: &RefundRecord,
        payment: &OnlinePayment,
        total_cent: i64,
    ) -> ChannelRefundResult {
        let request = b2b_core::RefundRequest {
            refund_no: record.refund_no.clone(),
            out_refund_no: record.out_refund_no.clone(),
            out_trade_no: Some(payment.out_trade_no.clone()),
            transaction_id: payment.transaction_id.clone(),
            amount_cent: record.amount_cent,
            total_cent,
            reason: if record.remark.is_empty() {
                "售后退款".to_owned()
            } else {
                record.remark.clone()
            },
            notify_url: None,
        };
        match self.payment.refund(&request).await {
            Ok(result) => result,
            Err(AppError::PaymentChannelRejected { .. }) => ChannelRefundResult {
                state: ChannelRefundState::Failed,
                channel_refund_id: None,
                fail_reason: Some("渠道拒绝退款".to_owned()),
            },
            Err(err) => {
                warn!(error = %err, refund_no = %record.refund_no, "渠道退款结果未知，置 unknown");
                ChannelRefundResult {
                    state: ChannelRefundState::Unknown,
                    channel_refund_id: None,
                    fail_reason: Some("渠道退款结果未知".to_owned()),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_online_refund(
        &self,
        session: &SessionView,
        scope: &str,
        idempotency_key: &str,
        request_hash: &str,
        claim_id: i64,
        response_code: i32,
        record: &RefundRecord,
        outcome: ChannelRefundResult,
        now: DateTime<Utc>,
    ) -> Result<RefundResult, AppError> {
        let (to_status, fail_reason) = match outcome.state {
            ChannelRefundState::Processing | ChannelRefundState::Success => ("processing", None),
            ChannelRefundState::Unknown => ("unknown", outcome.fail_reason.as_deref()),
            ChannelRefundState::Failed => ("failed", outcome.fail_reason.as_deref()),
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let affected = self
                .refunds
                .mark_channel_result(
                    &mut *tx,
                    record.refund_id,
                    &["pending"],
                    to_status,
                    outcome.channel_refund_id.as_deref(),
                    fail_reason,
                    now,
                )
                .await?;
            if affected != 1 {
                return Err(AppError::Internal("退款单发起状态已被并发推进".to_owned()));
            }
            let fresh = self
                .refunds
                .find_by_no(&mut *tx, &record.refund_no)
                .await?
                .ok_or(AppError::NotFound)?;
            let response = refund_json(&fresh);
            let saved = self
                .platform
                .save_idempotent_response_owned(
                    &mut *tx,
                    session.session.identity_id,
                    scope,
                    idempotency_key,
                    request_hash,
                    claim_id,
                    response_code,
                    &response,
                )
                .await?;
            if saved == 0 {
                return Err(lease_lost_error());
            }
            Ok(RefundResult {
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
                    warn!(error = %rollback_err, "回写退款状态失败后回滚也失败");
                }
                self.release_idempotency_best_effort(
                    session.session.identity_id,
                    scope,
                    idempotency_key,
                    request_hash,
                    claim_id,
                )
                .await;
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn save_idempotent_response(
        &self,
        identity_id: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
        claim_id: i64,
        code: i32,
        response: &Value,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let saved = self
                .platform
                .save_idempotent_response_owned(
                    &mut *tx,
                    identity_id,
                    scope,
                    key,
                    request_hash,
                    claim_id,
                    code,
                    response,
                )
                .await?;
            if saved == 0 {
                return Err(lease_lost_error());
            }
            Ok(())
        }
        .await;
        finish(tx, result).await
    }

    /// R1：入账失败后回读退款单；已被并发请求推进到 `succeeded` 时返回该单用于幂等收敛。
    async fn converged_succeeded_refund(
        &self,
        refund_no: &str,
    ) -> Result<Option<RefundRecord>, AppError> {
        let mut tx = self.uow.begin().await?;
        let record = self.refunds.find_by_no(&mut *tx, refund_no).await?;
        tx.commit().await?;
        Ok(record.filter(|record| record.status == "succeeded"))
    }

    async fn release_idempotency_best_effort(
        &self,
        identity_id: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
        claim_id: i64,
    ) {
        let Ok(mut tx) = self.uow.begin().await else {
            warn!("释放退款幂等占位：开启事务失败");
            return;
        };
        match self
            .platform
            .release_idempotency_owned(&mut *tx, identity_id, scope, key, request_hash, claim_id)
            .await
        {
            Ok(_) => {
                if let Err(err) = tx.commit().await {
                    warn!(error = %err, "释放退款幂等占位提交失败");
                }
            }
            Err(err) => {
                warn!(error = %err, "释放退款幂等占位失败");
                let _ = tx.rollback().await;
            }
        }
    }

    async fn append_audit(
        &self,
        tx: &mut dyn b2b_core::TransactionHandle,
        session: &SessionView,
        action: &str,
        refund_id: i64,
        after_data: Value,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok(action, "refund", Some(refund_id));
        entry.actor_user_id = Some(session.session.user_id);
        entry.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        entry.after_data = Some(after_data);
        entry.result = AuditResult::Ok;
        entry.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &entry).await
    }
}

/// 回调入账用例（`POST /callbacks/wechatpay/refund`；无会话，验签 + 通知唯一键幂等）。
#[derive(Clone)]
pub struct RefundNotifyWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    payment: Arc<PaymentFacade>,
    refunds: Arc<RefundExecutionFacade>,
    trade: Arc<TradeFacade>,
    after_sales: Arc<AfterSaleFacade>,
    coupons: Arc<b2b_modules::CouponFacade>,
    platform: Arc<PlatformFacade>,
    inventory: Arc<InventoryFacade>,
    documents: Arc<DocumentFacade>,
    delivery: Arc<DeliveryFacade>,
    invoices: Arc<InvoiceFacade>,
    /// M4-09 G3：退款成功同事务追加台账。
    ledger: Arc<CashLedgerFacade>,
    finance: Arc<FinanceLiteFacade>,
}

impl RefundNotifyWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        payment: Arc<PaymentFacade>,
        refunds: Arc<RefundExecutionFacade>,
        trade: Arc<TradeFacade>,
        after_sales: Arc<AfterSaleFacade>,
        coupons: Arc<b2b_modules::CouponFacade>,
        platform: Arc<PlatformFacade>,
        inventory: Arc<InventoryFacade>,
        documents: Arc<DocumentFacade>,
        delivery: Arc<DeliveryFacade>,
        invoices: Arc<InvoiceFacade>,
        ledger: Arc<CashLedgerFacade>,
        finance: Arc<FinanceLiteFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            payment,
            refunds,
            trade,
            after_sales,
            coupons,
            platform,
            inventory,
            documents,
            delivery,
            invoices,
            ledger,
            finance,
        }
    }

    /// 处理一条退款通知：验签 → 先插通知唯一键（funds 事务内）→ 锁退款单 → 入账。
    pub async fn handle(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<(String, NotificationResult), AppError> {
        let notification = match self
            .payment
            .verify_refund_notification(headers, raw_body)
            .await
        {
            Ok(notification) => notification,
            Err(err) => {
                if matches!(err, AppError::CallbackIdentityMismatch) {
                    crate::payment::record_callback_identity_mismatch(
                        self.uow.as_ref(),
                        self.platform.as_ref(),
                        self.clock.as_ref(),
                        self.payment.as_ref(),
                        headers,
                    )
                    .await;
                }
                return Err(err);
            }
        };
        let now = self.clock.now();
        let payload_sha256 = request_digest(&[&String::from_utf8_lossy(raw_body)]);
        let deps = crate::funds::RefundFundsDeps {
            refunds: self.refunds.as_ref(),
            trade: self.trade.as_ref(),
            after_sales: self.after_sales.as_ref(),
            coupons: self.coupons.as_ref(),
            platform: self.platform.as_ref(),
            inventory: self.inventory.as_ref(),
            documents: self.documents.as_ref(),
            delivery: self.delivery.as_ref(),
            invoices: self.invoices.as_ref(),
            ledger: self.ledger.as_ref(),
            finance: self.finance.as_ref(),
            shop_tz: self.shop_tz,
        };
        let outcome = crate::funds::apply_refund_notification(
            self.uow.as_ref(),
            deps,
            &notification,
            payload_sha256,
            now,
        )
        .await?;
        Ok((notification.notification_key, outcome))
    }
}

struct OnlinePayment {
    out_trade_no: String,
    transaction_id: Option<String>,
}

enum CreatePrepared {
    Replayed(Value),
    Done(RefundResult),
    Online {
        record: Box<RefundRecord>,
        payment: Box<OnlinePayment>,
        total_cent: i64,
        claim_id: i64,
    },
}

enum QueryPrepared {
    Replayed(Value),
    Done(RefundResult),
    Query(Box<RefundRecord>, i64),
}

enum RetryPrepared {
    Replayed(Value),
    Online {
        record: Box<RefundRecord>,
        payment: Box<OnlinePayment>,
        total_cent: i64,
        claim_id: i64,
    },
}

fn ensure_refund_permission(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("refund.execute")
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 硬门禁（P2-2）：`received_mismatch=true`（含部分/零实收、破损）禁止自动退款。
fn refund_blocked_by_receipt(record: &AfterSaleRecord) -> bool {
    if record.received_mismatch {
        return true;
    }
    if record.kind != "return_refund" {
        return false;
    }
    record.items.iter().any(|item| {
        item.received_qty <= 0
            || item.received_qty < item.qty
            || item.damage_qty > 0
            || item.restock_qty + item.damage_qty < item.received_qty
    })
}

fn validate_refund_items(
    order: &OrderSnapshot,
    locked: &AfterSaleRecord,
    lines: &[b2b_modules::OrderLineView],
    requested_amount: Option<i64>,
) -> Result<i64, AppError> {
    if locked.items.is_empty() {
        return Err(AppError::Internal("售后单缺少明细".to_owned()));
    }
    let total_refund = locked.items.iter().try_fold(0_i64, |sum, item| {
        sum.checked_add(item.refund_cent)
            .ok_or_else(|| AppError::Internal("售后退款金额溢出".to_owned()))
    })?;
    if total_refund <= 0 {
        return Err(AppError::Validation(vec![FieldError::new(
            "items",
            "售后单退款金额必须大于 0",
        )]));
    }
    let paid_basis = if order.payment_method == "cod" {
        order.collected_cent
    } else {
        order.paid_cent
    };
    let order_available = (paid_basis - order.refunded_cent).max(0);
    if total_refund > order_available {
        return Err(AppError::RefundAmountExceeds {
            details: vec![FieldError::new(
                "amount_cent",
                format!(
                    "退款金额 {} 分超过订单可退金额 {} 分",
                    total_refund, order_available
                ),
            )],
        });
    }
    if let Some(amount) = requested_amount {
        if amount <= 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "amount_cent",
                "退款金额必须大于 0",
            )]));
        }
        if amount != total_refund {
            if amount > total_refund || amount > order_available {
                return Err(AppError::RefundAmountExceeds {
                    details: vec![FieldError::new(
                        "amount_cent",
                        format!(
                            "退款金额 {} 分超过售后单可退金额 {} 分",
                            amount, total_refund
                        ),
                    )],
                });
            }
            return Err(AppError::Validation(vec![FieldError::new(
                "amount_cent",
                format!("退款金额必须等于售后明细合计 {total_refund} 分"),
            )]));
        }
    }
    for item in &locked.items {
        let Some(line) = lines
            .iter()
            .find(|line| line.order_item_id == item.order_item_id)
        else {
            return Err(AppError::Internal(format!(
                "订单明细缺失售后关联行：{}",
                item.order_item_id
            )));
        };
        if locked.kind == "return_refund" && line.returned_qty + item.qty > line.qty {
            return Err(AppError::AfterSaleQtyExceeds {
                details: vec![FieldError::new(
                    format!("order_item_id={}", item.order_item_id),
                    "退货数量超过订单行可退数量",
                )],
            });
        }
        if line.refunded_cent + item.refund_cent > line.net_amount_cent {
            return Err(AppError::RefundAmountExceeds {
                details: vec![FieldError::new(
                    format!("order_item_id={}", item.order_item_id),
                    "退款金额超过订单行可退净额",
                )],
            });
        }
    }
    Ok(total_refund)
}

fn resolve_channel<'a>(
    requested: Option<&'a str>,
    payment_method: &str,
) -> Result<&'a str, AppError> {
    match requested {
        Some("wechat") => {
            if payment_method == "cod" {
                return Err(AppError::Validation(vec![FieldError::new(
                    "channel",
                    "COD 订单退款渠道必须为 offline",
                )]));
            }
            Ok("wechat")
        }
        Some("offline") => Ok("offline"),
        Some(other) => Err(AppError::Validation(vec![FieldError::new(
            "channel",
            format!("退款渠道只能是 wechat / offline，收到 {other}"),
        )])),
        None => Ok(if payment_method == "cod" {
            "offline"
        } else {
            "wechat"
        }),
    }
}

fn parse_offline_date(raw: Option<&str>) -> Result<Option<NaiveDate>, AppError> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| {
            AppError::Validation(vec![FieldError::new(
                "offline_paid_date",
                "线下退款日期格式应为 YYYY-MM-DD",
            )])
        })
}

fn validate_create(request: &CreateRefundRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.after_sale_no.trim().is_empty() {
        errors.push(FieldError::new("after_sale_no", "售后单号不能为空"));
    }
    if request.idempotency_key.trim().is_empty() {
        errors.push(FieldError::new("Idempotency-Key", "发起退款必须携带幂等键"));
    }
    if request.remark.chars().count() > 500 {
        errors.push(FieldError::new("remark", "退款备注不能超过 500 字"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_refund_no(refund_no: &str) -> Result<(), AppError> {
    if refund_no.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "refund_no",
            "退款单号不能为空",
        )]));
    }
    Ok(())
}

fn validate_idem(key: &str, action: &str) -> Result<(), AppError> {
    if key.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            format!("{action}必须携带 Idempotency-Key"),
        )]));
    }
    Ok(())
}

fn validate_list_request(request: &RefundListRequest) -> Result<(), AppError> {
    if let Some(status) = &request.status {
        if !matches!(
            status.as_str(),
            "pending" | "processing" | "succeeded" | "failed" | "unknown"
        ) {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "退款状态不合法",
            )]));
        }
    }
    if let Some(channel) = &request.channel {
        if !matches!(channel.as_str(), "wechat" | "offline") {
            return Err(AppError::Validation(vec![FieldError::new(
                "channel",
                "退款渠道只能是 wechat / offline",
            )]));
        }
    }
    Ok(())
}

fn normalize_page(page: i64, page_size: i64) -> (i64, i64) {
    let page = page.max(1);
    let page_size = if page_size <= 0 {
        20
    } else {
        page_size.min(100)
    };
    (page, page_size)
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
                warn!(error = %rollback_err, "退款用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
