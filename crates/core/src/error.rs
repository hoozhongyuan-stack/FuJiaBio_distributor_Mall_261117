//! 统一错误与错误码。
//!
//! 错误码取值对齐 `design/state-machines.md` §0.2 与 §8「非法迁移拒绝矩阵」，
//! HTTP 状态码由本层给出，响应体渲染由 app 层完成（本层不依赖 axum）。
//!
//! 对外错误码**必须**在 `contracts/openapi.yaml` 的 `Error.code` 枚举里；
//! [`AppError::NotImplemented`] 只是 M0 骨架的内部占位，对外一律渲染成 500 `INTERNAL`，
//! 不出现在任何对外响应里（`crates/app/tests/contract_error_codes.rs` 守住这条）。

use serde::Serialize;

/// 字段级校验错误，用于 422 响应的 `details[]`（`details` 只放数组）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: String,
    /// 数组型入参的行号（设计 §3.4 第 2 步 `details[].index`）；非行级错误不出现。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    pub reason: String,
}

impl FieldError {
    pub fn new(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            index: None,
            reason: reason.into(),
        }
    }

    /// 行级错误：同时给出 `field` 与 `details[].index`（设计 §3.4 第 2 步）。
    pub fn at(index: usize, field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            index: Some(index),
            reason: reason.into(),
        }
    }
}

/// 应用统一错误。
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("需要登录")]
    AuthRequired,

    /// 登录名或口令不正确。对外文案统一，不区分「账号不存在」与「口令错误」。
    #[error("登录名或口令不正确")]
    InvalidCredentials,

    /// 登录失败限频（PRD §14.2 / ADR-002 D2、D6）：返回 429 + `Retry-After`。
    #[error("请求过于频繁")]
    RateLimited { retry_after_seconds: u64 },

    /// PostgreSQL `55P03 lock_not_available`（批量短事务等锁超时）：503 + 可重试提示。
    ///
    /// 与 `DbStatementTimeout` 同为数据库瞬时超时，不带 `current_status`/`allowed_actions`，
    /// 因此统一归 503（而非缺字段的 409），并可由 HTTP 层带 `Retry-After`。
    #[error("资源正被占用，请稍后重试")]
    DbLockTimeout,

    /// 配置中心支付身份咨询锁等待超时（R3.3.1）：对外同为 `DB_LOCK_TIMEOUT` 503，`Retry-After` 为 2s。
    #[error("资源正被占用，请稍后重试")]
    PaymentIdentityLockTimeout,

    /// PostgreSQL `57014 query_canceled`（语句执行超时）：503 + 可重试提示。
    #[error("数据查询超时，请稍后重试")]
    DbStatementTimeout,

    #[error("无权访问")]
    Forbidden,

    #[error("身份已停用")]
    IdentityDisabled,

    /// 客户档案未审核通过/已停用：只拦新下单与报价，不拦在途履约（C31）。
    #[error("客户账号不可用，请联系商家")]
    CustomerDisabled,

    #[error("资源不存在")]
    NotFound,

    #[error("参数校验失败")]
    Validation(Vec<FieldError>),

    /// 状态机冲突。响应必须带 `current_status` 与 `allowed_actions[]`（state-machines.md §0.2），
    /// 且两者**平铺在顶层**，不塞进 `details`。
    #[error("状态冲突：当前状态 {current_status}")]
    StateConflict {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    #[error("幂等键已被不同参数使用")]
    IdempotencyKeyReused,

    /// 不允许停用最后一个持有 `admin.identity` 的启用身份（安全复核 M5）：会把后台锁死。
    #[error("不能停用最后一个管理员身份")]
    LastAdmin,

    /// 库存不足（422）：`details[]` 每行给缺口（缺 N 瓶/箱）。不拆仓、不跨仓合并（U06）。
    #[error("库存不足")]
    StockInsufficient(Vec<FieldError>),

    /// 未达起送额（422）：`details[field=min_order]` 给出还差多少分。
    #[error("未达起送额")]
    MinOrderNotMet { gap_cent: i64 },

    /// 券不可用（422）：未达门槛、过期、等级不符或已被占用（U05）。
    #[error("优惠券不可用：{0}")]
    CouponUnavailable(String),

    /// 同一活动券每单限一张（422，D-01 多券叠加）。
    #[error("同一活动券每单限用一张")]
    CouponDuplicate { coupon_id: i64 },

    /// 支付金额与应付不一致（422；回调场景记异常，不入账）。
    #[error("支付金额与应付不一致")]
    PaymentAmountMismatch {
        expected_cent: i64,
        actual_cent: i64,
    },

    /// 支付方式未开通或不适用于该客户（422）：渠道未接入/未配置。
    #[error("支付方式不可用：{payment_method}")]
    PaymentChannelDisabled { payment_method: String },

    /// 支付渠道明确拒绝本次请求（422）：渠道 4xx 拒绝，确定未支付、未扣款。
    ///
    /// 与 [`Self::PaymentChannelDisabled`]（渠道未接入/未配置）分开，前端可据此区分
    /// 「暂不支持」与「本次被拒可重试」；只携带渠道类别，**不携带渠道原始报文或错误码**。
    #[error("支付渠道拒绝了本次支付请求：{channel}")]
    PaymentChannelRejected { channel: String },

    /// 报价已过期（409）：顶层 `current_status='expired'`，前端重新取价。
    #[error("报价已过期，请重新取价")]
    QuoteExpired {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 报价版本不一致（409）：需重新确认后再次提交。
    #[error("报价内容已变化，请重新确认")]
    QuoteChanged {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 当前状态不允许取消（409）：已出库或已终结（U33）。
    #[error("当前状态不允许取消：{current_status}")]
    CancellationNotAllowed {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 配送员不可用（422）：不存在、已停用，或绑定身份已停用（M3 §4.4）。
    #[error("配送员不可用：{courier_id}")]
    CourierUnavailable { courier_id: i64 },

    /// 当前状态不允许转单（409）：已代收、已签收、已有待确认申请，
    /// 或强制转单超出「已分配且未开始配送」（M3 §4.4）。
    #[error("当前状态不允许转单：{current_status}")]
    TransferNotAllowed {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 签收数量或代收金额与订单不一致（422）：`details[]` 逐行给字段与原因。
    #[error("签收数量或收款金额与订单不一致")]
    SignQtyMismatch { details: Vec<FieldError> },

    /// 回收抵扣超过原应收（422）：`details[field=recovery_items]` 给出两边金额（M3 §4.4）。
    #[error("回收抵扣超过原应收")]
    RecoveryExceedsPayable {
        receivable_cent: i64,
        recovery_cent: i64,
    },

    /// 回收商品已停用（422）：停用后不得继续用于签收抵扣（M3 §4.4）。
    #[error("回收商品已停用：{recovery_product_id}")]
    RecoveryProductDisabled {
        /// 在请求 `recovery_items[]` 中的下标，用于定位明细行。
        index: usize,
        recovery_product_id: i64,
    },

    /// 实收全部为 0（422）：签收至少需要一行实收 > 0；整单拒收走 M3-08 的拒收登记。
    #[error("签收必须至少一行实收大于 0")]
    SignNoReceivedQty,

    /// 在线/零元订单携带回收抵扣（422）：回收只适用于 COD（M3 §3.4 第 4 步）。
    #[error("在线支付或零元订单不得使用回收抵扣")]
    RecoveryNotAllowed {
        /// 在请求 `recovery_items[]` 中的下标，用于定位明细行。
        index: usize,
    },

    /// 退货验收数量不一致（422）：整单拒收要求实收等于应退，且可回库 + 破损等于应退。
    #[error("退货数量与退货入库单不一致")]
    ReturnQtyExceeds { details: Vec<FieldError> },

    /// 累计上交超过应收（422）：`details[field=amount_cent]` 含应收与已确认（U98）。
    #[error("累计上交超过应收")]
    CollectionExceedsReceivable {
        receivable_cent: i64,
        confirmed_cent: i64,
        amount_cent: i64,
    },

    /// 送货单版本已作废（409）：打印任务或打印视图绑定的是 `void` 版本（M3 §4.4）。
    #[error("送货单版本已作废，请重新生成版本")]
    NoteVersionVoid {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 同一版本已有进行中的打印任务（409）：`ux_print_jobs_inflight`（M3 §4.4）。
    #[error("该送货单已有进行中的打印任务")]
    PrintJobInflight {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 售后申请/通过数量超过可申请数量（422，M4 §5.2 / C19）。
    #[error("售后数量超过可申请数量")]
    AfterSaleQtyExceeds { details: Vec<FieldError> },

    /// 售后申请退款额超过行可退净额（422，M4 §5.2）。
    #[error("售后退款金额超过可退净额")]
    AfterSaleAmountExceeds { details: Vec<FieldError> },

    /// 客户自助售后已超时限（403，仅后台可代客发起，M4 §5.2 / §9.1）。
    #[error("已超出售后自助申请时限，请联系商家")]
    AfterSaleWindowExpired,

    /// 退款金额超过售后单/订单可退金额（422，M4 §5.2 / U11）。
    #[error("退款金额超过可退金额")]
    RefundAmountExceeds { details: Vec<FieldError> },

    /// 供应商已停用（422，M4 §5.2 / §6.1）。
    #[error("供应商已停用：{supplier_id}")]
    SupplierDisabled { supplier_id: i64 },

    /// 采购入库超过待收数量（422，M4 §5.2 / U07）。
    #[error("采购入库数量超过待收数量")]
    PurchaseOverReceipt { details: Vec<FieldError> },

    /// 采购退货超过未退量或当前可用库存（422，M4 §5.2 / U07）。
    #[error("采购退货数量超过可退数量")]
    PurchaseReturnQtyExceeded { details: Vec<FieldError> },

    /// 已有确认入库单后不得取消采购单（409，M4 §5.2）。
    #[error("采购单已部分入库，不能取消，只能关闭剩余数量")]
    PurchaseCancelNotAllowed {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 采购入库单已确认（409，M4 §5.2 / §6.3）。
    #[error("采购入库单已确认")]
    ReceiptAlreadyConfirmed {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 盘点确认时账面已发生变化（409，需重新快照复核，M4 §5.2 / U08）。
    #[error("盘点账面已发生变化，请复核后重新盘点")]
    StockCountBookChanged {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 盘点实存小于锁定量且未选择处置方式（422，C07 / M4 §5.2）。
    #[error("实存小于锁定量，必须先选择处置方式")]
    StockCountDispositionRequired { details: Vec<FieldError> },

    /// 调出仓与调入仓相同（422，M4 §5.2）。
    #[error("调出仓与调入仓不能相同")]
    TransferSameWarehouse,

    /// 调拨接收/差异核销数量超过在途（422，M4 §5.2 / C09）。
    #[error("调拨数量超过在途数量")]
    TransferQtyExceeded { details: Vec<FieldError> },

    /// 调拨差异已核销（409，M4 §5.2 / C09）。
    #[error("调拨差异已核销")]
    TransferVarianceAlreadyClosed {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 报损/其他出库缺少原因（422，C08 / M4 §5.2）。
    #[error("报损或调整出库必须填写原因")]
    OutboundLossReasonRequired { details: Vec<FieldError> },

    /// 未收款或超出可开票额度（422，C20 / M4 §5.2）。
    #[error("可开票额度不足")]
    InvoiceQuotaExceeded { details: Vec<FieldError> },

    /// 发票抬头类型/名称/税号非法（422，M4 §5.2）。
    #[error("发票抬头不合法")]
    InvoiceTitleInvalid { details: Vec<FieldError> },

    /// 同一发票申请已登记发票（409，M4 §5.2 / C20）。
    #[error("该发票申请已登记发票")]
    InvoiceAlreadyIssued {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 红冲累计超过原开票金额（422，C20 / M4 §5.2）。
    #[error("红冲金额超过原开票金额")]
    InvoiceRedFlushExceeded { details: Vec<FieldError> },

    /// 登记开票缺少附件（422，C20 / M4 §5.2）。
    #[error("登记发票必须上传附件")]
    InvoiceAttachmentRequired { details: Vec<FieldError> },

    /// 同期结算/对账单已存在或期间重叠（409，M4 §5.2）。
    #[error("结算或对账期间重叠")]
    SettlementPeriodOverlap {
        current_status: String,
        allowed_actions: Vec<String>,
    },

    /// 对账汇总金额与账本明细不符（422，M4 §5.2 / §9.3）。
    #[error("对账金额与账本明细不一致")]
    ReconAmountMismatch { details: Vec<FieldError> },

    // ---- 配置中心 v4.0（R4.0.2 新增码闭集）----
    #[error("小程序登录凭证无效，请重新登录")]
    MiniCodeInvalid,
    #[error("回调验签失败")]
    CallbackSignatureInvalid,
    #[error("客户尚未通过审核")]
    CustomerNotApproved,
    #[error("当前客户未开通在线支付")]
    CustomerPayDisabled,
    #[error("手机号一键登录未开放，请使用账号密码或微信授权登录")]
    MiniPhoneLoginDisabled,
    #[error("当前微信尚未绑定可用手机号")]
    WechatPhoneUnbound,
    #[error("微信绑定与手机号所属身份冲突")]
    WechatBindingConflict,
    #[error("邀请不存在或已失效")]
    InviteNotFound,
    #[error("邀请场景无效或不存在")]
    InviteSceneInvalid,
    #[error("该直写入口已废止，请使用草稿/发布接口")]
    SettingsLegacyWriteRemoved { details: Vec<FieldError> },
    #[error("请求包含未知或不兼容字段")]
    RequestFieldUnknown { details: Vec<FieldError> },
    #[error("客户资料尚未完善")]
    CustomerProfileIncomplete,
    #[error("当前支付身份未绑定 openid")]
    PaymentOpenidNotBound,
    #[error("支付配置不完整或不可解密")]
    PaymentConfigIncomplete { details: Vec<FieldError> },
    #[error("当前支付能力未就绪")]
    PaymentCapabilityNotReady { details: Vec<FieldError> },
    #[error("回调地址不符合 canonical 规则")]
    CallbackUrlNotCanonical { details: Vec<FieldError> },
    #[error("发布确认项不合法或缺失")]
    AttestationInvalid { details: Vec<FieldError> },
    #[error("平台公钥格式无效")]
    PlatformKeyInvalid { details: Vec<FieldError> },
    #[error("相同 key_id 的公钥内容不可变")]
    PlatformKeyConflict { details: Vec<FieldError> },
    #[error("延长平台公钥退役窗口需确认 extended_retire")]
    RetireWindowConfirmRequired,
    #[error("公钥退役窗口超出允许范围")]
    RetireWindowOutOfRange,
    #[error("探测目标地址不被允许")]
    SsrfBlocked,
    #[error("回调报文解密或结构无效")]
    CallbackPayloadInvalid,
    #[error("回调商户或应用身份不匹配")]
    CallbackIdentityMismatch,
    #[error("全局配置版本与预期不符")]
    ConfigVersionConflict { current_version: i64 },
    #[error("草稿版本与预期不符")]
    DraftRevisionConflict { current_draft_revision: i64 },
    #[error("支付商户身份已锁定，不可变更")]
    PaymentMerchantIdentityLocked { details: Vec<FieldError> },
    #[error("支付身份首次绑定冲突")]
    PaymentIdentityBindingConflict,
    #[error("太阳码当前不可用，请稍后重试")]
    SunCodeUnavailable,
    #[error("配置写维护栅栏已开启，请稍后重试")]
    SettingsWriteFenceActive,

    /// M0 骨架占位：该门面尚未实现业务规则。**只用于内部**，对外一律 500 `INTERNAL`。
    #[error("未实现：{0}")]
    NotImplemented(&'static str),

    #[error("内部错误：{0}")]
    Internal(String),
}

impl AppError {
    /// 对应的 HTTP 状态码。
    pub fn http_status(&self) -> u16 {
        match self {
            Self::AuthRequired => 401,
            Self::InvalidCredentials => 401,
            Self::RateLimited { .. } => 429,
            Self::Forbidden | Self::IdentityDisabled | Self::CustomerDisabled => 403,
            Self::NotFound => 404,
            Self::Validation(_) => 422,
            Self::StockInsufficient(_)
            | Self::MinOrderNotMet { .. }
            | Self::CouponUnavailable(_)
            | Self::CouponDuplicate { .. }
            | Self::PaymentAmountMismatch { .. }
            | Self::PaymentChannelDisabled { .. }
            | Self::PaymentChannelRejected { .. }
            | Self::CourierUnavailable { .. }
            | Self::SignQtyMismatch { .. }
            | Self::RecoveryExceedsPayable { .. }
            | Self::RecoveryProductDisabled { .. }
            | Self::SignNoReceivedQty
            | Self::RecoveryNotAllowed { .. }
            | Self::ReturnQtyExceeds { .. }
            | Self::CollectionExceedsReceivable { .. }
            | Self::AfterSaleQtyExceeds { .. }
            | Self::AfterSaleAmountExceeds { .. }
            | Self::RefundAmountExceeds { .. }
            | Self::SupplierDisabled { .. }
            | Self::PurchaseOverReceipt { .. }
            | Self::PurchaseReturnQtyExceeded { .. }
            | Self::StockCountDispositionRequired { .. }
            | Self::TransferSameWarehouse
            | Self::TransferQtyExceeded { .. }
            | Self::OutboundLossReasonRequired { .. }
            | Self::InvoiceQuotaExceeded { .. }
            | Self::InvoiceTitleInvalid { .. }
            | Self::InvoiceRedFlushExceeded { .. }
            | Self::InvoiceAttachmentRequired { .. }
            | Self::ReconAmountMismatch { .. } => 422,
            Self::AfterSaleWindowExpired => 403,
            Self::StateConflict { .. }
            | Self::IdempotencyKeyReused
            | Self::LastAdmin
            | Self::QuoteExpired { .. }
            | Self::QuoteChanged { .. }
            | Self::CancellationNotAllowed { .. }
            | Self::TransferNotAllowed { .. }
            | Self::NoteVersionVoid { .. }
            | Self::PrintJobInflight { .. }
            | Self::PurchaseCancelNotAllowed { .. }
            | Self::ReceiptAlreadyConfirmed { .. }
            | Self::StockCountBookChanged { .. }
            | Self::TransferVarianceAlreadyClosed { .. }
            | Self::InvoiceAlreadyIssued { .. }
            | Self::SettlementPeriodOverlap { .. }
            | Self::WechatBindingConflict => 409,
            Self::MiniCodeInvalid | Self::CallbackSignatureInvalid => 401,
            Self::CustomerNotApproved
            | Self::CustomerPayDisabled
            | Self::MiniPhoneLoginDisabled => 403,
            Self::InviteNotFound | Self::InviteSceneInvalid => 404,
            Self::SettingsLegacyWriteRemoved { .. } => 410,
            Self::CallbackPayloadInvalid | Self::CallbackIdentityMismatch => 400,
            Self::RequestFieldUnknown { .. }
            | Self::CustomerProfileIncomplete
            | Self::PaymentOpenidNotBound
            | Self::PaymentConfigIncomplete { .. }
            | Self::PaymentCapabilityNotReady { .. }
            | Self::CallbackUrlNotCanonical { .. }
            | Self::AttestationInvalid { .. }
            | Self::PlatformKeyInvalid { .. }
            | Self::PlatformKeyConflict { .. }
            | Self::RetireWindowConfirmRequired
            | Self::RetireWindowOutOfRange
            | Self::SsrfBlocked
            | Self::WechatPhoneUnbound => 422,
            Self::ConfigVersionConflict { .. }
            | Self::DraftRevisionConflict { .. }
            | Self::PaymentMerchantIdentityLocked { .. }
            | Self::PaymentIdentityBindingConflict
            | Self::SunCodeUnavailable => 409,
            Self::SettingsWriteFenceActive
            | Self::DbLockTimeout
            | Self::PaymentIdentityLockTimeout
            | Self::DbStatementTimeout => 503,
            // 未实现是「服务端还没做好」，不是「功能不存在」，对外按内部错误处理。
            Self::NotImplemented(_) | Self::Internal(_) => 500,
        }
    }

    /// 稳定错误码，前端按此分支，不解析文案。
    pub fn code(&self) -> &'static str {
        match self {
            Self::AuthRequired => "AUTH_REQUIRED",
            Self::InvalidCredentials => "INVALID_CREDENTIALS",
            Self::RateLimited { .. } => "RATE_LIMITED",
            Self::MiniCodeInvalid => "AUTH_MINI_CODE_INVALID",
            Self::CallbackSignatureInvalid => "PAYMENT_CALLBACK_SIGNATURE_INVALID",
            Self::CustomerNotApproved => "CUSTOMER_NOT_APPROVED",
            Self::CustomerPayDisabled => "CUSTOMER_PAY_DISABLED",
            Self::MiniPhoneLoginDisabled => "AUTH_MINI_PHONE_LOGIN_DISABLED",
            Self::WechatPhoneUnbound => "WECHAT_PHONE_UNBOUND",
            Self::WechatBindingConflict => "WECHAT_BINDING_CONFLICT",
            Self::InviteNotFound => "INVITE_NOT_FOUND",
            Self::InviteSceneInvalid => "INVITE_SCENE_INVALID",
            Self::SettingsLegacyWriteRemoved { .. } => "SETTINGS_LEGACY_WRITE_REMOVED",
            Self::RequestFieldUnknown { .. } => "REQUEST_FIELD_UNKNOWN",
            Self::CustomerProfileIncomplete => "CUSTOMER_PROFILE_INCOMPLETE",
            Self::PaymentOpenidNotBound => "PAYMENT_OPENID_NOT_BOUND",
            Self::PaymentConfigIncomplete { .. } => "PAYMENT_CONFIG_INCOMPLETE",
            Self::PaymentCapabilityNotReady { .. } => "PAYMENT_CAPABILITY_NOT_READY",
            Self::CallbackUrlNotCanonical { .. } => "CALLBACK_URL_NOT_CANONICAL",
            Self::AttestationInvalid { .. } => "ATTESTATION_INVALID",
            Self::PlatformKeyInvalid { .. } => "PLATFORM_KEY_INVALID",
            Self::PlatformKeyConflict { .. } => "PLATFORM_KEY_CONFLICT",
            Self::RetireWindowConfirmRequired => "RETIRE_WINDOW_CONFIRM_REQUIRED",
            Self::RetireWindowOutOfRange => "RETIRE_WINDOW_OUT_OF_RANGE",
            Self::SsrfBlocked => "SSRF_BLOCKED",
            Self::CallbackPayloadInvalid => "PAYMENT_CALLBACK_PAYLOAD_INVALID",
            Self::CallbackIdentityMismatch => "PAYMENT_CALLBACK_IDENTITY_MISMATCH",
            Self::ConfigVersionConflict { .. } => "CONFIG_VERSION_CONFLICT",
            Self::DraftRevisionConflict { .. } => "DRAFT_REVISION_CONFLICT",
            Self::PaymentMerchantIdentityLocked { .. } => "PAYMENT_MERCHANT_IDENTITY_LOCKED",
            Self::PaymentIdentityBindingConflict => "PAYMENT_IDENTITY_BINDING_CONFLICT",
            Self::SunCodeUnavailable => "SUN_CODE_UNAVAILABLE",
            Self::SettingsWriteFenceActive => "SETTINGS_WRITE_FENCE_ACTIVE",
            Self::DbLockTimeout | Self::PaymentIdentityLockTimeout => "DB_LOCK_TIMEOUT",
            Self::DbStatementTimeout => "DB_STATEMENT_TIMEOUT",
            Self::Forbidden => "FORBIDDEN",
            Self::IdentityDisabled => "IDENTITY_DISABLED",
            Self::CustomerDisabled => "CUSTOMER_DISABLED",
            Self::NotFound => "NOT_FOUND",
            Self::Validation(_) => "VALIDATION_FAILED",
            Self::StateConflict { .. } => "STATE_CONFLICT",
            Self::IdempotencyKeyReused => "IDEMPOTENCY_KEY_REUSED",
            Self::LastAdmin => "LAST_ADMIN",
            Self::StockInsufficient(_) => "STOCK_INSUFFICIENT",
            Self::MinOrderNotMet { .. } => "MIN_ORDER_NOT_MET",
            Self::CouponUnavailable(_) => "COUPON_UNAVAILABLE",
            Self::CouponDuplicate { .. } => "COUPON_DUPLICATE",
            Self::PaymentAmountMismatch { .. } => "PAYMENT_AMOUNT_MISMATCH",
            Self::PaymentChannelDisabled { .. } => "PAYMENT_CHANNEL_DISABLED",
            Self::PaymentChannelRejected { .. } => "PAYMENT_CHANNEL_REJECTED",
            Self::QuoteExpired { .. } => "QUOTE_EXPIRED",
            Self::QuoteChanged { .. } => "QUOTE_CHANGED",
            Self::CancellationNotAllowed { .. } => "CANCELLATION_NOT_ALLOWED",
            Self::CourierUnavailable { .. } => "COURIER_UNAVAILABLE",
            Self::TransferNotAllowed { .. } => "TRANSFER_NOT_ALLOWED",
            Self::SignQtyMismatch { .. } => "SIGN_QTY_MISMATCH",
            Self::RecoveryExceedsPayable { .. } => "RECOVERY_EXCEEDS_PAYABLE",
            Self::RecoveryProductDisabled { .. } => "RECOVERY_PRODUCT_DISABLED",
            Self::SignNoReceivedQty => "SIGN_NO_RECEIVED_QTY",
            Self::RecoveryNotAllowed { .. } => "RECOVERY_NOT_ALLOWED",
            Self::ReturnQtyExceeds { .. } => "RETURN_QTY_EXCEEDS",
            Self::CollectionExceedsReceivable { .. } => "COLLECTION_EXCEEDS_RECEIVABLE",
            Self::NoteVersionVoid { .. } => "NOTE_VERSION_VOID",
            Self::PrintJobInflight { .. } => "PRINT_JOB_INFLIGHT",
            Self::AfterSaleQtyExceeds { .. } => "AFTER_SALE_QTY_EXCEEDS",
            Self::AfterSaleAmountExceeds { .. } => "AFTER_SALE_AMOUNT_EXCEEDS",
            Self::AfterSaleWindowExpired => "AFTER_SALE_WINDOW_EXPIRED",
            Self::RefundAmountExceeds { .. } => "REFUND_AMOUNT_EXCEEDS",
            Self::SupplierDisabled { .. } => "SUPPLIER_DISABLED",
            Self::PurchaseOverReceipt { .. } => "PURCHASE_OVER_RECEIPT",
            Self::PurchaseReturnQtyExceeded { .. } => "PURCHASE_RETURN_QTY_EXCEEDED",
            Self::PurchaseCancelNotAllowed { .. } => "PURCHASE_CANCEL_NOT_ALLOWED",
            Self::ReceiptAlreadyConfirmed { .. } => "RECEIPT_ALREADY_CONFIRMED",
            Self::StockCountBookChanged { .. } => "STOCK_COUNT_BOOK_CHANGED",
            Self::StockCountDispositionRequired { .. } => "STOCK_COUNT_DISPOSITION_REQUIRED",
            Self::TransferSameWarehouse => "TRANSFER_SAME_WAREHOUSE",
            Self::TransferQtyExceeded { .. } => "TRANSFER_QTY_EXCEEDED",
            Self::TransferVarianceAlreadyClosed { .. } => "TRANSFER_VARIANCE_ALREADY_CLOSED",
            Self::OutboundLossReasonRequired { .. } => "OUTBOUND_LOSS_REASON_REQUIRED",
            Self::InvoiceQuotaExceeded { .. } => "INVOICE_QUOTA_EXCEEDED",
            Self::InvoiceTitleInvalid { .. } => "INVOICE_TITLE_INVALID",
            Self::InvoiceAlreadyIssued { .. } => "INVOICE_ALREADY_ISSUED",
            Self::InvoiceRedFlushExceeded { .. } => "INVOICE_RED_FLUSH_EXCEEDED",
            Self::InvoiceAttachmentRequired { .. } => "INVOICE_ATTACHMENT_REQUIRED",
            Self::SettlementPeriodOverlap { .. } => "SETTLEMENT_PERIOD_OVERLAP",
            Self::ReconAmountMismatch { .. } => "RECON_AMOUNT_MISMATCH",
            Self::NotImplemented(_) | Self::Internal(_) => "INTERNAL",
        }
    }

    /// 422 的字段明细。`details` 只承载数组形式的结构化校验信息。
    #[must_use]
    pub fn field_errors(&self) -> Option<Vec<FieldError>> {
        match self {
            Self::Validation(fields) => Some(fields.clone()),
            Self::StockInsufficient(details) => Some(details.clone()),
            Self::MinOrderNotMet { gap_cent } => Some(vec![FieldError::new(
                "min_order",
                format!("还差 {gap_cent} 分达到起送额"),
            )]),
            Self::CouponUnavailable(reason) => {
                Some(vec![FieldError::new("coupon", reason.clone())])
            }
            Self::CouponDuplicate { coupon_id } => Some(vec![FieldError::new(
                "coupons",
                format!("同一活动券（{coupon_id}）每单限用一张"),
            )]),
            Self::PaymentAmountMismatch {
                expected_cent,
                actual_cent,
            } => Some(vec![FieldError::new(
                "amount",
                format!("应付 {expected_cent} 分，实付 {actual_cent} 分"),
            )]),
            Self::PaymentChannelDisabled { payment_method } => Some(vec![FieldError::new(
                "payment_method",
                format!("支付方式 {payment_method} 未开通或不适用于该客户"),
            )]),
            // 只在 details 标渠道类别，不回显渠道原始报文/错误码。
            Self::PaymentChannelRejected { channel } => Some(vec![FieldError::new(
                "channel",
                format!("支付渠道 {channel} 拒绝了本次请求（未扣款，可稍后重试）"),
            )]),
            Self::CourierUnavailable { courier_id } => Some(vec![FieldError::new(
                "courier_id",
                format!("配送员 {courier_id} 不存在、已停用或身份已停用"),
            )]),
            Self::SignQtyMismatch { details } => Some(details.clone()),
            Self::RecoveryExceedsPayable {
                receivable_cent,
                recovery_cent,
            } => Some(vec![FieldError::new(
                "recovery_items",
                format!("回收合计 {recovery_cent} 分超过原应收 {receivable_cent} 分"),
            )]),
            Self::RecoveryProductDisabled {
                index,
                recovery_product_id,
            } => Some(vec![FieldError::at(
                *index,
                format!("recovery_items[{index}].recovery_product_id"),
                format!("回收商品 {recovery_product_id} 已停用"),
            )]),
            Self::SignNoReceivedQty => Some(vec![FieldError::new(
                "items",
                "至少一行实收数量必须大于 0；整单拒收请走拒收登记（M3-08）",
            )]),
            Self::RecoveryNotAllowed { index } => Some(vec![FieldError::at(
                *index,
                format!("recovery_items[{index}].recovery_product_id"),
                "在线支付或零元订单不得使用回收抵扣",
            )]),
            Self::ReturnQtyExceeds { details } => Some(details.clone()),
            Self::CollectionExceedsReceivable {
                receivable_cent,
                confirmed_cent,
                amount_cent,
            } => Some(vec![FieldError::new(
                "amount_cent",
                format!(
                    "应收 {receivable_cent} 分，已确认 {confirmed_cent} 分，本次 {amount_cent} 分超过待上交 {} 分",
                    receivable_cent - confirmed_cent
                ),
            )]),
            Self::AfterSaleQtyExceeds { details }
            | Self::AfterSaleAmountExceeds { details }
            | Self::RefundAmountExceeds { details }
            | Self::PurchaseOverReceipt { details }
            | Self::PurchaseReturnQtyExceeded { details }
            | Self::StockCountDispositionRequired { details }
            | Self::TransferQtyExceeded { details }
            | Self::OutboundLossReasonRequired { details }
            | Self::InvoiceQuotaExceeded { details }
            | Self::InvoiceTitleInvalid { details }
            | Self::InvoiceRedFlushExceeded { details }
            | Self::InvoiceAttachmentRequired { details }
            | Self::ReconAmountMismatch { details } => Some(details.clone()),
            Self::SupplierDisabled { supplier_id } => Some(vec![FieldError::new(
                "supplier_id",
                format!("供应商 {supplier_id} 已停用"),
            )]),
            Self::TransferSameWarehouse => Some(vec![FieldError::new(
                "to_warehouse_id",
                "调出仓与调入仓不能相同",
            )]),
            Self::SettingsLegacyWriteRemoved { details }
            | Self::PaymentMerchantIdentityLocked { details }
            | Self::RequestFieldUnknown { details }
            | Self::PaymentConfigIncomplete { details }
            | Self::PaymentCapabilityNotReady { details }
            | Self::CallbackUrlNotCanonical { details }
            | Self::AttestationInvalid { details }
            | Self::PlatformKeyInvalid { details }
            | Self::PlatformKeyConflict { details } => {
                if details.is_empty() {
                    None
                } else {
                    Some(details.clone())
                }
            }
            Self::ConfigVersionConflict { .. } => {
                Some(vec![FieldError::new("expected_version", "stale")])
            }
            Self::DraftRevisionConflict { .. } => {
                Some(vec![FieldError::new("expected_draft_revision", "stale")])
            }
            Self::CustomerPayDisabled => Some(vec![FieldError::new(
                "customers.online_pay_enabled",
                "disabled",
            )]),
            Self::CustomerDisabled => Some(vec![FieldError::new("customers.status", "disabled")]),
            Self::RetireWindowConfirmRequired => {
                Some(vec![FieldError::new("extended_retire", "required")])
            }
            Self::RetireWindowOutOfRange => {
                Some(vec![FieldError::new("retire_window_hours", "out_of_range")])
            }
            Self::WechatPhoneUnbound => Some(vec![FieldError::new(
                "phone",
                "当前微信尚未绑定可用手机号，请授权手机号后重试",
            )]),
            _ => None,
        }
    }

    /// 配置中心全局版本 CAS 冲突时放在信封顶层的 `current_version`。
    #[must_use]
    pub fn current_version(&self) -> Option<i64> {
        match self {
            Self::ConfigVersionConflict { current_version } => Some(*current_version),
            _ => None,
        }
    }

    /// 配置中心草稿版本 CAS 冲突时放在信封顶层的 `current_draft_revision`。
    #[must_use]
    pub fn current_draft_revision(&self) -> Option<i64> {
        match self {
            Self::DraftRevisionConflict {
                current_draft_revision,
            } => Some(*current_draft_revision),
            _ => None,
        }
    }

    /// 409 的当前状态与允许动作（渲染时平铺到响应顶层）。
    #[must_use]
    pub fn conflict(&self) -> Option<(&str, &[String])> {
        match self {
            Self::StateConflict {
                current_status,
                allowed_actions,
            }
            | Self::QuoteExpired {
                current_status,
                allowed_actions,
            }
            | Self::QuoteChanged {
                current_status,
                allowed_actions,
            }
            | Self::CancellationNotAllowed {
                current_status,
                allowed_actions,
            } => Some((current_status.as_str(), allowed_actions.as_slice())),
            Self::TransferNotAllowed {
                current_status,
                allowed_actions,
            }
            | Self::NoteVersionVoid {
                current_status,
                allowed_actions,
            }
            | Self::PrintJobInflight {
                current_status,
                allowed_actions,
            }
            | Self::PurchaseCancelNotAllowed {
                current_status,
                allowed_actions,
            }
            | Self::ReceiptAlreadyConfirmed {
                current_status,
                allowed_actions,
            }
            | Self::StockCountBookChanged {
                current_status,
                allowed_actions,
            }
            | Self::TransferVarianceAlreadyClosed {
                current_status,
                allowed_actions,
            }
            | Self::InvoiceAlreadyIssued {
                current_status,
                allowed_actions,
            }
            | Self::SettlementPeriodOverlap {
                current_status,
                allowed_actions,
            } => Some((current_status.as_str(), allowed_actions.as_slice())),
            _ => None,
        }
    }

    /// 报价过期：固定语义，避免调用方各写一份 `current_status`。
    #[must_use]
    pub fn quote_expired() -> Self {
        Self::QuoteExpired {
            current_status: "expired".to_owned(),
            allowed_actions: vec!["requote".to_owned()],
        }
    }

    /// 报价版本变化：需要用户重新确认，可选重新取价或按新版本提交。
    #[must_use]
    pub fn quote_changed() -> Self {
        Self::QuoteChanged {
            current_status: "changed".to_owned(),
            allowed_actions: vec!["requote".to_owned(), "submit".to_owned()],
        }
    }

    /// 送货单版本已作废：固定语义，`current_status='void'`，前端只刷新到新版本（N3）。
    #[must_use]
    pub fn note_version_void() -> Self {
        Self::NoteVersionVoid {
            current_status: "void".to_owned(),
            allowed_actions: vec!["reissue".to_owned()],
        }
    }

    /// 同一版本已有进行中打印任务：固定语义，`current_status='pending'`（M3 §4.4）。
    #[must_use]
    pub fn print_job_inflight() -> Self {
        Self::PrintJobInflight {
            current_status: "pending".to_owned(),
            allowed_actions: vec!["confirm_print".to_owned()],
        }
    }

    /// 429 / 数据库瞬时超时的 `Retry-After` 秒数；其他错误没有该语义。
    #[must_use]
    pub fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Self::RateLimited {
                retry_after_seconds,
            } => Some(*retry_after_seconds),
            Self::DbLockTimeout => Some(1),
            Self::PaymentIdentityLockTimeout => Some(2),
            Self::DbStatementTimeout => Some(1),
            Self::SettingsWriteFenceActive => Some(30),
            _ => None,
        }
    }

    /// 只进日志、不回显给客户端的内部细节。
    #[must_use]
    pub fn internal_detail(&self) -> Option<&str> {
        match self {
            Self::Internal(detail) => Some(detail.as_str()),
            Self::NotImplemented(target) => Some(target),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_conflict_exposes_flat_fields() {
        let err = AppError::StateConflict {
            current_status: "pending_payment".to_owned(),
            allowed_actions: vec!["cancel".to_owned()],
        };

        assert_eq!(err.http_status(), 409);
        assert_eq!(err.code(), "STATE_CONFLICT");

        let (current_status, allowed_actions) = err.conflict().expect("409 必须带状态与动作");
        assert_eq!(current_status, "pending_payment");
        assert_eq!(allowed_actions, ["cancel".to_owned()]);
    }

    #[test]
    fn validation_carries_field_level_array() {
        let err = AppError::Validation(vec![FieldError::new("qty", "库存不足")]);

        assert_eq!(err.http_status(), 422);
        assert_eq!(err.code(), "VALIDATION_FAILED");
        assert_eq!(err.field_errors().unwrap()[0].field, "qty");
        // 409 专属字段不得出现在其他错误上
        assert!(err.conflict().is_none());
    }

    #[test]
    fn rate_limited_carries_retry_after() {
        let err = AppError::RateLimited {
            retry_after_seconds: 42,
        };

        assert_eq!(err.http_status(), 429);
        assert_eq!(err.code(), "RATE_LIMITED");
        assert_eq!(err.retry_after_seconds(), Some(42));
        assert_eq!(AppError::InvalidCredentials.http_status(), 401);
        assert_eq!(AppError::InvalidCredentials.code(), "INVALID_CREDENTIALS");

        // 数据库瞬时超时：统一 503 受控错误 + 可重试提示，不带 409 的 current_status/allowed_actions。
        assert_eq!(AppError::DbLockTimeout.http_status(), 503);
        assert_eq!(AppError::DbLockTimeout.code(), "DB_LOCK_TIMEOUT");
        assert_eq!(AppError::DbLockTimeout.retry_after_seconds(), Some(1));
        assert_eq!(AppError::PaymentIdentityLockTimeout.http_status(), 503);
        assert_eq!(
            AppError::PaymentIdentityLockTimeout.code(),
            "DB_LOCK_TIMEOUT"
        );
        assert_eq!(
            AppError::PaymentIdentityLockTimeout.retry_after_seconds(),
            Some(2)
        );
        assert_eq!(AppError::DbStatementTimeout.http_status(), 503);
        assert_eq!(AppError::DbStatementTimeout.code(), "DB_STATEMENT_TIMEOUT");
        assert_eq!(AppError::DbStatementTimeout.retry_after_seconds(), Some(1));
    }

    #[test]
    fn m2_validation_codes_carry_field_details() {
        let stock = AppError::StockInsufficient(vec![FieldError::new("items[0]", "缺 5 瓶")]);
        assert_eq!(stock.http_status(), 422);
        assert_eq!(stock.code(), "STOCK_INSUFFICIENT");
        assert_eq!(stock.field_errors().unwrap()[0].field, "items[0]");
        assert!(stock.conflict().is_none(), "422 不带 current_status");

        let min_order = AppError::MinOrderNotMet { gap_cent: 1200 };
        assert_eq!(min_order.http_status(), 422);
        assert_eq!(min_order.code(), "MIN_ORDER_NOT_MET");
        assert_eq!(min_order.field_errors().unwrap()[0].field, "min_order");

        let coupon = AppError::CouponUnavailable("未达门槛".to_owned());
        assert_eq!(coupon.code(), "COUPON_UNAVAILABLE");
        assert_eq!(coupon.field_errors().unwrap()[0].field, "coupon");

        let duplicate = AppError::CouponDuplicate { coupon_id: 9 };
        assert_eq!(duplicate.http_status(), 422);
        assert_eq!(duplicate.code(), "COUPON_DUPLICATE");
        assert_eq!(duplicate.field_errors().unwrap()[0].field, "coupons");

        let mismatch = AppError::PaymentAmountMismatch {
            expected_cent: 10_000,
            actual_cent: 9_900,
        };
        assert_eq!(mismatch.code(), "PAYMENT_AMOUNT_MISMATCH");
        assert_eq!(mismatch.field_errors().unwrap()[0].field, "amount");

        let disabled = AppError::PaymentChannelDisabled {
            payment_method: "online".to_owned(),
        };
        assert_eq!(disabled.http_status(), 422);
        assert_eq!(disabled.code(), "PAYMENT_CHANNEL_DISABLED");
        assert_eq!(disabled.field_errors().unwrap()[0].field, "payment_method");
    }

    #[test]
    fn m2_conflict_codes_flatten_state_on_top_level() {
        let expired = AppError::quote_expired();
        assert_eq!(expired.http_status(), 409);
        assert_eq!(expired.code(), "QUOTE_EXPIRED");
        assert_eq!(expired.conflict().unwrap().0, "expired");
        assert!(expired.field_errors().is_none(), "409 不得带 details");

        let changed = AppError::quote_changed();
        assert_eq!(changed.http_status(), 409);
        assert_eq!(changed.code(), "QUOTE_CHANGED");
        let (status, actions) = changed.conflict().unwrap();
        assert_eq!(status, "changed");
        assert_eq!(actions, ["requote".to_owned(), "submit".to_owned()]);

        let cancel = AppError::CancellationNotAllowed {
            current_status: "pending_print".to_owned(),
            allowed_actions: vec![],
        };
        assert_eq!(cancel.http_status(), 409);
        assert_eq!(cancel.code(), "CANCELLATION_NOT_ALLOWED");
        assert_eq!(cancel.conflict().unwrap().0, "pending_print");
        assert!(cancel.field_errors().is_none());
    }

    #[test]
    fn m3_codes_split_into_409_and_422_shapes() {
        // 422：字段级明细走 details[]，不带 current_status
        let courier = AppError::CourierUnavailable { courier_id: 12 };
        assert_eq!(courier.http_status(), 422);
        assert_eq!(courier.code(), "COURIER_UNAVAILABLE");
        assert_eq!(courier.field_errors().unwrap()[0].field, "courier_id");
        assert!(courier.conflict().is_none());

        let sign = AppError::SignQtyMismatch {
            details: vec![
                FieldError::new("items[0].qty_received", "实收超过订单量"),
                FieldError::new("actual_collected_cent", "在线已付不得再收款"),
            ],
        };
        assert_eq!(sign.http_status(), 422);
        assert_eq!(sign.code(), "SIGN_QTY_MISMATCH");
        assert_eq!(sign.field_errors().unwrap().len(), 2);
        assert!(sign.conflict().is_none());

        let recovery = AppError::RecoveryProductDisabled {
            index: 1,
            recovery_product_id: 7,
        };
        assert_eq!(recovery.http_status(), 422);
        assert_eq!(recovery.code(), "RECOVERY_PRODUCT_DISABLED");
        assert_eq!(
            recovery.field_errors().unwrap()[0].field,
            "recovery_items[1].recovery_product_id"
        );

        let exceeded = AppError::RecoveryExceedsPayable {
            receivable_cent: 48_000,
            recovery_cent: 50_000,
        };
        assert_eq!(exceeded.http_status(), 422);
        assert_eq!(exceeded.code(), "RECOVERY_EXCEEDS_PAYABLE");
        assert_eq!(exceeded.field_errors().unwrap()[0].field, "recovery_items");
        assert!(exceeded.conflict().is_none(), "422 不带 current_status");

        // 409：current_status 与 allowed_actions 平铺顶层，不带 details
        let transfer = AppError::TransferNotAllowed {
            current_status: "delivering".to_owned(),
            allowed_actions: vec![],
        };
        assert_eq!(transfer.http_status(), 409);
        assert_eq!(transfer.code(), "TRANSFER_NOT_ALLOWED");
        assert_eq!(transfer.conflict().unwrap().0, "delivering");
        assert!(transfer.field_errors().is_none());

        let void = AppError::note_version_void();
        assert_eq!(void.http_status(), 409);
        assert_eq!(void.code(), "NOTE_VERSION_VOID");
        let (status, actions) = void.conflict().unwrap();
        assert_eq!(status, "void");
        assert_eq!(actions, ["reissue".to_owned()]);
        assert!(void.field_errors().is_none(), "409 不得带 details");

        let inflight = AppError::print_job_inflight();
        assert_eq!(inflight.http_status(), 409);
        assert_eq!(inflight.code(), "PRINT_JOB_INFLIGHT");
        assert_eq!(inflight.conflict().unwrap().0, "pending");
        assert!(inflight.field_errors().is_none(), "409 不得带 details");
    }

    #[test]
    fn not_implemented_is_reported_as_internal() {
        let err = AppError::NotImplemented("platform::next_document_no");

        assert_eq!(err.http_status(), 500);
        assert_eq!(err.code(), "INTERNAL");
        assert_eq!(
            err.internal_detail(),
            Some("platform::next_document_no"),
            "占位目标只进日志，不进响应"
        );
    }
}
