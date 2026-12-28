//! notification 模块：站内通知 / 未触达留痕 / 通知中心 / 模板 / 开关 / 订阅意向（M2-11 + M5-03）。
//!
//! 通知只从 outbox 消费产生，不在 HTTP handler 里判断业务（事件与状态变更同源）。
//! `notifications.dedupe_key` 唯一：同一订单同一节点重复投递只落一条，
//! 因此消费者天然幂等，重复事件不会多发。
//!
//! M5-03 新增：9 节点闭集、通知模板/开关、客户订阅意向与授权留痕、订阅发送尝试记录、
//! 客户通知中心（分页/已读/本人隔离）与可替换 `SubscribeGateway` 端口（本地适配器，不接真微信）。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, CustomerId, OrderId, TransactionHandle, UserId};
use chrono::{DateTime, Utc};
use serde_json::Value;

/// 通知节点全量闭集（9 个；与 `notifications.node` / 模板/订阅/发送记录 CHECK 一致，M5-03 冻结）。
pub const NODES: [&str; 9] = [
    "order_submitted",
    "payment_succeeded",
    "outbound_created",
    "delivery_assigned",
    "delivery_started",
    "order_signed",
    "after_sale_updated",
    "refund_result",
    "coupon_arrived",
];

/// 节点是否在闭集内。
#[must_use]
pub fn is_valid_node(node: &str) -> bool {
    NODES.contains(&node)
}

/// 内置默认模板（未在 `notification_templates` 配置时返回；`{{key}}` 取事件 payload）。
#[must_use]
pub fn default_template(node: &str) -> (&'static str, &'static str) {
    match node {
        "order_submitted" => ("订单已提交", "订单 {{order_no}} 已提交"),
        "payment_succeeded" => ("支付成功", "订单 {{order_no}} 已支付成功"),
        "outbound_created" => ("订单已出库", "订单 {{order_no}} 已出库，配送员将尽快送达"),
        "delivery_assigned" => (
            "订单已派单",
            "订单 {{order_no}} 已分配配送员 {{courier_name}}（{{courier_phone}}）",
        ),
        "delivery_started" => (
            "订单开始配送",
            "订单 {{order_no}} 已开始配送，配送员 {{courier_name}}（{{courier_phone}}）",
        ),
        "order_signed" => ("订单已签收", "订单 {{order_no}} 已签收"),
        "after_sale_updated" => (
            "售后进度更新",
            "售后单 {{after_sale_no}} 状态更新为 {{status}}",
        ),
        "refund_result" => ("退款结果", "订单 {{order_no}} 退款已处理"),
        "coupon_arrived" => ("优惠券到账", "优惠券 {{name}} 已到账"),
        _ => ("通知", ""),
    }
}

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

/// 站内通知视图（兼容旧接口；“我的通知”基础列表用）。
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

/// 通知完整记录（通知中心已读/重发内部使用）。
#[derive(Debug, Clone)]
pub struct NotificationRecord {
    pub notification_id: i64,
    pub customer_id: CustomerId,
    pub user_id: Option<i64>,
    pub node: String,
    pub order_id: Option<OrderId>,
    pub channel: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub read_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub dedupe_key: String,
}

/// 客户通知中心条目（分页列表）。
#[derive(Debug, Clone)]
pub struct NotificationCenterItem {
    pub notification_id: i64,
    pub node: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub order_id: Option<OrderId>,
    pub is_read: bool,
    pub read_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// 通知中心分页结果：(items, total, unread)。
pub type NotificationCenterPage = (Vec<NotificationCenterItem>, i64, i64);

/// 通知开关与本地订阅网关模式（单例）。
#[derive(Debug, Clone)]
pub struct NotificationSettingsView {
    pub inapp_enabled: bool,
    pub subscribe_enabled: bool,
    /// 本地适配器模式：`success` / `failure` / `disabled`（不接真微信）。
    pub gateway_mode: String,
    pub updated_by: Option<i64>,
    pub updated_at: DateTime<Utc>,
}

/// 节点级通知模板（无配置时由门面返回内置默认值，updated_at 为空）。
#[derive(Debug, Clone)]
pub struct NotificationTemplateView {
    pub node: String,
    pub title: String,
    pub body_template: String,
    pub updated_by: Option<i64>,
    pub updated_at: Option<DateTime<Utc>>,
    /// false 表示尚未落库、当前为内置默认模板。
    pub custom: bool,
}

/// 客户订阅意向与授权留痕视图。
#[derive(Debug, Clone)]
pub struct SubscriptionPreferenceView {
    pub node: String,
    pub subscribed: bool,
    pub authorized_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// 订阅发送尝试占位（写入用）：先以 `pending` 占位，再调用网关并回填 sent/failed/untouched。
#[derive(Debug, Clone)]
pub struct NewSendAttempt<'a> {
    pub notification_id: Option<i64>,
    pub customer_id: CustomerId,
    pub node: &'a str,
    pub order_id: Option<OrderId>,
    pub gateway: &'a str,
    pub dedupe_key: &'a str,
}

/// 订阅网关错误：本地模拟失败 / 网关未启用（真实微信网关归 V4）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubscribeGatewayError {
    Failed(String),
    Disabled,
}

/// 订阅发送请求（本地适配器不访问外网；`simulate_failure` 由设置 `gateway_mode=failure` 驱动）。
#[derive(Debug, Clone)]
pub struct SubscribeRequest {
    pub customer_id: CustomerId,
    pub node: String,
    pub title: String,
    pub body: String,
    pub payload: Value,
    pub simulate_failure: bool,
}

/// 订阅消息网关端口（可替换；默认 `LocalSubscribeGateway`）。
pub trait SubscribeGateway: Send + Sync + std::fmt::Debug {
    fn send<'a>(
        &'a self,
        request: &'a SubscribeRequest,
    ) -> BoxFuture<'a, Result<(), SubscribeGatewayError>>;
}

/// 通知仓库端口（`notifications` / `notification_untouched` / 模板 / 开关 / 订阅 / 发送记录）。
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

    /// 客户站内通知列表（倒序，最多 `limit` 条；兼容旧接口）。
    fn list_for_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<NotificationView>, AppError>>;

    /// 通知开关与本地网关模式。
    fn settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<NotificationSettingsView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::settings")) })
    }

    /// 更新通知开关与本地网关模式。
    fn update_settings<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _inapp_enabled: bool,
        _subscribe_enabled: bool,
        _gateway_mode: &'a str,
        _updated_by: Option<i64>,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<NotificationSettingsView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::update_settings")) })
    }

    /// 查询自定义模板（无行返回 None）。
    fn find_template<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _node: &'a str,
    ) -> BoxFuture<'a, Result<Option<NotificationTemplateView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 已落库的自定义模板列表。
    fn list_templates<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<NotificationTemplateView>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// 新增/更新节点模板。
    fn upsert_template<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _node: &'a str,
        _title: &'a str,
        _body_template: &'a str,
        _updated_by: Option<i64>,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<NotificationTemplateView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::upsert_template")) })
    }

    /// 客户单节点订阅意向。
    fn find_preference<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _node: &'a str,
    ) -> BoxFuture<'a, Result<Option<SubscriptionPreferenceView>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 客户已落库的订阅意向行。
    fn list_preferences<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<SubscriptionPreferenceView>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// 更新客户订阅意向（授权留痕 authorized_at）。
    fn upsert_preference<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _node: &'a str,
        _subscribed: bool,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<SubscriptionPreferenceView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::upsert_preference")) })
    }

    /// 按 `dedupe_key` 占位一次订阅发送尝试（插入 `pending`；已存在返回 false，重复消费直接跳过网关）。
    fn reserve_send_attempt<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _attempt: &'a NewSendAttempt<'a>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::reserve_send_attempt")) })
    }

    /// 回填占位尝试的最终状态/原因，返回尝试 id。
    fn finish_send_attempt<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _dedupe_key: &'a str,
        _status: &'a str,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("notify::finish_send_attempt")) })
    }

    /// 按 id 读通知完整记录。
    fn find_notification<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _notification_id: i64,
    ) -> BoxFuture<'a, Result<Option<NotificationRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 按 dedupe_key 读通知完整记录。
    fn find_by_dedupe<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _dedupe_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<NotificationRecord>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 客户通知中心分页（只含客户本人站内通知 `user_id IS NULL`；返回 (items,total,unread)）。
    fn list_center<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<NotificationCenterPage, AppError>> {
        Box::pin(async { Ok((Vec::new(), 0, 0)) })
    }

    /// 标记已读（`read_at=COALESCE(read_at, now)`；返回更新后的条目）。
    fn mark_read<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _notification_id: i64,
        _customer_id: CustomerId,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<NotificationCenterItem>, AppError>> {
        Box::pin(async { Ok(None) })
    }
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
        if !is_valid_node(&draft.node) {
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
        if !is_valid_node(node) {
            return Err(AppError::Internal(format!("未知的通知节点：{node}")));
        }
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

    pub async fn settings(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<NotificationSettingsView, AppError> {
        self.repo.settings(tx).await
    }

    pub async fn update_settings(
        &self,
        tx: &mut dyn TransactionHandle,
        inapp_enabled: bool,
        subscribe_enabled: bool,
        gateway_mode: &str,
        updated_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<NotificationSettingsView, AppError> {
        if !matches!(gateway_mode, "success" | "failure" | "disabled") {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "gateway_mode",
                "只支持 success / failure / disabled",
            )]));
        }
        self.repo
            .update_settings(
                tx,
                inapp_enabled,
                subscribe_enabled,
                gateway_mode,
                updated_by,
                now,
            )
            .await
    }

    /// 自定义模板（无行返回 None）。
    pub async fn find_template(
        &self,
        tx: &mut dyn TransactionHandle,
        node: &str,
    ) -> Result<Option<NotificationTemplateView>, AppError> {
        if !is_valid_node(node) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "node",
                "未知的通知节点",
            )]));
        }
        self.repo.find_template(tx, node).await
    }

    /// 9 节点全量模板视图（未配置节点回退内置默认模板）。
    pub async fn list_templates(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<NotificationTemplateView>, AppError> {
        let rows = self.repo.list_templates(tx).await?;
        let mut out = Vec::with_capacity(NODES.len());
        for node in NODES {
            if let Some(row) = rows.iter().find(|row| row.node == node) {
                out.push(row.clone());
            } else {
                let (title, body_template) = default_template(node);
                out.push(NotificationTemplateView {
                    node: node.to_owned(),
                    title: title.to_owned(),
                    body_template: body_template.to_owned(),
                    updated_by: None,
                    updated_at: None,
                    custom: false,
                });
            }
        }
        Ok(out)
    }

    pub async fn upsert_template(
        &self,
        tx: &mut dyn TransactionHandle,
        node: &str,
        title: &str,
        body_template: &str,
        updated_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<NotificationTemplateView, AppError> {
        let title = title.trim();
        let body_template = body_template.trim();
        let mut errors = Vec::new();
        if !is_valid_node(node) {
            errors.push(b2b_core::FieldError::new("node", "未知的通知节点"));
        }
        if title.is_empty() || title.chars().count() > 100 {
            errors.push(b2b_core::FieldError::new(
                "title",
                "模板标题必填且不超过 100 字",
            ));
        }
        if body_template.is_empty() || body_template.chars().count() > 500 {
            errors.push(b2b_core::FieldError::new(
                "body_template",
                "模板正文必填且不超过 500 字",
            ));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        self.repo
            .upsert_template(tx, node, title, body_template, updated_by, now)
            .await
    }

    pub async fn find_preference(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &str,
    ) -> Result<Option<SubscriptionPreferenceView>, AppError> {
        self.repo.find_preference(tx, customer_id, node).await
    }

    /// 9 节点全量订阅意向视图（未落库节点为未订阅）。
    pub async fn list_preferences(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Vec<SubscriptionPreferenceView>, AppError> {
        let rows = self.repo.list_preferences(tx, customer_id).await?;
        let mut out = Vec::with_capacity(NODES.len());
        for node in NODES {
            if let Some(row) = rows.iter().find(|row| row.node == node) {
                out.push(row.clone());
            } else {
                out.push(SubscriptionPreferenceView {
                    node: node.to_owned(),
                    subscribed: false,
                    authorized_at: None,
                    updated_at: None,
                });
            }
        }
        Ok(out)
    }

    pub async fn upsert_preference(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        node: &str,
        subscribed: bool,
        now: DateTime<Utc>,
    ) -> Result<SubscriptionPreferenceView, AppError> {
        if !is_valid_node(node) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "node",
                "未知的通知节点",
            )]));
        }
        self.repo
            .upsert_preference(tx, customer_id, node, subscribed, now)
            .await
    }

    /// 占位发送尝试（`dedupe_key` 唯一）：返回 true 表示本次是首次消费，可继续调用网关；
    /// false 表示重复消费，应直接跳过（无论站内通知开关是否开启）。
    pub async fn reserve_send_attempt(
        &self,
        tx: &mut dyn TransactionHandle,
        attempt: &NewSendAttempt<'_>,
    ) -> Result<bool, AppError> {
        if !is_valid_node(attempt.node) {
            return Err(AppError::Internal(format!(
                "未知的通知节点：{}",
                attempt.node
            )));
        }
        self.repo.reserve_send_attempt(tx, attempt).await
    }

    pub async fn finish_send_attempt(
        &self,
        tx: &mut dyn TransactionHandle,
        dedupe_key: &str,
        status: &str,
        reason: &str,
    ) -> Result<i64, AppError> {
        if !matches!(status, "sent" | "failed" | "untouched") {
            return Err(AppError::Internal(format!("非法的发送尝试状态：{status}")));
        }
        self.repo
            .finish_send_attempt(tx, dedupe_key, status, reason)
            .await
    }

    pub async fn find_notification(
        &self,
        tx: &mut dyn TransactionHandle,
        notification_id: i64,
    ) -> Result<Option<NotificationRecord>, AppError> {
        self.repo.find_notification(tx, notification_id).await
    }

    pub async fn find_by_dedupe(
        &self,
        tx: &mut dyn TransactionHandle,
        dedupe_key: &str,
    ) -> Result<Option<NotificationRecord>, AppError> {
        self.repo.find_by_dedupe(tx, dedupe_key).await
    }

    pub async fn list_center(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        page: i64,
        page_size: i64,
    ) -> Result<NotificationCenterPage, AppError> {
        self.repo
            .list_center(tx, customer_id, page.max(1), page_size.clamp(1, 50))
            .await
    }

    pub async fn mark_read(
        &self,
        tx: &mut dyn TransactionHandle,
        notification_id: i64,
        customer_id: CustomerId,
        now: DateTime<Utc>,
    ) -> Result<Option<NotificationCenterItem>, AppError> {
        self.repo
            .mark_read(tx, notification_id, customer_id, now)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_literals_match_migration_check() {
        assert_eq!(NODES.len(), 9);
        assert_eq!(
            NODES,
            [
                "order_submitted",
                "payment_succeeded",
                "outbound_created",
                "delivery_assigned",
                "delivery_started",
                "order_signed",
                "after_sale_updated",
                "refund_result",
                "coupon_arrived",
            ]
        );
        for node in NODES {
            assert!(is_valid_node(node));
            let (title, body) = default_template(node);
            assert!(!title.is_empty() && !body.is_empty(), "{node}");
        }
        assert!(!is_valid_node("unknown_node"));
    }
}
