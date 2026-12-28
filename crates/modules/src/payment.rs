//! payment 模块：支付单与渠道回调的写入主权（M2-09）。
//!
//! 职责边界：
//! - 本模块只管 `payments` / `payment_notifications` 两张表的事实与状态迁移；
//! - 订单状态、券核销、库存释放仍归 trade / marketing / inventory 的门面；
//! - 渠道 IO 走 `b2b_core::ports::PaymentGateway`（实现只在 adapters），
//!   本模块不发起 HTTP，也不接触任何凭据。
//!
//! 状态机（state-machines P1–P7）：`created → pending → succeeded/failed`，
//! 请求超时进 `unknown` 且禁止换键重付；重复发起返回同一笔在途支付单（D-14）。
//! 所有迁移都是条件更新（AGENTS.md R6），受影响行数为 0 表示已被别处推进。

use std::sync::Arc;

use b2b_core::ports::{
    ChannelNotification, ChannelNotificationHeaders, ChannelQueryResult, ChannelRefundNotification,
    ChannelRefundResult, PaymentGateway, PrepayParams, PrepayRequest, RefundRequest,
};
use b2b_core::{AppError, BoxFuture, CustomerId, FundsTx, OrderId, PaymentId, TransactionHandle};
use chrono::{DateTime, Utc};

/// 一笔支付单（`payments` 的一行）。
#[derive(Debug, Clone)]
pub struct PaymentRecord {
    pub payment_id: PaymentId,
    pub payment_no: String,
    pub order_id: OrderId,
    pub order_no: String,
    pub customer_id: CustomerId,
    pub channel: String,
    pub amount_cent: i64,
    pub status: String,
    pub out_trade_no: String,
    pub transaction_id: Option<String>,
    pub paid_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl PaymentRecord {
    /// 是否在途（`created` / `pending` / `unknown`）：在途时禁止再建第二笔。
    #[must_use]
    pub fn is_inflight(&self) -> bool {
        matches!(self.status.as_str(), "created" | "pending" | "unknown")
    }
}

/// 新建支付单入参。
#[derive(Debug, Clone)]
pub struct NewPayment {
    pub payment_no: String,
    pub order_id: OrderId,
    pub order_no: String,
    pub customer_id: CustomerId,
    pub channel: String,
    pub amount_cent: i64,
    /// 渠道商户单号，带 `B2B` 业务前缀（ADR-004 K5）。
    pub out_trade_no: String,
    /// 下单时捕获的全局配置快照版本（诊断列，非身份/密钥列）。
    pub config_version: Option<i64>,
}

/// 渠道通知落库入参（`notification_key` 唯一，先插再处理）。
#[derive(Debug, Clone)]
pub struct NewNotification {
    pub notification_key: String,
    pub out_trade_no: String,
    pub payment_id: Option<PaymentId>,
    pub verified: bool,
    pub payload_sha256: String,
}

/// 通知处理结论（落 `payment_notifications.result`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationResult {
    /// 首次处理并已入账。
    Applied,
    /// 重复通知，只记一行。
    Duplicate,
    /// 金额/商户号不符或迟到到账，进异常清单。
    Anomaly,
    /// 验签失败，不记录业务结论。
    Rejected,
}

impl NotificationResult {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Duplicate => "duplicate",
            Self::Anomaly => "anomaly",
            Self::Rejected => "rejected",
        }
    }
}

/// 支付仓库端口（`payments` / `payment_notifications` 的唯一读写出入口）。
pub trait PaymentRepository: Send + Sync + std::fmt::Debug {
    /// 该订单的在途支付单（`created`/`pending`/`unknown`），重复发起时复用。
    fn find_inflight<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>>;

    /// 新建支付单（初始 `created`）。
    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPayment,
    ) -> BoxFuture<'a, Result<PaymentRecord, AppError>>;

    /// 按支付单号读（不锁）。
    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>>;

    /// 按渠道商户单号锁定支付单（`FOR UPDATE`），回调入账的第一把锁。
    fn lock_by_out_trade_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>>;

    /// 条件迁移：`WHERE id = $1 AND status = ANY(from)`。
    fn transition<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        payment_id: PaymentId,
        from: &'a [&'a str],
        to: &'a str,
        transaction_id: Option<&'a str>,
        paid_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 先插通知唯一键：`true` = 首次，`false` = 重复通知。
    fn insert_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewNotification,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 回填通知处理结论。
    fn finish_notification<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        notification_key: &'a str,
        payment_id: Option<PaymentId>,
        result: NotificationResult,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 某订单的全部支付单（详情页展示）。
    fn list_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<PaymentRecord>, AppError>>;

    /// 该订单是否已有成功支付（取消/关单前的核实）。
    fn has_succeeded<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 该订单最近一笔成功支付（在线退款向渠道提供原支付单号/交易号，只读）。
    fn find_succeeded_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<PaymentRecord>, AppError>>;
}

/// payment 门面：包装仓库端口 + 渠道网关（渠道实现只在 adapters）。
#[derive(Debug, Clone)]
pub struct PaymentFacade {
    repo: Arc<dyn PaymentRepository>,
    gateway: Arc<dyn PaymentGateway>,
    /// 渠道回调地址（真实渠道下单参数）；由配置注入，门面负责补齐。
    notify_url: Option<String>,
}

impl PaymentFacade {
    #[must_use]
    pub fn new(
        repo: Arc<dyn PaymentRepository>,
        gateway: Arc<dyn PaymentGateway>,
        notify_url: Option<String>,
    ) -> Self {
        Self {
            repo,
            gateway,
            notify_url: notify_url.filter(|url| !url.trim().is_empty()),
        }
    }

    /// 渠道标识（落 `payments.channel`）。
    #[must_use]
    pub fn channel(&self) -> &'static str {
        self.gateway.channel()
    }

    /// 适配器标识（`local` / `disabled` / `wechat`）：排障与「本地/真实可区分」。
    #[must_use]
    pub fn adapter(&self) -> &'static str {
        self.gateway.adapter()
    }

    /// 渠道就绪自检：未接入/凭据缺失时返回 422，用例层据此短路。
    pub fn ensure_ready(&self) -> Result<(), AppError> {
        self.gateway.ensure_ready()
    }

    /// 期望的商户号与 AppID。
    #[must_use]
    pub fn merchant(&self) -> (&str, &str) {
        self.gateway.merchant()
    }

    /// 当前生效的商户号与 AppID（快照网关取当前租约值，非快照网关回退 `merchant`）。
    #[must_use]
    pub fn current_merchant(&self) -> (String, String) {
        self.gateway.current_merchant()
    }

    /// 渠道下单（外部 IO，必须在资金事务之前完成）。
    ///
    /// 回调地址由门面用配置补齐：调用点只描述「这一单多少钱」，不关心部署域名。
    pub async fn prepay(&self, request: &PrepayRequest) -> Result<PrepayParams, AppError> {
        let request = PrepayRequest {
            notify_url: request
                .notify_url
                .clone()
                .or_else(|| self.notify_url.clone()),
            ..request.clone()
        };
        self.gateway.prepay(&request).await
    }

    /// 用锁内捕获的支付租约发起下单（事务外调用，避免换用新提交的商户身份）。
    pub async fn prepay_with_lease(
        &self,
        request: &PrepayRequest,
        lease: Option<&b2b_core::settings_config::PaymentLease>,
    ) -> Result<PrepayParams, AppError> {
        let request = PrepayRequest {
            notify_url: request
                .notify_url
                .clone()
                .or_else(|| self.notify_url.clone()),
            ..request.clone()
        };
        self.gateway.prepay_with_lease(&request, lease).await
    }

    /// 主动查单（外部 IO）。
    pub async fn query(&self, out_trade_no: &str) -> Result<ChannelQueryResult, AppError> {
        self.gateway.query(out_trade_no).await
    }

    /// 验签并解密渠道回调（外部 IO；验签失败返回 401）。
    pub async fn verify_and_decrypt(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<ChannelNotification, AppError> {
        self.gateway.verify_and_decrypt(headers, raw_body).await
    }

    /// 发起渠道退款（外部 IO，必须在资金事务外完成）。
    pub async fn refund(&self, request: &RefundRequest) -> Result<ChannelRefundResult, AppError> {
        let request = RefundRequest {
            notify_url: request.notify_url.clone().or_else(|| {
                self.notify_url.as_deref().map(|url| {
                    if let Some(prefix) = url.strip_suffix("/order") {
                        format!("{prefix}/refund")
                    } else {
                        url.to_owned()
                    }
                })
            }),
            ..request.clone()
        };
        self.gateway.refund(&request).await
    }

    /// 查询渠道退款结果（外部 IO）。
    pub async fn query_refund(&self, out_refund_no: &str) -> Result<ChannelRefundResult, AppError> {
        self.gateway.query_refund(out_refund_no).await
    }

    /// 验签并解密退款结果回调（外部 IO）。
    pub async fn verify_refund_notification(
        &self,
        headers: &ChannelNotificationHeaders,
        raw_body: &[u8],
    ) -> Result<ChannelRefundNotification, AppError> {
        self.gateway
            .verify_refund_notification(headers, raw_body)
            .await
    }

    pub async fn find_inflight(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Option<PaymentRecord>, AppError> {
        self.repo.find_inflight(tx, order_id).await
    }

    pub async fn create(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewPayment,
    ) -> Result<PaymentRecord, AppError> {
        self.repo.create(tx, input).await
    }

    pub async fn find_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_no: &str,
    ) -> Result<Option<PaymentRecord>, AppError> {
        self.repo.find_by_no(tx, payment_no).await
    }

    pub async fn lock_by_out_trade_no(
        &self,
        tx: &mut dyn TransactionHandle,
        out_trade_no: &str,
    ) -> Result<Option<PaymentRecord>, AppError> {
        self.repo.lock_by_out_trade_no(tx, out_trade_no).await
    }

    /// 非资金迁移白名单：`created` → 渠道在途状态。
    ///
    /// `succeeded` **不在**白名单里：改支付单为成功是资金事实，只能经
    /// [`Self::mark_succeeded_in_funds`] 在资金事务内写（安全复核 L10）。
    const CHANNEL_INFLIGHT_TARGETS: [&str; 2] = ["pending", "unknown"];

    /// 非资金迁移：渠道下单后回写 `created` → `pending`/`unknown`。
    ///
    /// 门面**不提供**「任意目标状态」的迁移入口：目标只接受
    /// [`Self::CHANNEL_INFLIGHT_TARGETS`] 白名单，`succeeded` 只能走资金事务。
    pub async fn mark_channel_inflight(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_id: PaymentId,
        to: &str,
    ) -> Result<u64, AppError> {
        if !Self::CHANNEL_INFLIGHT_TARGETS.contains(&to) {
            return Err(AppError::Internal(format!(
                "支付单迁移目标 {to} 不在普通事务白名单内"
            )));
        }
        self.repo
            .transition(tx, payment_id, &["created"], to, None, None)
            .await
    }

    /// 非资金迁移：查单确认渠道已关闭 → `closed`。
    pub async fn mark_closed(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_id: PaymentId,
        from: &[&str],
    ) -> Result<u64, AppError> {
        self.repo
            .transition(tx, payment_id, from, "closed", None, None)
            .await
    }

    /// 非资金迁移：渠道明确失败（微信 `PAYERROR`、下单被 4xx 拒绝）→ `failed`。
    ///
    /// 与 `unknown` 的区别：`failed` 表示**确定未支付**，不再在途，客户可以重新发起；
    /// `unknown` 表示结果未知，禁止换键重付（P5）。两者都不是资金事实，
    /// 改 `succeeded` 仍然只能走 [`Self::mark_succeeded_in_funds`]。
    pub async fn mark_failed(
        &self,
        tx: &mut dyn TransactionHandle,
        payment_id: PaymentId,
        from: &[&str],
    ) -> Result<u64, AppError> {
        self.repo
            .transition(tx, payment_id, from, "failed", None, None)
            .await
    }

    /// 入账：在途支付单 → `succeeded`。
    ///
    /// 只接受 [`FundsTx`]：改支付单为成功属于资金事实，普通事务在类型上就调不到
    /// （安全复核 L10）。非资金的 `pending`/`unknown`/`closed` 迁移仍走
    /// [`Self::mark_channel_inflight`] 与 [`Self::mark_closed`]。
    pub async fn mark_succeeded_in_funds(
        &self,
        tx: &mut FundsTx,
        payment_id: PaymentId,
        transaction_id: Option<&str>,
        paid_at: Option<DateTime<Utc>>,
    ) -> Result<u64, AppError> {
        self.repo
            .transition(
                tx.handle(),
                payment_id,
                &["created", "pending", "unknown"],
                "succeeded",
                transaction_id,
                paid_at,
            )
            .await
    }

    pub async fn insert_notification(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewNotification,
    ) -> Result<bool, AppError> {
        self.repo.insert_notification(tx, input).await
    }

    pub async fn finish_notification(
        &self,
        tx: &mut dyn TransactionHandle,
        notification_key: &str,
        payment_id: Option<PaymentId>,
        result: NotificationResult,
    ) -> Result<(), AppError> {
        self.repo
            .finish_notification(tx, notification_key, payment_id, result)
            .await
    }

    pub async fn list_by_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Vec<PaymentRecord>, AppError> {
        self.repo.list_by_order(tx, order_id).await
    }

    pub async fn has_succeeded(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<bool, AppError> {
        self.repo.has_succeeded(tx, order_id).await
    }

    pub async fn find_succeeded_by_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Option<PaymentRecord>, AppError> {
        self.repo.find_succeeded_by_order(tx, order_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflight_covers_unknown_to_block_new_payments() {
        let base = PaymentRecord {
            payment_id: PaymentId::new(1),
            payment_no: "ZF202612180001".to_owned(),
            order_id: OrderId::new(1),
            order_no: "XS202612180001".to_owned(),
            customer_id: CustomerId::new(1),
            channel: "wechat".to_owned(),
            amount_cent: 52000,
            status: "created".to_owned(),
            out_trade_no: "B2BZF202612180001".to_owned(),
            transaction_id: None,
            paid_at: None,
            created_at: Utc::now(),
        };
        for status in ["created", "pending", "unknown"] {
            assert!(
                PaymentRecord {
                    status: status.to_owned(),
                    ..base.clone()
                }
                .is_inflight(),
                "{status} 必须算在途"
            );
        }
        for status in ["succeeded", "failed", "closed"] {
            assert!(
                !PaymentRecord {
                    status: status.to_owned(),
                    ..base.clone()
                }
                .is_inflight(),
                "{status} 不在途"
            );
        }
    }

    #[test]
    fn notification_results_use_stable_literals() {
        assert_eq!(NotificationResult::Applied.as_str(), "applied");
        assert_eq!(NotificationResult::Duplicate.as_str(), "duplicate");
        assert_eq!(NotificationResult::Anomaly.as_str(), "anomaly");
        assert_eq!(NotificationResult::Rejected.as_str(), "rejected");
    }
}
