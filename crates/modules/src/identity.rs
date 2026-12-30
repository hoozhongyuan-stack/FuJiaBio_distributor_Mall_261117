//! identity 模块：账号、多重身份、会话、权限组四维范围。
//!
//! 依据 ADR-003：会话校验 = 进程内缓存（TTL 30s）+ 每请求读 `principal_auth_version`；
//! 权限变更必须同事务 bump `auth_version`，漏 bump 视为缺陷。
//! M0 尚未引入缓存层，因此每请求直接回表（ADR-003 §1 的 S1），
//! 登录时把版本快照写进 `sessions.auth_version`，请求到来时与 `principal_auth_version` 比对：
//! 不一致即判旧会话失效——这与「缓存里存版本」等价，且不依赖任何异步通知。
//!
//! 身份类型只有四种（与 `migrations/0001_init.sql` 的 `identities.kind` CHECK、
//! `contracts/openapi.yaml` 的 `Session.identities[].kind` 三处必须一致）：
//! 仓库、财务、运营、客服等后台岗位一律归 [`IdentityKind::Staff`]，差别只由
//! `permission_groups` 的四维数据范围表达，不新增身份类型——避免「一类岗位一个枚举」
//! 导致权限判断散落各处。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, IdentityId, SessionId, TransactionHandle, UserId};
use chrono::{DateTime, Utc};

/// 身份类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdentityKind {
    /// 客户（采购方）：小程序自购或业务员代客。
    Customer,
    /// 业务员：归属客户、代客下单、业绩归属。
    Salesperson,
    /// 配送员：抢单/派单、签收、代收交款。
    Courier,
    /// 后台员工：仓库、财务、运营、管理员统一归此类，能力由权限组决定。
    Staff,
}

impl IdentityKind {
    /// 全部取值，供契约/迁移一致性测试遍历。
    pub const ALL: [Self; 4] = [
        Self::Customer,
        Self::Salesperson,
        Self::Courier,
        Self::Staff,
    ];

    /// 落库与对外 JSON 使用的稳定字面量（不得随意改名，前后端与库约束都依赖它）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Salesperson => "salesperson",
            Self::Courier => "courier",
            Self::Staff => "staff",
        }
    }

    /// 由库/契约字面量解析。未收敛的旧类型（如 `warehouse`）一律视为非法，防止回潮。
    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == raw)
    }
}

impl std::fmt::Display for IdentityKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 身份状态。停用只作用于该身份，不影响同一账号的其他身份（C01 / U03）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStatus {
    Active,
    Disabled,
}

impl IdentityStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

/// 会话渠道：PC 后台（Cookie + CSRF）与小程序（Bearer 不透明令牌）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionChannel {
    Pc,
    Mini,
}

impl SessionChannel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pc => "pc",
            Self::Mini => "mini",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        match raw {
            "pc" => Some(Self::Pc),
            "mini" => Some(Self::Mini),
            _ => None,
        }
    }
}

/// 业务员维度（C21 四维之二）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SalespersonScope {
    /// 本人客户。
    SelfOnly,
    /// 后台指定的客户范围（M1 才建模指定关系，M0 视同本人）。
    Assigned,
    /// 全部。
    All,
}

impl SalespersonScope {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SelfOnly => "self",
            Self::Assigned => "assigned",
            Self::All => "all",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        match raw {
            "self" => Some(Self::SelfOnly),
            "assigned" => Some(Self::Assigned),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// 客户归属维度（C21 四维之三）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomerScope {
    /// 本人客户。
    Own,
    /// 全部客户。
    All,
}

impl CustomerScope {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::All => "all",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        match raw {
            "own" => Some(Self::Own),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// 四维数据范围（C21：仓库 / 业务员 / 客户归属 / 时间范围，缺一不可）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataScope {
    /// 授权仓库；`all_warehouses = false` 时按它过滤。
    pub warehouse_ids: Vec<i64>,
    /// 全部仓库（只读或可写由授权项表达，M0 只区分可见性）。
    pub all_warehouses: bool,
    pub salesperson_scope: SalespersonScope,
    pub customer_scope: CustomerScope,
    /// 近 N 月；`None` = 不限。
    pub months_limit: Option<i32>,
}

impl DataScope {
    /// 仓库维度的可见集合：`None` = 全部仓库；`Some(vec)` = 受限集合（可能为空，调用方必须 fail-closed）。
    #[must_use]
    pub fn visible_warehouses(&self) -> Option<&[i64]> {
        if self.all_warehouses {
            None
        } else {
            Some(&self.warehouse_ids)
        }
    }

    /// 客户类业务行的归属过滤：`own` 收敛为本人，`all` 不限。
    #[must_use]
    pub const fn customer_owner_filter(&self, viewer: IdentityId) -> Option<IdentityId> {
        match self.customer_scope {
            CustomerScope::Own => Some(viewer),
            CustomerScope::All => None,
        }
    }

    /// 拒绝全权的空范围：无仓库、无客户、近 1 月——用于「新建权限组未配置」的默认值。
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            warehouse_ids: Vec::new(),
            all_warehouses: false,
            salesperson_scope: SalespersonScope::SelfOnly,
            customer_scope: CustomerScope::Own,
            months_limit: Some(1),
        }
    }
}

/// 授权项编码全集。库层不写死枚举，改由本常量 + 契约约束，避免 M1 增项就改迁移。
pub const PERMISSION_CODES: &[&str] = &[
    "order.view",
    "order.edit",
    "order.approve",
    "refund.execute",
    "commission.settle",
    "delivery_fee.settle",
    "export.execute",
    "cost.view",
    "admin.identity",
    "admin.permission",
    // M1：客户、定价、目录与期初导入各自独立授权项（PRD §3.2 / §5.3 / §13.1）。
    "customer.view",
    "customer.approve",
    "customer.edit",
    "price.view",
    "price.edit",
    "catalog.edit",
    "import.execute",
    "sales.edit",
    // M2：优惠券配置（后台营销）独立授权项，避免与订单/客户权限混用。
    "marketing.view",
    "marketing.edit",
    // M5-01：营销装修（微页面/Banner/导航/弹窗）编辑与发布，与发券/改券分离。
    "marketing.decorate",
    // M3：履约四轴各自独立授权项（方案 §7.2 / D-M3-05）。
    // 「确认出库」不得并进 `order.edit`：扣库存与改单据必须职责分离。
    "outbound.confirm",   // 确认出库、退货入库验收（仓库维度）
    "print.execute",      // 打印视图、建任务、确认出纸、批量、打印设置
    "delivery.manage",    // 派单、发布/撤销抢单、强制转单、配送员档案、任务列表
    "collection.confirm", // 代收交款确认与列表（财务四维）
    "receipt.confirm",    // 纸质回单登记与核对（财务四维）
    // M4：逆向与账务权限项（方案 §5.3；退款/提成/配送费/导出复用既有码）。
    "after_sale.view",    // 后台售后列表与详情
    "after_sale.manage",  // 代客发起售后、受理/驳回、人工核对终结
    "after_sale.receive", // 仓库登记售后实收/可回库/破损（仓库范围）
    "invoice.manage",     // 发票申请受理/退回、登记开票、红冲、后台查询
    "purchase.view",      // 供应商/采购单/入库/退货/往来查询（全仓只读）
    "purchase.manage",    // 供应商档案、采购录单与确认（写限目标仓）
    "purchase.pay",       // 供应商付款/收回退款登记与确认
    "stock.operate",      // 盘点、缺货工单、调拨、报损/其他出库（仓库范围）
    "finance.reconcile",  // 客户/配送员/供应商对账与对账单确认
    // M4-09（P2-R2 收口）：员工上传附件的独立授权项；客户与配送员自助上传不受此限。
    "file.upload", // 员工上传附件（发票/售后举证/退款凭证/采购凭证）
    // M5-03：通知中心后台配置（模板/开关/人工重发；R12 全店）。
    "notification.manage",
    // M5-04：经营报表查看 / 快照重算（导出仍复用 export.execute）。
    "report.view",
    "report.manage",
    // M5-05：归档执行（批次创建/列表/详情）与冷表查询（独立授权项）。
    "archive.manage",
    "archive.view",
    // B2/S18：操作日志只读（仅超管；迁移不回填，由超管在权限组页手动授予）。
    "audit.view",
    // B3/S3：业务员档案读写统一授权项（迁移不回填，由管理组手动授予）。
    "salesman.manage",
    // B3/S6、S7：后台设置与加密凭据读写统一授权项（迁移不回填，引导账号受控授予）。
    "settings.manage",
    // B3/S10：协议管理读写统一授权项（迁移不回填，引导账号受控授予）。
    "agreement.manage",
    // B3/S9：素材与素材分组写授权项（迁移不回填，引导账号受控授予）；
    // marketing.decorate 保留为装修引用侧权限。
    "material.manage",
    // 配置中心：凭据读写专用授权项；不得加入引导授予集，只能带外或已持码者委派。
    "settings.credentials.manage",
];

/// 权限组（角色）。
///
/// 角色 = 权限组成员关系（`staff_credentials.group_id`）；权限 = `permissions`；
/// 数据范围 = 四维 [`DataScope`]；三者组合成一次授权判定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionGroupView {
    pub group_id: Option<i64>,
    pub name: String,
    pub permissions: Vec<String>,
    pub data: DataScope,
    pub can_view_cost: bool,
}

/// 后台权限组列表/详情行（含成员数，S4 只读展示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionGroupSummary {
    pub group_id: i64,
    pub name: String,
    pub permissions: Vec<String>,
    pub data: DataScope,
    pub can_view_cost: bool,
    pub member_count: i64,
    pub created_at: DateTime<Utc>,
}

impl PermissionGroupView {
    /// 无权限组（例如小程序客户身份）时的兜底：任何操作都拒绝。
    #[must_use]
    pub fn without_group() -> Self {
        Self {
            group_id: None,
            name: String::new(),
            permissions: Vec::new(),
            data: DataScope::deny_all(),
            can_view_cost: false,
        }
    }

    #[must_use]
    pub fn has_permission(&self, code: &str) -> bool {
        self.permissions.iter().any(|granted| granted == code)
    }

    /// 是否需要「查看成本」字段（T-07：未授权不返回成本字段，而不是返回后隐藏）。
    ///
    /// 两个来源必须同时满足（评审 N3）：权限组列 `can_view_cost` **且** 授权项含
    /// `cost.view`。只开列不授权项视为配置未完成，按不可见处理。
    #[must_use]
    pub fn cost_visible(&self) -> bool {
        self.can_view_cost && self.has_permission("cost.view")
    }

    /// 四类入口的授权判定：列表、详情、导出、附件分别校验（PRD §13.1 验收、C21）。
    ///
    /// 导出是**全局独立授权项**（T-07）：只有 `export.execute` 才算，且默认仅管理员与财务开启；
    /// 未授权时接口必须返回 403，不能只靠前端隐藏按钮。
    pub fn authorize(
        &self,
        viewer: IdentityId,
        entry: AccessEntry,
        permission: &str,
        target: &AccessTarget,
    ) -> Result<AccessGrant, AccessDenied> {
        if !self.has_permission(permission) {
            return Err(AccessDenied::MissingPermission(permission.to_owned()));
        }
        if entry == AccessEntry::Export && !self.has_permission("export.execute") {
            return Err(AccessDenied::ExportNotGranted);
        }

        if let WarehouseTarget::One(warehouse_id) = target.warehouse {
            let allowed =
                self.data.all_warehouses || self.data.warehouse_ids.contains(&warehouse_id.get());
            if !allowed {
                return Err(AccessDenied::WarehouseOutOfScope(warehouse_id.get()));
            }
        }

        if let SalespersonTarget::Specific(salesperson_id) = target.salesperson {
            let allowed = match self.data.salesperson_scope {
                SalespersonScope::All => true,
                // 指定关系在 M1 建模；M0 只有「指向本人」可放行。
                SalespersonScope::SelfOnly | SalespersonScope::Assigned => salesperson_id == viewer,
            };
            if !allowed {
                return Err(AccessDenied::SalespersonOutOfScope);
            }
        }

        if let CustomerOwnerTarget::Specific(owner_id) = target.customer_owner {
            let allowed = match self.data.customer_scope {
                CustomerScope::All => true,
                CustomerScope::Own => owner_id == viewer,
            };
            if !allowed {
                return Err(AccessDenied::CustomerOutOfScope);
            }
        }

        match (self.data.months_limit, target.months_back) {
            (Some(limit), MonthsBack::Months(months_back)) if months_back > limit => {
                return Err(AccessDenied::TimeRangeOutOfScope {
                    limit_months: limit,
                    requested_months: months_back,
                });
            }
            // 「显式不限」不能绕过月份上限：有上限时必须给出具体月份。
            (Some(limit), MonthsBack::Unbounded) => {
                return Err(AccessDenied::TimeRangeOutOfScope {
                    limit_months: limit,
                    requested_months: i32::MAX,
                });
            }
            _ => {}
        }

        Ok(AccessGrant {
            cost_visible: self.cost_visible(),
        })
    }
}

/// 四类入口（列表 / 详情 / 导出 / 附件）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessEntry {
    List,
    Detail,
    Export,
    Attachment,
}

impl AccessEntry {
    /// 四类入口的全集，测试逐项覆盖放行与拒绝。
    pub const ALL: [Self; 4] = [Self::List, Self::Detail, Self::Export, Self::Attachment];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Detail => "detail",
            Self::Export => "export",
            Self::Attachment => "attachment",
        }
    }
}

/// 仓库维度：必须显式声明「全部」或「指定仓库」，没有隐式默认（安全复核 M1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarehouseTarget {
    /// 显式声明不受仓库范围限制（仅限管理类操作或已按范围过滤的查询）。
    All,
    One(b2b_core::WarehouseId),
}

/// 业务员维度：必须显式声明「不限」或「指定业务员」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SalespersonTarget {
    Any,
    Specific(IdentityId),
}

/// 客户归属维度：必须显式声明「不限」或「指定归属业务员」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomerOwnerTarget {
    Any,
    Specific(IdentityId),
}

/// 时间范围：必须显式声明「不适用 / 不限 / 最近 N 个月」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonthsBack {
    /// 该操作不读取业务行（如权限组维护），时间维度不适用。
    NotApplicable,
    /// 显式不限时间；若权限组配置了 `months_limit` 则拒绝（不能借「不限」绕过）。
    Unbounded,
    Months(i32),
}

/// 数据范围判定目标。
///
/// **没有 `Default`**：调用方必须显式选择维度，缺参数不能退化成「跳过校验」（安全复核 M1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessTarget {
    pub warehouse: WarehouseTarget,
    pub salesperson: SalespersonTarget,
    pub customer_owner: CustomerOwnerTarget,
    pub months_back: MonthsBack,
}

impl AccessTarget {
    /// 管理类操作（不读取订单/客户业务行）：三个数据维度都显式声明不受限，时间维度不适用。
    ///
    /// 该构造函数是唯一「全放行」组合，只允许用于权限组、字典维护这类不触碰业务数据的入口；
    /// 需要按客户/仓库读取数据时必须用下面的专用构造函数。
    #[must_use]
    pub const fn administrative() -> Self {
        Self {
            warehouse: WarehouseTarget::All,
            salesperson: SalespersonTarget::Any,
            customer_owner: CustomerOwnerTarget::Any,
            months_back: MonthsBack::NotApplicable,
        }
    }

    /// 业务行入口：只判定授权项，具体范围由用例层按 `DataScope` 逐行过滤。
    ///
    /// 与 [`Self::administrative`] 的区别是**义务**：使用本构造的入口必须在同一请求内
    /// 按 `DataScope` 过滤返回行，范围为空时 fail-closed（架构测试与「受限范围组」
    /// 用例共同守住）。管理类入口（身份停用、权限组维护）才用 `administrative()`；
    /// 业务路由文件里不允许出现后者（安全复核：M2 订单列表重演）。
    #[must_use]
    pub const fn scoped_rows() -> Self {
        Self {
            warehouse: WarehouseTarget::All,
            salesperson: SalespersonTarget::Any,
            customer_owner: CustomerOwnerTarget::Any,
            months_back: MonthsBack::NotApplicable,
        }
    }

    /// 指定仓库。
    #[must_use]
    pub const fn for_warehouse(warehouse_id: b2b_core::WarehouseId) -> Self {
        Self {
            warehouse: WarehouseTarget::One(warehouse_id),
            ..Self::administrative()
        }
    }

    /// 指定业务员。
    #[must_use]
    pub const fn for_salesperson(salesperson_id: IdentityId) -> Self {
        Self {
            salesperson: SalespersonTarget::Specific(salesperson_id),
            ..Self::administrative()
        }
    }

    /// 指定客户归属。
    #[must_use]
    pub const fn for_customer_owner(owner_id: IdentityId) -> Self {
        Self {
            customer_owner: CustomerOwnerTarget::Specific(owner_id),
            ..Self::administrative()
        }
    }

    /// 指定时间范围（最近 N 个月）。
    #[must_use]
    pub const fn with_months(months: i32) -> Self {
        Self {
            months_back: MonthsBack::Months(months),
            ..Self::administrative()
        }
    }

    /// 显式不限时间（有 `months_limit` 的组会被拒绝）。
    #[must_use]
    pub const fn unbounded_months() -> Self {
        Self {
            months_back: MonthsBack::Unbounded,
            ..Self::administrative()
        }
    }
}

/// 授权判定结果：放行时只额外告诉调用方「成本字段是否可见」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessGrant {
    pub cost_visible: bool,
}

/// 拒绝原因。对外的统一错误码是 `FORBIDDEN`（403），原因只用于测试与审计。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccessDenied {
    #[error("缺少授权项 {0}")]
    MissingPermission(String),
    #[error("未获得导出授权")]
    ExportNotGranted,
    #[error("仓库 {0} 不在授权范围")]
    WarehouseOutOfScope(i64),
    #[error("业务员范围不足")]
    SalespersonOutOfScope,
    #[error("客户归属范围不足")]
    CustomerOutOfScope,
    #[error("时间范围超出授权：授权 {limit_months} 个月，请求 {requested_months} 个月")]
    TimeRangeOutOfScope {
        limit_months: i32,
        requested_months: i32,
    },
}

impl From<AccessDenied> for AppError {
    fn from(_denied: AccessDenied) -> Self {
        AppError::Forbidden
    }
}

/// 手机号命中的账号与身份行（M3-14 小程序登录激活 `courier` 身份用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneIdentityRecord {
    pub user_id: UserId,
    pub identity_id: IdentityId,
    /// `identities.kind`：`customer` / `courier` / `salesperson` / `staff`。
    pub kind: String,
    /// `identities.status`：`active` / `disabled`。
    pub status: String,
}

/// `wechat_user_bindings` 一行归属（B-14）。
///
/// 只承载绑定归属字段；绝不包含 `session_key`（`session_key` 无列、不落库）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WechatUserBinding {
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub unionid: Option<String>,
}

/// 会话快照：缓存内容的形态，权限判定必须配 `auth_version` 使用。
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub session_id: SessionId,
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub identity_kind: IdentityKind,
    /// 身份编号，如 `KH000001`（客户）、`YW000001`（业务员）。
    pub identity_code: String,
    /// 登录时快照的授权版本；与 `principal_auth_version.auth_version` 不一致即会话失效（ADR-003）。
    pub auth_version: i64,
    pub expires_at: DateTime<Utc>,
}

/// 一次请求拿到的会话全貌：快照 + 当前身份状态 + 当前授权版本 + 权限组。
#[derive(Debug, Clone)]
pub struct SessionView {
    pub session: SessionSnapshot,
    pub identity_status: IdentityStatus,
    pub current_auth_version: i64,
    pub group: PermissionGroupView,
}

impl SessionView {
    /// 登录后身份被停用、权限被改动（bump 版本）、会话被撤销，都会让旧会话失效。
    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.session.auth_version != self.current_auth_version
    }

    /// 每个请求都必须先过这道门：停用身份即使持有未过期令牌也拒绝（T-11、§14.2）。
    pub fn ensure_usable(&self) -> Result<(), AppError> {
        if !self.identity_status.is_active() {
            return Err(AppError::IdentityDisabled);
        }
        if self.is_stale() {
            // 版本不一致说明授权已变更，旧会话必须重新登录。
            return Err(AppError::AuthRequired);
        }
        Ok(())
    }
}

/// 新建会话的参数集合（令牌摘要 + 授权版本快照）。
///
/// L9：`token_hash` 是令牌摘要，按凭据对待，不得经 `Debug` 外泄，
/// 因此手写实现把它替换成 `<redacted>`。
#[derive(Clone)]
pub struct NewSession<'a> {
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub channel: SessionChannel,
    pub token_hash: &'a [u8],
    /// 登录时的 `principal_auth_version` 快照。
    pub auth_version: i64,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for NewSession<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewSession")
            .field("user_id", &self.user_id)
            .field("identity_id", &self.identity_id)
            .field("channel", &self.channel)
            .field("token_hash", &"<redacted>")
            .field("auth_version", &self.auth_version)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// 员工数据范围快照（异步任务无会话时按创建者 `user_id` 回读；只含范围，不含权限）。
#[derive(Debug, Clone)]
pub struct StaffDataScope {
    pub identity_id: IdentityId,
    pub data: DataScope,
}

/// 后台登录凭据（仅登录用例读取；口令摘要不出本结构）。
///
/// L9：口令摘要不得经 `Debug` 外泄，因此**不 derive `Debug`**，手写实现只打印业务字段。
#[derive(Clone)]
pub struct StaffLogin {
    pub identity_id: IdentityId,
    pub user_id: UserId,
    pub identity_code: String,
    pub password_hash: String,
    pub identity_status: IdentityStatus,
    pub group_id: Option<i64>,
}

impl std::fmt::Debug for StaffLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaffLogin")
            .field("identity_id", &self.identity_id)
            .field("user_id", &self.user_id)
            .field("identity_code", &self.identity_code)
            .field("password_hash", &"<redacted>")
            .field("identity_status", &self.identity_status)
            .field("group_id", &self.group_id)
            .finish()
    }
}

/// identity 数据入口（会话、授权版本、权限组、身份状态的唯一读写出入口）。
pub trait SessionRepository: Send + Sync + std::fmt::Debug {
    /// 按令牌摘要读取会话全貌（含当前授权版本与权限组）。
    ///
    /// 已过期/已撤销的会话返回 `None`；身份停用与版本失配由调用方用
    /// [`SessionView::ensure_usable`] 区分 401/403。
    fn load_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token_hash: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<SessionView>, AppError>>;

    /// 按后台用户 id 读取其 Staff 身份当前权限组的数据范围（异步导出 worker 无会话时
    /// 只用于按创建者范围过滤，不做权限重判；无 Staff 身份或未绑权限组返回 `None`）。
    fn load_staff_data_scope<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _user_id: UserId,
    ) -> BoxFuture<'a, Result<Option<StaffDataScope>, AppError>> {
        Box::pin(async { Ok(None) })
    }

    /// 读取身份当前授权版本。
    fn auth_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 权限/状态变更同事务调用：版本 +1 并返回新值。
    fn bump_auth_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 登录凭据查找（按登录名；不存在返回 `None`）。
    fn find_staff_login<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        login_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<StaffLogin>, AppError>>;

    /// 按身份读取后台登录口令摘要（敏感操作二次确认校验用；只读摘要，不返回明文）。
    fn find_staff_password_hash<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>>;

    /// 建立会话：只落令牌摘要与授权版本快照，明文令牌不落库。
    fn create_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionId, AppError>>;

    /// 撤销会话（退出登录）；返回是否真的撤销了一条有效会话。
    fn revoke_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 停用/启用身份，返回受影响行数（0 行说明状态已是目标值或身份不存在）。
    fn set_identity_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        status: IdentityStatus,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 读取身份当前状态；身份不存在返回 `None`（区分 404 与「已是目标态」）。
    fn identity_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<IdentityStatus>, AppError>>;

    /// 读取身份所属账号（通知业务员时按身份找账号）；身份不存在返回 `None`。
    ///
    /// 通知模块只拿得到账号 id，不得自己去读 `identities` 表（AGENTS.md R2），
    /// 因此这条反查由 identity 模块提供。
    fn user_id_of_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<UserId>, AppError>>;

    /// 统计持有某授权项且状态启用的身份数（`exclude` 用于排除即将停用的目标）。
    fn active_permission_holder_count<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        permission: &'a str,
        exclude: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 登录成功后回填 `staff_credentials.last_login_at`。
    fn touch_last_login<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 读取身份所属权限组；无组返回 `None`。
    fn load_permission_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>>;

    /// 按组 id 读取权限组（授权变更前后快照）。
    fn group_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>>;

    /// 后台权限组列表（含成员数，S4）。
    fn list_permission_groups<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<PermissionGroupSummary>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::list_permission_groups")) })
    }

    /// 后台权限组详情（含成员数，S4）。
    fn permission_group_summary<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupSummary>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::permission_group_summary",
            ))
        })
    }

    /// 覆写权限组的授权项，返回受影响行数。
    fn replace_group_permissions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
        permissions: &'a [String],
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 权限组下的全部身份（权限变更时逐个 bump 版本）。
    fn identities_in_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IdentityId>, AppError>>;

    /// 权限组是否含非 Staff 身份（`audit.view` 禁止授予非 Staff 组）。
    fn group_has_non_staff_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 按手机号读取该账号已有的全部身份行（只读；不存在返回空数组）。
    ///
    /// 小程序登录（M3-14）据此判断该手机号是否仅绑定 `courier` 身份。
    fn find_identities_by_phone<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PhoneIdentityRecord>, AppError>>;

    /// 期初导入客户时按手机号确保「账号 + 客户身份」存在（C29）。
    ///
    /// 返回 `(user_id, identity_id, created)`；已存在则复用，不覆盖手机号以外的资料。
    fn ensure_customer_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>>;

    /// 配送员档案按手机号确保「账号 + `courier` 身份」存在（M3-11）。
    ///
    /// 角色授予守卫：手机号命中既有用户时，若该用户已有任何非 `courier` 身份则拒绝
    /// （422，提示改用显式 `identity_id`）；只有无任何身份或仅已有 `courier` 身份时才复用/补建。
    /// 已有 `courier` 身份停用同样拒绝（422，需先启用身份）。
    /// 返回 `(user_id, identity_id, created)`（`created` 表示本次新建了 `courier` 身份）。
    fn ensure_courier_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>>;

    /// 业务员档案按手机号确保「账号 + `salesperson` 身份」存在（B3/S3）。
    ///
    /// 角色授予守卫：手机号命中既有用户时，若该用户已有任何非 `salesperson` 身份则拒绝
    /// （422，提示改用显式 `identity_id`）；只有无任何身份或仅已有 `salesperson` 身份时才复用/补建。
    /// 已有 `salesperson` 身份停用同样拒绝（422，需先启用身份）。
    /// 返回 `(user_id, identity_id, created)`（`created` 表示本次新建了 `salesperson` 身份）。
    fn ensure_salesperson_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>>;

    /// 同一 `(app_id, openid)` 首次绑定串行化锁（事务级 advisory lock，事务结束自动释放）。
    ///
    /// 必须在事务内第一条读 `wechat_user_bindings` 之前获取；全局锁顺序登记见 `AGENTS.md` R3。
    fn lock_wechat_binding<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _scope_key: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::lock_wechat_binding")) })
    }

    /// 按 `(app_id, openid)` 读取 `wechat_user_bindings` 绑定行。
    fn find_wechat_binding<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _app_id: &'a str,
        _openid: &'a str,
    ) -> BoxFuture<'a, Result<Option<WechatUserBinding>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::find_wechat_binding")) })
    }

    /// 首次写入绑定行；`ON CONFLICT (app_id, openid) DO NOTHING` 返回是否本次真正插入。
    #[allow(clippy::too_many_arguments)]
    fn insert_wechat_binding<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _app_id: &'a str,
        _openid: &'a str,
        _user_id: UserId,
        _identity_id: IdentityId,
        _unionid: Option<&'a str>,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::insert_wechat_binding")) })
    }

    /// 已绑定 openid 刷新 `last_login_at` 与 `unionid`（`COALESCE`），不触碰归属列。
    fn touch_wechat_binding<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _app_id: &'a str,
        _openid: &'a str,
        _unionid: Option<&'a str>,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::touch_wechat_binding")) })
    }

    /// 按主键读取身份行（含 `user_id`/`kind`/`status`）。
    fn find_identity_by_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<PhoneIdentityRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::find_identity_by_id")) })
    }
}

/// identity 门面。其他模块与 HTTP 层只经由本类型访问身份/会话能力。
#[derive(Debug, Clone)]
pub struct IdentityFacade {
    sessions: Arc<dyn SessionRepository>,
}

impl IdentityFacade {
    #[must_use]
    pub fn new(sessions: Arc<dyn SessionRepository>) -> Self {
        Self { sessions }
    }

    /// 按令牌读取会话快照（M0 每请求回表，不做缓存）。
    pub async fn load_session(
        &self,
        tx: &mut dyn TransactionHandle,
        token: &str,
    ) -> Result<Option<SessionView>, AppError> {
        // 只把摘要交给仓库，明文令牌不出本层（日志与缓存里都不出现）。
        self.sessions
            .load_session(tx, &b2b_core::auth::session_token_hash(token))
            .await
    }

    /// 按后台用户 id 读取 Staff 身份当前数据范围（异步导出 worker 用；不返回权限）。
    pub async fn load_staff_data_scope(
        &self,
        tx: &mut dyn TransactionHandle,
        user_id: UserId,
    ) -> Result<Option<StaffDataScope>, AppError> {
        self.sessions.load_staff_data_scope(tx, user_id).await
    }

    /// 读取身份当前授权版本，用于每请求失效校验。
    pub async fn auth_version(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<i64, AppError> {
        self.sessions.auth_version(tx, identity_id).await
    }

    /// 权限变更同事务调用：版本 +1。
    pub async fn bump_auth_version(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<i64, AppError> {
        self.sessions.bump_auth_version(tx, identity_id).await
    }

    /// 登录凭据查找。
    pub async fn find_staff_login(
        &self,
        tx: &mut dyn TransactionHandle,
        login_name: &str,
    ) -> Result<Option<StaffLogin>, AppError> {
        self.sessions.find_staff_login(tx, login_name).await
    }

    /// 按身份读取后台登录口令摘要（敏感操作二次确认校验用）。
    pub async fn find_staff_password_hash(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<String>, AppError> {
        self.sessions
            .find_staff_password_hash(tx, identity_id)
            .await
    }

    /// 建立会话。
    pub async fn create_session(
        &self,
        tx: &mut dyn TransactionHandle,
        session: NewSession<'_>,
    ) -> Result<SessionId, AppError> {
        self.sessions.create_session(tx, session).await
    }

    /// 撤销会话。
    pub async fn revoke_session(
        &self,
        tx: &mut dyn TransactionHandle,
        session_id: SessionId,
    ) -> Result<bool, AppError> {
        self.sessions.revoke_session(tx, session_id).await
    }

    /// 停用/启用身份。
    pub async fn set_identity_status(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
        status: IdentityStatus,
    ) -> Result<u64, AppError> {
        self.sessions
            .set_identity_status(tx, identity_id, status)
            .await
    }

    /// 读取身份当前状态；不存在返回 `None`。
    pub async fn identity_status(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<IdentityStatus>, AppError> {
        self.sessions.identity_status(tx, identity_id).await
    }

    /// 身份所属账号 id；不存在返回 `None`。
    pub async fn user_id_of_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<UserId>, AppError> {
        self.sessions.user_id_of_identity(tx, identity_id).await
    }

    /// 统计持有某授权项的启用身份数（排除 `exclude`）。
    pub async fn active_permission_holder_count(
        &self,
        tx: &mut dyn TransactionHandle,
        permission: &str,
        exclude: IdentityId,
    ) -> Result<i64, AppError> {
        self.sessions
            .active_permission_holder_count(tx, permission, exclude)
            .await
    }

    /// 登录成功后回填 `last_login_at`。
    pub async fn touch_last_login(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<(), AppError> {
        self.sessions.touch_last_login(tx, identity_id).await
    }

    /// 读取权限组。
    pub async fn load_permission_group(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<PermissionGroupView>, AppError> {
        self.sessions.load_permission_group(tx, identity_id).await
    }

    /// 覆写授权项。
    pub async fn replace_group_permissions(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
        permissions: &[String],
    ) -> Result<u64, AppError> {
        self.sessions
            .replace_group_permissions(tx, group_id, permissions)
            .await
    }

    /// 按组 id 读取权限组（授权变更审计的前后快照）。
    pub async fn group_by_id(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<Option<PermissionGroupView>, AppError> {
        self.sessions.group_by_id(tx, group_id).await
    }

    /// 权限组下的身份列表。
    pub async fn identities_in_group(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<Vec<IdentityId>, AppError> {
        self.sessions.identities_in_group(tx, group_id).await
    }

    /// 权限组是否含非 Staff 身份。
    pub async fn group_has_non_staff_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<bool, AppError> {
        self.sessions
            .group_has_non_staff_identity(tx, group_id)
            .await
    }

    /// 后台权限组列表（含成员数，S4）。
    pub async fn list_permission_groups(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<PermissionGroupSummary>, AppError> {
        self.sessions.list_permission_groups(tx).await
    }

    /// 后台权限组详情（含成员数，S4）。
    pub async fn permission_group_summary(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<Option<PermissionGroupSummary>, AppError> {
        self.sessions.permission_group_summary(tx, group_id).await
    }

    /// 按手机号读取账号已有身份行（小程序登录选激活身份用，M3-14）。
    pub async fn find_identities_by_phone(
        &self,
        tx: &mut dyn TransactionHandle,
        phone: &str,
    ) -> Result<Vec<PhoneIdentityRecord>, AppError> {
        self.sessions.find_identities_by_phone(tx, phone).await
    }

    /// 同一 `(app_id, openid)` 首次绑定串行化锁（事务级 advisory lock）。
    pub async fn lock_wechat_binding(
        &self,
        tx: &mut dyn TransactionHandle,
        scope_key: &str,
    ) -> Result<(), AppError> {
        self.sessions.lock_wechat_binding(tx, scope_key).await
    }

    /// 按 `(app_id, openid)` 读取绑定归属。
    pub async fn find_wechat_binding(
        &self,
        tx: &mut dyn TransactionHandle,
        app_id: &str,
        openid: &str,
    ) -> Result<Option<WechatUserBinding>, AppError> {
        self.sessions.find_wechat_binding(tx, app_id, openid).await
    }

    /// 首次写入绑定行（`ON CONFLICT DO NOTHING` 防 23505）；返回是否本次插入。
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_wechat_binding(
        &self,
        tx: &mut dyn TransactionHandle,
        app_id: &str,
        openid: &str,
        user_id: UserId,
        identity_id: IdentityId,
        unionid: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.sessions
            .insert_wechat_binding(tx, app_id, openid, user_id, identity_id, unionid, now)
            .await
    }

    /// 刷新绑定最近登录时间与 `unionid`（不更新归属列）。
    pub async fn touch_wechat_binding(
        &self,
        tx: &mut dyn TransactionHandle,
        app_id: &str,
        openid: &str,
        unionid: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.sessions
            .touch_wechat_binding(tx, app_id, openid, unionid, now)
            .await
    }

    /// 按主键读取身份行。
    pub async fn find_identity_by_id(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<PhoneIdentityRecord>, AppError> {
        self.sessions.find_identity_by_id(tx, identity_id).await
    }

    /// 期初导入客户：按手机号确保账号与客户身份存在。
    pub async fn ensure_customer_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        phone: &str,
    ) -> Result<(UserId, IdentityId, bool), AppError> {
        self.sessions.ensure_customer_identity(tx, phone).await
    }

    /// 配送员档案：按手机号确保账号与 `courier` 身份存在（角色守卫见端口说明）。
    pub async fn ensure_courier_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        phone: &str,
    ) -> Result<(UserId, IdentityId, bool), AppError> {
        self.sessions.ensure_courier_identity(tx, phone).await
    }

    /// 业务员档案：按手机号确保账号与 `salesperson` 身份存在（角色守卫见端口说明）。
    pub async fn ensure_salesperson_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        phone: &str,
    ) -> Result<(UserId, IdentityId, bool), AppError> {
        self.sessions.ensure_salesperson_identity(tx, phone).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use b2b_core::WarehouseId;

    fn group(permissions: &[&str], data: DataScope, can_view_cost: bool) -> PermissionGroupView {
        PermissionGroupView {
            group_id: Some(10),
            name: "深圳仓管".to_owned(),
            permissions: permissions.iter().map(|code| (*code).to_owned()).collect(),
            data,
            can_view_cost,
        }
    }

    fn scoped(warehouses: &[i64], months_limit: Option<i32>) -> DataScope {
        DataScope {
            warehouse_ids: warehouses.to_vec(),
            all_warehouses: false,
            salesperson_scope: SalespersonScope::SelfOnly,
            customer_scope: CustomerScope::Own,
            months_limit,
        }
    }

    #[test]
    fn staff_login_debug_never_prints_the_password_hash() {
        let login = StaffLogin {
            identity_id: IdentityId::new(3),
            user_id: UserId::new(7),
            identity_code: "ST-0001".to_owned(),
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$hash".to_owned(),
            identity_status: IdentityStatus::Active,
            group_id: Some(10),
        };

        let rendered = format!("{login:?}");
        assert!(rendered.contains("ST-0001"), "身份编码可留：{rendered}");
        assert!(
            !rendered.contains("argon2"),
            "口令摘要不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }

    #[test]
    fn new_session_debug_never_prints_the_token_hash() {
        let hash = [222_u8, 173, 190, 239];
        let expires_at = DateTime::parse_from_rfc3339("2026-12-18T00:00:00Z")
            .expect("固定时间")
            .with_timezone(&Utc);
        let session = NewSession {
            user_id: UserId::new(7),
            identity_id: IdentityId::new(3),
            channel: SessionChannel::Pc,
            token_hash: &hash,
            auth_version: 5,
            expires_at,
        };

        let rendered = format!("{session:?}");
        assert!(
            !rendered.contains("222"),
            "令牌摘要不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }

    #[test]
    fn kind_literals_are_stable_and_closed() {
        assert_eq!(
            IdentityKind::ALL.map(IdentityKind::as_str),
            ["customer", "salesperson", "courier", "staff"]
        );
        assert_eq!(
            IdentityKind::from_literal("courier"),
            Some(IdentityKind::Courier)
        );
        // 旧枚举值必须解析失败：仓库/财务/管理已收敛到 staff + 权限组。
        for legacy in ["warehouse", "finance", "admin", "deliveryman"] {
            assert_eq!(IdentityKind::from_literal(legacy), None);
        }
    }

    #[test]
    fn four_entries_allow_inside_scope_and_deny_outside() {
        let viewer = IdentityId::new(7);
        let inside = AccessTarget::for_warehouse(WarehouseId::new(1));
        let outside = AccessTarget::for_warehouse(WarehouseId::new(2));
        let permitted = group(
            &["order.view", "export.execute"],
            scoped(&[1], Some(12)),
            false,
        );

        for entry in AccessEntry::ALL {
            // 导出需要独立授权项（T-07）；本组已授予，因此只受数据范围约束。
            let expected_deny = AccessDenied::WarehouseOutOfScope(2);

            let granted = permitted
                .authorize(viewer, entry, "order.view", &inside)
                .unwrap_or_else(|err| panic!("{} 在范围内必须放行：{err}", entry.as_str()));
            assert!(!granted.cost_visible);

            let denied = permitted
                .authorize(viewer, entry, "order.view", &outside)
                .unwrap_err();
            assert_eq!(denied, expected_deny, "入口 {}", entry.as_str());
        }
    }

    #[test]
    fn export_requires_its_own_grant() {
        let viewer = IdentityId::new(7);
        let target = AccessTarget::administrative();
        let permitted = group(
            &["order.view", "export.execute"],
            scoped(&[1], Some(12)),
            false,
        );

        assert!(
            permitted
                .authorize(viewer, AccessEntry::Export, "order.view", &target)
                .is_ok()
        );

        let without_export = group(&["order.view"], scoped(&[1], Some(12)), false);
        assert_eq!(
            without_export
                .authorize(viewer, AccessEntry::Export, "order.view", &target)
                .unwrap_err(),
            AccessDenied::ExportNotGranted
        );
    }

    #[test]
    fn missing_permission_denies_every_entry() {
        let viewer = IdentityId::new(7);
        let permitted = group(&[], scoped(&[1], None), false);

        for entry in AccessEntry::ALL {
            assert_eq!(
                permitted
                    .authorize(viewer, entry, "order.view", &AccessTarget::administrative())
                    .unwrap_err(),
                AccessDenied::MissingPermission("order.view".to_owned())
            );
        }
    }

    #[test]
    fn cost_field_visibility_follows_the_independent_grant() {
        let viewer = IdentityId::new(7);
        let target = AccessTarget::administrative();

        let no_cost = group(&["order.view"], scoped(&[], None), false);
        assert!(
            !no_cost
                .authorize(viewer, AccessEntry::Detail, "order.view", &target)
                .unwrap()
                .cost_visible
        );

        let with_cost = group(&["order.view", "cost.view"], scoped(&[], None), true);
        assert!(
            with_cost
                .authorize(viewer, AccessEntry::Detail, "order.view", &target)
                .unwrap()
                .cost_visible
        );

        // 评审 N3：列开 true 但没授予 cost.view，按不可见处理（两个来源同时满足）。
        let column_only = group(&["order.view"], scoped(&[], None), true);
        assert!(
            !column_only
                .authorize(viewer, AccessEntry::Detail, "order.view", &target)
                .unwrap()
                .cost_visible,
            "can_view_cost=true 但缺 cost.view 授权项时必须不可见"
        );
        assert!(!column_only.cost_visible());
    }

    #[test]
    fn salesperson_and_customer_ownership_are_enforced() {
        let viewer = IdentityId::new(7);
        let someone_else = IdentityId::new(8);
        let own = group(&["order.view"], scoped(&[], None), false);

        assert!(
            own.authorize(
                viewer,
                AccessEntry::List,
                "order.view",
                &AccessTarget {
                    salesperson: SalespersonTarget::Specific(viewer),
                    customer_owner: CustomerOwnerTarget::Specific(viewer),
                    ..AccessTarget::administrative()
                }
            )
            .is_ok()
        );
        assert_eq!(
            own.authorize(
                viewer,
                AccessEntry::List,
                "order.view",
                &AccessTarget {
                    salesperson: SalespersonTarget::Specific(someone_else),
                    ..AccessTarget::administrative()
                }
            )
            .unwrap_err(),
            AccessDenied::SalespersonOutOfScope
        );
        assert_eq!(
            own.authorize(
                viewer,
                AccessEntry::Detail,
                "order.view",
                &AccessTarget {
                    customer_owner: CustomerOwnerTarget::Specific(someone_else),
                    ..AccessTarget::administrative()
                }
            )
            .unwrap_err(),
            AccessDenied::CustomerOutOfScope
        );
    }

    #[test]
    fn time_range_limit_applies_to_every_entry() {
        let viewer = IdentityId::new(7);
        let limited = group(
            &["order.view", "export.execute"],
            scoped(&[], Some(12)),
            false,
        );
        let target = AccessTarget {
            months_back: MonthsBack::Months(13),
            ..AccessTarget::administrative()
        };

        for entry in AccessEntry::ALL {
            assert_eq!(
                limited
                    .authorize(viewer, entry, "order.view", &target)
                    .unwrap_err(),
                AccessDenied::TimeRangeOutOfScope {
                    limit_months: 12,
                    requested_months: 13,
                }
            );
        }

        // 不限时间范围的权限组不拦截
        let unlimited = group(&["order.view", "export.execute"], scoped(&[], None), false);
        for entry in AccessEntry::ALL {
            assert!(
                unlimited
                    .authorize(viewer, entry, "order.view", &target)
                    .is_ok()
            );
        }
    }

    #[test]
    fn unbounded_months_cannot_bypass_limit() {
        let viewer = IdentityId::new(7);
        let limited = group(&["order.view"], scoped(&[], Some(12)), false);

        assert_eq!(
            limited
                .authorize(
                    viewer,
                    AccessEntry::List,
                    "order.view",
                    &AccessTarget::unbounded_months()
                )
                .unwrap_err(),
            AccessDenied::TimeRangeOutOfScope {
                limit_months: 12,
                requested_months: i32::MAX,
            },
            "「显式不限时间」不能绕过月份的硬上限"
        );

        // 明确给出 12 个月内则放行。
        assert!(
            limited
                .authorize(
                    viewer,
                    AccessEntry::List,
                    "order.view",
                    &AccessTarget::with_months(12)
                )
                .is_ok()
        );
    }

    #[test]
    fn stale_or_disabled_sessions_are_rejected() {
        let mut view = SessionView {
            session: SessionSnapshot {
                session_id: SessionId::new(1),
                user_id: UserId::new(2),
                identity_id: IdentityId::new(3),
                identity_kind: IdentityKind::Staff,
                identity_code: "SP000001".to_owned(),
                auth_version: 4,
                expires_at: Utc::now() + chrono::Duration::hours(1),
            },
            identity_status: IdentityStatus::Active,
            current_auth_version: 4,
            group: PermissionGroupView::without_group(),
        };

        assert!(view.ensure_usable().is_ok());

        // 权限变更 bump 版本 → 旧会话下一次请求即失效
        view.current_auth_version = 5;
        assert!(view.is_stale());
        assert!(matches!(view.ensure_usable(), Err(AppError::AuthRequired)));

        // 身份停用优先报 403
        view.current_auth_version = 4;
        view.identity_status = IdentityStatus::Disabled;
        assert!(matches!(
            view.ensure_usable(),
            Err(AppError::IdentityDisabled)
        ));
    }

    #[test]
    fn permission_codes_are_unique_and_cover_the_four_entries() {
        let mut seen = std::collections::HashSet::new();
        for code in PERMISSION_CODES {
            assert!(seen.insert(*code), "授权项重复：{code}");
            assert!(code.contains('.'), "授权项须带域前缀：{code}");
        }
        assert!(PERMISSION_CODES.contains(&"export.execute"));
        assert!(PERMISSION_CODES.contains(&"cost.view"));
        // M3 五个履约授权项（方案 §7.2 / D-M3-05）：四轴独立，出库不得并入 order.edit。
        for code in [
            "outbound.confirm",
            "print.execute",
            "delivery.manage",
            "collection.confirm",
            "receipt.confirm",
        ] {
            assert!(PERMISSION_CODES.contains(&code), "缺少 M3 授权项：{code}");
        }
        // M4 九个授权项（方案 §5.3）+ 复用既有退款/结算/导出/成本码。
        for code in [
            "after_sale.view",
            "after_sale.manage",
            "after_sale.receive",
            "invoice.manage",
            "purchase.view",
            "purchase.manage",
            "purchase.pay",
            "stock.operate",
            "finance.reconcile",
        ] {
            assert!(PERMISSION_CODES.contains(&code), "缺少 M4 授权项：{code}");
        }
        for code in [
            "refund.execute",
            "commission.settle",
            "delivery_fee.settle",
            "export.execute",
            "cost.view",
        ] {
            assert!(
                PERMISSION_CODES.contains(&code),
                "缺少 M4 复用授权项：{code}"
            );
        }
        // B3/S3：业务员档案读写统一授权项。
        assert!(
            PERMISSION_CODES.contains(&"salesman.manage"),
            "缺少 B3 业务员档案授权项：salesman.manage"
        );
        // B3/S6、S7：后台设置与加密凭据读写统一授权项。
        assert!(
            PERMISSION_CODES.contains(&"agreement.manage"),
            "PERMISSION_CODES 缺少 B3/S10 授权项 agreement.manage"
        );
        assert!(
            PERMISSION_CODES.contains(&"settings.manage"),
            "缺少 B3 设置与凭据授权项：settings.manage"
        );
        // B3/S9：素材与素材分组写授权项。
        assert!(
            PERMISSION_CODES.contains(&"material.manage"),
            "PERMISSION_CODES 缺少 B3/S9 授权项 material.manage"
        );
    }
}
