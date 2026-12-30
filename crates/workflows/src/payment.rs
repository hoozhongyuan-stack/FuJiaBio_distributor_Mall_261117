//! 支付发起 / 查单 / 回调用例（M2-09）。
//!
//! 三条硬约束：
//! 1. **资金入账在 `funds` 用例里**：这里只做发起支付、查单与验签，资金事务由
//!    [`crate::funds`] 用 `begin_funds()` 开出（`SET LOCAL synchronous_commit=on`
//!    在第一条写语句前，AGENTS.md R5；资金门面只接受 `FundsTx`，L10）。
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
use b2b_core::settings_config::{ConfigSnapshot, PaymentLease, SnapshotSync, SourceMode};
use b2b_core::{
    AppError, ChannelNotificationHeaders, ChannelPaymentState, Clock, CustomerId, FieldError,
    IdentityId, PaymentId, PrepayRequest, ShopTimeZone, TransactionHandle,
};
use b2b_modules::payment::{NotificationResult, PaymentRecord};
use b2b_modules::settings_audit::{ConfigAuditDTO, GateBlockReasonCode};
use b2b_modules::{
    AuditEntry, AuditResult, CashLedgerFacade, CouponFacade, CustomerFacade, CustomerStatus,
    IdempotencyOutcome, IdentityKind, PaymentFacade, PlatformFacade, SessionView,
    SettingsConfigFacade, TradeFacade,
};
use serde_json::{Value, json};
use tracing::warn;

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
    /// M4-09 G3：在线收款同事务追加台账。
    ledger: Arc<CashLedgerFacade>,
    snapshot_sync: Option<Arc<dyn SnapshotSync>>,
    settings_config: Option<Arc<SettingsConfigFacade>>,
    cipher: Option<Arc<b2b_core::SecretCipher>>,
    production: bool,
    env_defaults: b2b_modules::settings_config::EnvLeaseDefaults,
}

fn payment_incomplete_details(
    snap: &ConfigSnapshot,
    existing_names: Option<&std::collections::BTreeSet<String>>,
) -> Vec<FieldError> {
    let secret_reason = |active_name: &str| {
        if existing_names.is_some_and(|set| set.contains(active_name)) {
            "undecryptable"
        } else {
            "missing"
        }
    };
    let mut details = Vec::new();
    if snap.payment.mch_id.is_empty() {
        details.push(FieldError::new("mch_id", "missing"));
    }
    if snap.payment.effective_appid.is_empty() {
        details.push(FieldError::new("effective_appid", "missing"));
    }
    if snap.payment.mch_serial_no.is_empty() {
        details.push(FieldError::new("mch_serial_no", "missing"));
    }
    if snap.payment.notify_url.is_empty() {
        details.push(FieldError::new("notify_url", "missing"));
    }
    if snap.payment.mch_private_key_pem.is_none() {
        details.push(FieldError::new(
            "mch_private_key",
            secret_reason("wechatpay_mch_private_key"),
        ));
    }
    if snap.payment.apiv3_key.is_none() {
        details.push(FieldError::new(
            "api_v3_key",
            secret_reason("wechatpay_api_v3_key"),
        ));
    }
    if !snap.payment.has_active_platform_key_now(snap.built_at) {
        details.push(FieldError::new("platform_keys", "missing"));
    }
    details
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
        ledger: Arc<CashLedgerFacade>,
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
            ledger,
            snapshot_sync: None,
            settings_config: None,
            cipher: None,
            production: false,
            env_defaults: b2b_modules::settings_config::EnvLeaseDefaults::default(),
        }
    }

    /// 注入配置中心快照运行时（发起支付的运行时门禁与共享身份锁前置）。
    #[must_use]
    pub fn with_snapshot_runtime(
        mut self,
        sync: Arc<dyn SnapshotSync>,
        settings_config: Arc<SettingsConfigFacade>,
        cipher: Option<Arc<b2b_core::SecretCipher>>,
    ) -> Self {
        self.snapshot_sync = Some(sync);
        self.settings_config = Some(settings_config);
        self.cipher = cipher;
        self
    }

    /// 注入运行环境是否生产（由装配层显式传入，禁止业务代码直读环境变量比较）。
    #[must_use]
    pub fn with_production(mut self, production: bool) -> Self {
        self.production = production;
        self
    }

    /// 注入 env 模式租约默认值（锁内事务重建快照时使用同一 env 来源）。
    #[must_use]
    pub fn with_env_lease_defaults(
        mut self,
        env_defaults: b2b_modules::settings_config::EnvLeaseDefaults,
    ) -> Self {
        self.env_defaults = env_defaults;
        self
    }

    /// 发起支付前的快照门禁预检（不持有写事务；最终在支付事务内再经共享锁复核开关）。
    async fn ensure_prepay_gates(&self, session: &SessionView) -> Result<(), AppError> {
        let Some(sync) = self.snapshot_sync.as_ref() else {
            return Ok(());
        };
        let snap = sync.sync_throttled().await?;

        if snap.gateway_disabled {
            self.audit_gate_blocked(
                GateBlockReasonCode::CapabilityNotReady,
                Some(snap.config_version),
            )
            .await;
            return Err(AppError::PaymentCapabilityNotReady {
                details: vec![FieldError::new("gateway", "breaker_on")],
            });
        }

        if session.session.identity_kind != IdentityKind::Customer {
            return Err(AppError::Forbidden);
        }

        let profile = {
            let mut probe = self.uow.begin().await?;
            let found = self
                .customer
                .find_by_identity(&mut *probe, session.session.identity_id)
                .await;
            if let Err(err) = probe.rollback().await {
                warn!(error = %err, "支付客户资格探测回滚失败");
            }
            found?
        };
        let Some(profile) = profile else {
            return Err(AppError::CustomerProfileIncomplete);
        };
        if profile.status == CustomerStatus::Disabled {
            self.audit_gate_blocked(
                GateBlockReasonCode::CustomerDisabled,
                Some(snap.config_version),
            )
            .await;
            return Err(AppError::CustomerDisabled);
        }
        if !profile.status.can_purchase() {
            self.audit_gate_blocked(
                GateBlockReasonCode::CustomerNotApproved,
                Some(snap.config_version),
            )
            .await;
            return Err(AppError::CustomerNotApproved);
        }
        if !profile.payment.online {
            self.audit_gate_blocked(
                GateBlockReasonCode::CustomerSwitchOff,
                Some(snap.config_version),
            )
            .await;
            return Err(AppError::CustomerPayDisabled);
        }

        // `disabled` 网关保留基线 `ensure_ready()` 短路口（422 PAYMENT_CHANNEL_DISABLED）。
        if self.payment.adapter() == "disabled" {
            return Ok(());
        }

        if !snap.payment.online_pay_enabled {
            self.audit_gate_blocked(
                GateBlockReasonCode::ShopSwitchOff,
                Some(snap.config_version),
            )
            .await;
            return Err(AppError::PaymentCapabilityNotReady {
                details: vec![FieldError::new("online_pay_enabled", "shop_switch_off")],
            });
        }

        if let Some(settings_config) = self.settings_config.as_ref() {
            if self.payment.adapter() == "wechat" || snap.source_mode == SourceMode::Db {
                let openid = {
                    let mut probe = self.uow.begin().await?;
                    let found = settings_config
                        .find_wechat_openid_for_identity(
                            &mut *probe,
                            session.session.identity_id.get(),
                            &snap.payment.effective_appid,
                        )
                        .await;
                    if let Err(err) = probe.rollback().await {
                        warn!(error = %err, "支付 openid 绑定探测回滚失败");
                    }
                    found?
                };
                if openid
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .is_empty()
                {
                    self.audit_gate_blocked(
                        GateBlockReasonCode::OpenidNotBound,
                        Some(snap.config_version),
                    )
                    .await;
                    return Err(AppError::PaymentOpenidNotBound);
                }
            }
        }

        if snap.source_mode == SourceMode::Db {
            if self.production && !snap.payment.identity_locked {
                self.audit_gate_blocked(
                    GateBlockReasonCode::IdentityLocked,
                    Some(snap.config_version),
                )
                .await;
                return Err(AppError::PaymentCapabilityNotReady {
                    details: vec![FieldError::new(
                        "payment.identity_locked",
                        "identity_locked",
                    )],
                });
            }

            if !snap.capabilities.payment_ready {
                let mut names: Option<std::collections::BTreeSet<String>> = None;
                if let Some(sc) = self.settings_config.as_ref() {
                    let mut probe = self.uow.begin().await?;
                    let rows = sc.list_active_secret_versions(&mut *probe).await;
                    let _ = probe.rollback().await;
                    if let Ok(rows) = rows {
                        names = Some(rows.into_iter().map(|(n, _)| n).collect());
                    }
                }
                let mut details = payment_incomplete_details(&snap, names.as_ref());
                if details.is_empty() {
                    details.push(FieldError::new("payment", "not_ready"));
                }
                self.audit_gate_blocked(
                    GateBlockReasonCode::ConfigIncomplete,
                    Some(snap.config_version),
                )
                .await;
                return Err(AppError::PaymentConfigIncomplete { details });
            }
        }

        Ok(())
    }

    /// 支付事务内第一把锁：支付身份共享咨询锁，锁内确认并返回本次捕获的快照租约。
    async fn lock_and_capture_lease(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Option<Arc<ConfigSnapshot>>, AppError> {
        let (Some(settings_config), Some(sync)) =
            (self.settings_config.as_ref(), self.snapshot_sync.as_ref())
        else {
            return Ok(None);
        };
        settings_config.lock_payment_identity_shared(tx).await?;
        let shop = settings_config.load_shop_config(&mut *tx, false).await?;
        let current = sync.holder().current();
        let lease = if shop.version == current.config_version {
            current
        } else {
            let bundle = settings_config.load_snapshot_bundle(&mut *tx).await?;
            let assembled = b2b_modules::settings_config::assemble_snapshot_from_bundle(
                &bundle,
                self.cipher.as_deref(),
                &self.env_defaults,
                current.gateway_disabled,
                self.clock.now(),
            );
            if assembled.config_version != shop.version {
                return Err(AppError::ConfigVersionConflict {
                    current_version: shop.version,
                });
            }
            Arc::new(assembled)
        };
        if lease.config_version != shop.version {
            return Err(AppError::ConfigVersionConflict {
                current_version: shop.version,
            });
        }
        Ok(Some(lease))
    }

    async fn audit_gate_blocked(
        &self,
        reason_code: GateBlockReasonCode,
        config_version: Option<i64>,
    ) {
        let dto = ConfigAuditDTO::SettingsConfigGateBlocked {
            reason_code,
            config_version,
        };
        let after_data = match dto.to_audit_json("failed") {
            Ok(value) => value,
            Err(err) => {
                warn!(
                    error = err,
                    "构造 settings.config.gate_blocked 审计载荷失败"
                );
                return;
            }
        };
        let mut tx = match self.uow.begin().await {
            Ok(tx) => tx,
            Err(err) => {
                warn!(error = %err, "gate_blocked 审计开启事务失败");
                return;
            }
        };
        let mut entry = AuditEntry::ok("settings.config.gate_blocked", "shop_settings", Some(1));
        entry.result = AuditResult::Failed;
        entry.after_data = Some(after_data);
        if let Err(err) = self.platform.append_audit(&mut *tx, &entry).await {
            warn!(error = %err, "gate_blocked 审计写入失败");
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "gate_blocked 审计回滚失败");
            }
            return;
        }
        if let Err(err) = tx.commit().await {
            warn!(error = %err, "gate_blocked 审计提交失败");
        }
    }

    /// 客户本人判定：只有登录身份是 `customer` 且客户档案归属该身份才通过；
    /// 忽略 `X-Acting-Customer-Id`（支付三接口契约仅客户本人，不开放代客头）。
    async fn own_customer_id(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
    ) -> Result<CustomerId, AppError> {
        if session.session.identity_kind != IdentityKind::Customer {
            return Err(AppError::Forbidden);
        }
        let profile = self
            .customer
            .find_by_identity(tx, session.session.identity_id)
            .await?
            .ok_or(AppError::Forbidden)?;
        if !profile.status.can_purchase() {
            return Err(AppError::Forbidden);
        }
        Ok(profile.customer_id)
    }

    /// 资金用例依赖的门面（入账逻辑在 `crate::funds`）。
    fn funds_deps(&self) -> crate::funds::FundsDeps<'_> {
        crate::funds::FundsDeps {
            payment: self.payment.as_ref(),
            trade: self.trade.as_ref(),
            coupons: self.coupons.as_ref(),
            platform: self.platform.as_ref(),
            ledger: self.ledger.as_ref(),
            shop_tz: self.shop_tz,
        }
    }

    /// 发起支付（P1/P2/P5）。
    ///
    /// 两段事务：先落本地支付单并占幂等（`created`），再调渠道（事务外），
    /// 最后把渠道结果写回（`pending` / `unknown`）。中途失败留下的是可复用的在途支付单，
    /// 不会出现「钱扣了本地没单」的窗口。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        order_no: &str,
        idempotency_key: &str,
    ) -> Result<PaymentPrepayResult, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        self.ensure_prepay_gates(session).await?;

        // --- 第一段：锁订单 → 授权 → 幂等 → 复用或新建支付单 ---
        let mut tx = self.uow.begin().await?;
        let mut captured_lease: Option<PaymentLease> = None;
        let opened = async {
            let lock_lease = self.lock_and_capture_lease(&mut *tx).await?;
            let customer_id = self.own_customer_id(&mut *tx, session).await?;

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
            // 锁内复核店铺在线开关：关闭则整事务回滚。
            if lock_lease
                .as_ref()
                .is_some_and(|s| !s.payment.online_pay_enabled)
            {
                return Err(AppError::PaymentCapabilityNotReady {
                    details: vec![FieldError::new("online_pay_enabled", "shop_switch_off")],
                });
            }
            // V4-B 短路口：渠道未接入/凭据缺失时不建支付单、不占幂等，直接 422。
            // 必须在落支付单之前判断，否则会留下一条永远调不起来的在途支付单。
            self.payment.ensure_ready()?;
            if self.payment.adapter() != "disabled"
                && lock_lease.as_ref().is_some_and(|s| {
                    s.source_mode == SourceMode::Db && !s.capabilities.payment_ready
                })
            {
                if let (Some(snap), Some(sc)) = (lock_lease.as_ref(), self.settings_config.as_ref())
                {
                    let rows = sc.list_active_secret_versions(&mut *tx).await?;
                    let names: std::collections::BTreeSet<String> =
                        rows.into_iter().map(|(n, _)| n).collect();
                    return Err(AppError::PaymentConfigIncomplete {
                        details: payment_incomplete_details(snap, Some(&names)),
                    });
                }
            }
            if order.status != "pending_payment" {
                return Err(AppError::StateConflict {
                    current_status: order.status.clone(),
                    allowed_actions: b2b_modules::allowed_actions_for(&order.status),
                });
            }

            captured_lease = lock_lease.as_ref().map(|s| s.payment.clone());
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
                                config_version: lock_lease.as_ref().map(|s| s.config_version),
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
                if self.snapshot_sync.is_some()
                    && matches!(
                        &err,
                        AppError::PaymentCapabilityNotReady { details }
                            if details.iter().any(|item| item.reason == "shop_switch_off")
                    )
                {
                    self.audit_gate_blocked(
                        GateBlockReasonCode::ShopSwitchOff,
                        self.snapshot_sync
                            .as_ref()
                            .map(|sync| sync.holder().current().config_version),
                    )
                    .await;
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
                let response = json!({"payment": Value::Null, "prepay": Value::Null});
                // 第一段已占位幂等：早返回前必须回填响应，否则同键重试撞上空响应 → 500。
                self.save_early_response(session.session.identity_id, idempotency_key, &response)
                    .await?;
                return Ok(PaymentPrepayResult {
                    replayed: false,
                    response,
                });
            }
            Opened::Ready(payment) => payment,
        };

        // `unknown` 禁止换键重付：前端显示「支付确认中」，不再向渠道要调起参数（P5）。
        if payment.status == "unknown" {
            let response = json!({"payment": payment_json(&payment), "prepay": Value::Null});
            // 同 `NoPrepay`：占位已提交，早返回前回填响应，同键重试才能重放而不是 500。
            self.save_early_response(session.session.identity_id, idempotency_key, &response)
                .await?;
            return Ok(PaymentPrepayResult {
                replayed: false,
                response,
            });
        }

        // --- 第二段：渠道下单（事务外）→ 回写状态与幂等响应 ---
        let prepay_request = PrepayRequest {
            payment_no: payment.payment_no.clone(),
            out_trade_no: payment.out_trade_no.clone(),
            amount_cent: payment.amount_cent,
            description: format!("订单 {}", payment.order_no),
            // 回调地址由 `PaymentFacade` 用配置补齐（用例层不关心部署域名）。
            notify_url: None,
        };
        let prepay = match self
            .payment
            .prepay_with_lease(&prepay_request, captured_lease.as_ref())
            .await
        {
            // V4-B：渠道**明确拒绝**（4xx：参数/商户号/AppID/证书类）或渠道未接入，
            // 都是「确定未支付」：支付单置 `failed`、释放幂等占位，再上抛 422。
            // 不释放占位的话，同一 `Idempotency-Key` 重试会在 `claim` 读到空响应 → 500（P1）。
            Err(err)
                if matches!(
                    err,
                    AppError::PaymentChannelRejected { .. }
                        | AppError::PaymentChannelDisabled { .. }
                ) =>
            {
                warn!(error = %err, payment_no = %payment.payment_no, "渠道明确拒绝发起支付，支付单置 failed 并释放幂等占位");
                self.mark_failed_and_release(
                    payment.payment_id,
                    session.session.identity_id,
                    idempotency_key,
                )
                .await;
                return Err(err);
            }
            other => other,
        };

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
                .mark_channel_inflight(&mut *tx, payment.payment_id, status)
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
                // 回滚已撤掉状态回写，但第一段提交的幂等占位仍无响应：
                // 释放占位，避免同键重试撞上「占位缺少首次响应」→ 500。
                self.release_idempotency_best_effort(session.session.identity_id, idempotency_key)
                    .await;
                Err(err)
            }
        }
    }

    /// 占位后的早返回（COD/零元、`unknown` 禁止重付）：回填 200 幂等响应。
    ///
    /// 第一段已提交幂等占位；不回填的话同键重试会在 `claim` 读到空响应 → 500（P1）。
    async fn save_early_response(
        &self,
        identity_id: IdentityId,
        idempotency_key: &str,
        response: &Value,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    identity_id,
                    CREATE_PAYMENT_SCOPE,
                    idempotency_key,
                    200,
                    response,
                )
                .await
        }
        .await;
        match result {
            Ok(()) => tx.commit().await,
            Err(err) => {
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "回填幂等响应失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    /// 渠道明确拒绝后：支付单置 `failed`，并释放尚未回填响应的幂等占位。
    ///
    /// 两步各用独立事务提交：置 `failed` 必须先提交再上抛 422（否则回滚会撤掉 `failed`，
    /// 留下一条永远调不起来的 `created` 在途单）；释放占位让同一 `Idempotency-Key`
    /// 重试可以重新执行并再次得到 422，而不是 500。失败只告警，不覆盖原始 422。
    async fn mark_failed_and_release(
        &self,
        payment_id: PaymentId,
        identity_id: IdentityId,
        idempotency_key: &str,
    ) {
        match self.uow.begin().await {
            Ok(mut tx) => {
                match self
                    .payment
                    .mark_failed(&mut *tx, payment_id, &["created", "pending"])
                    .await
                {
                    Ok(_) => {
                        if let Err(err) = tx.commit().await {
                            warn!(error = %err, "支付单置 failed 提交失败");
                        }
                    }
                    Err(err) => {
                        warn!(error = %err, "支付单置 failed 失败，保持原状态以便重试");
                        if let Err(rollback_err) = tx.rollback().await {
                            warn!(error = %rollback_err, "支付单置 failed 失败后回滚也失败");
                        }
                    }
                }
            }
            Err(err) => warn!(error = %err, "渠道拒绝后开启事务失败，支付单状态未更新"),
        }
        self.release_idempotency_best_effort(identity_id, idempotency_key)
            .await;
    }

    /// 尽力释放尚未回填响应的幂等占位（独立事务；失败只告警）。
    async fn release_idempotency_best_effort(
        &self,
        identity_id: IdentityId,
        idempotency_key: &str,
    ) {
        let Ok(mut tx) = self.uow.begin().await else {
            warn!("释放幂等占位：开启事务失败");
            return;
        };
        match self
            .platform
            .release_idempotency(&mut *tx, identity_id, CREATE_PAYMENT_SCOPE, idempotency_key)
            .await
        {
            Ok(_) => {
                if let Err(err) = tx.commit().await {
                    warn!(error = %err, "释放幂等占位提交失败");
                }
            }
            Err(err) => {
                warn!(error = %err, "释放幂等占位失败，同键重试可能返回 500");
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "释放幂等占位失败后回滚也失败");
                }
            }
        }
    }

    /// 查询支付单（仅客户本人订单）。
    pub async fn get(
        &self,
        session: Option<&SessionView>,
        payment_no: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let customer_id = self.own_customer_id(&mut *tx, session).await?;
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
        payment_no: &str,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();

        let mut tx = self.uow.begin().await?;
        let payment = async {
            let customer_id = self.own_customer_id(&mut *tx, session).await?;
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
            let fresh = crate::funds::apply_channel_success(
                self.uow.as_ref(),
                self.funds_deps(),
                &payment.out_trade_no,
                channel.amount_cent,
                channel.transaction_id.as_deref(),
                channel.paid_at,
                now,
                request_id,
            )
            .await?;
            return Ok(payment_json(&fresh));
        }

        let mut tx = self.uow.begin().await?;
        let result = async {
            match channel.state {
                // 渠道侧已关闭/撤销。
                ChannelPaymentState::Closed => {
                    self.payment
                        .mark_closed(
                            &mut *tx,
                            payment.payment_id,
                            &["created", "pending", "unknown"],
                        )
                        .await?;
                }
                // 渠道明确失败（`PAYERROR`）：收敛成 `failed`，不再在途，客户可重新发起。
                ChannelPaymentState::Failed => {
                    self.payment
                        .mark_failed(
                            &mut *tx,
                            payment.payment_id,
                            &["created", "pending", "unknown"],
                        )
                        .await?;
                }
                // `Pending` 保持现状；`Success` 已在上面走资金事务。
                ChannelPaymentState::Pending | ChannelPaymentState::Success => {}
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
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
    payment: Arc<PaymentFacade>,
    trade: Arc<TradeFacade>,
    coupons: Arc<CouponFacade>,
    /// M4-09 G3：在线收款同事务追加台账。
    ledger: Arc<CashLedgerFacade>,
}

impl PaymentNotifyWorkflow {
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
        ledger: Arc<CashLedgerFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
            payment,
            trade,
            coupons,
            ledger,
        }
    }

    /// 处理一条渠道通知。返回处理结论（路由按渠道协议回 200，验签失败在调用前 401）。
    pub async fn handle(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<NotificationResult, AppError> {
        let notification = match self.payment.verify_and_decrypt(headers, raw_body).await {
            Ok(notification) => notification,
            Err(err) => {
                if matches!(err, AppError::CallbackIdentityMismatch) {
                    record_callback_identity_mismatch(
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

        // 入账（资金事务）在 funds 用例里，本文件不开资金事务（L10）。
        crate::funds::apply_notification(
            self.uow.as_ref(),
            self.funds_deps(),
            &notification,
            payload_sha256,
            now,
        )
        .await
    }

    fn funds_deps(&self) -> crate::funds::FundsDeps<'_> {
        crate::funds::FundsDeps {
            payment: self.payment.as_ref(),
            trade: self.trade.as_ref(),
            coupons: self.coupons.as_ref(),
            platform: self.platform.as_ref(),
            ledger: self.ledger.as_ref(),
            shop_tz: self.shop_tz,
        }
    }
}

/// 支付/退款回调身份错配审计（R3.6.2 `payment.callback.identity_mismatch`，只记 serial、时间戳与比对字段，不记密文/明文）。
pub(crate) async fn record_callback_identity_mismatch(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    clock: &dyn Clock,
    payment: &PaymentFacade,
    headers: &ChannelNotificationHeaders,
) {
    let serial_clean: String = headers
        .serial
        .as_deref()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let callback_serial = if serial_clean.is_empty() {
        "-".to_owned()
    } else {
        serial_clean
    };
    let raw_ts = headers.timestamp.as_deref().unwrap_or("");
    let callback_timestamp =
        if !raw_ts.is_empty() && raw_ts.len() <= 20 && raw_ts.bytes().all(|b| b.is_ascii_digit()) {
            raw_ts.to_owned()
        } else {
            clock.now().to_rfc3339()
        };
    let (expected_mch_id, _) = payment.current_merchant();
    let dto = ConfigAuditDTO::PaymentCallbackIdentityMismatch {
        callback_serial,
        callback_timestamp,
        expected_mch_id,
        actual_mch_id: None,
    };
    let res = async {
        let payload = dto
            .to_audit_json("failed")
            .map_err(|e| AppError::Internal(format!("identity_mismatch dto invalid: {e}")))?;
        let mut tx = uow.begin().await?;
        let mut entry = b2b_modules::AuditEntry::ok(
            "payment.callback.identity_mismatch",
            "payment_callback",
            None,
        );
        entry.result = b2b_modules::AuditResult::Failed;
        entry.before_data = None;
        entry.after_data = Some(payload);
        platform.append_audit(&mut *tx, &entry).await?;
        tx.commit().await
    }
    .await;
    if let Err(err) = res {
        tracing::warn!(error = %err, "回调身份错配审计写入失败");
    }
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
