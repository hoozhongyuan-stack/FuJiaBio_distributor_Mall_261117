//! customer 模块：客户档案、审核、等级、归属、地址、支付方式、公司分组名、
//! 业务员邀请、拜访打卡与跟进记录（唯一写入主权）。
//!
//! 依据 PRD §3、§4 与 `design/delivery-plan.md` M1：
//! - 审核通过前任何渠道都不得返回采购报价（U01）：本模块只提供资格事实，
//!   取价由 `pricing` 模块按资格决定是否报价；
//! - 支付方式取「店铺已启用 ∩ 客户获准」的交集（U19）；
//! - 公司分组名是**纯检索字段**，不参与权限、价格、对账与业绩（C02/U24）；
//! - 扫码只记录来源，不建立或改变归属；后台转移必须留记录（U02）；
//! - 打卡只接受现场拍照（库层 `source='camera'`），与文字跟进彼此独立（U18）。
//!
//! 门面不开启事务：事务句柄由用例层传入（`AGENTS.md` 分层约定）。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, CustomerId, CustomerLevelId, FileId, IdentityId, Money, TransactionHandle,
    UserId,
};
use chrono::{DateTime, Utc};

const MAX_COMPANY_NAME_CHARS: usize = 100;
const MAX_STORE_SHORT_NAME_CHARS: usize = 60;
const MAX_GROUP_NAME_CHARS: usize = 60;
const MAX_CONTACT_NAME_CHARS: usize = 40;
const MAX_PHONE_CHARS: usize = 20;
const MAX_REJECT_REASON_CHARS: usize = 200;
const MAX_LEVEL_NAME_CHARS: usize = 40;
const MAX_LEVEL_SORT_NO: i32 = 99_999;

/// 客户档案状态。取值与 `customers.status` 的 CHECK 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomerStatus {
    Pending,
    Approved,
    Rejected,
    Disabled,
}

impl CustomerStatus {
    pub const ALL: [Self; 4] = [
        Self::Pending,
        Self::Approved,
        Self::Rejected,
        Self::Disabled,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Disabled => "disabled",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == raw)
    }

    /// 只有「审核通过且正常」的客户才允许看价与采购（PRD §3.2）。
    #[must_use]
    pub const fn can_purchase(self) -> bool {
        matches!(self, Self::Approved)
    }

    /// 409 时平铺给前端的允许动作。
    #[must_use]
    pub const fn allowed_actions(self) -> &'static [&'static str] {
        match self {
            Self::Pending => &["approve", "reject"],
            Self::Approved => &["transfer", "disable", "price.edit"],
            Self::Rejected => &["resubmit"],
            Self::Disabled => &["enable"],
        }
    }
}

impl std::fmt::Display for CustomerStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一组可用支付方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PaymentMethodSet {
    pub cod: bool,
    pub online: bool,
}

impl PaymentMethodSet {
    #[must_use]
    pub const fn new(cod: bool, online: bool) -> Self {
        Self { cod, online }
    }

    /// 交集：客户自购与代客下单都只看「店铺启用 ∩ 客户获准」（PRD §3.3、U19）。
    #[must_use]
    pub const fn intersect(self, other: Self) -> Self {
        Self {
            cod: self.cod && other.cod,
            online: self.online && other.online,
        }
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        !self.cod && !self.online
    }

    /// 对外字面量，顺序固定（cod 在前）。
    #[must_use]
    pub fn methods(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.cod {
            out.push("cod");
        }
        if self.online {
            out.push("online");
        }
        out
    }
}

/// 客户档案视图（不含凭据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerProfile {
    pub customer_id: CustomerId,
    pub identity_id: IdentityId,
    pub identity_code: String,
    pub level_id: Option<CustomerLevelId>,
    pub level_name: Option<String>,
    pub discount_bps: Option<i32>,
    pub company_name: String,
    pub store_short_name: String,
    /// 公司分组名：纯检索字段（C02）。
    pub group_name: String,
    pub contact_name: String,
    pub phone: String,
    pub status: CustomerStatus,
    pub salesperson_id: Option<IdentityId>,
    pub payment: PaymentMethodSet,
    pub reject_reason: Option<String>,
    pub first_approved_at: Option<DateTime<Utc>>,
    /// 最近一次注册审核的操作人（users.id）与时间。
    pub reviewed_by: Option<UserId>,
    pub reviewed_by_name: Option<String>,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl CustomerProfile {
    /// 能否查看采购价格：仅「审核通过且正常」。
    #[must_use]
    pub fn can_view_price(&self) -> bool {
        self.status.can_purchase()
    }
}

/// 身份基础事实（业务员校验、自审阻断用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityProfile {
    pub user_id: UserId,
    pub kind: String,
    pub status: String,
}

/// 客户等级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerLevel {
    pub level_id: CustomerLevelId,
    pub name: String,
    pub discount_bps: i32,
    pub sort_no: i32,
    pub active: bool,
    /// 归属该等级的已通过客户数（客户等级页「已通过客户数」）。
    pub customer_count: i64,
    /// 引用该等级的商品等级价条数（sku_level_prices，用于与商品等级价对齐核对）。
    pub level_price_count: i64,
}

/// 新建/编辑客户等级的入参。
#[derive(Debug, Clone)]
pub struct CustomerLevelInput {
    pub name: String,
    pub discount_bps: i32,
    pub sort_no: i32,
    pub active: bool,
}

/// 客户基础资料编辑入参（不含等级/归属/支付方式）。
#[derive(Debug, Clone)]
pub struct CustomerProfileUpdate {
    pub company_name: String,
    pub store_short_name: String,
    pub group_name: String,
    pub contact_name: String,
    pub phone: String,
}

/// 客户注册/重新申请入参。
///
/// L9：`invite_token` 是邀请凭据，不得经 `Debug` 外泄，因此不 derive `Debug`。
#[derive(Clone)]
pub struct CustomerApplicationInput {
    pub company_name: String,
    pub store_short_name: String,
    pub group_name: String,
    pub contact_name: String,
    pub phone: String,
    pub invite_token: Option<String>,
}

impl std::fmt::Debug for CustomerApplicationInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomerApplicationInput")
            .field("company_name", &self.company_name)
            .field("store_short_name", &self.store_short_name)
            .field("group_name", &self.group_name)
            .field("contact_name", &self.contact_name)
            .field("phone", &self.phone)
            .field("invite_token", &"<redacted>")
            .finish()
    }
}

/// 审核结论。
#[derive(Debug, Clone)]
pub enum ReviewDecision {
    /// 通过：必须指定等级，支付方式至少一项（PRD §3.3）。
    Approve {
        level_id: CustomerLevelId,
        payment: PaymentMethodSet,
        salesperson_id: Option<IdentityId>,
    },
    /// 驳回：必须填原因；客户可查看原因并重新申请。
    Reject { reason: String },
}

/// 审核结果。
#[derive(Debug, Clone)]
pub struct ReviewOutcome {
    pub customer_id: CustomerId,
    pub status: CustomerStatus,
    pub ownership_changed: bool,
    pub before: CustomerProfile,
    /// 审核更新后的实际档案快照（审计 `after_data` 必须取它，避免与库不一致）。
    pub after: CustomerProfile,
    pub reviewed_by: Option<UserId>,
    pub reviewed_by_name: Option<String>,
    pub reviewed_at: Option<DateTime<Utc>>,
}

/// 注册申请提交结果（含提交前状态与业务员归属，供归因门禁判断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplicationSubmitOutcome {
    pub customer_id: CustomerId,
    pub status: CustomerStatus,
    pub previous_status: Option<CustomerStatus>,
    pub previous_salesperson_id: Option<IdentityId>,
}

/// 注册申请邀请归因结果（供审计；不包含明文 token）。
///
/// `result` 取值：`no_token` / `state_not_eligible` / `invalid_token` /
/// `inactive_salesperson` / `attributed` / `reassigned` / `kept_existing`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteAttributionOutcome {
    pub invite_id: Option<i64>,
    pub from_salesperson_id: Option<IdentityId>,
    pub to_salesperson_id: Option<IdentityId>,
    pub result: &'static str,
}

/// 注册申请结果（申请档案 + 邀请归因审计信息）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerApplicationResult {
    pub customer_id: CustomerId,
    pub status: CustomerStatus,
    pub invite_attribution: InviteAttributionOutcome,
}

/// 归因用的有效邀请候选（不含 token）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InviteAttributionCandidate {
    pub invite_id: i64,
    pub salesperson_id: IdentityId,
}

/// 归属变更记录（只追加）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipChange {
    pub customer_id: CustomerId,
    pub from_salesperson_id: Option<IdentityId>,
    pub to_salesperson_id: IdentityId,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}

/// 客户地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerAddress {
    pub address_id: i64,
    pub receiver: String,
    pub phone: String,
    pub province: String,
    pub city: String,
    pub district: String,
    pub detail: String,
    pub area_id: Option<i64>,
    pub is_default: bool,
}

/// 地址入参。
#[derive(Debug, Clone)]
pub struct AddressInput {
    pub receiver: String,
    pub phone: String,
    pub province: String,
    pub city: String,
    pub district: String,
    pub detail: String,
    pub area_id: Option<i64>,
    pub is_default: bool,
}

/// 业务员邀请（太阳码）。
///
/// L9：`token` 是邀请凭据，不得经 `Debug` 外泄，因此**不 derive `Debug`**。
#[derive(Clone, PartialEq, Eq)]
pub struct SalespersonInvite {
    pub invite_id: i64,
    pub token: String,
    pub salesperson_id: IdentityId,
    pub share_target: String,
    pub share_ref: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for SalespersonInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SalespersonInvite")
            .field("invite_id", &self.invite_id)
            .field("token", &"<redacted>")
            .field("salesperson_id", &self.salesperson_id)
            .field("share_target", &self.share_target)
            .field("share_ref", &self.share_ref)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl SalespersonInvite {
    /// 太阳码承载不透明 token，不暴露数字/字母邀请码。
    #[must_use]
    pub fn sun_code_payload(&self) -> String {
        format!("invite:{}", self.token)
    }
}

/// 扫码结果：只告诉来源业务员，不改归属。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteResolution {
    pub salesperson_id: IdentityId,
    /// 业务员档案姓名；未建档或姓名为空时为 `None`（前端用中性文案）。
    pub salesperson_name: Option<String>,
    pub ownership_changed: bool,
    pub current_owner_id: Option<IdentityId>,
    /// 该邀请现在是否可归因到来源业务员——绑定身份 `kind=salesperson` 且 `status=active`。
    /// `false` 时附不含敏感信息的不可归因原因码 `attribution_blocked_reason`。
    pub attributable: bool,
    /// 不可归因原因码：`inactive_salesperson`（绑定身份 kind≠salesperson 或 status≠active）；
    /// 可归因时为 `None`。
    pub attribution_blocked_reason: Option<&'static str>,
}

/// 拜访打卡入参。`source` 由接口固定为 `camera`，不接受相册或文件导入。
#[derive(Debug, Clone)]
pub struct VisitInput {
    pub customer_id: CustomerId,
    pub salesperson_id: IdentityId,
    /// 当前登录用户（上传者本人校验用）。
    pub user_id: UserId,
    pub latitude: f64,
    pub longitude: f64,
    pub address_text: String,
    pub photo_file_id: FileId,
}

/// 一条拜访打卡。
#[derive(Debug, Clone, PartialEq)]
pub struct VisitRecord {
    pub visit_id: i64,
    pub customer_id: CustomerId,
    pub salesperson_id: IdentityId,
    pub latitude: f64,
    pub longitude: f64,
    pub address_text: String,
    pub photo_file_id: FileId,
    pub checked_in_at: DateTime<Utc>,
}

/// 跟进记录入参。
#[derive(Debug, Clone)]
pub struct FollowUpInput {
    pub customer_id: CustomerId,
    pub salesperson_id: IdentityId,
    pub content: String,
}

/// 一条跟进记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUpRecord {
    pub follow_up_id: i64,
    pub customer_id: CustomerId,
    pub salesperson_id: IdentityId,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

/// 客户交接写 SQL 的归属条件：期望原归属（并发保护）+ 范围归属（本人复核）。
#[derive(Debug, Clone, Copy, Default)]
pub struct TransferGuard {
    pub expected_owner: Option<IdentityId>,
    pub scope_owner: Option<IdentityId>,
}

/// 拜访 / 跟进记录的查询范围（业务员范围 + 客户当前归属 + 时间窗口）。
#[derive(Debug, Clone, Default)]
pub struct RecordScope {
    pub customer_id: Option<CustomerId>,
    /// 记录业务员过滤（受限业务员范围固定为本人，全部范围按可选入参）。
    pub salesperson_id: Option<IdentityId>,
    /// 客户当前归属过滤（受限业务员范围固定为本人，避免交接后仍读到旧客户记录）。
    pub customer_owner_id: Option<IdentityId>,
    /// 早于该时间的记录不返回（`months_limit` 时间窗口）。
    pub since: Option<DateTime<Utc>>,
    pub limit: i64,
}

/// 客户列表筛选。
#[derive(Debug, Clone, Default)]
pub struct CustomerFilter {
    pub status: Option<CustomerStatus>,
    pub level_id: Option<CustomerLevelId>,
    pub salesperson_id: Option<IdentityId>,
    pub unassigned_only: bool,
    /// 公司名 / 门店简称 / 公司分组名 / 联系人或电话的模糊检索。
    pub keyword: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 客户期初应收应付入参（正数应收、负数应付）。
#[derive(Debug, Clone)]
pub struct OpeningBalanceInput {
    pub customer_id: CustomerId,
    pub receivable_cent: i64,
    pub note: String,
}

/// customer 数据入口（写入主权的唯一出口）。
pub trait CustomerRepository: Send + Sync + std::fmt::Debug {
    fn shop_payment_methods<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<PaymentMethodSet, AppError>> {
        Box::pin(async {
            Err(AppError::Internal(
                "shop payment switches must be read from ConfigSnapshot".to_owned(),
            ))
        })
    }

    /// 整单起送额（分）；0 表示不限（`ConfigSnapshot.trade.min_order_cent`）。
    fn shop_min_order_cent<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::Internal(
                "shop min order must be read from ConfigSnapshot".to_owned(),
            ))
        })
    }

    /// 在线支付超时分钟数（`ConfigSnapshot.trade.pay_timeout_minutes`，默认 30）。
    ///
    /// 下单时按当时的配置算出 `orders.pay_deadline_at`（§7.2 / S6）。
    fn shop_pay_timeout_minutes<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::Internal(
                "shop pay timeout must be read from ConfigSnapshot".to_owned(),
            ))
        })
    }

    /// 售后自助天数（`ConfigSnapshot.trade.after_sale_days`，默认 7）。
    ///
    /// 签收通知的「售后截止日」= `signed_at + after_sale_days`（M3-12 节点 6）。
    fn shop_after_sale_days<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async {
            Err(AppError::Internal(
                "shop after sale days must be read from ConfigSnapshot".to_owned(),
            ))
        })
    }

    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>>;

    fn find_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>>;

    /// 按手机号定位客户（期初应收应付导入按手机号匹配）。
    fn find_by_phone<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>>;

    /// 批量读取客户档案（批量支付方式的范围校验与前后值审计）。
    fn find_by_ids<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_ids: &'a [CustomerId],
    ) -> BoxFuture<'a, Result<Vec<CustomerProfile>, AppError>>;

    /// 身份基础事实（存在性、kind、status、所属用户）。
    fn identity_profile<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<IdentityProfile>, AppError>>;

    /// 首次申请建立档案；驳回后重新申请把状态改回 `pending`（同一账号只有一份有效申请）。
    ///
    /// 返回提交后档案与提交前状态/归属，供门面判断是否允许写入邀请归因。
    fn submit_application<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        input: &'a CustomerApplicationInput,
    ) -> BoxFuture<'a, Result<ApplicationSubmitOutcome, AppError>>;

    /// 注册归因：按期望原归属条件更新业务员归属，并追加归属变更记录。
    ///
    /// 仅用于新建申请或驳回重提（覆盖旧归属）；返回 `true` 表示实际写入变更。
    #[allow(clippy::too_many_arguments)]
    fn assign_owner_for_application<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        expected_owner: Option<IdentityId>,
        salesperson_id: IdentityId,
        reason: &'a str,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 按 token 查找有效邀请（active 且未过期），不写命中、不改归属。
    fn find_active_invite_by_token<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Option<InviteAttributionCandidate>, AppError>>;

    /// 记录注册申请邀请命中（不写归属）。
    fn record_invite_hit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        invite_id: i64,
        user_id: Option<UserId>,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 审核：条件更新（只允许从 `pending` 迁移），受影响行数为 0 时返回当前状态。
    fn review<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        decision: &'a ReviewDecision,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>>;

    fn list<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a CustomerFilter,
    ) -> BoxFuture<'a, Result<(Vec<CustomerProfile>, i64), AppError>>;

    /// 批量设置支付方式：以勾选结果替换所选客户的原设置（PRD §3.3）。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    fn replace_payment_methods<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_ids: &'a [CustomerId],
        payment: PaymentMethodSet,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 客户交接：校验原归属与目标业务员，写 `customers.salesperson_id` 与变更记录。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    fn transfer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        guard: TransferGuard,
        to_salesperson_id: IdentityId,
        reason: &'a str,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<CustomerProfile, AppError>>;

    fn ownership_changes<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<OwnershipChange>, AppError>>;

    fn levels<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        active_only: bool,
    ) -> BoxFuture<'a, Result<Vec<CustomerLevel>, AppError>>;

    fn upsert_level<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        level_id: Option<CustomerLevelId>,
        input: &'a CustomerLevelInput,
    ) -> BoxFuture<'a, Result<CustomerLevel, AppError>>;

    /// 编辑客户基础资料（公司名/门店简称/分组名/联系人/手机号）。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    fn update_profile<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        input: &'a CustomerProfileUpdate,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<CustomerProfile, AppError>>;

    /// 启用/停用客户：条件更新（approved ↔ disabled），0 行返回当前状态。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    fn set_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        target: CustomerStatus,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>>;

    /// 调整客户等级：条件更新（仅 approved / disabled 可调），0 行返回当前状态。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    fn assign_level<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        level_id: CustomerLevelId,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>>;

    fn addresses<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<CustomerAddress>, AppError>>;

    fn save_address<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: Option<i64>,
        input: &'a AddressInput,
    ) -> BoxFuture<'a, Result<CustomerAddress, AppError>>;

    fn delete_address<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    fn set_default_address<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: i64,
    ) -> BoxFuture<'a, Result<CustomerAddress, AppError>>;

    fn create_invite<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: IdentityId,
        share_target: &'a str,
        share_ref: Option<&'a str>,
    ) -> BoxFuture<'a, Result<SalespersonInvite, AppError>>;

    /// 扫码：只记录命中；不写归属（U02）。
    fn resolve_invite<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token: &'a str,
        user_id: Option<UserId>,
        customer_id: Option<CustomerId>,
    ) -> BoxFuture<'a, Result<InviteResolution, AppError>>;

    fn add_visit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a VisitInput,
    ) -> BoxFuture<'a, Result<VisitRecord, AppError>>;

    fn visits<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        scope: &'a RecordScope,
    ) -> BoxFuture<'a, Result<Vec<VisitRecord>, AppError>>;

    fn add_follow_up<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a FollowUpInput,
    ) -> BoxFuture<'a, Result<FollowUpRecord, AppError>>;

    fn follow_ups<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        scope: &'a RecordScope,
    ) -> BoxFuture<'a, Result<Vec<FollowUpRecord>, AppError>>;

    /// 按公司分组名统计「成交客户数」：按客户账号去重，不按分组计 1（U24）。
    ///
    /// `owner` 是数据范围过滤（`None` = 不限）：受限组只能统计自己名下客户（安全复核 M1）。
    fn count_customers_by_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_name: &'a str,
        owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 期初应收应付（导入用；整批事务内调用）。
    fn upsert_opening_balance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a OpeningBalanceInput,
        import_batch_id: Option<i64>,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 期初库存导入需要按旧编码找规格（客户/商品模板也允许指定旧编码）。
    fn find_level_by_name<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<CustomerLevelId>, AppError>>;

    /// 期初导入客户：按已存在的客户身份建立/更新一份已审核档案（C29）。
    #[allow(clippy::too_many_arguments)]
    fn upsert_imported_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        company_name: &'a str,
        contact_name: &'a str,
        phone: &'a str,
        group_name: &'a str,
        level_id: Option<CustomerLevelId>,
        payment: PaymentMethodSet,
    ) -> BoxFuture<'a, Result<CustomerId, AppError>>;
}

/// customer 门面：其他模块与 HTTP 层只经此访问客户能力。
#[derive(Debug, Clone)]
pub struct CustomerFacade {
    repo: Arc<dyn CustomerRepository>,
    snapshot_sync: Arc<std::sync::RwLock<Option<Arc<dyn b2b_core::settings_config::SnapshotSync>>>>,
}

impl CustomerFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn CustomerRepository>) -> Self {
        Self {
            repo,
            snapshot_sync: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// 注入配置快照源：注入后 4 个店铺配置读取改走快照，未注入时回退仓储默认实现。
    #[must_use]
    pub fn with_snapshot_sync(
        self,
        sync: Arc<dyn b2b_core::settings_config::SnapshotSync>,
    ) -> Self {
        self.set_snapshot_sync(sync);
        self
    }

    /// 设置/更新快照源（供装配层在注入密钥环后统一重绑工作流）。
    pub fn set_snapshot_sync(&self, sync: Arc<dyn b2b_core::settings_config::SnapshotSync>) {
        *self
            .snapshot_sync
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sync);
    }

    fn snapshot_sync_source(&self) -> Option<Arc<dyn b2b_core::settings_config::SnapshotSync>> {
        self.snapshot_sync
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub async fn shop_payment_methods(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<PaymentMethodSet, AppError> {
        if let Some(sync) = self.snapshot_sync_source() {
            let snap = sync.sync_throttled_with_tx(tx).await?;
            return Ok(PaymentMethodSet {
                cod: snap.trade.cod_enabled,
                online: snap.payment.online_pay_enabled,
            });
        }
        self.repo.shop_payment_methods(tx).await
    }

    pub async fn shop_min_order_cent(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<i64, AppError> {
        if let Some(sync) = self.snapshot_sync_source() {
            let snap = sync.sync_throttled_with_tx(tx).await?;
            return Ok(snap.trade.min_order_cent);
        }
        self.repo.shop_min_order_cent(tx).await
    }

    pub async fn shop_pay_timeout_minutes(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<i64, AppError> {
        if let Some(sync) = self.snapshot_sync_source() {
            let snap = sync.sync_throttled_with_tx(tx).await?;
            return Ok(i64::from(snap.trade.pay_timeout_minutes));
        }
        self.repo.shop_pay_timeout_minutes(tx).await
    }

    pub async fn shop_after_sale_days(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<i64, AppError> {
        if let Some(sync) = self.snapshot_sync_source() {
            let snap = sync.sync_throttled_with_tx(tx).await?;
            return Ok(i64::from(snap.trade.after_sale_days));
        }
        self.repo.shop_after_sale_days(tx).await
    }

    pub async fn find_by_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<CustomerProfile>, AppError> {
        self.repo.find_by_identity(tx, identity_id).await
    }

    pub async fn find_by_id(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Option<CustomerProfile>, AppError> {
        self.repo.find_by_id(tx, customer_id).await
    }

    pub async fn find_by_phone(
        &self,
        tx: &mut dyn TransactionHandle,
        phone: &str,
    ) -> Result<Option<CustomerProfile>, AppError> {
        self.repo.find_by_phone(tx, phone).await
    }

    pub async fn find_by_ids(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_ids: &[CustomerId],
    ) -> Result<Vec<CustomerProfile>, AppError> {
        self.repo.find_by_ids(tx, customer_ids).await
    }

    pub async fn identity_profile(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<IdentityProfile>, AppError> {
        self.repo.identity_profile(tx, identity_id).await
    }

    /// 业务员目标校验：必须存在、`kind=salesperson` 且启用，否则 422。
    pub async fn ensure_active_salesperson(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: IdentityId,
        field: &str,
    ) -> Result<(), AppError> {
        let identity = self.repo.identity_profile(tx, salesperson_id).await?;
        let reason = match identity {
            None => Some("业务员不存在"),
            Some(profile) if profile.kind != "salesperson" => Some("该身份不是业务员"),
            Some(profile) if profile.status != "active" => Some("业务员已停用"),
            Some(_) => None,
        };
        if let Some(reason) = reason {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                field, reason,
            )]));
        }
        Ok(())
    }

    /// 注册/重新申请：公司名、联系人、手机号必填，分组名可空。
    ///
    /// 邀请归因门禁：
    /// - 仅新建申请（无既有档案）与 `rejected` 驳回重提允许写归属；`pending`/`approved`/`disabled` 忽略 token；
    /// - 邀请必须 active 且未过期，归属业务员身份必须 `kind=salesperson` 且 `status=active`，否则忽略 token；
    /// - 有效归因先记录命中，再按期望原归属写入（驳回重提可覆盖旧业务员并留归属变更记录）。
    ///
    /// token 无效/过期/停用/业务员停用均不阻断注册。
    pub async fn submit_application(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
        input: &CustomerApplicationInput,
    ) -> Result<CustomerApplicationResult, AppError> {
        validate_application(input)?;
        let invite_token = input
            .invite_token
            .as_deref()
            .map(str::trim)
            .filter(|token| !token.is_empty());
        let submitted = self.repo.submit_application(tx, identity_id, input).await?;
        let previous_owner = submitted.previous_salesperson_id;
        let mut attribution = InviteAttributionOutcome {
            invite_id: None,
            from_salesperson_id: previous_owner,
            to_salesperson_id: previous_owner,
            result: "no_token",
        };
        if let Some(token) = invite_token {
            let eligible = matches!(
                submitted.previous_status,
                None | Some(CustomerStatus::Rejected)
            );
            if !eligible {
                attribution.result = "state_not_eligible";
            } else {
                match self.repo.find_active_invite_by_token(tx, token).await? {
                    None => {
                        attribution.result = "invalid_token";
                    }
                    Some(candidate) => {
                        attribution.invite_id = Some(candidate.invite_id);
                        let owner = self
                            .repo
                            .identity_profile(tx, candidate.salesperson_id)
                            .await?;
                        let active = owner.as_ref().is_some_and(|profile| {
                            profile.kind == "salesperson" && profile.status == "active"
                        });
                        if !active {
                            attribution.result = "inactive_salesperson";
                        } else {
                            let user_id = self
                                .repo
                                .identity_profile(tx, identity_id)
                                .await?
                                .map(|profile| profile.user_id);
                            self.repo
                                .record_invite_hit(
                                    tx,
                                    candidate.invite_id,
                                    user_id,
                                    submitted.customer_id,
                                )
                                .await?;
                            if previous_owner == Some(candidate.salesperson_id) {
                                attribution.result = "kept_existing";
                            } else {
                                let changed = self
                                    .repo
                                    .assign_owner_for_application(
                                        tx,
                                        submitted.customer_id,
                                        previous_owner,
                                        candidate.salesperson_id,
                                        "注册申请邀请归因",
                                        user_id,
                                    )
                                    .await?;
                                if !changed {
                                    return Err(AppError::Internal(
                                        "邀请归因写入失败：客户归属已变化".to_owned(),
                                    ));
                                }
                                attribution.to_salesperson_id = Some(candidate.salesperson_id);
                                attribution.result = if previous_owner.is_none() {
                                    "attributed"
                                } else {
                                    "reassigned"
                                };
                            }
                        }
                    }
                }
            }
        }
        Ok(CustomerApplicationResult {
            customer_id: submitted.customer_id,
            status: submitted.status,
            invite_attribution: attribution,
        })
    }

    pub async fn review(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        decision: &ReviewDecision,
        actor_user_id: Option<UserId>,
    ) -> Result<ReviewOutcome, AppError> {
        if let ReviewDecision::Reject { reason } = decision {
            if reason.trim().is_empty() {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "reject_reason",
                    "驳回必须填写原因",
                )]));
            }
            if reason.trim().chars().count() > MAX_REJECT_REASON_CHARS {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "reject_reason",
                    format!("驳回原因不能超过 {MAX_REJECT_REASON_CHARS} 字"),
                )]));
            }
        }
        if let ReviewDecision::Approve {
            payment,
            level_id,
            salesperson_id,
        } = decision
        {
            if payment.is_empty() {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "payment_methods",
                    "审核通过时至少开放一种支付方式",
                )]));
            }
            let levels = self.repo.levels(tx, false).await?;
            let level = levels
                .into_iter()
                .find(|level| level.level_id == *level_id)
                .ok_or_else(|| {
                    AppError::Validation(vec![b2b_core::FieldError::new(
                        "level_id",
                        "客户等级不存在",
                    )])
                })?;
            if !level.active {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "level_id",
                    "已停用的客户等级不能分配给客户",
                )]));
            }
            if let Some(salesperson_id) = salesperson_id {
                self.ensure_active_salesperson(tx, *salesperson_id, "salesperson_id")
                    .await?;
            }
        }

        let before = self
            .repo
            .find_by_id(tx, customer_id)
            .await?
            .ok_or(AppError::NotFound)?;

        // 阻断自审：审核人与客户当前归属业务员属于同一 user_id。
        if before.status == CustomerStatus::Pending {
            if let (Some(actor_user_id), Some(owner_identity)) =
                (actor_user_id, before.salesperson_id)
            {
                if let Some(owner) = self.repo.identity_profile(tx, owner_identity).await? {
                    if owner.user_id == actor_user_id {
                        return Err(AppError::Forbidden);
                    }
                }
            }
        }

        let reviewed = self
            .repo
            .review(tx, customer_id, decision, actor_user_id)
            .await?;

        match reviewed {
            Ok(profile) => {
                let ownership_changed = match decision {
                    ReviewDecision::Approve { salesperson_id, .. } => {
                        salesperson_id.is_some_and(|to| Some(to) != before.salesperson_id)
                    }
                    ReviewDecision::Reject { .. } => false,
                };
                let reviewed_by = profile.reviewed_by;
                let reviewed_by_name = profile.reviewed_by_name.clone();
                let reviewed_at = profile.reviewed_at;
                Ok(ReviewOutcome {
                    customer_id,
                    status: profile.status,
                    ownership_changed,
                    before,
                    after: profile,
                    reviewed_by,
                    reviewed_by_name,
                    reviewed_at,
                })
            }
            Err(current) => Err(AppError::StateConflict {
                current_status: current.as_str().to_owned(),
                allowed_actions: current
                    .allowed_actions()
                    .iter()
                    .map(|action| (*action).to_owned())
                    .collect(),
            }),
        }
    }

    pub async fn list(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &CustomerFilter,
    ) -> Result<(Vec<CustomerProfile>, i64), AppError> {
        self.repo.list(tx, filter).await
    }

    /// 批量设置支付方式：勾选结果替换所选客户的原设置，其他客户不受影响。
    ///
    /// `scope_owner` 非空时由仓储层在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn replace_payment_methods(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_ids: &[CustomerId],
        payment: PaymentMethodSet,
        scope_owner: Option<IdentityId>,
    ) -> Result<u64, AppError> {
        if customer_ids.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "customer_ids",
                "至少选择一个客户",
            )]));
        }
        if payment.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "payment_methods",
                "至少选择一种支付方式",
            )]));
        }
        self.repo
            .replace_payment_methods(tx, customer_ids, payment, scope_owner)
            .await
    }

    pub async fn transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        to_salesperson_id: IdentityId,
        reason: &str,
        actor_user_id: Option<UserId>,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        self.ensure_active_salesperson(tx, to_salesperson_id, "to_salesperson_id")
            .await?;
        let before = self
            .repo
            .find_by_id(tx, customer_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if !before.status.can_purchase() {
            return Err(AppError::StateConflict {
                current_status: before.status.as_str().to_owned(),
                allowed_actions: before
                    .status
                    .allowed_actions()
                    .iter()
                    .map(|action| (*action).to_owned())
                    .collect(),
            });
        }
        self.repo
            .transfer(
                tx,
                customer_id,
                TransferGuard {
                    expected_owner: before.salesperson_id,
                    scope_owner,
                },
                to_salesperson_id,
                reason,
                actor_user_id,
            )
            .await
    }

    pub async fn ownership_changes(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Vec<OwnershipChange>, AppError> {
        self.repo.ownership_changes(tx, customer_id).await
    }

    pub async fn levels(
        &self,
        tx: &mut dyn TransactionHandle,
        active_only: bool,
    ) -> Result<Vec<CustomerLevel>, AppError> {
        self.repo.levels(tx, active_only).await
    }

    pub async fn upsert_level(
        &self,
        tx: &mut dyn TransactionHandle,
        level_id: Option<CustomerLevelId>,
        input: &CustomerLevelInput,
    ) -> Result<CustomerLevel, AppError> {
        if input.name.trim().is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "name",
                "等级名称不能为空",
            )]));
        }
        if input.name.trim().chars().count() > MAX_LEVEL_NAME_CHARS {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "name",
                format!("等级名称不能超过 {MAX_LEVEL_NAME_CHARS} 字"),
            )]));
        }
        if !(1..=1000).contains(&input.discount_bps) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "discount_bps",
                "默认折扣必须在 1 到 1000 之间（10 折 = 1000）",
            )]));
        }
        if !(0..=MAX_LEVEL_SORT_NO).contains(&input.sort_no) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "sort_no",
                format!("排序必须为 0 到 {MAX_LEVEL_SORT_NO} 的整数"),
            )]));
        }
        self.repo.upsert_level(tx, level_id, input).await
    }

    /// 编辑客户基础资料：公司名、联系人、手机号必填；分组名/门店简称可空。
    ///
    /// `scope_owner` 非空时由仓储层在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn update_profile(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        input: &CustomerProfileUpdate,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        let mut errors = Vec::new();
        if input.company_name.trim().is_empty() {
            errors.push(b2b_core::FieldError::new(
                "company_name",
                "公司名称不能为空",
            ));
        } else if input.company_name.trim().chars().count() > MAX_COMPANY_NAME_CHARS {
            errors.push(b2b_core::FieldError::new(
                "company_name",
                format!("公司名称不能超过 {MAX_COMPANY_NAME_CHARS} 字"),
            ));
        }
        if input.store_short_name.trim().chars().count() > MAX_STORE_SHORT_NAME_CHARS {
            errors.push(b2b_core::FieldError::new(
                "store_short_name",
                format!("门店简称不能超过 {MAX_STORE_SHORT_NAME_CHARS} 字"),
            ));
        }
        if input.group_name.trim().chars().count() > MAX_GROUP_NAME_CHARS {
            errors.push(b2b_core::FieldError::new(
                "group_name",
                format!("公司分组名不能超过 {MAX_GROUP_NAME_CHARS} 字"),
            ));
        }
        if input.contact_name.trim().is_empty() {
            errors.push(b2b_core::FieldError::new("contact_name", "联系人不能为空"));
        } else if input.contact_name.trim().chars().count() > MAX_CONTACT_NAME_CHARS {
            errors.push(b2b_core::FieldError::new(
                "contact_name",
                format!("联系人不能超过 {MAX_CONTACT_NAME_CHARS} 字"),
            ));
        }
        let phone = input.phone.trim();
        if phone.len() < 6
            || phone.len() > MAX_PHONE_CHARS
            || !phone.bytes().all(|byte| byte.is_ascii_digit())
        {
            errors.push(b2b_core::FieldError::new(
                "phone",
                format!("手机号必须是 6 到 {MAX_PHONE_CHARS} 位数字"),
            ));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        self.repo
            .update_profile(tx, customer_id, input, scope_owner)
            .await
    }

    /// 启用/停用客户：仅 approved ↔ disabled 可迁移，其余状态返回 409 平铺。
    ///
    /// `scope_owner` 非空时由仓储层在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn set_status(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        target: CustomerStatus,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        if !matches!(target, CustomerStatus::Approved | CustomerStatus::Disabled) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "status",
                "只支持启用（approved）或停用（disabled）",
            )]));
        }
        let current = self
            .repo
            .find_by_id(tx, customer_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if current.status == target {
            return Err(state_conflict(current.status));
        }
        match self
            .repo
            .set_status(tx, customer_id, target, scope_owner)
            .await?
        {
            Ok(profile) => Ok(profile),
            Err(status) => Err(state_conflict(status)),
        }
    }

    /// 调整客户等级：等级必须存在且启用；仅 approved / disabled 客户可调。
    ///
    /// `scope_owner` 非空时由仓储层在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn assign_level(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        level_id: CustomerLevelId,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        let levels = self.repo.levels(tx, false).await?;
        let level = levels
            .into_iter()
            .find(|level| level.level_id == level_id)
            .ok_or_else(|| {
                AppError::Validation(vec![b2b_core::FieldError::new(
                    "level_id",
                    "客户等级不存在",
                )])
            })?;
        if !level.active {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "level_id",
                "已停用的客户等级不能分配给客户",
            )]));
        }
        match self
            .repo
            .assign_level(tx, customer_id, level_id, scope_owner)
            .await?
        {
            Ok(profile) => Ok(profile),
            Err(status) => Err(state_conflict(status)),
        }
    }

    pub async fn addresses(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> Result<Vec<CustomerAddress>, AppError> {
        self.repo.addresses(tx, customer_id).await
    }

    pub async fn save_address(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: Option<i64>,
        input: &AddressInput,
    ) -> Result<CustomerAddress, AppError> {
        validate_address(input)?;
        self.repo
            .save_address(tx, customer_id, address_id, input)
            .await
    }

    pub async fn delete_address(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.delete_address(tx, customer_id, address_id).await
    }

    pub async fn set_default_address(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: i64,
    ) -> Result<CustomerAddress, AppError> {
        self.repo
            .set_default_address(tx, customer_id, address_id)
            .await
    }

    pub async fn create_invite(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: IdentityId,
        share_target: &str,
        share_ref: Option<&str>,
    ) -> Result<SalespersonInvite, AppError> {
        if !matches!(share_target, "home" | "product" | "page") {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "share_target",
                "分享目标只支持 home / product / page",
            )]));
        }
        self.repo
            .create_invite(tx, salesperson_id, share_target, share_ref)
            .await
    }

    pub async fn resolve_invite(
        &self,
        tx: &mut dyn TransactionHandle,
        token: &str,
        user_id: Option<UserId>,
        customer_id: Option<CustomerId>,
    ) -> Result<InviteResolution, AppError> {
        self.repo
            .resolve_invite(tx, token, user_id, customer_id)
            .await
    }

    pub async fn add_visit(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &VisitInput,
    ) -> Result<VisitRecord, AppError> {
        if !(-90.0..=90.0).contains(&input.latitude) || !(-180.0..=180.0).contains(&input.longitude)
        {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "location",
                "定位坐标不合法，请重新获取现场定位",
            )]));
        }
        self.repo.add_visit(tx, input).await
    }

    pub async fn visits(
        &self,
        tx: &mut dyn TransactionHandle,
        mut scope: RecordScope,
    ) -> Result<Vec<VisitRecord>, AppError> {
        scope.limit = scope.limit.clamp(1, 200);
        self.repo.visits(tx, &scope).await
    }

    pub async fn add_follow_up(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &FollowUpInput,
    ) -> Result<FollowUpRecord, AppError> {
        let trimmed = input.content.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 500 {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "content",
                "跟进内容必须是 1 到 500 字的非空文字",
            )]));
        }
        self.repo.add_follow_up(tx, input).await
    }

    pub async fn follow_ups(
        &self,
        tx: &mut dyn TransactionHandle,
        mut scope: RecordScope,
    ) -> Result<Vec<FollowUpRecord>, AppError> {
        scope.limit = scope.limit.clamp(1, 200);
        self.repo.follow_ups(tx, &scope).await
    }

    pub async fn count_customers_by_group(
        &self,
        tx: &mut dyn TransactionHandle,
        group_name: &str,
        owner: Option<IdentityId>,
    ) -> Result<i64, AppError> {
        self.repo
            .count_customers_by_group(tx, group_name, owner)
            .await
    }

    pub async fn upsert_opening_balance(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &OpeningBalanceInput,
        import_batch_id: Option<i64>,
    ) -> Result<(), AppError> {
        self.repo
            .upsert_opening_balance(tx, input, import_batch_id)
            .await
    }

    pub async fn find_level_by_name(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
    ) -> Result<Option<CustomerLevelId>, AppError> {
        self.repo.find_level_by_name(tx, name).await
    }

    /// 期初导入客户：档案直接置为已审核，支付方式按店铺交集取可用项。
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_imported_customer(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
        company_name: &str,
        contact_name: &str,
        phone: &str,
        group_name: &str,
        level_id: Option<CustomerLevelId>,
        payment: PaymentMethodSet,
    ) -> Result<CustomerId, AppError> {
        if company_name.trim().is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "company_name",
                "公司名称不能为空",
            )]));
        }
        self.repo
            .upsert_imported_customer(
                tx,
                identity_id,
                company_name.trim(),
                contact_name.trim(),
                phone.trim(),
                group_name.trim(),
                level_id,
                payment,
            )
            .await
    }
}

/// 客户自购/代客下单时的有效支付方式：店铺启用 ∩ 客户获准。
pub fn effective_payment_methods(
    shop: PaymentMethodSet,
    customer: PaymentMethodSet,
) -> PaymentMethodSet {
    shop.intersect(customer)
}

/// 期初应收应付：正数应收、负数应付，零不需要建档。
pub fn opening_balance_value(receivable_cent: i64) -> Money {
    Money::from_cent(receivable_cent)
}

fn state_conflict(status: CustomerStatus) -> AppError {
    AppError::StateConflict {
        current_status: status.as_str().to_owned(),
        allowed_actions: status
            .allowed_actions()
            .iter()
            .map(|action| (*action).to_owned())
            .collect(),
    }
}

fn validate_application(input: &CustomerApplicationInput) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if input.company_name.trim().is_empty() {
        errors.push(b2b_core::FieldError::new(
            "company_name",
            "公司名称不能为空",
        ));
    } else if input.company_name.trim().chars().count() > MAX_COMPANY_NAME_CHARS {
        errors.push(b2b_core::FieldError::new(
            "company_name",
            format!("公司名称不能超过 {MAX_COMPANY_NAME_CHARS} 字"),
        ));
    }
    if input.store_short_name.trim().chars().count() > MAX_STORE_SHORT_NAME_CHARS {
        errors.push(b2b_core::FieldError::new(
            "store_short_name",
            format!("门店简称不能超过 {MAX_STORE_SHORT_NAME_CHARS} 字"),
        ));
    }
    if input.group_name.trim().chars().count() > MAX_GROUP_NAME_CHARS {
        errors.push(b2b_core::FieldError::new(
            "group_name",
            format!("公司分组名不能超过 {MAX_GROUP_NAME_CHARS} 字"),
        ));
    }
    if input.contact_name.trim().is_empty() {
        errors.push(b2b_core::FieldError::new("contact_name", "联系人不能为空"));
    } else if input.contact_name.trim().chars().count() > MAX_CONTACT_NAME_CHARS {
        errors.push(b2b_core::FieldError::new(
            "contact_name",
            format!("联系人不能超过 {MAX_CONTACT_NAME_CHARS} 字"),
        ));
    }
    let phone = input.phone.trim();
    if phone.len() < 6
        || phone.len() > MAX_PHONE_CHARS
        || !phone.bytes().all(|byte| byte.is_ascii_digit())
    {
        errors.push(b2b_core::FieldError::new(
            "phone",
            format!("手机号必须是 6 到 {MAX_PHONE_CHARS} 位数字"),
        ));
    }
    if let Some(token) = input.invite_token.as_deref() {
        let token = token.trim();
        if token.chars().count() > 128 {
            errors.push(b2b_core::FieldError::new(
                "invite_token",
                "邀请 token 不能超过 128 字符",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_address(input: &AddressInput) -> Result<(), AppError> {
    let mut errors = Vec::new();
    for (field, value) in [
        ("receiver", &input.receiver),
        ("phone", &input.phone),
        ("province", &input.province),
        ("city", &input.city),
        ("district", &input.district),
        ("detail", &input.detail),
    ] {
        if value.trim().is_empty() {
            errors.push(b2b_core::FieldError::new(field, "地址必填项不能为空"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payment_intersection_requires_both_sides() {
        let shop = PaymentMethodSet::new(true, true);
        // U19：客户只获准 COD → 交集只有 COD。
        assert_eq!(
            effective_payment_methods(shop, PaymentMethodSet::new(true, false)).methods(),
            ["cod"]
        );
        // 店铺未开在线支付，即使客户两项都获准也只显示 COD。
        assert_eq!(
            effective_payment_methods(
                PaymentMethodSet::new(true, false),
                PaymentMethodSet::new(true, true)
            )
            .methods(),
            ["cod"]
        );
        assert_eq!(
            effective_payment_methods(shop, PaymentMethodSet::new(true, true)).methods(),
            ["cod", "online"]
        );
        assert!(
            effective_payment_methods(shop, PaymentMethodSet::default()).is_empty(),
            "两边无交集时必须为空，结算禁止提交"
        );
    }

    #[test]
    fn only_approved_customers_can_view_price_and_purchase() {
        for status in CustomerStatus::ALL {
            assert_eq!(status.can_purchase(), status == CustomerStatus::Approved);
        }
        // 驳回状态可重新申请（不是死状态）。
        assert!(
            CustomerStatus::Rejected
                .allowed_actions()
                .contains(&"resubmit")
        );
        assert!(
            CustomerStatus::Pending
                .allowed_actions()
                .contains(&"approve")
        );
        // 停用后可重新启用（PC 后台客户管理「启用账号」）。
        assert_eq!(CustomerStatus::Disabled.allowed_actions(), &["enable"]);
        assert!(
            CustomerStatus::Approved
                .allowed_actions()
                .contains(&"disable")
        );
    }

    #[test]
    fn status_literals_match_database_check() {
        assert_eq!(
            CustomerStatus::ALL.map(CustomerStatus::as_str),
            ["pending", "approved", "rejected", "disabled"]
        );
        for status in CustomerStatus::ALL {
            assert_eq!(CustomerStatus::from_literal(status.as_str()), Some(status));
        }
        assert_eq!(CustomerStatus::from_literal("frozen"), None);
    }

    #[test]
    fn invite_payload_is_opaque_token_not_numeric_code() {
        let invite = SalespersonInvite {
            invite_id: 1,
            token: "opaque-token".to_owned(),
            salesperson_id: IdentityId::new(2),
            share_target: "home".to_owned(),
            share_ref: None,
            expires_at: None,
        };
        assert_eq!(invite.sun_code_payload(), "invite:opaque-token");
        assert!(
            !invite
                .sun_code_payload()
                .chars()
                .all(|c| c.is_ascii_digit())
        );
    }

    #[test]
    fn salesperson_invite_debug_never_prints_the_token() {
        let invite = SalespersonInvite {
            invite_id: 1,
            token: "opaque-invite-token-value".to_owned(),
            salesperson_id: IdentityId::new(2),
            share_target: "home".to_owned(),
            share_ref: None,
            expires_at: None,
        };

        let rendered = format!("{invite:?}");
        assert!(
            !rendered.contains("opaque-invite-token-value"),
            "邀请令牌不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }

    #[test]
    fn opening_balance_keeps_sign() {
        assert_eq!(opening_balance_value(12_300).to_string(), "123.00");
        assert_eq!(opening_balance_value(-12_300).to_string(), "-123.00");
    }
}
