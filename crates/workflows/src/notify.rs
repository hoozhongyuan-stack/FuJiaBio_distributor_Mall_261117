//! 通知消费与通知中心用例（M2-11 首批 + M3-12 履约 + M5-03 九节点/模板/开关/订阅/发送记录/重发）。
//!
//! 只从 outbox 消费，不在 HTTP 处理器里判断业务（事件与状态变更同源）。
//! `dedupe_key` 唯一，重复投递不会多发；通知失败只让事件重试，不回滚业务事务
//! （业务事务在入队时已经提交）。
//!
//! 节点与生产者（9 节点闭集，M5-03 冻结）：
//! - `order.submitted` → `order_submitted`
//! - `payment.succeeded` → `payment_succeeded`
//! - `outbound.confirmed` → `outbound_created`
//! - `delivery.assigned` → `delivery_assigned`
//! - `delivery.started` → `delivery_started`
//! - `order.signed` / `delivery.signed` → `order_signed`（共用 dedupe_key）
//! - `after_sale.updated` → `after_sale_updated`
//! - `refund.succeeded` → `refund_result`
//! - `coupon.arrived` → `coupon_arrived`
//!
//! 订阅通道（D-M5-12）：`SubscribeGateway` 端口 + 本地适配器（开发/测试用，不访问外网，成功/失败由设置
//! `gateway_mode=success/failure/disabled` 控制）；发送前校验客户订阅意向与开关；
//! 生产未接真实微信订阅时由装配层注入 `DisabledSubscribeGateway`（或设置 `gateway_mode=disabled`），
//! 网关返回 Disabled 一律落 `untouched`/`gateway_disabled`，绝不假 `sent`；站内消息独立投递不受影响。
//! 未授权/无订阅/关闭/失败落 `notification_untouched`（失败原因 `send_failed`），并写 `notification_send_attempts`。

use std::sync::Arc;

use b2b_core::ports::BoxFuture;
use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, Clock, CustomerId, FieldError, Money, OrderId, ShopTimeZone, TransactionHandle,
    UserId,
};
use b2b_modules::{
    AuditEntry, AuditResult, CustomerFacade, IdempotencyOutcome, IdentityFacade, NotificationDraft,
    NotificationFacade, NotificationSettingsView, NotificationTemplateView, OutboxEvent,
    PlatformFacade, SessionView, SubscribeGateway, SubscribeGatewayError, SubscribeRequest,
    SubscriptionPreferenceView, is_valid_node,
};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use tracing::warn;

/// 未授权（客户无订阅意向记录）的未触达原因（保持旧常量导出兼容既有断言）。
pub const UNTOUCHED_REASON: &str = "not_authorized";
/// 客户显式未订阅该节点。
pub const NO_SUBSCRIPTION_REASON: &str = "no_subscription";
/// 管理端关闭订阅开关。
pub const SUBSCRIBE_DISABLED_REASON: &str = "subscribe_disabled";
/// 网关未启用（真实微信网关归 V4）。
pub const GATEWAY_DISABLED_REASON: &str = "gateway_disabled";
/// 本地适配器模拟发送失败。
pub const SEND_FAILED_REASON: &str = "send_failed";

/// 幂等作用域（M5-03）。
pub const READ_NOTIFICATION_SCOPE: &str = "notification.read";
pub const PREFERENCE_UPDATE_SCOPE: &str = "subscription.preference.update";
pub const TEMPLATE_UPSERT_SCOPE: &str = "notification.template.upsert";
pub const SETTINGS_UPDATE_SCOPE: &str = "notification.settings.update";
pub const RESEND_NOTIFICATION_SCOPE: &str = "notification.resend";

/// 本地订阅网关（开发/CI）：不访问外网，可按请求模拟成功/失败。
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalSubscribeGateway;

impl SubscribeGateway for LocalSubscribeGateway {
    fn send<'a>(
        &'a self,
        request: &'a SubscribeRequest,
    ) -> BoxFuture<'a, Result<(), SubscribeGatewayError>> {
        Box::pin(async move {
            if request.simulate_failure {
                b2b_core::observability::record_subscribe_gateway_result(false);
                Err(SubscribeGatewayError::Failed(
                    "local_gateway_simulated_failure".to_owned(),
                ))
            } else {
                b2b_core::observability::record_subscribe_gateway_result(true);
                Ok(())
            }
        })
    }
}

/// 显式未启用的订阅网关（生产缺配置时使用；不报错启动但发送返回 Disabled）。
#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledSubscribeGateway;

impl SubscribeGateway for DisabledSubscribeGateway {
    fn send<'a>(
        &'a self,
        _request: &'a SubscribeRequest,
    ) -> BoxFuture<'a, Result<(), SubscribeGatewayError>> {
        Box::pin(async { Err(SubscribeGatewayError::Disabled) })
    }
}

/// 通知消费与通知中心用例。
#[derive(Clone)]
pub struct NotificationWorkflow {
    uow: Arc<dyn UnitOfWork>,
    notify: Arc<NotificationFacade>,
    identity: Arc<IdentityFacade>,
    customer: Arc<CustomerFacade>,
    platform: Arc<PlatformFacade>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    gateway: Arc<dyn SubscribeGateway>,
    /// 写入 `notification_send_attempts.gateway` 与日志的网关标识（`local` / `disabled`），不谎标通道。
    gateway_label: &'static str,
}

impl NotificationWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        notify: Arc<NotificationFacade>,
        identity: Arc<IdentityFacade>,
        customer: Arc<CustomerFacade>,
        platform: Arc<PlatformFacade>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
    ) -> Self {
        Self::with_gateway(
            uow,
            notify,
            identity,
            customer,
            platform,
            clock,
            shop_tz,
            Arc::new(LocalSubscribeGateway),
        )
    }

    /// 按运行环境装配订阅网关：生产未接真实微信订阅网关，固定使用 `DisabledSubscribeGateway`，
    /// 即使后台 `gateway_mode` 仍是默认 `success` 也不会假 `sent`；非生产沿用本地模拟网关。
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn for_environment(
        uow: Arc<dyn UnitOfWork>,
        notify: Arc<NotificationFacade>,
        identity: Arc<IdentityFacade>,
        customer: Arc<CustomerFacade>,
        platform: Arc<PlatformFacade>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        is_production: bool,
    ) -> Self {
        if is_production {
            Self {
                uow,
                notify,
                identity,
                customer,
                platform,
                clock,
                shop_tz,
                gateway: Arc::new(DisabledSubscribeGateway),
                gateway_label: "disabled",
            }
        } else {
            Self::new(uow, notify, identity, customer, platform, clock, shop_tz)
        }
    }

    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn with_gateway(
        uow: Arc<dyn UnitOfWork>,
        notify: Arc<NotificationFacade>,
        identity: Arc<IdentityFacade>,
        customer: Arc<CustomerFacade>,
        platform: Arc<PlatformFacade>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        gateway: Arc<dyn SubscribeGateway>,
    ) -> Self {
        Self {
            uow,
            notify,
            identity,
            customer,
            platform,
            clock,
            shop_tz,
            gateway,
            gateway_label: "local",
        }
    }

    /// 当前装配的订阅网关标识（`local` / `disabled`）。
    #[must_use]
    pub fn subscribe_gateway_label(&self) -> &'static str {
        self.gateway_label
    }

    /// 按事件类型分发；未注册的事件类型直接忽略（非通知类履约事件由 worker 仅记录）。
    pub async fn handle(&self, event: &OutboxEvent) -> Result<(), AppError> {
        match event.event_type.as_str() {
            "order.submitted" => self.order_submitted(event).await,
            "payment.succeeded" => self.payment_succeeded(event).await,
            "outbound.confirmed" => self.outbound_confirmed(event).await,
            "delivery.assigned" => self.delivery_assigned(event).await,
            "delivery.started" => self.delivery_started(event).await,
            "order.signed" | "delivery.signed" => self.order_signed(event).await,
            "after_sale.updated" => self.after_sale_updated(event).await,
            "refund.succeeded" => self.refund_result(event).await,
            "coupon.arrived" => self.coupon_arrived(event).await,
            _ => Ok(()),
        }
    }

    /// 站内 + 订阅投递（模板覆盖、开关、订阅意向、网关、未触达、发送记录）。
    #[allow(clippy::too_many_arguments)]
    async fn deliver_node(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &str,
        order_id: Option<OrderId>,
        default_title: &str,
        default_body: &str,
        payload: &Value,
        dedupe_key: &str,
    ) -> Result<(), AppError> {
        let settings = self.notify.settings(tx).await?;
        let template = self.notify.find_template(tx, node).await?;
        let title = template
            .as_ref()
            .map(|template| render_template(&template.title, payload))
            .unwrap_or_else(|| default_title.to_owned());
        let body = template
            .as_ref()
            .map(|template| render_template(&template.body_template, payload))
            .unwrap_or_else(|| default_body.to_owned());

        let mut notification_id: Option<i64> = None;
        if settings.inapp_enabled {
            let inserted = self
                .notify
                .append(
                    tx,
                    &NotificationDraft {
                        customer_id,
                        user_id: None,
                        node: node.to_owned(),
                        order_id,
                        channel: "inapp".to_owned(),
                        title: title.clone(),
                        body: body.clone(),
                        payload: payload.clone(),
                        dedupe_key: dedupe_key.to_owned(),
                    },
                )
                .await?;
            if !inserted {
                // 重复事件：站内通知已落，订阅尝试/未触达/发送记录也不重复。
                return Ok(());
            }
            if let Some(record) = self.notify.find_by_dedupe(tx, dedupe_key).await? {
                notification_id = Some(record.notification_id);
            }
        }

        let attempt_key = format!("{dedupe_key}:subscribe");
        // P2-1：无论站内通知开关是否开启，发送尝试都先按 dedupe_key 占位；重复消费直接跳过网关。
        let reserved = self
            .notify
            .reserve_send_attempt(
                tx,
                &b2b_modules::NewSendAttempt {
                    notification_id,
                    customer_id,
                    node,
                    order_id,
                    gateway: self.gateway_label,
                    dedupe_key: &attempt_key,
                },
            )
            .await?;
        if !reserved {
            return Ok(());
        }
        let preference_subscribed = if settings.subscribe_enabled {
            self.notify
                .find_preference(tx, customer_id, node)
                .await?
                .map(|preference| preference.subscribed)
        } else {
            None
        };
        let (status, reason) = match untouched_reason_before_send(
            settings.subscribe_enabled,
            &settings.gateway_mode,
            preference_subscribed,
        ) {
            Some(reason) => ("untouched", reason.to_owned()),
            None => {
                let request = SubscribeRequest {
                    customer_id,
                    node: node.to_owned(),
                    title: title.clone(),
                    body: body.clone(),
                    payload: payload.clone(),
                    simulate_failure: settings.gateway_mode == "failure",
                };
                gateway_attempt_outcome(self.gateway.send(&request).await)
            }
        };
        if status == "failed" {
            tracing::warn!(
                signal = "notification.send.failed",
                node,
                gateway = self.gateway_label,
                reason = %reason,
                "订阅消息发送失败"
            );
        }
        if status != "sent" {
            self.notify
                .record_untouched(tx, customer_id, node, order_id, &reason)
                .await?;
        }
        self.notify
            .finish_send_attempt(tx, &attempt_key, status, &reason)
            .await?;
        Ok(())
    }

    /// 提交成功：给客户一条站内通知；代客下单再提醒归属业务员。
    async fn order_submitted(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let order_id = OrderId::new(event.aggregate_id);
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "order.submitted 事件缺少 customer_id".to_owned(),
            ));
        };
        let order_no = event.payload["order_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let dedupe_key = format!(
            "order:{}:submitted:customer:{}",
            order_id.get(),
            customer_id.get()
        );

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "order_submitted",
                Some(order_id),
                "订单已提交",
                &format!("订单 {order_no} 已提交"),
                &event.payload,
                &dedupe_key,
            )
            .await?;

            // 代客下单：同时提醒归属业务员（C01 §4.3）。
            if event.payload["channel"].as_str() == Some("assisted") {
                if let Some(salesperson_id) = event.payload["salesperson_id"].as_i64() {
                    let identity_id = b2b_core::IdentityId::new(salesperson_id);
                    if let Some(user_id) = self
                        .identity
                        .user_id_of_identity(&mut *tx, identity_id)
                        .await?
                    {
                        self.notify
                            .append(
                                &mut *tx,
                                &NotificationDraft {
                                    customer_id,
                                    user_id: Some(user_id),
                                    node: "order_submitted".to_owned(),
                                    order_id: Some(order_id),
                                    channel: "inapp".to_owned(),
                                    title: "代客下单提醒".to_owned(),
                                    body: format!("代客订单 {order_no} 已提交"),
                                    payload: event.payload.clone(),
                                    dedupe_key: format!(
                                        "order:{}:submitted:salesperson:{}",
                                        order_id.get(),
                                        salesperson_id
                                    ),
                                },
                            )
                            .await?;
                    }
                }
            }
            Ok(())
        }
        .await;
        finish(tx, result).await
    }

    /// 支付成功：给客户一条站内通知。
    async fn payment_succeeded(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "payment.succeeded 事件缺少 customer_id".to_owned(),
            ));
        };
        let order_id = event.payload["order_id"].as_i64().map(OrderId::new);
        let order_no = event.payload["order_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let key = order_id.map_or_else(
            || format!("payment:{}:succeeded", event.aggregate_id),
            |id| format!("order:{}:paid:customer:{}", id.get(), customer_id.get()),
        );

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "payment_succeeded",
                order_id,
                "支付成功",
                &format!("订单 {order_no} 已支付成功"),
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 出库创建（节点 4）：M3-02 出库事务入队 `outbound.confirmed`。
    async fn outbound_confirmed(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "outbound.confirmed 事件缺少 customer_id".to_owned(),
            ));
        };
        let order_id = event.payload["order_id"].as_i64().map(OrderId::new);
        let key = format!(
            "outbound:{}:customer:{}",
            event.aggregate_id,
            customer_id.get()
        );

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "outbound_created",
                order_id,
                "订单已出库",
                "您的订单已出库，配送员将尽快送达",
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 派单（节点 4a）：`delivery.assigned`（派单/抢单/转单生效）。
    async fn delivery_assigned(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "delivery.assigned 事件缺少 customer_id".to_owned(),
            ));
        };
        let Some(order_id) = event.payload["order_id"].as_i64().map(OrderId::new) else {
            return Err(AppError::Internal(
                "delivery.assigned 事件缺少 order_id".to_owned(),
            ));
        };
        let order_no = event.payload["order_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let courier_name = event.payload["courier_name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let courier_phone = event.payload["courier_phone"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let body = format!("订单 {order_no} 已分配配送员 {courier_name}（{courier_phone}）");
        let key = format!(
            "order:{}:delivery_assigned:customer:{}",
            order_id.get(),
            customer_id.get()
        );

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "delivery_assigned",
                Some(order_id),
                "订单已派单",
                &body,
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 开始配送（节点 5）：M3-05 开始配送事务入队 `delivery.started`。
    async fn delivery_started(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "delivery.started 事件缺少 customer_id".to_owned(),
            ));
        };
        let Some(order_id) = event.payload["order_id"].as_i64().map(OrderId::new) else {
            return Err(AppError::Internal(
                "delivery.started 事件缺少 order_id".to_owned(),
            ));
        };
        let order_no = event.payload["order_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let courier_name = event.payload["courier_name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let courier_phone = event.payload["courier_phone"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let body = delivery_started_body(&order_no, &courier_name, &courier_phone);
        let key = format!(
            "order:{}:delivery_started:customer:{}",
            order_id.get(),
            customer_id.get()
        );

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "delivery_started",
                Some(order_id),
                "订单开始配送",
                &body,
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 签收完成（节点 6）：`order.signed` / `delivery.signed` 共用同一节点与去重键。
    async fn order_signed(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal("签收事件缺少 customer_id".to_owned()));
        };
        let Some(order_id) = event.payload["order_id"].as_i64().map(OrderId::new) else {
            return Err(AppError::Internal("签收事件缺少 order_id".to_owned()));
        };
        let Some(signed_at) = event.payload["signed_at"]
            .as_str()
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|value| value.with_timezone(&Utc))
        else {
            return Err(AppError::Internal(
                "签收事件缺少合法的 signed_at".to_owned(),
            ));
        };
        let order_no = event.payload["order_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let collected_cent = event.payload["collected_cent"].as_i64().unwrap_or(0);
        let recovery_cent = event.payload["recovery_cent"].as_i64().unwrap_or(0);
        let key = format!(
            "order:{}:signed:customer:{}",
            order_id.get(),
            customer_id.get()
        );

        let mut tx = self.uow.begin().await?;
        let result = async {
            let after_sale_days = self.customer.shop_after_sale_days(&mut *tx).await?;
            let deadline = signed_at + Duration::days(after_sale_days);
            let deadline_text = self.shop_tz.business_date(deadline).to_string();
            let body = order_signed_body(&order_no, collected_cent, recovery_cent, &deadline_text);
            self.deliver_node(
                &mut *tx,
                customer_id,
                "order_signed",
                Some(order_id),
                "订单已签收",
                &body,
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 售后进度更新（节点 7）：`after_sale.updated`。
    async fn after_sale_updated(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "after_sale.updated 事件缺少 customer_id".to_owned(),
            ));
        };
        let order_id = event.payload["order_id"].as_i64().map(OrderId::new);
        let after_sale_no = event.payload["after_sale_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let status = event.payload["status"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let body = format!("售后单 {after_sale_no} 状态更新为 {status}");
        let key = format!(
            "after_sale:{}:status:{}:customer:{}",
            after_sale_no,
            status,
            customer_id.get()
        );
        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "after_sale_updated",
                order_id,
                "售后进度更新",
                &body,
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 退款结果（节点 8）：`refund.succeeded`。
    async fn refund_result(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "refund.succeeded 事件缺少 customer_id".to_owned(),
            ));
        };
        let order_id = event.payload["order_id"].as_i64().map(OrderId::new);
        let order_no = event.payload["order_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let refund_no = event.payload["refund_no"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let amount_cent = event.payload["amount_cent"].as_i64().unwrap_or(0);
        let body = format!(
            "订单 {order_no} 退款 {} 已处理（退款单 {refund_no}）",
            Money::from_cent(amount_cent)
        );
        let key = format!("refund:{refund_no}:customer:{}", customer_id.get());
        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "refund_result",
                order_id,
                "退款结果",
                &body,
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    /// 优惠券到账（节点 9）：`coupon.arrived`。
    async fn coupon_arrived(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "coupon.arrived 事件缺少 customer_id".to_owned(),
            ));
        };
        let name = event.payload["name"]
            .as_str()
            .unwrap_or("优惠券")
            .to_owned();
        let instance_id = event.payload["coupon_instance_id"]
            .as_i64()
            .unwrap_or(event.aggregate_id);
        let body = format!("优惠券 {name} 已到账");
        let key = format!(
            "coupon:{instance_id}:arrived:customer:{}",
            customer_id.get()
        );
        let mut tx = self.uow.begin().await?;
        let result = async {
            self.deliver_node(
                &mut *tx,
                customer_id,
                "coupon_arrived",
                None,
                "优惠券到账",
                &body,
                &event.payload,
                &key,
            )
            .await
        }
        .await;
        finish(tx, result).await
    }

    // ------------------------------------------------------------------
    // M5-03 客户通知中心与订阅意向
    // ------------------------------------------------------------------

    /// 客户通知中心分页列表（仅本人站内通知）。
    pub async fn list_center(
        &self,
        customer_id: CustomerId,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total, unread) = self
            .notify
            .list_center(&mut *tx, customer_id, page, page_size)
            .await?;
        finish(tx, Ok(())).await?;
        Ok(json!({
            "items": items.iter().map(center_item_json).collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total, "unread": unread },
        }))
    }

    /// 客户标记通知已读（本人隔离；跨客户 403；幂等 `notification.read`）。
    pub async fn mark_read(
        &self,
        session: Option<&SessionView>,
        customer_id: CustomerId,
        notification_id: i64,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "notification_id": notification_id,
            "customer_id": customer_id.get(),
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    READ_NOTIFICATION_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .notify
                .find_notification(&mut *tx, notification_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if record.customer_id != customer_id || record.user_id.is_some() {
                return Err(AppError::Forbidden);
            }
            let item = self
                .notify
                .mark_read(&mut *tx, notification_id, customer_id, now)
                .await?
                .ok_or(AppError::NotFound)?;
            let body = center_item_json(&item);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    READ_NOTIFICATION_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 客户 9 节点订阅意向列表。
    pub async fn list_preferences(&self, customer_id: CustomerId) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let rows = self.notify.list_preferences(&mut *tx, customer_id).await?;
        finish(tx, Ok(())).await?;
        Ok(json!({
            "items": rows.iter().map(preference_json).collect::<Vec<_>>(),
        }))
    }

    /// 客户更新订阅意向（授权留痕 + 审计；幂等 `subscription.preference.update`）。
    pub async fn update_preference(
        &self,
        session: Option<&SessionView>,
        customer_id: CustomerId,
        node: &str,
        subscribed: bool,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let node = node.trim();
        if !is_valid_node(node) {
            return Err(AppError::Validation(vec![FieldError::new(
                "node",
                "未知的通知节点",
            )]));
        }
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "customer_id": customer_id.get(),
            "node": node,
            "subscribed": subscribed,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    PREFERENCE_UPDATE_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let preference = self
                .notify
                .upsert_preference(&mut *tx, customer_id, node, subscribed, now)
                .await?;
            let body = preference_json(&preference);
            let mut entry = AuditEntry::ok(
                "subscription.preference_updated",
                "customer",
                Some(customer_id.get()),
            );
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            entry.after_data = Some(body.clone());
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    PREFERENCE_UPDATE_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    // ------------------------------------------------------------------
    // M5-03 后台：模板 / 开关 / 重发（notification.manage，R12 全店）
    // ------------------------------------------------------------------

    /// 9 节点模板列表（未配置节点返回内置默认模板）。
    pub async fn list_templates(&self) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let templates = self.notify.list_templates(&mut *tx).await?;
        finish(tx, Ok(())).await?;
        Ok(json!({
            "items": templates.iter().map(template_json).collect::<Vec<_>>(),
        }))
    }

    /// 更新节点模板（幂等 `notification.template.upsert`；审计 `notification.template_updated`）。
    pub async fn upsert_template(
        &self,
        session: Option<&SessionView>,
        node: &str,
        title: &str,
        body_template: &str,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let node = node.trim();
        let request_hash = quote_version_hash(&json!({
            "node": node,
            "title": title,
            "body_template": body_template,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    TEMPLATE_UPSERT_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let template = self
                .notify
                .upsert_template(
                    &mut *tx,
                    node,
                    title,
                    body_template,
                    Some(session.session.user_id.get()),
                    now,
                )
                .await?;
            let body = template_json(&template);
            let mut entry = AuditEntry::ok(
                "notification.template_updated",
                "notification_template",
                None,
            );
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            entry.after_data = Some(body.clone());
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    TEMPLATE_UPSERT_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 通知开关与本地网关模式。
    pub async fn get_settings(&self) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let settings = self.notify.settings(&mut *tx).await?;
        finish(tx, Ok(())).await?;
        Ok(settings_json(&settings))
    }

    /// 更新通知开关/本地网关模式（幂等 `notification.settings.update`；审计）。
    #[allow(clippy::too_many_arguments)]
    pub async fn update_settings(
        &self,
        session: Option<&SessionView>,
        inapp_enabled: bool,
        subscribe_enabled: bool,
        gateway_mode: &str,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let gateway_mode = gateway_mode.trim();
        if !matches!(gateway_mode, "success" | "failure" | "disabled") {
            return Err(AppError::Validation(vec![FieldError::new(
                "gateway_mode",
                "只支持 success / failure / disabled",
            )]));
        }
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "inapp_enabled": inapp_enabled,
            "subscribe_enabled": subscribe_enabled,
            "gateway_mode": gateway_mode,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    SETTINGS_UPDATE_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let settings = self
                .notify
                .update_settings(
                    &mut *tx,
                    inapp_enabled,
                    subscribe_enabled,
                    gateway_mode,
                    Some(session.session.user_id.get()),
                    now,
                )
                .await?;
            let body = settings_json(&settings);
            let mut entry = AuditEntry::ok(
                "notification.settings_updated",
                "notification_settings",
                Some(1),
            );
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            entry.after_data = Some(body.clone());
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    SETTINGS_UPDATE_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }

    /// 人工重发通知（订阅通道；幂等 `notification.resend`；写发送记录/未触达/审计）。
    pub async fn resend(
        &self,
        session: Option<&SessionView>,
        notification_id: i64,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let request_hash = quote_version_hash(&json!({ "notification_id": notification_id }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    RESEND_NOTIFICATION_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let record = self
                .notify
                .find_notification(&mut *tx, notification_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let settings = self.notify.settings(&mut *tx).await?;
            let attempt_key = format!(
                "resend:{}:{}:{}",
                notification_id,
                actor.get(),
                idempotency_key
            );
            // 人工重发使用独立 resend:{id}:{actor}:{key} 占位去重，不影响原事件发送记录。
            let reserved = self
                .notify
                .reserve_send_attempt(
                    &mut *tx,
                    &b2b_modules::NewSendAttempt {
                        notification_id: Some(notification_id),
                        customer_id: record.customer_id,
                        node: &record.node,
                        order_id: record.order_id,
                        gateway: self.gateway_label,
                        dedupe_key: &attempt_key,
                    },
                )
                .await?;
            if !reserved {
                return Err(AppError::IdempotencyKeyReused);
            }
            let preference_subscribed = if settings.subscribe_enabled {
                self.notify
                    .find_preference(&mut *tx, record.customer_id, &record.node)
                    .await?
                    .map(|preference| preference.subscribed)
            } else {
                None
            };
            let (status, reason) = match untouched_reason_before_send(
                settings.subscribe_enabled,
                &settings.gateway_mode,
                preference_subscribed,
            ) {
                Some(reason) => ("untouched", reason.to_owned()),
                None => {
                    let request = SubscribeRequest {
                        customer_id: record.customer_id,
                        node: record.node.clone(),
                        title: record.title.clone(),
                        body: record.body.clone(),
                        payload: json!({
                            "notification_id": record.notification_id,
                            "node": record.node,
                        }),
                        simulate_failure: settings.gateway_mode == "failure",
                    };
                    gateway_attempt_outcome(self.gateway.send(&request).await)
                }
            };
            if status == "failed" {
                tracing::warn!(
                    signal = "notification.send.failed",
                    node = %record.node,
                    gateway = self.gateway_label,
                    reason = %reason,
                    "人工重发订阅消息失败"
                );
            }
            if status != "sent" {
                self.notify
                    .record_untouched(
                        &mut *tx,
                        record.customer_id,
                        &record.node,
                        record.order_id,
                        &reason,
                    )
                    .await?;
            }
            let attempt_id = self
                .notify
                .finish_send_attempt(&mut *tx, &attempt_key, status, &reason)
                .await?;
            let body = json!({
                "notification_id": notification_id,
                "status": status,
                "reason": reason,
                "attempt_id": attempt_id,
            });
            let mut entry =
                AuditEntry::ok("notification.resent", "notification", Some(notification_id));
            entry.actor_user_id = Some(session.session.user_id);
            entry.actor_identity = Some(format!(
                "{}:{}",
                session.session.identity_kind.as_str(),
                session.session.identity_code
            ));
            entry.after_data = Some(body.clone());
            entry.result = AuditResult::Ok;
            self.platform.append_audit(&mut *tx, &entry).await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    RESEND_NOTIFICATION_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                finish(tx, Ok(())).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(error)
            }
        }
    }
}

/// 网关调用前的未触达判定（纯函数，分支顺序与既有 M5-03 口径一致）：返回 `Some(reason)` 时不调用网关。
fn untouched_reason_before_send(
    subscribe_enabled: bool,
    gateway_mode: &str,
    preference_subscribed: Option<bool>,
) -> Option<&'static str> {
    if !subscribe_enabled {
        return Some(SUBSCRIBE_DISABLED_REASON);
    }
    match preference_subscribed {
        None => Some(UNTOUCHED_REASON),
        Some(false) => Some(NO_SUBSCRIPTION_REASON),
        Some(true) if gateway_mode == "disabled" => Some(GATEWAY_DISABLED_REASON),
        Some(true) => None,
    }
}

/// 网关调用结果 → 发送尝试状态与原因（纯函数）：`Disabled` 一律 `untouched`/`gateway_disabled`，不假 `sent`。
fn gateway_attempt_outcome(result: Result<(), SubscribeGatewayError>) -> (&'static str, String) {
    match result {
        Ok(()) => ("sent", String::new()),
        Err(SubscribeGatewayError::Disabled) => ("untouched", GATEWAY_DISABLED_REASON.to_owned()),
        Err(SubscribeGatewayError::Failed(_)) => ("failed", SEND_FAILED_REASON.to_owned()),
    }
}

/// 模板占位符渲染：`{{payload字段}}` 用事件 payload 标量值替换（未命中保留原文）。
fn render_template(template: &str, payload: &Value) -> String {
    let mut rendered = template.to_owned();
    if let Some(map) = payload.as_object() {
        for (key, value) in map {
            let replacement = match value {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(flag) => flag.to_string(),
                _ => continue,
            };
            rendered = rendered.replace(&format!("{{{{{key}}}}}"), &replacement);
        }
    }
    rendered
}

fn center_item_json(item: &b2b_modules::NotificationCenterItem) -> Value {
    json!({
        "notification_id": item.notification_id,
        "node": item.node,
        "title": item.title,
        "body": item.body,
        "status": item.status,
        "order_id": item.order_id.map(|id| id.get()),
        "is_read": item.is_read,
        "read_at": item.read_at.map(|value| value.to_rfc3339()),
        "created_at": item.created_at.to_rfc3339(),
    })
}

fn preference_json(preference: &SubscriptionPreferenceView) -> Value {
    json!({
        "node": preference.node,
        "subscribed": preference.subscribed,
        "authorized_at": preference.authorized_at.map(|value| value.to_rfc3339()),
        "updated_at": preference.updated_at.map(|value| value.to_rfc3339()),
    })
}

fn template_json(template: &NotificationTemplateView) -> Value {
    json!({
        "node": template.node,
        "title": template.title,
        "body_template": template.body_template,
        "updated_by": template.updated_by,
        "updated_at": template.updated_at.map(|value| value.to_rfc3339()),
        "custom": template.custom,
    })
}

fn settings_json(settings: &NotificationSettingsView) -> Value {
    json!({
        "inapp_enabled": settings.inapp_enabled,
        "subscribe_enabled": settings.subscribe_enabled,
        "gateway_mode": settings.gateway_mode,
        "updated_by": settings.updated_by,
        "updated_at": settings.updated_at.to_rfc3339(),
    })
}

/// 节点 5 文案：含配送员姓名与电话（M3 §2.1.5 / 节点 5 内容）。
fn delivery_started_body(order_no: &str, courier_name: &str, courier_phone: &str) -> String {
    format!("订单 {order_no} 已开始配送，配送员 {courier_name}（{courier_phone}）")
}

/// 节点 6 文案：含实收金额、回收抵扣、售后截止日（M3 §6.2 M3-12）。
fn order_signed_body(
    order_no: &str,
    collected_cent: i64,
    recovery_cent: i64,
    deadline: &str,
) -> String {
    format!(
        "订单 {order_no} 已签收：实收 {} 元，回收抵扣 {} 元，售后截止 {deadline}",
        Money::from_cent(collected_cent),
        Money::from_cent(recovery_cent)
    )
}

fn customer_of(payload: &Value) -> Option<CustomerId> {
    payload["customer_id"].as_i64().map(CustomerId::new)
}

/// 供测试与调试读取目标账号（业务员提醒）。
#[must_use]
pub fn user_of(payload: &Value) -> Option<UserId> {
    payload["user_id"].as_i64().map(UserId::new)
}

async fn finish(
    tx: Box<dyn TransactionHandle>,
    result: Result<(), AppError>,
) -> Result<(), AppError> {
    match result {
        Ok(()) => {
            tx.commit().await?;
            Ok(())
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "通知写入回滚失败");
            }
            Err(err)
        }
    }
}

/// 事件载荷示例（测试构造用，避免各用例各写一份字段名）。
#[must_use]
pub fn submitted_payload(order_no: &str, customer_id: i64) -> Value {
    json!({
        "order_no": order_no,
        "customer_id": customer_id,
        "channel": "self",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customer_is_read_from_payload() {
        let payload = submitted_payload("XS202612180001", 9);
        assert_eq!(customer_of(&payload), Some(CustomerId::new(9)));
        assert_eq!(customer_of(&json!({})), None);
        assert_eq!(user_of(&json!({"user_id": 3})), Some(UserId::new(3)));
    }

    #[test]
    fn delivery_started_body_contains_courier_name_and_phone() {
        let body = delivery_started_body("XS202612190001", "配送员甲", "13900001111");
        assert!(body.contains("XS202612190001"));
        assert!(body.contains("配送员甲"));
        assert!(body.contains("13900001111"));
    }

    #[test]
    fn order_signed_body_contains_amounts_and_deadline() {
        let body = order_signed_body("XS202612190002", 28_000, 20_000, "2026-12-26");
        assert!(body.contains("XS202612190002"));
        assert!(body.contains("实收 280.00 元"));
        assert!(body.contains("回收抵扣 200.00 元"));
        assert!(body.contains("售后截止 2026-12-26"));
    }

    #[test]
    fn template_rendering_replaces_payload_placeholders() {
        let rendered = render_template(
            "售后单 {{after_sale_no}} 状态更新为 {{status}}",
            &json!({"after_sale_no": "AS001", "status": "approved", "unknown": {"nested": 1}}),
        );
        assert_eq!(rendered, "售后单 AS001 状态更新为 approved");
        assert_eq!(
            render_template("订单 {{missing}}", &json!({})),
            "订单 {{missing}}"
        );
    }

    #[test]
    fn local_gateway_supports_success_and_failure_without_network() {
        let gateway = LocalSubscribeGateway;
        let request = SubscribeRequest {
            customer_id: CustomerId::new(1),
            node: "order_submitted".to_owned(),
            title: "t".to_owned(),
            body: "b".to_owned(),
            payload: json!({}),
            simulate_failure: false,
        };
        let ok = futures_lite_block_on(gateway.send(&request));
        assert_eq!(ok, Ok(()));
        let failed_request = SubscribeRequest {
            simulate_failure: true,
            ..request
        };
        let failed = futures_lite_block_on(gateway.send(&failed_request));
        assert!(matches!(failed, Err(SubscribeGatewayError::Failed(_))));
        let disabled = futures_lite_block_on(DisabledSubscribeGateway.send(&failed_request));
        assert_eq!(disabled, Err(SubscribeGatewayError::Disabled));
    }

    #[test]
    fn disabled_gateway_never_reports_sent_even_when_gateway_mode_is_success() {
        // 生产装配 DisabledSubscribeGateway 时，即便后台 gateway_mode 仍是默认 success，
        // 网关返回 Disabled 也必须映射为 untouched/gateway_disabled，绝不落 sent。
        let request = SubscribeRequest {
            customer_id: CustomerId::new(1),
            node: "order_submitted".to_owned(),
            title: "t".to_owned(),
            body: "b".to_owned(),
            payload: json!({}),
            simulate_failure: false,
        };
        let (status, reason) = gateway_attempt_outcome(futures_lite_block_on(
            DisabledSubscribeGateway.send(&request),
        ));
        assert_eq!(
            (status, reason.as_str()),
            ("untouched", GATEWAY_DISABLED_REASON)
        );
        assert_ne!(status, "sent");

        let (sent, empty) = gateway_attempt_outcome(Ok(()));
        assert_eq!((sent, empty.as_str()), ("sent", ""));
        let (failed, fail_reason) =
            gateway_attempt_outcome(Err(SubscribeGatewayError::Failed("x".to_owned())));
        assert_eq!(
            (failed, fail_reason.as_str()),
            ("failed", SEND_FAILED_REASON)
        );
    }

    #[test]
    fn pre_send_untouched_reason_keeps_branch_precedence() {
        // 管理端关闭订阅开关优先于一切，且不查偏好也落 subscribe_disabled。
        assert_eq!(
            untouched_reason_before_send(false, "success", Some(true)),
            Some(SUBSCRIBE_DISABLED_REASON)
        );
        assert_eq!(
            untouched_reason_before_send(false, "disabled", None),
            Some(SUBSCRIBE_DISABLED_REASON)
        );
        // 未授权 / 未订阅优先于 gateway_mode=disabled（与 M5-03 3a/3b/3d 口径一致）。
        assert_eq!(
            untouched_reason_before_send(true, "disabled", None),
            Some(UNTOUCHED_REASON)
        );
        assert_eq!(
            untouched_reason_before_send(true, "disabled", Some(false)),
            Some(NO_SUBSCRIPTION_REASON)
        );
        assert_eq!(
            untouched_reason_before_send(true, "disabled", Some(true)),
            Some(GATEWAY_DISABLED_REASON)
        );
        // 已订阅且 gateway_mode=success/failure 才进入网关调用。
        assert_eq!(
            untouched_reason_before_send(true, "success", Some(true)),
            None
        );
        assert_eq!(
            untouched_reason_before_send(true, "failure", Some(true)),
            None
        );
    }

    fn futures_lite_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(future)
    }
}
