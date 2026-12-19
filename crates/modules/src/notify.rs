//! notification 模块：站内通知与未触达留痕的写入主权（M2-11）。
//!
//! 通知只从 outbox 消费产生，不在 HTTP handler 里判断业务（事件与状态变更同源）。
//! `notifications.dedupe_key` 唯一：同一订单同一节点重复投递只落一条，
//! 因此消费者天然幂等，重复事件不会多发。
//!
//! 订阅消息（微信）在 M2 未接线：每个节点落一条站内通知的同时，
//! 若对应的外部触达不可用，就写一条 `notification_untouched` 留痕（PRD §12.1）。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, CustomerId, OrderId, TransactionHandle, UserId};
use chrono::{DateTime, Utc};
use serde_json::Value;

/// 通知节点（与 `notifications.node` 的 CHECK 一致，0008 迁移起含履约节点 5/6）。
pub const NODES: [&str; 5] = [
    "order_submitted",
    "payment_succeeded",
    "outbound_created",
    "delivery_started",
    "order_signed",
];

/// 一条待写通知。
#[derive(Debug, Clone)]
pub struct NotificationDraft {
    pub customer_id: CustomerId,
    /// 目标账号：站内通知发给客户时为空；代客下单提醒业务员时填业务员账号。
    pub user_id: Option<UserId>,
    pub node: String,
    pub order_id: Option<OrderId>,
    /// 渠道：`inapp`（站内）/ `subscribe`（订阅消息）。
    pub channel: String,
    pub title: String,
    pub body: String,
    pub payload: Value,
    /// 幂等键：同一订单同一节点只发一次。
    pub dedupe_key: String,
}

/// 站内通知视图（“我的通知”列表用）。
#[derive(Debug, Clone)]
pub struct NotificationView {
    pub notification_id: i64,
    pub node: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub order_id: Option<OrderId>,
    pub created_at: DateTime<Utc>,
}

/// 通知仓库端口（`notifications` / `notification_untouched` 的唯一写入口）。
pub trait NotificationRepository: Send + Sync + std::fmt::Debug {
    /// 追加一条通知；`dedupe_key` 已存在时返回 `false`（不重复发）。
    fn append<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        draft: &'a NotificationDraft,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 记一条「未触达」留痕（同客户同节点同订单只记一次）。
    fn record_untouched<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &'a str,
        order_id: Option<OrderId>,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 客户站内通知列表（倒序，最多 `limit` 条）。
    fn list_for_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<NotificationView>, AppError>>;
}

/// notification 门面。
#[derive(Debug, Clone)]
pub struct NotificationFacade {
    repo: Arc<dyn NotificationRepository>,
}

impl NotificationFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn NotificationRepository>) -> Self {
        Self { repo }
    }

    pub async fn append(
        &self,
        tx: &mut dyn TransactionHandle,
        draft: &NotificationDraft,
    ) -> Result<bool, AppError> {
        if !NODES.contains(&draft.node.as_str()) {
            return Err(AppError::Internal(format!(
                "未知的通知节点：{}",
                draft.node
            )));
        }
        if draft.dedupe_key.trim().is_empty() {
            return Err(AppError::Internal("通知缺少 dedupe_key".to_owned()));
        }
        self.repo.append(tx, draft).await
    }

    pub async fn record_untouched(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &str,
        order_id: Option<OrderId>,
        reason: &str,
    ) -> Result<(), AppError> {
        self.repo
            .record_untouched(tx, customer_id, node, order_id, reason)
            .await
    }

    pub async fn list_for_customer(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        limit: i64,
    ) -> Result<Vec<NotificationView>, AppError> {
        self.repo
            .list_for_customer(tx, customer_id, limit.clamp(1, 100))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_literals_match_migration_check() {
        assert_eq!(
            NODES,
            [
                "order_submitted",
                "payment_succeeded",
                "outbound_created",
                "delivery_started",
                "order_signed",
            ]
        );
    }
}
