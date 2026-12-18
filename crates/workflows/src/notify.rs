//! 通知消费用例（M2-11）：outbox 事件 → 站内通知 + 未触达留痕。
//!
//! 只从 outbox 消费，不在 HTTP 处理器里判断业务（事件与状态变更同源）。
//! `dedupe_key` 唯一，重复投递不会多发；通知失败只让事件重试，不回滚业务事务
//! （业务事务在入队时已经提交）。
//!
//! 节点与生产者：
//! - `order.submitted`（M2-06 提交订单）
//! - `payment.succeeded`（M2-09 支付入账）
//! - `outbound.confirmed`（M3 出库；M2 只注册处理器，暂无生产者）

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, OrderId, TransactionHandle, UserId};
use b2b_modules::{IdentityFacade, NotificationDraft, NotificationFacade, OutboxEvent};
use serde_json::{Value, json};
use tracing::warn;

/// 订阅消息渠道在 M2 未接线：留痕原因固定，便于 M5 统计待补发。
pub const UNTOUCHED_REASON: &str = "subscribe_channel_not_wired";

/// 通知消费用例。
#[derive(Clone)]
pub struct NotificationWorkflow {
    uow: Arc<dyn UnitOfWork>,
    notify: Arc<NotificationFacade>,
    identity: Arc<IdentityFacade>,
}

impl NotificationWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        notify: Arc<NotificationFacade>,
        identity: Arc<IdentityFacade>,
    ) -> Self {
        Self {
            uow,
            notify,
            identity,
        }
    }

    /// 按事件类型分发；未注册的事件类型直接忽略（M3 再补）。
    pub async fn handle(&self, event: &OutboxEvent) -> Result<(), AppError> {
        match event.event_type.as_str() {
            "order.submitted" => self.order_submitted(event).await,
            "payment.succeeded" => self.payment_succeeded(event).await,
            "outbound.confirmed" => self.outbound_confirmed(event).await,
            _ => Ok(()),
        }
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

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.notify
                .append(
                    &mut *tx,
                    &NotificationDraft {
                        customer_id,
                        user_id: None,
                        node: "order_submitted".to_owned(),
                        order_id: Some(order_id),
                        channel: "inapp".to_owned(),
                        title: "订单已提交".to_owned(),
                        body: format!("订单 {order_no} 已提交"),
                        payload: event.payload.clone(),
                        dedupe_key: format!(
                            "order:{}:submitted:customer:{}",
                            order_id.get(),
                            customer_id.get()
                        ),
                    },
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

            self.notify
                .record_untouched(
                    &mut *tx,
                    customer_id,
                    "order_submitted",
                    Some(order_id),
                    UNTOUCHED_REASON,
                )
                .await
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

        let mut tx = self.uow.begin().await?;
        let result = async {
            let key = order_id.map_or_else(
                || format!("payment:{}:succeeded", event.aggregate_id),
                |id| format!("order:{}:paid:customer:{}", id.get(), customer_id.get()),
            );
            self.notify
                .append(
                    &mut *tx,
                    &NotificationDraft {
                        customer_id,
                        user_id: None,
                        node: "payment_succeeded".to_owned(),
                        order_id,
                        channel: "inapp".to_owned(),
                        title: "支付成功".to_owned(),
                        body: format!("订单 {order_no} 已支付成功"),
                        payload: event.payload.clone(),
                        dedupe_key: key,
                    },
                )
                .await?;
            self.notify
                .record_untouched(
                    &mut *tx,
                    customer_id,
                    "payment_succeeded",
                    order_id,
                    UNTOUCHED_REASON,
                )
                .await
        }
        .await;
        finish(tx, result).await
    }

    /// 出库创建：M2 无生产者（出库属 M3），处理器先就位，M3 接入即生效。
    async fn outbound_confirmed(&self, event: &OutboxEvent) -> Result<(), AppError> {
        let Some(customer_id) = customer_of(&event.payload) else {
            return Err(AppError::Internal(
                "outbound.confirmed 事件缺少 customer_id".to_owned(),
            ));
        };
        let order_id = event.payload["order_id"].as_i64().map(OrderId::new);

        let mut tx = self.uow.begin().await?;
        let result = async {
            self.notify
                .append(
                    &mut *tx,
                    &NotificationDraft {
                        customer_id,
                        user_id: None,
                        node: "outbound_created".to_owned(),
                        order_id,
                        channel: "inapp".to_owned(),
                        title: "订单已出库".to_owned(),
                        body: "您的订单已出库，配送员将尽快送达".to_owned(),
                        payload: event.payload.clone(),
                        dedupe_key: format!(
                            "outbound:{}:customer:{}",
                            event.aggregate_id,
                            customer_id.get()
                        ),
                    },
                )
                .await?;
            self.notify
                .record_untouched(
                    &mut *tx,
                    customer_id,
                    "outbound_created",
                    order_id,
                    UNTOUCHED_REASON,
                )
                .await
        }
        .await;
        finish(tx, result).await
    }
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
}
