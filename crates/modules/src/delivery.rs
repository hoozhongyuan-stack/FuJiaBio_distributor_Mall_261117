//! delivery 模块：配送任务生命周期、配送员可用性与转单（M3-05/M3-06，D1–D9）。
//!
//! 写入主权：
//! - `delivery_tasks` 的 **INSERT 由出库事务完成**（M3-02 的 `OutboundRepository`，
//!   一单一任务、`order_id` 唯一），本模块只负责**状态迁移**（发布/撤销/派单/抢单/
//!   开始/转单/取消），不再另建任务；
//! - `transfer_requests` 只由本模块写入（T1–T5，`ux_transfer_pending` 保证同任务
//!   最多一条待确认申请）；
//! - `couriers` 的写入主权在本模块（M3-11 档案：新建档案、启停状态）；派单/转单前校验
//!   「配送员在用 + 绑定身份启用」。`users`/`identities` 的写入归 `identity` 模块，
//!   按手机号建配送员身份走 `IdentityFacade::ensure_courier_identity`，本模块只写 `couriers`。
//!
//! 状态机（M3 §3.3.1）：
//! - D1 出库 → `pending_assign`（已由出库事务落库）；
//! - D2 `pending_assign → pending_grab`（发布抢单，写 `grab_published_at`）；
//! - D3 `pending_grab → pending_assign`（撤销发布，清 `grab_published_at`）；
//! - D4 `pending_grab → pending_delivery`（抢单，首个成功者生效）；
//! - D5 `pending_assign → pending_delivery`（后台派单，校验配送员可用）；
//! - D6 `pending_delivery → delivering`（责任人开始配送）；
//! - D8 任一非终态 → `cancelled`（订单关闭/取消时清责任人、保留历史；
//!   本切片的取消/关单路径只覆盖 `pending_payment`，因此是幂等空操作，
//!   M3-08/M3-09 的出库后关闭入口复用同一方法）。
//!
//! 所有迁移都是**条件更新**（AGENTS.md R6）：0 行由用例层翻译成 409，
//! `current_status` 与 `allowed_actions` 由 [`task_allowed_actions_for`] 给出。
//!
//! 门面不开事务、不取号（任务号在出库时取），事务句柄由用例层传入。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, IdentityId, TransactionHandle, UserId, WarehouseId};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

/// 配送员（含绑定身份状态），派单与大厅准入共用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourierRecord {
    pub courier_id: i64,
    pub identity_id: IdentityId,
    pub name: String,
    pub phone: String,
    /// `couriers.status`：`active` / `disabled`。
    pub status: String,
    /// 绑定身份的 `identities.status`：`active` / `disabled`。
    pub identity_status: String,
}

impl CourierRecord {
    /// 可用 = 配送员在用且绑定身份启用。
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.status == "active" && self.identity_status == "active"
    }
}

/// 配送员档案视图（契约 `Courier`，M3-11）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourierAdminView {
    pub courier_id: i64,
    pub name: String,
    pub phone: String,
    pub identity_id: IdentityId,
    /// `active` / `disabled`。
    pub status: String,
    /// 绑定身份状态 `active` / `disabled`（与档案 `status` 分开，便于运维区分）。
    pub identity_status: String,
    /// 在途任务数：`pending_delivery` / `delivering` 且责任人为本配送员。
    pub active_task_count: i64,
}

/// 配送员绑定身份（建档案前校验：必须存在、是 `courier`、身份启用且未被档案占用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourierIdentityBinding {
    pub identity_id: IdentityId,
    /// `identities.kind`。
    pub kind: String,
    /// `identities.status`：`active` / `disabled`。
    pub status: String,
    /// 已绑定的配送员档案 id；未绑定为 `None`。
    pub courier_id: Option<i64>,
}

/// 配送任务视图（契约 `DeliveryTask`）。
///
/// **字段白名单**：不含成本、提成、等级与内部备注（C17 的例外只放开收件资料，
/// 不放开经营数据）。`estimated_delivery_fee_cent` 属成本可见性字段，只在
/// `cost.view` + `can_view_cost` 双条件满足时由用例层输出（R12 / U102）；
/// 配送员端的收益字段 `courier_fee_cent` 来源独立（任务上的可空收益快照，未配置为 null），
/// 不复用成本/预估配送费字段。
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryTaskRecord {
    pub task_id: i64,
    pub task_no: String,
    pub order_id: i64,
    pub order_no: String,
    pub status: String,
    pub warehouse_id: WarehouseId,
    pub warehouse_name: String,
    pub customer_company: String,
    /// 门店简称（`customers.store_short_name`；可能为空串，由展示层回退公司名）。
    pub store_short_name: String,
    pub receiver: String,
    pub receiver_phone: String,
    pub receiver_address: String,
    pub delivery_area: Option<String>,
    pub expected_slot: Option<String>,
    pub box_count: i64,
    /// 未配置重量时为 `None`（展示「暂无」）。
    pub estimated_weight_kg: Option<Decimal>,
    /// COD 应收 = 应付 − 已付（不低于 0）；在线/零元订单为 0。
    pub receivable_cent: i64,
    /// 预估配送费（Σ 单位配送费 × 数量）；输出前按成本可见性裁剪。
    pub estimated_delivery_fee_cent: i64,
    /// 签收后实际计提的配送费（按实收数量）；未签收为 0（M3-07）；成本可见性口径。
    pub delivery_fee_cent: i64,
    /// 配送员收益字段（独立来源：出库建任务时按 `delivery_fee_rules` 业务规则快照）；
    /// `None` = 未配置，不回落成本值；与 `estimated_delivery_fee_cent`/`delivery_fee_cent` 分离。
    pub courier_fee_cent: Option<i64>,
    /// 签收时的回收抵扣合计；未签收为 0（M3-07）。
    pub recovery_cent: i64,
    /// 已代收金额（转单/取消前置：`> 0` 不得转单/作废）。
    pub collected_cent: i64,
    pub courier_id: Option<i64>,
    pub courier_name: Option<String>,
    pub courier_phone: Option<String>,
    pub abnormal_reason: Option<String>,
    pub version: i64,
    pub grab_published_at: Option<DateTime<Utc>>,
    /// 开始配送时间（M3-06 强制转单要求 `started_at IS NULL`）。
    pub started_at: Option<DateTime<Utc>>,
    /// 签收时间（M3-13 订单详情 `delivery.signed_at` / 售后截止日来源）。
    pub signed_at: Option<DateTime<Utc>>,
}

/// 转单申请（契约 `TransferRequest` + 交接历史所需的内部时间与操作方）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferRequestRecord {
    pub request_id: i64,
    pub task_id: i64,
    pub task_no: String,
    pub from_courier_id: i64,
    pub to_courier_id: i64,
    /// `courier`（配送员申请）/ `staff`（后台强制）。
    pub initiated_by: String,
    /// `pending` / `accepted` / `rejected` / `withdrawn` / `expired`。
    pub status: String,
    pub reason: String,
    /// 申请凭证图片公开 file_id（0031 新增列）；`None` = 无凭证。
    pub proof_file_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

/// 待我确认的转单申请（接收方视角，M3-14）：申请本体 + 申请方姓名 + 盲接摘要。
///
/// 盲接字段集：任务号 / 客户简称（公司名 + 门店简称）/ 地址 / 件数 / 金额；
/// **不包含客户电话**（`receiver_phone` 不入投影，也不进响应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingTransferRecord {
    pub request_id: i64,
    pub task_no: String,
    pub from_courier_id: i64,
    pub from_courier_name: String,
    pub reason: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub customer_company: String,
    pub store_short_name: String,
    pub receiver_address: String,
    pub box_count: i64,
    pub receivable_cent: i64,
}

/// 配送员月度配送费逐单行（M3-14/B-08，`GET /couriers/me/delivery-fees`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourierFeeRecord {
    pub task_no: String,
    pub order_no: String,
    pub signed_at: Option<DateTime<Utc>>,
    /// 配送员收益快照（可空：未配置业务规则为 `None`，不计入 total）。
    pub courier_fee_cent: Option<i64>,
    /// 是否已进入 confirmed/paid 配送费结算单（B-08 结算状态）。
    pub settled: bool,
    /// 客户公司/门店名（「我的配送费」逐单展示的店铺名）。
    pub customer_company: String,
    /// 发货仓名（仓库维度展示）。
    pub warehouse_name: String,
}

/// 配送员待签收任务预估行（B-08：`pending_delivery`/`delivering` 任务）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourierPendingFeeRecord {
    pub task_no: String,
    pub order_no: String,
    pub status: String,
    /// 配送员收益快照（未配置业务规则为 `None`，不计入合计）。
    pub courier_fee_cent: Option<i64>,
    pub customer_company: String,
    pub warehouse_name: String,
}

/// 任务单头（只读定位用）：先拿订单号，再按「订单 → 任务」加锁（AGENTS.md R3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryTaskHeader {
    pub order_no: String,
    pub status: String,
    pub courier_id: Option<i64>,
}

/// 配送任务筛选（大厅/我的/后台共用）；范围字段由会话注入，前端不可放宽。
#[derive(Debug, Clone, Default)]
pub struct DeliveryTaskFilter {
    pub status: Option<String>,
    pub courier_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub delivery_area_id: Option<i64>,
    pub cod_only: bool,
    pub abnormal_only: bool,
    /// 与 `abnormal_only` 联用：是否排除终态 `completed`/`cancelled`。
    /// 仅小程序配送员端点开启；后台保持既有「`abnormal_reason` 非空」口径。
    pub abnormal_exclude_terminal: bool,
    /// `None` = 全部仓库；`Some([])` = 受限但为空，调用方必须 fail-closed。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 客户归属为本人时只返回该业务员名下客户的任务。
    pub scope_owner_salesperson: Option<i64>,
    /// 近 N 个月范围（下单时间下限）。
    pub scope_placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 配送任务仓库端口（`delivery_tasks` 状态迁移的唯一出口）。
pub trait DeliveryTaskRepository: Send + Sync + std::fmt::Debug {
    /// 按任务号取单头（只读，不加锁）；不存在返回 `None`。
    fn find_task_header<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskHeader>, AppError>>;

    /// 按任务号取任务视图（只读，不加锁）；不存在返回 `None`。
    fn find_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>>;

    /// 按订单号取任务视图（只读，不加锁；一单一任务）；不存在返回 `None`。
    fn find_task_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>>;

    /// 锁定任务行（`FOR UPDATE`），必须在订单行锁之后调用。
    fn lock_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryTaskRecord>, AppError>>;

    /// D2：`pending_assign → pending_grab`，写 `grab_published_at`；存在 pending 转单时不动。
    fn publish<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D3：`pending_grab → pending_assign`，清 `grab_published_at`。
    fn unpublish<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D5：`pending_assign → pending_delivery`，写责任人；同事务让 pending 转单失效。
    fn assign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D4：`pending_grab → pending_delivery`（条件更新，首个成功者生效）。
    fn grab<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D6：`pending_delivery → delivering`，写 `started_at`。
    fn start<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D7：`delivering → completed`，写 `signed_at` 与三项金额（条件更新）。
    ///
    /// 签收的计价与单据由 [`SignRepository`] 落库；本方法只推进任务状态，
    /// 0 行说明任务已被并发推进（由用例层返回 409 或幂等结果）。
    fn complete_sign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        signed_at: DateTime<Utc>,
        delivery_fee_cent: i64,
        collected_cent: i64,
        recovery_cent: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D10：异常重派 `delivering → pending_delivery`，清 `started_at`、写 `abnormal_reason`。
    ///
    /// 同一任务不新建、不计配送费；责任人保留（货仍在配送员手上）。
    fn retry_delivery<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// O14/D8：整单拒收退回，`delivering → cancelled`，清责任人并写 `abnormal_reason`。
    ///
    /// 订单主状态不在本方法内推进（验收事务才置 `closed`）；
    /// `collected_cent > 0` 的任务不动，由用例层按「已代收不得拒收」返回 409。
    fn reject_to_cancelled<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D9：转单生效，责任人从 `from` 换成 `to`（`pending_delivery`/`delivering`，未代收）。
    fn transfer_to<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D9（后台强制）：仅 `pending_delivery` 且 `started_at IS NULL` 时换责任人。
    fn force_transfer_to<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// D8：订单关闭/取消时把非终态任务置 `cancelled`，清责任人并让 pending 转单失效。
    ///
    /// 有未处理代收（`collected_cent > 0`）的任务不动；返回受影响行数。
    fn cancel_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 配送任务列表（大厅/我的/后台共用）：按筛选分页，返回 `(items, total)`。
    fn list_tasks<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a DeliveryTaskFilter,
    ) -> BoxFuture<'a, Result<(Vec<DeliveryTaskRecord>, i64), AppError>>;

    /// 配送员月度计提配送费（M3-14）：仅 `completed` 且 `signed_at ∈ [from, to)`，按签收时间倒序。
    fn list_courier_fees<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<CourierFeeRecord>, AppError>>;

    /// 配送员待签收任务预估（B-08）：`pending_delivery`/`delivering` 且责任人为本人的任务。
    fn list_courier_pending_fees<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<CourierPendingFeeRecord>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "delivery::list_courier_pending_fees",
            ))
        })
    }
}

/// 配送员仓库端口（`couriers` 写入主权，M3-05 可用性 + M3-11 档案）。
pub trait CourierRepository: Send + Sync + std::fmt::Debug {
    /// 按绑定身份取配送员；不存在返回 `None`（该身份不是配送员）。
    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>>;

    /// 按 id 取「在用 + 身份启用」的配送员；不可用返回 `None`（派单 422）。
    fn find_available<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>>;

    /// 以 `FOR SHARE` 锁住配送员行与绑定身份行，再返回可用性（M1：派单 TOCTOU）。
    ///
    /// 锁在事务提交时释放；与停用配送员/身份的事务互斥，校验结果在本事务内稳定。
    fn lock_available<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>>;

    /// 档案列表（可按 `active`/`disabled` 过滤），带在途任务数。
    fn list_couriers<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        status: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<CourierAdminView>, AppError>>;

    /// 按 id 只读档案视图。
    fn find_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>>;

    /// 锁定配送员行（`FOR UPDATE`）并返回当前档案视图（停用校验用）。
    fn lock_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>>;

    /// 按身份 id 读绑定信息（含 `identities.kind`、状态与已绑定档案 id）。
    fn find_identity_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierIdentityBinding>, AppError>>;

    /// 按手机号查配送员档案（`couriers.phone` 唯一冲突预检；本表暂无 DB 唯一约束）。
    fn find_courier_by_phone<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>>;

    /// 建配送员档案（`couriers.identity_id` 唯一，冲突由用例层预检）。
    fn create_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        name: &'a str,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<CourierAdminView, AppError>>;

    /// 该配送员在途任务数（`pending_delivery` / `delivering`）。
    fn count_active_tasks<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 条件改状态：`WHERE id=$1 AND status=$2`，返回是否命中（R6）。
    fn set_courier_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
}

/// 回收商品档案仓库端口（`recovery_products` 写入主权，M3-11）。
///
/// 签收候选只读仍由 [`SignRepository`] 提供；本端口负责后台档案的增/查/启停。
pub trait RecoveryProductRepository: Send + Sync + std::fmt::Debug {
    /// 档案列表（可按 `on`/`off` 过滤），含停用行。
    fn list_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        status: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>>;

    /// 按 id 只读。
    fn find_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: i64,
    ) -> BoxFuture<'a, Result<Option<RecoveryProductRecord>, AppError>>;

    /// 按名称只读（名称唯一预检）。
    fn find_product_by_name<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<RecoveryProductRecord>, AppError>>;

    /// 新增回收商品（默认 `on`；名称唯一冲突翻译为 422 `field=name`）。
    fn create_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        unit_name: &'a str,
        unit_price_cent: i64,
    ) -> BoxFuture<'a, Result<RecoveryProductRecord, AppError>>;

    /// 条件改状态：`WHERE id=$1 AND status=$2`，返回是否命中（R6）。
    fn set_product_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
}

/// 回收商品档案门面（M3-11）。
#[derive(Debug, Clone)]
pub struct RecoveryProductFacade {
    products: Arc<dyn RecoveryProductRepository>,
}

impl RecoveryProductFacade {
    #[must_use]
    pub fn new(products: Arc<dyn RecoveryProductRepository>) -> Self {
        Self { products }
    }

    /// 档案列表。
    pub async fn list_products(
        &self,
        tx: &mut dyn TransactionHandle,
        status: Option<&str>,
    ) -> Result<Vec<RecoveryProductRecord>, AppError> {
        self.products.list_products(tx, status).await
    }

    /// 按 id 只读。
    pub async fn find_product(
        &self,
        tx: &mut dyn TransactionHandle,
        product_id: i64,
    ) -> Result<Option<RecoveryProductRecord>, AppError> {
        self.products.find_product(tx, product_id).await
    }

    /// 按名称只读。
    pub async fn find_product_by_name(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
    ) -> Result<Option<RecoveryProductRecord>, AppError> {
        self.products.find_product_by_name(tx, name).await
    }

    /// 新增回收商品。
    pub async fn create_product(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
        unit_name: &str,
        unit_price_cent: i64,
    ) -> Result<RecoveryProductRecord, AppError> {
        self.products
            .create_product(tx, name, unit_name, unit_price_cent)
            .await
    }

    /// 条件改状态。
    pub async fn set_product_status(
        &self,
        tx: &mut dyn TransactionHandle,
        product_id: i64,
        from_status: &str,
        to_status: &str,
    ) -> Result<bool, AppError> {
        self.products
            .set_product_status(tx, product_id, from_status, to_status)
            .await
    }
}

/// 转单申请仓库端口（`transfer_requests` 的唯一写出口，M3-06）。
///
/// 锁序统一为「任务 → 配送员/身份 → 转单申请」：接受转单也先锁任务，
/// 避免与强制转单/派单的「任务 → 申请」方向成环（AGENTS.md R3）。
pub trait TransferRequestRepository: Send + Sync + std::fmt::Debug {
    /// 同任务的待确认申请（只读）；没有返回 `None`。
    fn find_pending_for_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// 同任务的全部转单申请（只读，按创建时间升序；交接历史用）。
    fn list_for_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_no: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TransferRequestRecord>, AppError>>;

    /// 按 id 只读申请；不存在返回 `None`。
    fn find_request<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// 锁定申请行（`FOR UPDATE`），必须在任务行锁之后调用。
    fn lock_request<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// T1：插入 `pending` 申请；同任务已有 pending（含并发触发唯一键）返回 `None`。
    ///
    /// `proof_file_id` 为转单申请凭证图片（0031）；`None` = 无凭证。
    #[allow(clippy::too_many_arguments)]
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        task_no: &'a str,
        from_courier_id: i64,
        to_courier_id: i64,
        initiated_by: &'a str,
        reason: &'a str,
        proof_file_id: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Option<TransferRequestRecord>, AppError>>;

    /// T2–T4：条件迁移 `pending → accepted/rejected/withdrawn`。
    fn mark_decided<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        request_id: i64,
        from_status: &'a str,
        to_status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// T5：把同任务的 pending 申请置 `expired`。
    fn expire_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 接收方待确认的转单申请（M3-14，只读，按创建时间升序）。
    fn list_pending_incoming<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IncomingTransferRecord>, AppError>>;
}

/// 签收计价需要的一条订单明细（单位配送费快照，D-M3-07：行合计 = 单位 × 数量）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignOrderLine {
    pub order_item_id: i64,
    pub qty: i64,
    /// `order_items.delivery_fee_cent`：**单位**配送费（分/销售单位），未配置为 0。
    pub unit_delivery_fee_cent: i64,
}

/// 回收商品（签收回收抵扣的候选与快照来源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryProductRecord {
    pub recovery_product_id: i64,
    pub name: String,
    pub unit_name: String,
    pub unit_price_cent: i64,
    /// `on` / `off`：停用商品不得用于签收抵扣（422）。
    pub status: String,
}

impl RecoveryProductRecord {
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.status == "on"
    }
}

/// 签收明细行（实收数量，销售单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSignItem {
    pub order_item_id: i64,
    pub qty_received: i64,
}

/// 回收抵扣明细（单价为签收时快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRecoveryItem {
    pub recovery_product_id: i64,
    pub product_name: String,
    pub unit_price_cent: i64,
    pub qty: i64,
    pub amount_cent: i64,
}

/// 新建签收记录（`sign_records` + `sign_items` + `recovery_items`，同事务）。
#[derive(Debug, Clone)]
pub struct NewSignRecord {
    pub task_id: i64,
    pub courier_id: i64,
    pub signer_name: String,
    pub pay_channel: Option<String>,
    pub actual_collected_cent: i64,
    pub proof_file_id: Option<i64>,
    pub signed_at: DateTime<Utc>,
    pub items: Vec<NewSignItem>,
    pub recovery_items: Vec<NewRecoveryItem>,
}

/// 已落库的签收记录（重复签收时用于重建首次结果）。
#[derive(Debug, Clone)]
pub struct SignRecord {
    pub sign_id: i64,
    pub task_id: i64,
    pub courier_id: i64,
    pub signer_name: String,
    pub pay_channel: Option<String>,
    pub actual_collected_cent: i64,
    pub proof_file_id: Option<i64>,
    pub signed_at: DateTime<Utc>,
    pub items: Vec<NewSignItem>,
    pub recovery_items: Vec<NewRecoveryItem>,
}

/// 少货退货入库单（`source='delivery_shortage'`，Q12：只补库存，不改订单状态）。
#[derive(Debug, Clone)]
pub struct NewShortageInbound {
    /// `RT` 前缀入库单号（用例层取号）。
    pub inbound_no: String,
    pub task_id: i64,
    pub order_id: i64,
    pub warehouse_id: WarehouseId,
    /// 应退数量（销售单位）；同一订单行合并为一行。
    pub items: Vec<NewShortageInboundItem>,
}

/// 少货入库单的一行（应退 = 订单数量 − 实收数量）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewShortageInboundItem {
    pub order_item_id: i64,
    pub qty_expected: i64,
}

/// 签收凭证文件（`files` 表的只读投影，用于存在性与归属校验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignProofFile {
    pub file_id: i64,
    /// 上传者；系统预置或历史数据可能为空。
    pub created_by: Option<i64>,
    pub visibility: String,
}

/// 签收写入端口（`sign_records` / `sign_items` / `recovery_items` 的唯一出口）。
///
/// 写入主权（M3-07）：
/// - 签收记录、回收明细、少货入库单的**创建**只经本端口（M3-09 的退货验收复用同一张表，
///   但只做状态迁移与库存回补，不改这里的创建语义）；
/// - `cash_collections` 的代收行也由本端口创建（`status='pending'`），
///   M3-10 的交款确认在同一门面扩展，不另起第二个写入口。
///
/// 锁序（AGENTS.md R3）：本端口的方法都要求调用方已持有「订单 → 任务」的行锁；
/// 签收记录先落库，券核销在用例层随后按 `coupon_instance_id` 升序执行（不新增跨行锁）。
pub trait SignRepository: Send + Sync + std::fmt::Debug {
    /// 读订单明细（只读；`FOR UPDATE` 在订单行上，明细行不单独加锁）。
    fn load_sign_lines<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
    ) -> BoxFuture<'a, Result<Vec<SignOrderLine>, AppError>>;

    /// 取启用的回收商品（签收页候选）。
    fn list_recovery_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>>;

    /// 按 id 取回收商品（含停用行，供 422 定位）。
    fn find_recovery_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        recovery_product_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>>;

    /// 按任务取已存在的签收记录（重复签收时重建首次结果）；没有返回 `None`。
    fn find_sign_by_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
    ) -> BoxFuture<'a, Result<Option<SignRecord>, AppError>>;

    /// 写签收记录与明细（`sign_records.task_id` 唯一，冲突原样上抛）。
    fn create_sign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSignRecord,
    ) -> BoxFuture<'a, Result<SignRecord, AppError>>;

    /// 取该任务的少货入库单号（无少货返回 `None`）。
    fn find_shortage_inbound_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>>;

    /// 创建少货退货入库单（`pending`），返回入库单号。
    fn create_shortage_inbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewShortageInbound,
    ) -> BoxFuture<'a, Result<String, AppError>>;

    /// 取签收凭证文件（只读；不存在返回 `None`，归属由用例层判定）。
    fn find_proof_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<Option<SignProofFile>, AppError>>;
}

/// 当前任务状态下允许的动作（409 顶层 `allowed_actions`，由后端给出）。
#[must_use]
pub fn task_allowed_actions_for(status: &str) -> Vec<String> {
    match status {
        "pending_assign" => vec!["publish".to_owned(), "assign".to_owned()],
        "pending_grab" => vec!["unpublish".to_owned(), "grab".to_owned()],
        "pending_delivery" => vec!["start".to_owned(), "transfer".to_owned()],
        // 配送中：可签收（M3-07）、转单或拒收/异常重派（M3-08）。
        "delivering" => vec![
            "sign".to_owned(),
            "transfer".to_owned(),
            "reject".to_owned(),
        ],
        _ => Vec::new(),
    }
}

/// 已有待确认转单时，本任务仍允许的动作（转单本身被挡住）。
#[must_use]
pub fn transfer_blocked_actions_for(status: &str) -> Vec<String> {
    match status {
        "pending_delivery" => vec!["start".to_owned()],
        // 配送中：转单被待确认申请挡住，但签收与拒收（M3-07/M3-08）仍可继续。
        "delivering" => vec!["sign".to_owned(), "reject".to_owned()],
        _ => Vec::new(),
    }
}

/// delivery 门面。
#[derive(Debug, Clone)]
pub struct DeliveryFacade {
    tasks: Arc<dyn DeliveryTaskRepository>,
    couriers: Arc<dyn CourierRepository>,
    transfers: Arc<dyn TransferRequestRepository>,
}

impl DeliveryFacade {
    #[must_use]
    pub fn new(
        tasks: Arc<dyn DeliveryTaskRepository>,
        couriers: Arc<dyn CourierRepository>,
        transfers: Arc<dyn TransferRequestRepository>,
    ) -> Self {
        Self {
            tasks,
            couriers,
            transfers,
        }
    }

    /// 按绑定身份取配送员（大厅/抢单/开始配送的准入）。
    pub async fn find_courier_by_identity(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> Result<Option<CourierRecord>, AppError> {
        self.couriers.find_by_identity(tx, identity_id).await
    }

    /// 按 id 取可用配送员（派单前置：配送员在用 + 身份启用）。
    pub async fn find_available_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Option<CourierRecord>, AppError> {
        self.couriers.find_available(tx, courier_id).await
    }

    /// 以 `FOR SHARE` 锁读可用配送员（派单用；锁定后到提交前不会被停用）。
    pub async fn lock_available_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Option<CourierRecord>, AppError> {
        self.couriers.lock_available(tx, courier_id).await
    }

    /// 配送员档案列表（M3-11）。
    pub async fn list_couriers(
        &self,
        tx: &mut dyn TransactionHandle,
        status: Option<&str>,
    ) -> Result<Vec<CourierAdminView>, AppError> {
        self.couriers.list_couriers(tx, status).await
    }

    /// 按 id 读配送员档案视图。
    pub async fn find_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Option<CourierAdminView>, AppError> {
        self.couriers.find_courier(tx, courier_id).await
    }

    /// 锁定配送员行并返回档案视图（停用校验用）。
    pub async fn lock_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Option<CourierAdminView>, AppError> {
        self.couriers.lock_courier(tx, courier_id).await
    }

    /// 按身份 id 读绑定信息。
    pub async fn find_identity_binding(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: i64,
    ) -> Result<Option<CourierIdentityBinding>, AppError> {
        self.couriers.find_identity_binding(tx, identity_id).await
    }

    /// 按手机号查配送员档案（唯一冲突预检）。
    pub async fn find_courier_by_phone(
        &self,
        tx: &mut dyn TransactionHandle,
        phone: &str,
    ) -> Result<Option<CourierAdminView>, AppError> {
        self.couriers.find_courier_by_phone(tx, phone).await
    }

    /// 新建配送员档案。
    pub async fn create_courier(
        &self,
        tx: &mut dyn TransactionHandle,
        identity_id: IdentityId,
        name: &str,
        phone: &str,
    ) -> Result<CourierAdminView, AppError> {
        self.couriers
            .create_courier(tx, identity_id, name, phone)
            .await
    }

    /// 在途任务数。
    pub async fn count_active_tasks(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<i64, AppError> {
        self.couriers.count_active_tasks(tx, courier_id).await
    }

    /// 条件改配送员状态。
    pub async fn set_courier_status(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
        from_status: &str,
        to_status: &str,
    ) -> Result<bool, AppError> {
        self.couriers
            .set_courier_status(tx, courier_id, from_status, to_status)
            .await
    }

    /// 只读单头（定位订单号，不锁任务）。
    pub async fn find_task_header(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<DeliveryTaskHeader>, AppError> {
        self.tasks.find_task_header(tx, task_no).await
    }

    /// 只读任务视图。
    pub async fn find_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<DeliveryTaskRecord>, AppError> {
        self.tasks.find_task(tx, task_no).await
    }

    /// 按订单号只读任务视图（订单详情履约段用）。
    pub async fn find_task_by_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
    ) -> Result<Option<DeliveryTaskRecord>, AppError> {
        self.tasks.find_task_by_order(tx, order_no).await
    }

    /// 锁定任务行（调用方必须已持订单锁）。
    pub async fn lock_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<DeliveryTaskRecord>, AppError> {
        self.tasks.lock_task(tx, task_no).await
    }

    /// D2 发布抢单。
    pub async fn publish(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks.publish(tx, task_no, now).await
    }

    /// D3 撤销发布。
    pub async fn unpublish(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<bool, AppError> {
        self.tasks.unpublish(tx, task_no).await
    }

    /// D5 后台派单。
    pub async fn assign(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks
            .assign(tx, task_no, courier_id, assigned_by, now)
            .await
    }

    /// D4 抢单。
    pub async fn grab(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        courier_id: i64,
        assigned_by: UserId,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks
            .grab(tx, task_no, courier_id, assigned_by, now)
            .await
    }

    /// D6 开始配送。
    pub async fn start(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.tasks.start(tx, task_no, now).await
    }

    /// D7 任务置已签收（写 `signed_at` 与三项金额）。
    #[allow(clippy::too_many_arguments)]
    pub async fn complete_sign(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        signed_at: DateTime<Utc>,
        delivery_fee_cent: i64,
        collected_cent: i64,
        recovery_cent: i64,
    ) -> Result<bool, AppError> {
        self.tasks
            .complete_sign(
                tx,
                task_no,
                signed_at,
                delivery_fee_cent,
                collected_cent,
                recovery_cent,
            )
            .await
    }

    /// D10 异常重派：`delivering → pending_delivery`。
    pub async fn retry_delivery(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        reason: &str,
    ) -> Result<bool, AppError> {
        self.tasks.retry_delivery(tx, task_no, reason).await
    }

    /// O14 整单拒收退回：`delivering → cancelled`（清责任人）。
    pub async fn reject_to_cancelled(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        reason: &str,
    ) -> Result<bool, AppError> {
        self.tasks.reject_to_cancelled(tx, task_no, reason).await
    }

    /// D9 转单生效（换责任人）。
    pub async fn transfer_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> Result<bool, AppError> {
        self.tasks
            .transfer_to(tx, task_no, from_courier_id, to_courier_id)
            .await
    }

    /// D9 强制转单（仅待配送且未开始）。
    pub async fn force_transfer_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
        from_courier_id: i64,
        to_courier_id: i64,
    ) -> Result<bool, AppError> {
        self.tasks
            .force_transfer_to(tx, task_no, from_courier_id, to_courier_id)
            .await
    }

    /// 同任务的待确认转单（只读）。
    pub async fn find_pending_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers.find_pending_for_task(tx, task_no).await
    }

    /// 同任务的全部转单申请（只读，按创建时间升序）。
    pub async fn list_transfers_for_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_no: &str,
    ) -> Result<Vec<TransferRequestRecord>, AppError> {
        self.transfers.list_for_task(tx, task_no).await
    }

    /// 按 id 只读转单申请。
    pub async fn find_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        request_id: i64,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers.find_request(tx, request_id).await
    }

    /// 锁定转单申请行（调用方必须已持任务锁）。
    pub async fn lock_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        request_id: i64,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers.lock_request(tx, request_id).await
    }

    /// 新建待确认转单申请（同任务已有 pending 返回 `None`）。
    ///
    /// `proof_file_id` 为转单申请凭证图片（0031）；`None` = 无凭证。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_pending_transfer(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
        task_no: &str,
        from_courier_id: i64,
        to_courier_id: i64,
        initiated_by: &str,
        reason: &str,
        proof_file_id: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<Option<TransferRequestRecord>, AppError> {
        self.transfers
            .create_pending(
                tx,
                task_id,
                task_no,
                from_courier_id,
                to_courier_id,
                initiated_by,
                reason,
                proof_file_id,
                now,
            )
            .await
    }

    /// 转单申请条件迁移。
    pub async fn mark_transfer_decided(
        &self,
        tx: &mut dyn TransactionHandle,
        request_id: i64,
        from_status: &str,
        to_status: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        self.transfers
            .mark_decided(tx, request_id, from_status, to_status, now)
            .await
    }

    /// 把同任务的 pending 申请置 `expired`。
    pub async fn expire_pending_transfers(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.transfers.expire_pending(tx, task_id, now).await
    }

    /// D8 订单关闭/取消时作废任务（幂等；无任务时 0 行）。
    pub async fn cancel_for_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
        reason: &str,
    ) -> Result<u64, AppError> {
        self.tasks.cancel_for_order(tx, order_no, reason).await
    }

    /// 配送任务列表。
    pub async fn list_tasks(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &DeliveryTaskFilter,
    ) -> Result<(Vec<DeliveryTaskRecord>, i64), AppError> {
        self.tasks.list_tasks(tx, filter).await
    }

    /// 配送员月度计提配送费（M3-14）。
    pub async fn list_courier_fees(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<CourierFeeRecord>, AppError> {
        self.tasks.list_courier_fees(tx, courier_id, from, to).await
    }

    /// 配送员待签收任务预估（B-08）。
    pub async fn list_courier_pending_fees(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Vec<CourierPendingFeeRecord>, AppError> {
        self.tasks.list_courier_pending_fees(tx, courier_id).await
    }

    /// 接收方待确认的转单申请（M3-14）。
    pub async fn list_pending_incoming_transfers(
        &self,
        tx: &mut dyn TransactionHandle,
        courier_id: i64,
    ) -> Result<Vec<IncomingTransferRecord>, AppError> {
        self.transfers.list_pending_incoming(tx, courier_id).await
    }
}

/// 签收门面（M3-07）：签收记录、回收明细、少货入库单与代收行的唯一入口。
#[derive(Debug, Clone)]
pub struct SignFacade {
    signs: Arc<dyn SignRepository>,
}

impl SignFacade {
    #[must_use]
    pub fn new(signs: Arc<dyn SignRepository>) -> Self {
        Self { signs }
    }

    /// 订单明细（单位配送费快照）。
    pub async fn load_sign_lines(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: i64,
    ) -> Result<Vec<SignOrderLine>, AppError> {
        self.signs.load_sign_lines(tx, order_id).await
    }

    /// 启用的回收商品（签收页候选）。
    pub async fn list_recovery_products(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<RecoveryProductRecord>, AppError> {
        self.signs.list_recovery_products(tx).await
    }

    /// 按 id 取回收商品（含停用行）。
    pub async fn find_recovery_products(
        &self,
        tx: &mut dyn TransactionHandle,
        recovery_product_ids: &[i64],
    ) -> Result<Vec<RecoveryProductRecord>, AppError> {
        self.signs
            .find_recovery_products(tx, recovery_product_ids)
            .await
    }

    /// 按任务取已存在的签收记录。
    pub async fn find_sign_by_task(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
    ) -> Result<Option<SignRecord>, AppError> {
        self.signs.find_sign_by_task(tx, task_id).await
    }

    /// 写签收记录与明细。
    pub async fn create_sign(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewSignRecord,
    ) -> Result<SignRecord, AppError> {
        self.signs.create_sign(tx, input).await
    }

    /// 该任务的少货入库单号。
    pub async fn find_shortage_inbound_no(
        &self,
        tx: &mut dyn TransactionHandle,
        task_id: i64,
    ) -> Result<Option<String>, AppError> {
        self.signs.find_shortage_inbound_no(tx, task_id).await
    }

    /// 创建少货退货入库单（`source='delivery_shortage'`）。
    pub async fn create_shortage_inbound(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewShortageInbound,
    ) -> Result<String, AppError> {
        self.signs.create_shortage_inbound(tx, input).await
    }

    /// 取签收凭证文件（存在性 + 归属校验在用例层）。
    pub async fn find_proof_file(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
    ) -> Result<Option<SignProofFile>, AppError> {
        self.signs.find_proof_file(tx, file_id).await
    }
}

/// 重量展示值：`numeric` 转 `f64`（只用于展示，不参与金额运算）。
#[must_use]
pub fn weight_as_f64(weight: Option<Decimal>) -> Option<f64> {
    weight.and_then(|value| value.to_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_actions_follow_state_machine() {
        assert_eq!(
            task_allowed_actions_for("pending_assign"),
            vec!["publish".to_owned(), "assign".to_owned()]
        );
        assert_eq!(
            task_allowed_actions_for("pending_grab"),
            vec!["unpublish".to_owned(), "grab".to_owned()]
        );
        assert_eq!(
            task_allowed_actions_for("pending_delivery"),
            vec!["start".to_owned(), "transfer".to_owned()]
        );
        assert_eq!(
            task_allowed_actions_for("delivering"),
            vec![
                "sign".to_owned(),
                "transfer".to_owned(),
                "reject".to_owned()
            ]
        );
        assert!(task_allowed_actions_for("completed").is_empty());
        assert!(task_allowed_actions_for("cancelled").is_empty());
        assert_eq!(
            transfer_blocked_actions_for("pending_delivery"),
            vec!["start".to_owned()],
            "已有待确认转单时仍可开始配送"
        );
        assert_eq!(
            transfer_blocked_actions_for("delivering"),
            vec!["sign".to_owned(), "reject".to_owned()],
            "转单被挡不影响签收与拒收"
        );
    }

    #[test]
    fn recovery_product_availability_requires_on_status() {
        let mut product = RecoveryProductRecord {
            recovery_product_id: 1,
            name: "周转箱".to_owned(),
            unit_name: "个".to_owned(),
            unit_price_cent: 1_000,
            status: "on".to_owned(),
        };
        assert!(product.is_available());
        product.status = "off".to_owned();
        assert!(!product.is_available(), "停用回收商品不得用于抵扣");
    }

    #[test]
    fn courier_availability_requires_both_statuses() {
        let base = CourierRecord {
            courier_id: 1,
            identity_id: IdentityId::new(2),
            name: "配送员 E".to_owned(),
            phone: "13900000000".to_owned(),
            status: "active".to_owned(),
            identity_status: "active".to_owned(),
        };
        assert!(base.is_available());

        let mut disabled = base.clone();
        disabled.status = "disabled".to_owned();
        assert!(!disabled.is_available(), "配送员停用不得派单");

        let mut identity_disabled = base;
        identity_disabled.identity_status = "disabled".to_owned();
        assert!(!identity_disabled.is_available(), "绑定身份停用不得派单");
    }
}
