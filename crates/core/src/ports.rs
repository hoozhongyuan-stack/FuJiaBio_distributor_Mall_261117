//! 端口：事务工作单元（UnitOfWork）与事务句柄的公共契约。
//!
//! 事务边界由**用例层**（workflows）划定：workflow 从 [`UnitOfWork`] 开启事务，把
//! `&mut dyn TransactionHandle` 交给各模块门面；门面只透传，不自己 `begin`，
//! 也不提交/回滚。这样一次用例的所有写入落在同一个事务里，避免「库存扣了、单据没落」。
//!
//! 具体实现（PostgreSQL 连接与 `sqlx::Transaction`）在 `b2b-adapters`，本层不含 SQL 与连接池。

use std::any::Any;
use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;

use chrono::{DateTime, Utc};

use crate::error::AppError;

/// 便于在对象安全（object-safe）的端口方法里返回 `async` 结果。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 事务句柄（不透明）。
///
/// 门面只把它原样传给 repository 端口，不解读内部结构；适配器在实现里向下转型。
#[allow(clippy::redundant_pub_crate)]
pub trait TransactionHandle: Send + Sync + Debug {
    /// 供适配器向下转型取回具体事务类型。
    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// 提交。消费句柄，防止提交后继续在同一事务里写。
    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>>;

    /// 回滚。未显式调用时由适配器在句柄析构时兜底回滚。
    fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>>;
}

/// 工作单元端口：由 `b2b-adapters` 实现，`app` 装配。
pub trait UnitOfWork: Send + Sync + Debug {
    /// 普通业务事务。连接级默认 `synchronous_commit=off`（见 ADR-002 D8）。
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>>;

    /// 批量短事务：事务内 `SET LOCAL lock_timeout='5s'` / `statement_timeout='30s'` /
    /// `idle_in_transaction_session_timeout='60s'`，随事务结束失效；普通业务不使用。
    fn begin_batch(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>>;

    /// `REPEATABLE READ` 只读一致性快照事务（M5-05 归档复制/校验用；同一事务内多次查询看到同一快照）。
    fn begin_repeatable_read(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>>;

    /// 资金类事务：仅支付入账、退款、结算交款、账户调账四类可调用。
    ///
    /// 实现必须在**第一条写语句之前**执行 `SET LOCAL synchronous_commit = on`，
    /// 且与业务 SQL 处于同一事务（AGENTS.md R5）。
    ///
    /// 返回值是独立的 [`FundsTx`] 类型：资金门面的写方法只接受它，
    /// 普通事务句柄在类型上就写不了资金（安全复核 L10）。
    fn begin_funds(&self) -> BoxFuture<'_, Result<FundsTx, AppError>>;
}

/// 资金事务句柄：**只能由 [`UnitOfWork::begin_funds`] 产生**。
///
/// 安全复核 L10：把「资金事务」与普通事务在类型上分开。
/// 资金写入门面（`TradeFacade::mark_paid` / `PaymentFacade::mark_succeeded_in_funds` /
/// `CouponFacade::consume_in_funds`）只接受 `&mut FundsTx`，
/// 因此「拿普通 `begin()` 写钱」编译不过，也不需要靠评审盯。
#[derive(Debug)]
pub struct FundsTx(Box<dyn TransactionHandle>);

impl FundsTx {
    /// 由工作单元实现调用（其余层不得自行拼装：见 `crates/workflows/tests/architecture.rs`）。
    #[must_use]
    pub fn from_handle(handle: Box<dyn TransactionHandle>) -> Self {
        Self(handle)
    }

    /// 底层事务句柄：仅用于把 `FundsTx` 传给只读或非资金端口（门面按 `&mut dyn` 收）。
    pub fn handle(&mut self) -> &mut dyn TransactionHandle {
        &mut *self.0
    }

    /// 提交。消费句柄，防止提交后继续写。
    pub async fn commit(self) -> Result<(), AppError> {
        self.0.commit().await
    }

    /// 回滚。
    pub async fn rollback(self) -> Result<(), AppError> {
        self.0.rollback().await
    }
}

impl std::ops::Deref for FundsTx {
    type Target = dyn TransactionHandle;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

impl std::ops::DerefMut for FundsTx {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut *self.0
    }
}

/// 渠道下单请求（发起支付）。
#[derive(Debug, Clone)]
pub struct PrepayRequest {
    /// 本地支付单号（`payments.payment_no`），只用于日志与本地幂等。
    pub payment_no: String,
    /// 渠道商户单号（`payments.out_trade_no`），带 `B2B` 业务前缀。
    pub out_trade_no: String,
    pub amount_cent: i64,
    /// 商品描述（渠道账单展示用），不得包含客户隐私。
    pub description: String,
    /// 渠道回调地址（下单参数）；真实渠道必填，本地/未接入渠道忽略。
    ///
    /// 由用例层留空、`PaymentFacade` 用配置里的 `PAYMENT_NOTIFY_URL` 补齐，
    /// 避免每个调用点各写一份回调地址。
    pub notify_url: Option<String>,
}

/// 渠道返回的小程序调起参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepayParams {
    pub time_stamp: String,
    pub nonce_str: String,
    pub package: String,
    /// 签名算法；契约固定 `RSA`（微信支付公钥模式）。
    pub sign_type: String,
    pub pay_sign: String,
}

/// 渠道侧支付状态（主动查单的结果）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelPaymentState {
    /// 已支付成功。
    Success,
    /// 仍未支付（含用户未完成支付）。
    Pending,
    /// 渠道明确失败（微信 `PAYERROR`）：确定未支付，不是「结果未知」。
    Failed,
    /// 渠道侧已关闭/撤销。
    Closed,
}

/// 主动查单结果。
#[derive(Debug, Clone)]
pub struct ChannelQueryResult {
    pub state: ChannelPaymentState,
    pub transaction_id: Option<String>,
    pub amount_cent: Option<i64>,
    pub paid_at: Option<DateTime<Utc>>,
}

/// 渠道回调的验签头（微信支付公钥模式四项，缺任一项即验签失败）。
#[derive(Debug, Clone, Default)]
pub struct ChannelNotificationHeaders {
    pub serial: Option<String>,
    pub signature: Option<String>,
    pub timestamp: Option<String>,
    pub nonce: Option<String>,
}

/// 验签并解密后的渠道通知事实。
///
/// 只承载「渠道说了什么」，不代表业务已认可：金额/商户号/AppID 的一致性由用例层判定。
#[derive(Debug, Clone)]
pub struct ChannelNotification {
    /// 渠道通知唯一标识（幂等第一道，落 `payment_notifications.notification_key`）。
    pub notification_key: String,
    pub out_trade_no: String,
    pub transaction_id: Option<String>,
    pub amount_cent: i64,
    pub mchid: String,
    pub appid: String,
    /// 渠道侧是否判定支付成功（非成功事件不入账）。
    pub success: bool,
    pub paid_at: Option<DateTime<Utc>>,
}

/// 渠道退款请求（外部 IO 参数，M4-04；金额单位分）。
#[derive(Debug, Clone)]
pub struct RefundRequest {
    /// 本地退款单号（`refunds.refund_no`）。
    pub refund_no: String,
    /// 渠道退款商户单号（`refunds.out_refund_no`）。
    pub out_refund_no: String,
    /// 原支付渠道商户单号（`payments.out_trade_no`）。
    pub out_trade_no: Option<String>,
    /// 原支付渠道交易号（`payments.transaction_id`）。
    pub transaction_id: Option<String>,
    /// 本次退款金额（分）。
    pub amount_cent: i64,
    /// 原支付总金额（分）。
    pub total_cent: i64,
    pub reason: String,
    /// 退款结果回调地址；由 `PaymentFacade` 按配置补齐。
    pub notify_url: Option<String>,
}

/// 渠道退款状态（`refunds.status` 的口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelRefundState {
    /// 渠道已受理，处理中（`processing`）。
    Processing,
    /// 渠道明确退款成功（`succeeded`）。
    Success,
    /// 渠道明确失败（`failed`）。
    Failed,
    /// 结果未知（`unknown`）：只能查询收敛，禁止重复发起。
    Unknown,
}

/// 渠道退款结果。
#[derive(Debug, Clone)]
pub struct ChannelRefundResult {
    pub state: ChannelRefundState,
    pub channel_refund_id: Option<String>,
    pub fail_reason: Option<String>,
}

/// 退款结果回调（验签解密后的渠道事实）。
#[derive(Debug, Clone)]
pub struct ChannelRefundNotification {
    pub notification_key: String,
    pub out_refund_no: String,
    pub channel_refund_id: Option<String>,
    pub amount_cent: Option<i64>,
    pub mchid: String,
    pub appid: String,
    /// 渠道判定退款成功。
    pub success: bool,
    /// 渠道判定退款关闭/异常（明确失败）。
    pub failed: bool,
    pub finished_at: Option<DateTime<Utc>>,
    pub fail_reason: Option<String>,
}

/// 支付渠道端口（M2-08，真实渠道 V4-B）。
///
/// 实现由 `b2b-adapters` 提供：本地网关（开发/测试，生产拒绝装配）、
/// 未接入渠道的占位网关，以及 V4-B 的微信支付 APIv3 网关。
///
/// 约束：本端口**不发业务事务**，也不得在调用方事务内做外部 IO——
/// 用例层必须先完成 IO（下单/查单/验签），再开资金事务写库。
pub trait PaymentGateway: Send + Sync + Debug {
    /// 渠道标识（落 `payments.channel`）：`wechat` / `cod`。
    ///
    /// 本地网关同样返回 `wechat`：`payments.channel` 的取值域由迁移约束
    /// （`CHECK (channel IN ('wechat','cod'))`），「本地假单」与「真实单」靠
    /// [`Self::adapter`] 区分，不占业务列。
    fn channel(&self) -> &'static str;

    /// 适配器标识：`local` / `disabled` / `wechat`（排障与启动日志用，不落库）。
    fn adapter(&self) -> &'static str;

    /// 渠道就绪自检：凭据缺失或渠道未接入时返回 422 `PAYMENT_CHANNEL_DISABLED`。
    ///
    /// 用例层在**建支付单之前**调用：未就绪直接 422 短路，不落 `unknown`、
    /// 不让客户拿到必然失败的调起参数。
    fn ensure_ready(&self) -> Result<(), AppError>;

    /// 期望的商户号与 AppID（回调一致性校验的比对基准）；未配置时返回空串。
    fn merchant(&self) -> (&str, &str);

    /// 当前生效的商户号与 AppID（拥有所有权版本）。
    ///
    /// 默认取 [`Self::merchant`]；动态快照网关可覆写为当前 lease 的 `mch_id` / `effective_appid`。
    fn current_merchant(&self) -> (String, String) {
        let (m, a) = self.merchant();
        (m.to_owned(), a.to_owned())
    }

    /// 当前运行时支付租约（来自配置快照）；非快照驱动网关默认返回 `None`。
    fn payment_lease(&self) -> Option<crate::settings_config::PaymentLease> {
        None
    }

    /// 当前配置快照版本；非快照驱动网关默认返回 `None`。
    fn snapshot_config_version(&self) -> Option<i64> {
        None
    }

    /// 当前是否按 DB 快照 lease 取支付凭据；默认 `false`。
    fn uses_db_lease(&self) -> bool {
        false
    }

    /// 渠道下单，返回小程序调起参数。
    fn prepay<'a>(
        &'a self,
        request: &'a PrepayRequest,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>>;

    /// 使用事务内捕获的指定支付租约发起下单（默认回退 [`Self::prepay`]）。
    fn prepay_with_lease<'a>(
        &'a self,
        request: &'a PrepayRequest,
        _lease: Option<&'a crate::settings_config::PaymentLease>,
    ) -> BoxFuture<'a, Result<PrepayParams, AppError>> {
        self.prepay(request)
    }

    /// 主动查单（`unknown` 收敛用；查单天然幂等）。
    fn query<'a>(
        &'a self,
        out_trade_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelQueryResult, AppError>>;

    /// 验签并解密渠道回调；验签失败返回 401 `AUTH_REQUIRED`，不落任何业务结论。
    fn verify_and_decrypt<'a>(
        &'a self,
        headers: &'a ChannelNotificationHeaders,
        raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelNotification, AppError>>;

    /// 发起渠道退款（外部 IO，M4-04）。未接入退款能力的网关默认返回 422。
    fn refund<'a>(
        &'a self,
        _request: &'a RefundRequest,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async {
            Err(AppError::PaymentChannelDisabled {
                payment_method: "refund".to_owned(),
            })
        })
    }

    /// 查询渠道退款结果（`unknown` 收敛用，外部 IO）。
    fn query_refund<'a>(
        &'a self,
        _out_refund_no: &'a str,
    ) -> BoxFuture<'a, Result<ChannelRefundResult, AppError>> {
        Box::pin(async {
            Err(AppError::PaymentChannelDisabled {
                payment_method: "refund_query".to_owned(),
            })
        })
    }

    /// 验签并解密退款结果回调；验签失败返回 401 `AUTH_REQUIRED`。
    fn verify_refund_notification<'a>(
        &'a self,
        _headers: &'a ChannelNotificationHeaders,
        _raw_body: &'a [u8],
    ) -> BoxFuture<'a, Result<ChannelRefundNotification, AppError>> {
        Box::pin(async { Err(AppError::AuthRequired) })
    }
}

/// 微信 `jscode2session` 成功结果。
///
/// `session_key` 视同 AppSecret 级秘密：包装在 `Zeroizing` 中，Drop 时清零；
/// 不落库、不写日志/审计、不返回前端。手写 `Debug` 只显示 `<redacted>`。
pub struct WechatCodeSession {
    pub openid: String,
    pub unionid: Option<String>,
    pub session_key: zeroize::Zeroizing<String>,
}

impl std::fmt::Debug for WechatCodeSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WechatCodeSession")
            .field("openid", &"<redacted>")
            .field("unionid_present", &self.unionid.is_some())
            .field("session_key", &"<redacted>")
            .finish()
    }
}

/// 微信身份侧最小网关端口（B-14）：只做 `code2Session` 与 `getPhoneNumber` 服务端换号。
///
/// 与支付渠道 [`PaymentGateway`] 完全独立；实现侧必须：
/// - 生产固定请求 `https://api.weixin.qq.com`，禁跟随重定向、限制响应体大小；
/// - 错误不回微信 `errmsg`/`errcode`、不泄露含 secret/token 的 URL；
/// - 换号与换 openid 均在数据库事务之外调用。
pub trait WechatAuthGateway: Send + Sync + Debug {
    /// 用 `wx.login` 的 `code` 换 `openid`/`session_key`；失败统一返回 `MiniCodeInvalid`。
    fn code2session<'a>(
        &'a self,
        app_id: &'a str,
        app_secret: &'a str,
        code: &'a str,
    ) -> BoxFuture<'a, Result<WechatCodeSession, AppError>>;

    /// 用 `getPhoneNumber` 动态码经服务端接口换得已验证手机号；失败统一返回 `MiniCodeInvalid`。
    fn phone_number<'a>(
        &'a self,
        app_id: &'a str,
        app_secret: &'a str,
        phone_code: &'a str,
    ) -> BoxFuture<'a, Result<String, AppError>>;
}
