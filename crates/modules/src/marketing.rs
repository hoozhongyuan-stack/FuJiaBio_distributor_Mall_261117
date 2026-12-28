//! marketing 模块：券（配置、领取、我的券、占用/释放/核销、多券抵扣）（M2-05/05A/05B）。
//!
//! 金额与顺序的计算全部在 `b2b_core::coupon` 的纯函数里（可被 M4 退款直接复用）；
//! 本模块只负责把库里的券事实翻译成候选券、做等级/范围交集，然后调用纯函数。
//!
//! 锁定顺序（AGENTS.md R3）：券实例一律按 `coupon_instance_id` **升序**加锁；
//! 抵扣顺序（面额/到期/创建）只决定 `sort_no` 与回退顺序，不改变加锁顺序。

use std::collections::HashMap;
use std::sync::Arc;

use b2b_core::coupon::{
    AppliedCoupon, CouponCandidate, CouponLine, DiscountPlan, OrderCouponRow, RejectedCoupon,
    plan_coupon_refund, plan_discount,
};
use b2b_core::{AppError, BoxFuture, CustomerId, FieldError, FundsTx, OrderId, TransactionHandle};
use chrono::{DateTime, Utc};

/// 我的一张券（含不可用原因）。
#[derive(Debug, Clone)]
pub struct MyCouponView {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub kind: String,
    pub face_cent: i64,
    pub threshold_cent: i64,
    pub status: String,
    pub source: String,
    pub claimed_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub unavailable_reason: Option<String>,
}

/// 可领券列表行（领券中心；`claimed_count` 为该客户名下非作废实例数）。
#[derive(Debug, Clone)]
pub struct ClaimableCouponView {
    pub coupon_id: i64,
    pub name: String,
    pub kind: String,
    pub face_cent: i64,
    pub threshold_cent: i64,
    pub total_qty: i32,
    pub issued_qty: i32,
    pub remaining_qty: i32,
    pub per_user_limit: i32,
    pub claim_start_at: Option<DateTime<Utc>>,
    pub claim_end_at: Option<DateTime<Utc>>,
    pub valid_from: DateTime<Utc>,
    pub valid_to: DateTime<Utc>,
    /// 当前客户已持有的非作废实例数（用于每人限领判定）。
    pub claimed_count: i64,
}

/// 领券结果。
#[derive(Debug, Clone)]
pub struct ClaimedCoupon {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub expires_at: DateTime<Utc>,
}

/// 报价/下单时参与计算的券事实（由仓库一次读出，避免 N+1）。
#[derive(Debug, Clone)]
pub struct CouponFacts {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub face_cent: i64,
    pub threshold_cent: i64,
    /// 实例状态（available/occupied/used/void/expired）。
    pub instance_status: String,
    /// 活动状态（draft/active/paused/ended）。
    pub coupon_status: String,
    pub valid_from: DateTime<Utc>,
    pub valid_to: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub claimed_at: DateTime<Utc>,
    /// 适用等级；空表示不适用（C12 交集的第一半）。
    pub level_ids: Vec<i64>,
    pub scope_sku_ids: Vec<i64>,
    pub scope_category_ids: Vec<i64>,
}

impl CouponFacts {
    /// 该券能否覆盖这条明细（分类或 SKU 命中，且行允许用券）。
    fn covers(&self, line: &CouponableLine) -> bool {
        if !line.coupon_allowed || line.amount_cent <= 0 {
            return false;
        }
        if self.scope_sku_ids.is_empty() && self.scope_category_ids.is_empty() {
            // 范围为空视为全场可用（后台表单要求必填，历史数据兜底不误伤）。
            return true;
        }
        self.scope_sku_ids.contains(&line.sku_id)
            || line
                .category_id
                .is_some_and(|category| self.scope_category_ids.contains(&category))
    }
}

/// 一条待优惠明细（报价/下单共用）。
#[derive(Debug, Clone)]
pub struct CouponableLine {
    pub sku_id: i64,
    pub category_id: Option<i64>,
    pub amount_cent: i64,
    pub coupon_allowed: bool,
}

/// 多券计算上下文：客户等级 + 明细 + 现在。
#[derive(Debug, Clone)]
pub struct CouponQuoteContext {
    pub level_id: Option<i64>,
    pub now: DateTime<Utc>,
    pub lines: Vec<CouponableLine>,
}

/// 已成功占用的券（占用结果，抵扣额由报价计划提供）。
#[derive(Debug, Clone)]
pub struct OccupiedCoupon {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub face_cent: i64,
}

/// 下单时要写入 `order_coupons` 的一行。
#[derive(Debug, Clone)]
pub struct OrderCouponDraft {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
}

/// 订单券回退输入行（M4-04 退款成功时锁定与计算用）。
#[derive(Debug, Clone)]
pub struct CouponRefundFact {
    pub order_coupon_id: i64,
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
    pub restored_cent: i64,
    pub restorable: bool,
    /// 券实例当前状态（`used`/`occupied`/`available`/`expired`/`void`）。
    pub instance_status: String,
    /// 券实例核销归属订单（可能已被其它订单核销，B1）。
    pub used_order_id: Option<OrderId>,
    /// 券实例占用归属订单（可能已被其它订单占用，B1）。
    pub occupied_order_id: Option<OrderId>,
}

/// 退款券回退结果（B1：绑定已转移的券只累计账务额、不改实例并交审计）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CouponRestoreOutcome {
    pub restored_cent: i64,
    pub skipped: Vec<CouponRestoreSkip>,
}

/// 被跳过恢复的券（已被其它订单占用/核销或状态不匹配）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouponRestoreSkip {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub skipped_cent: i64,
    pub reason: String,
}

/// 券仓库端口（`coupons` / `coupon_instances` 的唯一写入口）。
pub trait CouponRepository: Send + Sync + std::fmt::Debug {
    fn list_customer_coupons<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<MyCouponView>, AppError>>;

    /// 可领券列表（领券中心）：进行中且未过期的活动券 + 当前客户已领数量。
    fn list_claimable_coupons<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<ClaimableCouponView>, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "marketing::list_claimable_coupons",
            ))
        })
    }

    /// 自领一张：锁 `coupons` 行 → 校验窗口/限领/余量 → 生成实例并扣减余量。
    fn claim<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        coupon_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<ClaimedCoupon, AppError>>;

    /// 读取参与计算的券事实（只读本人实例）。
    fn load_facts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        coupon_instance_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<CouponFacts>, AppError>>;

    /// 逐张占用（id 升序，条件更新）；任一张失败返回 422，由调用方回滚整单。
    ///
    /// `order_id` 为 `None` 表示订单尚未落库（提交订单阶段的锁序是券先于订单），
    /// 占用只置 `status='occupied'`，落单后必须调用 [`CouponRepository::attach_order`] 回填。
    fn occupy<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        order_id: Option<OrderId>,
        coupon_instance_ids: &'a [i64],
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<OccupiedCoupon>, AppError>>;

    /// 把已占用的券回填到刚生成的订单上（提交订单专用，与落单同事务）。
    ///
    /// 每行必须命中「`status='occupied'` 且尚未绑定订单」，否则返回 500——说明
    /// 占用与回填之间被别的路径改走，账实已经不一致。
    fn attach_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        coupon_instance_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 退款成功时锁定订单券（`coupon_instances` 按 id 升序 `FOR UPDATE`）并读取回退事实。
    fn lock_refund_coupons<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<CouponRefundFact>, AppError>>;

    /// 回写一张券的累计回退额/状态；仅当券实例仍绑定本订单
    /// （`used_order_id = 本单` 且占用为空/本单，或 `occupied_order_id = 本单` 且未核销）
    /// 时恢复 `available`/`expired` 并清归属；返回 `true` 表示实例已恢复，`false` 表示跳过。
    #[allow(clippy::too_many_arguments)]
    fn apply_coupon_restore<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        order_coupon_id: i64,
        coupon_instance_id: i64,
        add_cent: i64,
        restored_status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 释放该订单占用的券（取消/关单）：未过期回 `available`，过期置 `expired`。
    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 核销该订单占用的券（在线支付成功 / COD 收款）。
    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 后台券配置列表（`status` 为空表示全部），返回当页与总数。
    fn list_configs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        status: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<CouponConfigView>, i64), AppError>>;

    /// 读单张券配置；`for_update` 为真时锁行（改状态前先锁，避免与并发改状态交错）。
    fn find_config<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        coupon_id: i64,
        for_update: bool,
    ) -> BoxFuture<'a, Result<Option<CouponConfigView>, AppError>>;

    /// 新建券配置（`draft`），同时写入适用等级与商品范围。
    fn create_config<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        config: &'a NewCouponConfig,
    ) -> BoxFuture<'a, Result<CouponConfigView, AppError>>;

    /// 条件更新券配置状态：`WHERE id = $1 AND status = $2`，返回受影响行数。
    fn set_config_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        coupon_id: i64,
        expected: &'a str,
        next: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 定向发放批次列表（`coupon_id`/`status` 可空），返回当页与总数。
    fn list_batches<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        coupon_id: Option<i64>,
        status: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<CouponBatchView>, i64), AppError>>;

    /// 读单张定向发放批次。
    fn find_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CouponBatchView>, AppError>>;

    /// 只读预览定向发放（与发放同校验/同目标解析/同失败分类，但不写库、不占名额）。
    fn preview_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCouponBatch,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<CouponBatchPreview, AppError>>;

    /// 装修：创建微页面（含草稿 v1 与组件）。
    fn create_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a DecorationPageInput,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>>;
    /// 装修：微页面列表。
    fn list_pages<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<PageView>, i64), AppError>>;
    /// 装修：微页面详情（含版本与组件）。
    fn find_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
    ) -> BoxFuture<'a, Result<Option<PageView>, AppError>>;
    /// 装修：保存草稿（无草稿则新增版本 N+1），已发布版本内容不可改。
    fn save_page_draft<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        title: &'a str,
        remark: &'a str,
        components: &'a [DecorationComponentInput],
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>>;
    /// 装修：发布当前草稿（旧 published 置 archived）。
    fn publish_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>>;
    /// 装修：回滚 = 以历史版本为源生成新版本并发布（历史版本不可变）；
    /// 同时归档遗留草稿（返回被归档的草稿版本 id 列表供审计 `decoration.draft_superseded`）。
    fn rollback_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        version_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(PageView, Vec<i64>), AppError>>;
    /// 装修：下线当前 published 版本。
    fn offline_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>>;

    /// 装修：Banner/导航/弹窗列表。
    fn list_slots<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        status: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<DecorationSlotView>, i64), AppError>>;
    fn find_slot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
    ) -> BoxFuture<'a, Result<Option<DecorationSlotView>, AppError>>;
    fn create_slot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        input: &'a DecorationSlotInput,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<DecorationSlotView, AppError>>;
    fn update_slot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
        input: &'a DecorationSlotInput,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<DecorationSlotView, AppError>>;
    fn set_slot_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
        status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<DecorationSlotView, AppError>>;

    /// 素材登记（M5-02/S9；`file_id` 唯一，仅公开文件；`group_id` 可空表示未分组）。
    #[allow(clippy::too_many_arguments)]
    fn create_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
        name: &'a str,
        kind: &'a str,
        group_id: Option<i64>,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<MaterialView, AppError>>;
    /// 素材列表（`kind` / 分组可空；按创建时间倒序）。
    #[allow(clippy::too_many_arguments)]
    fn list_materials<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: Option<&'a str>,
        group_id: Option<i64>,
        ungrouped: bool,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<MaterialView>, i64), AppError>>;
    fn find_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        material_id: i64,
    ) -> BoxFuture<'a, Result<Option<MaterialView>, AppError>>;
    fn update_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        material_id: i64,
        name: &'a str,
        kind: &'a str,
        group_change: MaterialGroupChange,
    ) -> BoxFuture<'a, Result<Option<MaterialView>, AppError>>;
    /// 删除素材（被运营位或组件引用时 422；返回素材视图 + 存储键供磁盘清理）。
    fn delete_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        material_id: i64,
    ) -> BoxFuture<'a, Result<Option<(MaterialView, String)>, AppError>>;

    /// 锁定分组行（FOR SHARE）：素材入组/移动前校验分组存在并与删组串行（锁序：分组 → 素材）。
    fn lock_material_group_share<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
    /// 新建素材分组（name 唯一冲突 422 `name`）。
    fn create_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        sort_no: i32,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<MaterialGroupView, AppError>>;
    /// 素材分组分页列表（按 sort_no, id 升序；含 material_count）。
    fn list_material_groups<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<MaterialGroupView>, i64), AppError>>;
    fn find_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<MaterialGroupView>, AppError>>;
    /// 修改分组名称/排序（`name`/`sort_no` 可空表示不改；name 唯一冲突 422 `name`）。
    fn update_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
        name: Option<&'a str>,
        sort_no: Option<i32>,
    ) -> BoxFuture<'a, Result<Option<MaterialGroupView>, AppError>>;
    /// 删除分组（仅删分组行，FK ON DELETE SET NULL 解绑素材；返回分组视图 + 解绑素材数）。
    fn delete_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<(MaterialGroupView, i64)>, AppError>>;

    /// 小程序首页：启用且处于生效时间窗内的运营位（图片按公开文件过滤）。
    fn list_public_slots<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<DecorationSlotView>, AppError>>;
    /// 小程序首页：已发布微页面摘要。
    fn list_published_pages<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<PublishedPageSummary>, AppError>>;
    /// 小程序微页面：按 slug 读取已发布版本与清洗后的组件（草稿/下线/归档不返回）。
    fn find_published_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        slug: &'a str,
    ) -> BoxFuture<'a, Result<Option<PublishedPageView>, AppError>>;

    /// 创建批次并逐客户发放（锁序：取号在用例层 → `coupons` → 批次 → 实例）。
    fn issue_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCouponBatch,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<CouponBatchView, AppError>>;

    /// 撤回批次（Q08：只回补失败名额；available 作废、occupied 跳过、used 不动）。
    fn withdraw_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
        reason: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<CouponBatchView, AppError>>;
}

/// 定向发放批次视图（契约 `CouponBatch`；`status` 由 `withdrawn_at` 派生）。
#[derive(Debug, Clone)]
pub struct CouponBatchView {
    pub batch_id: i64,
    pub batch_no: String,
    pub coupon_id: i64,
    pub target_type: String,
    pub target_ref: String,
    pub target_count: i32,
    pub deducted_qty: i32,
    pub success_count: i32,
    pub fail_count: i32,
    pub restored_qty: i32,
    pub voided_instances: i32,
    pub occupied_skipped: i32,
    pub used_untouched: i32,
    pub status: String,
    pub issued_by: i64,
    pub created_at: DateTime<Utc>,
    pub withdrawn_at: Option<DateTime<Utc>>,
}

/// 定向发放批次入参（批次号由用例层取号后传入）。
#[derive(Debug, Clone)]
pub struct NewCouponBatch {
    pub batch_no: String,
    pub coupon_id: i64,
    pub target_type: String,
    pub target_ref: String,
    pub customer_ids: Vec<i64>,
    pub issued_by: i64,
}

/// 定向发放只读预览（契约 `CouponBatchPreview`；不写库、不占名额）。
#[derive(Debug, Clone)]
pub struct CouponBatchPreview {
    pub coupon_id: i64,
    pub target_type: String,
    /// 去重/匹配后的目标人数（命中人数，含后续按等级/状态/限领跳过者）。
    pub target_count: i32,
    /// 预计成功发券量（等级/状态/限领均通过）。
    pub expected_issue_count: i32,
    /// 非 approved 跳过数。
    pub skip_status_count: i32,
    /// 客户等级不在券适用等级内（含客户未设等级）跳过数。
    pub skip_level_count: i32,
    /// 该券在该客户名下（不含 void）已达每人限领的跳过数。
    pub skip_limit_count: i32,
    pub skip_total_count: i32,
    /// 当前可发余量。
    pub remaining_qty: i32,
    /// 整批预扣所需名额（= target_count，与发放容量校验同口径）。
    pub required_qty: i32,
    pub sufficient: bool,
    pub shortage_qty: i32,
}

/// 装修组件入参（U197/U198）。
#[derive(Debug, Clone)]
pub struct DecorationComponentInput {
    pub component_type: String,
    pub sort_no: i32,
    pub title: String,
    pub config: serde_json::Value,
    pub ref_ids: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct DecorationPageInput {
    pub slug: String,
    pub title: String,
    pub remark: String,
    pub components: Vec<DecorationComponentInput>,
}

#[derive(Debug, Clone)]
pub struct DecorationSlotInput {
    pub title: String,
    pub image_file_id: Option<i64>,
    pub link_type: String,
    pub link_ref: String,
    pub sort_no: i32,
    pub status: String,
    pub start_at: Option<DateTime<Utc>>,
    pub end_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct PageComponentView {
    pub component_id: i64,
    pub component_type: String,
    pub sort_no: i32,
    pub title: String,
    pub config: serde_json::Value,
    pub ref_ids: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct PageVersionView {
    pub version_id: i64,
    pub page_id: i64,
    pub version_no: i32,
    pub status: String,
    pub title: String,
    pub remark: String,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub components: Vec<PageComponentView>,
}

#[derive(Debug, Clone)]
pub struct PageView {
    pub page_id: i64,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub latest_version_no: i32,
    pub published_version_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub versions: Vec<PageVersionView>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecorationSlotKind {
    Banner,
    NavItem,
    PopupAd,
    Notice,
}

impl DecorationSlotKind {
    #[must_use]
    pub fn table(self) -> &'static str {
        match self {
            Self::Banner => "banners",
            Self::NavItem => "nav_items",
            Self::PopupAd => "popup_ads",
            Self::Notice => "notices",
        }
    }
    #[must_use]
    pub fn audit_prefix(self) -> &'static str {
        match self {
            Self::Banner => "banner",
            Self::NavItem => "nav_item",
            Self::PopupAd => "popup_ad",
            Self::Notice => "notice",
        }
    }
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Banner => "Banner",
            Self::NavItem => "导航",
            Self::PopupAd => "弹窗广告",
            Self::Notice => "公告",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecorationSlotView {
    pub slot_id: i64,
    pub title: String,
    pub image_file_id: Option<i64>,
    pub link_type: String,
    pub link_ref: String,
    pub sort_no: i32,
    pub status: String,
    pub start_at: Option<DateTime<Utc>>,
    pub end_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 营销素材视图（`materials` 关联 `files`，M5-02/S9；仅公开文件可登记）。
#[derive(Debug, Clone)]
pub struct MaterialView {
    pub material_id: i64,
    pub file_id: i64,
    pub name: String,
    pub kind: String,
    pub group_id: Option<i64>,
    pub group_name: Option<String>,
    pub visibility: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

/// 素材分组视图（S9；`material_count` 为组内素材数，与列表筛选口径一致）。
#[derive(Debug, Clone)]
pub struct MaterialGroupView {
    pub group_id: i64,
    pub name: String,
    pub sort_no: i32,
    pub material_count: i64,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

/// 素材分组变更语义：`Keep` 保持原分组，`Set(None)` 移到未分组，`Set(Some(id))` 移入分组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialGroupChange {
    Keep,
    Set(Option<i64>),
}

/// 小程序首页可见的已发布微页面摘要（M5-02）。
#[derive(Debug, Clone)]
pub struct PublishedPageSummary {
    pub slug: String,
    pub title: String,
}

/// 小程序读取的已发布微页面（仅 published 版本与清洗后的组件，M5-02）。
#[derive(Debug, Clone)]
pub struct PublishedPageView {
    pub page_id: i64,
    pub slug: String,
    pub title: String,
    pub version_id: i64,
    pub version_no: i32,
    pub published_at: Option<DateTime<Utc>>,
    pub components: Vec<PageComponentView>,
}

/// 后台券配置视图（与契约 `Coupon` 一一对应）。
#[derive(Debug, Clone)]
pub struct CouponConfigView {
    pub coupon_id: i64,
    pub name: String,
    pub kind: String,
    pub face_cent: i64,
    pub threshold_cent: i64,
    pub total_qty: i32,
    pub issued_qty: i32,
    pub remaining_qty: i32,
    pub per_user_limit: i32,
    pub claim_start_at: Option<DateTime<Utc>>,
    pub claim_end_at: Option<DateTime<Utc>>,
    pub valid_from: DateTime<Utc>,
    pub valid_to: DateTime<Utc>,
    pub status: String,
    pub level_ids: Vec<i64>,
    pub category_ids: Vec<i64>,
    pub sku_ids: Vec<i64>,
}

/// 新建券配置入参（后台表单校验通过后传入）。
#[derive(Debug, Clone)]
pub struct NewCouponConfig {
    pub name: String,
    pub kind: String,
    pub face_cent: i64,
    pub threshold_cent: i64,
    pub total_qty: i32,
    pub per_user_limit: i32,
    pub claim_start_at: Option<DateTime<Utc>>,
    pub claim_end_at: Option<DateTime<Utc>>,
    pub valid_from: DateTime<Utc>,
    pub valid_to: DateTime<Utc>,
    pub level_ids: Vec<i64>,
    pub category_ids: Vec<i64>,
    pub sku_ids: Vec<i64>,
}

/// 券配置允许的状态迁移（`draft → active → paused → active|ended`）。
///
/// 只用于给出 409 的 `allowed_actions` 与拒绝非法目标值；真正的写入仍走
/// `UPDATE ... WHERE id = $1 AND status = $2`（AGENTS.md R6）。
#[must_use]
pub fn coupon_status_actions(current: &str) -> Vec<String> {
    let actions: &[&str] = match current {
        "draft" => &["active", "ended"],
        "active" => &["paused", "ended"],
        "paused" => &["active", "ended"],
        _ => &[],
    };
    actions.iter().map(|item| (*item).to_owned()).collect()
}

/// marketing 门面。
#[derive(Debug, Clone)]
pub struct CouponFacade {
    repo: Arc<dyn CouponRepository>,
}

impl CouponFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn CouponRepository>) -> Self {
        Self { repo }
    }

    pub async fn my_coupons(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        now: DateTime<Utc>,
    ) -> Result<Vec<MyCouponView>, AppError> {
        self.repo.list_customer_coupons(tx, customer_id, now).await
    }

    pub async fn claimable_coupons(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        now: DateTime<Utc>,
    ) -> Result<Vec<ClaimableCouponView>, AppError> {
        self.repo.list_claimable_coupons(tx, customer_id, now).await
    }

    pub async fn claim(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        coupon_id: i64,
        now: DateTime<Utc>,
    ) -> Result<ClaimedCoupon, AppError> {
        self.repo.claim(tx, customer_id, coupon_id, now).await
    }

    /// 多券抵扣与分摊（逐券独立校验 → 抵扣顺序 → 分摊到分）。
    pub async fn plan_quote(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        coupon_instance_ids: &[i64],
        context: &CouponQuoteContext,
    ) -> Result<DiscountPlan, AppError> {
        if coupon_instance_ids.is_empty() {
            return Ok(plan_discount(&[], &core_lines(&context.lines)));
        }

        let facts = self
            .repo
            .load_facts(tx, customer_id, coupon_instance_ids)
            .await?;
        if facts.len() != coupon_instance_ids.len() {
            return Err(AppError::CouponUnavailable(
                "优惠券不存在或不属于当前客户".to_owned(),
            ));
        }

        // 同一活动券每单限一张（D-01）：不静默取一张。
        let mut seen = std::collections::BTreeSet::new();
        for fact in &facts {
            if !seen.insert(fact.coupon_id) {
                return Err(AppError::CouponDuplicate {
                    coupon_id: fact.coupon_id,
                });
            }
        }

        let core_lines = core_lines(&context.lines);
        let mut candidates: Vec<CouponCandidate> = Vec::new();
        let mut rejected: Vec<RejectedCoupon> = Vec::new();

        for fact in &facts {
            if let Some(reason) = unavailable_reason(fact, context) {
                rejected.push(RejectedCoupon {
                    coupon_instance_id: fact.coupon_instance_id,
                    coupon_id: fact.coupon_id,
                    name: fact.name.clone(),
                    reason,
                });
                continue;
            }
            let eligible_lines = context
                .lines
                .iter()
                .enumerate()
                .filter(|(_, line)| fact.covers(line))
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            candidates.push(CouponCandidate {
                coupon_instance_id: fact.coupon_instance_id,
                coupon_id: fact.coupon_id,
                name: fact.name.clone(),
                face_cent: fact.face_cent,
                threshold_cent: fact.threshold_cent,
                expires_at: fact.expires_at,
                created_at: fact.claimed_at,
                eligible_lines,
            });
        }

        let mut plan = plan_discount(&candidates, &core_lines);
        plan.rejected.extend(rejected);

        // 明确勾选却一张都用不了：按 422 返回，不静默按无券计算。
        if plan.coupons.is_empty() {
            let reason = plan
                .rejected
                .first()
                .map(|item| item.reason.clone())
                .unwrap_or_else(|| "优惠券不可用".to_owned());
            return Err(AppError::CouponUnavailable(reason));
        }
        Ok(plan)
    }

    pub async fn occupy(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        order_id: Option<OrderId>,
        coupon_instance_ids: &[i64],
        now: DateTime<Utc>,
    ) -> Result<Vec<OccupiedCoupon>, AppError> {
        self.repo
            .occupy(tx, customer_id, order_id, coupon_instance_ids, now)
            .await
    }

    /// 落单后把占用的券回填到订单（与提交订单同事务）。
    pub async fn attach_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        coupon_instance_ids: &[i64],
    ) -> Result<(), AppError> {
        self.repo
            .attach_order(tx, order_id, coupon_instance_ids)
            .await
    }

    /// 释放某订单占用的券（占用或未出库取消时已核销的券同口径退回：未过期置 `available`，
    /// 已过期置 `expired`；`occupied_order_id` / `used_order_id` 与 `used_at` 清空）。
    ///
    /// 锁序与 `occupy` 一致：先按**券实例 id 升序** `ORDER BY id ... FOR UPDATE` 一次性锁全量，
    /// 再逐张条件更新。多券订单的取消/关单/下单失败回滚都走这里，
    /// 与提交订单的加锁顺序相同（AGENTS.md R3），避免两条路径互相等待。
    pub async fn release(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo.release(tx, order_id, now).await
    }

    pub async fn consume(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo.consume(tx, order_id, now).await
    }

    /// 入账时核销券：只接受资金事务（安全复核 L10），普通事务请用 [`Self::consume`]。
    pub async fn consume_in_funds(
        &self,
        tx: &mut FundsTx,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.repo.consume(tx.handle(), order_id, now).await
    }

    /// 后台券配置列表（`status` 为空表示全部）。
    pub async fn list_configs(
        &self,
        tx: &mut dyn TransactionHandle,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<CouponConfigView>, i64), AppError> {
        self.repo.list_configs(tx, status, page, page_size).await
    }

    /// 新建券配置：字段校验 → 落库为 `draft`。
    pub async fn create_config(
        &self,
        tx: &mut dyn TransactionHandle,
        config: &NewCouponConfig,
    ) -> Result<CouponConfigView, AppError> {
        validate_coupon_config(
            config.face_cent,
            config.threshold_cent,
            config.per_user_limit,
            config.total_qty,
            config.valid_from,
            config.valid_to,
        )?;
        let mut errors = Vec::new();
        if !matches!(config.kind.as_str(), "threshold" | "no_threshold") {
            errors.push(FieldError::new(
                "kind",
                "券类型只支持 threshold / no_threshold",
            ));
        }
        if config.name.trim().is_empty() {
            errors.push(FieldError::new("name", "券名称不能为空"));
        }
        if config.level_ids.is_empty() {
            errors.push(FieldError::new(
                "level_ids",
                "至少选择一个适用等级，否则券无法参与抵扣",
            ));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        self.repo.create_config(tx, config).await
    }

    /// 改券配置状态：先锁行确定当前状态，再条件更新；非法目标返回 409。
    pub async fn change_config_status(
        &self,
        tx: &mut dyn TransactionHandle,
        coupon_id: i64,
        next: &str,
    ) -> Result<CouponConfigView, AppError> {
        let current = self
            .repo
            .find_config(tx, coupon_id, true)
            .await?
            .ok_or(AppError::NotFound)?;
        let allowed = coupon_status_actions(&current.status);
        if !allowed.iter().any(|item| item == next) {
            return Err(AppError::StateConflict {
                current_status: current.status.clone(),
                allowed_actions: allowed,
            });
        }
        let updated = self
            .repo
            .set_config_status(tx, coupon_id, &current.status, next)
            .await?;
        if updated != 1 {
            // 行在锁内被改走：说明条件更新与锁不一致，属实现缺陷而不是并发冲突。
            return Err(AppError::Internal(
                "券配置状态条件更新未命中目标行".to_owned(),
            ));
        }
        self.repo
            .find_config(tx, coupon_id, false)
            .await?
            .ok_or(AppError::NotFound)
    }

    /// 定向发放批次列表（`status` 仅 issued / withdrawn）。
    pub async fn list_batches(
        &self,
        tx: &mut dyn TransactionHandle,
        coupon_id: Option<i64>,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<CouponBatchView>, i64), AppError> {
        if let Some(value) = status {
            if !matches!(value, "issued" | "withdrawn") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "批次状态只支持 issued / withdrawn",
                )]));
            }
        }
        self.repo
            .list_batches(tx, coupon_id, status, page, page_size)
            .await
    }

    pub async fn find_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_no: &str,
    ) -> Result<Option<CouponBatchView>, AppError> {
        self.repo.find_batch(tx, batch_no).await
    }

    /// 创建定向发放批次并立即发放；目标/余量/券状态校验在仓库锁内完成。
    pub async fn issue_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewCouponBatch,
        now: DateTime<Utc>,
    ) -> Result<CouponBatchView, AppError> {
        validate_coupon_batch(input)?;
        self.repo.issue_batch(tx, input, now).await
    }

    /// 只读预览定向发放；不取号、不写库、不占名额。
    pub async fn preview_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewCouponBatch,
        now: DateTime<Utc>,
    ) -> Result<CouponBatchPreview, AppError> {
        validate_coupon_batch_target(input)?;
        self.repo.preview_batch(tx, input, now).await
    }

    /// 撤回定向发放批次（Q08）；原因必填（trim 后 1..=200 字符）。
    pub async fn withdraw_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_no: &str,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<CouponBatchView, AppError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "reason",
                "撤回原因不能为空",
            )]));
        }
        if reason.chars().count() > 200 {
            return Err(AppError::Validation(vec![FieldError::new(
                "reason",
                "撤回原因不超过 200 字",
            )]));
        }
        self.repo.withdraw_batch(tx, batch_no, reason, now).await
    }

    /// 券回退计算（M2-05B，纯计算不写库；M4 退款复用）。
    #[must_use]
    pub fn plan_refund(
        &self,
        rows: &[OrderCouponRow],
        payable_cent: i64,
        refund_cent: i64,
    ) -> Vec<b2b_core::CouponRefundPlan> {
        plan_coupon_refund(rows, payable_cent, refund_cent)
    }

    /// 退款成功时执行券回退（M4-04 / D-M4-06）。
    ///
    /// 调用 M2 纯函数 `plan_coupon_refund` 计算本次回退；每张券以剩余分摊额
    /// `min(face_cent, discount_cent) - restored_cent` 为上限，累计不超上限；
    /// 锁序由仓库层按 `coupon_instance_id` 升序 `FOR UPDATE` 保证。
    /// 返回本次实际累计回退金额（分，用于审计）。
    pub async fn restore_on_refund(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        payable_cent: i64,
        refund_cent: i64,
        now: DateTime<Utc>,
    ) -> Result<CouponRestoreOutcome, AppError> {
        let facts = self.repo.lock_refund_coupons(tx, order_id, now).await?;
        if facts.is_empty() {
            return Ok(CouponRestoreOutcome::default());
        }
        let rows: Vec<OrderCouponRow> = facts
            .iter()
            .map(|fact| OrderCouponRow {
                coupon_instance_id: fact.coupon_instance_id,
                coupon_id: fact.coupon_id,
                face_cent: fact.face_cent,
                discount_cent: fact.discount_cent,
                sort_no: fact.sort_no,
                restorable: fact.restorable,
            })
            .collect();
        let mut plans = plan_coupon_refund(&rows, payable_cent, refund_cent);
        let fact_map: HashMap<i64, &CouponRefundFact> = facts
            .iter()
            .map(|fact| (fact.coupon_instance_id, fact))
            .collect();
        let mut outcome = CouponRestoreOutcome::default();
        for plan in &mut plans {
            let Some(fact) = fact_map.get(&plan.coupon_instance_id).copied() else {
                continue;
            };
            let cap = fact.face_cent.min(fact.discount_cent);
            let remaining = (cap - fact.restored_cent).max(0);
            plan.refund_cent = plan.refund_cent.min(remaining);
            if plan.refund_cent <= 0 {
                continue;
            }
            let bound_to_order = fact_bound_to_order(fact, order_id);
            let bound_elsewhere = fact_bound_elsewhere(fact, order_id);
            let applied = self
                .repo
                .apply_coupon_restore(
                    tx,
                    order_id,
                    fact.order_coupon_id,
                    fact.coupon_instance_id,
                    plan.refund_cent,
                    plan.restored_status,
                    now,
                )
                .await?;
            if !applied && bound_elsewhere {
                outcome.skipped.push(CouponRestoreSkip {
                    coupon_instance_id: fact.coupon_instance_id,
                    coupon_id: fact.coupon_id,
                    skipped_cent: plan.refund_cent,
                    reason: format!(
                        "coupon instance bound to another order (status={})",
                        fact.instance_status
                    ),
                });
            } else if !applied && bound_to_order {
                return Err(AppError::Internal(format!(
                    "券实例归属于本单但恢复未生效：coupon_instance={}",
                    fact.coupon_instance_id
                )));
            }
            outcome.restored_cent = outcome
                .restored_cent
                .checked_add(plan.refund_cent)
                .ok_or_else(|| AppError::Internal("券回退金额溢出".to_owned()))?;
        }
        Ok(outcome)
    }
}

/// B1：券实例是否仍绑定本订单。
fn fact_bound_to_order(fact: &CouponRefundFact, order_id: OrderId) -> bool {
    match fact.instance_status.as_str() {
        "used" => {
            fact.used_order_id == Some(order_id)
                && match fact.occupied_order_id {
                    None => true,
                    Some(id) => id == order_id,
                }
        }
        "occupied" => fact.occupied_order_id == Some(order_id) && fact.used_order_id.is_none(),
        _ => false,
    }
}

/// B1：券实例是否已被其它订单占用/核销（跳过恢复并交审计）。
fn fact_bound_elsewhere(fact: &CouponRefundFact, order_id: OrderId) -> bool {
    match fact.instance_status.as_str() {
        "used" => {
            matches!(fact.used_order_id, Some(id) if id != order_id)
                || matches!(fact.occupied_order_id, Some(id) if id != order_id)
        }
        "occupied" => {
            matches!(fact.occupied_order_id, Some(id) if id != order_id)
                || matches!(fact.used_order_id, Some(id) if id != order_id)
        }
        _ => false,
    }
}

fn core_lines(lines: &[CouponableLine]) -> Vec<CouponLine> {
    lines
        .iter()
        .map(|line| CouponLine {
            amount_cent: line.amount_cent,
        })
        .collect()
}

/// 逐券可用性：状态、有效期、活动状态、等级交集（明细交集在 `covers` 里）。
fn unavailable_reason(fact: &CouponFacts, context: &CouponQuoteContext) -> Option<String> {
    if fact.instance_status != "available" {
        return Some(match fact.instance_status.as_str() {
            "occupied" => "该券已被订单占用".to_owned(),
            "used" => "该券已使用".to_owned(),
            "expired" => "该券已过期".to_owned(),
            _ => "该券不可用".to_owned(),
        });
    }
    if fact.coupon_status != "active" {
        return Some("券活动已暂停或结束".to_owned());
    }
    if fact.expires_at <= context.now
        || fact.valid_to <= context.now
        || fact.valid_from > context.now
    {
        return Some("该券不在有效期内".to_owned());
    }
    if fact.level_ids.is_empty() {
        return Some("该券未配置适用等级".to_owned());
    }
    if let Some(level_id) = context.level_id {
        if !fact.level_ids.contains(&level_id) {
            return Some("等级不符".to_owned());
        }
    } else {
        return Some("客户未设置等级".to_owned());
    }
    None
}

/// 把 `DiscountPlan` 转成 `order_coupons` 行与明细分摊（下单/报价共用）。
#[must_use]
pub fn order_coupon_drafts(plan: &DiscountPlan) -> Vec<OrderCouponDraft> {
    plan.coupons
        .iter()
        .map(|coupon: &AppliedCoupon| OrderCouponDraft {
            coupon_instance_id: coupon.coupon_instance_id,
            coupon_id: coupon.coupon_id,
            face_cent: coupon.face_cent,
            discount_cent: coupon.discount_cent,
            sort_no: coupon.sort_no,
        })
        .collect()
}

impl CouponFacade {
    pub async fn create_page(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &DecorationPageInput,
        now: DateTime<Utc>,
    ) -> Result<PageView, AppError> {
        validate_decoration_page(input)?;
        self.repo.create_page(tx, input, now).await
    }
    pub async fn list_pages(
        &self,
        tx: &mut dyn TransactionHandle,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<PageView>, i64), AppError> {
        self.repo.list_pages(tx, page, page_size).await
    }
    pub async fn find_page(
        &self,
        tx: &mut dyn TransactionHandle,
        page_id: i64,
    ) -> Result<Option<PageView>, AppError> {
        self.repo.find_page(tx, page_id).await
    }
    pub async fn save_page_draft(
        &self,
        tx: &mut dyn TransactionHandle,
        page_id: i64,
        title: &str,
        remark: &str,
        components: &[DecorationComponentInput],
        now: DateTime<Utc>,
    ) -> Result<PageView, AppError> {
        validate_page_save(title, remark, components)?;
        self.repo
            .save_page_draft(tx, page_id, title, remark, components, now)
            .await
    }
    pub async fn publish_page(
        &self,
        tx: &mut dyn TransactionHandle,
        page_id: i64,
        now: DateTime<Utc>,
    ) -> Result<PageView, AppError> {
        self.repo.publish_page(tx, page_id, now).await
    }
    pub async fn rollback_page(
        &self,
        tx: &mut dyn TransactionHandle,
        page_id: i64,
        version_id: i64,
        now: DateTime<Utc>,
    ) -> Result<(PageView, Vec<i64>), AppError> {
        self.repo.rollback_page(tx, page_id, version_id, now).await
    }
    pub async fn offline_page(
        &self,
        tx: &mut dyn TransactionHandle,
        page_id: i64,
        now: DateTime<Utc>,
    ) -> Result<PageView, AppError> {
        self.repo.offline_page(tx, page_id, now).await
    }
    pub async fn list_slots(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<DecorationSlotView>, i64), AppError> {
        if let Some(value) = status {
            if !matches!(value, "enabled" | "disabled") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "status",
                    "状态只支持 enabled / disabled",
                )]));
            }
        }
        self.repo
            .list_slots(tx, kind, status, page, page_size)
            .await
    }
    pub async fn find_slot(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
    ) -> Result<Option<DecorationSlotView>, AppError> {
        self.repo.find_slot(tx, kind, slot_id).await
    }
    pub async fn create_slot(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        input: &DecorationSlotInput,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<DecorationSlotView, AppError> {
        validate_slot(input, now)?;
        self.repo
            .create_slot(tx, kind, input, created_by, now)
            .await
    }
    pub async fn update_slot(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
        input: &DecorationSlotInput,
        now: DateTime<Utc>,
    ) -> Result<DecorationSlotView, AppError> {
        validate_slot(input, now)?;
        self.repo.update_slot(tx, kind, slot_id, input, now).await
    }
    pub async fn set_slot_status(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<DecorationSlotView, AppError> {
        if !matches!(status, "enabled" | "disabled") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "状态只支持 enabled / disabled",
            )]));
        }
        self.repo
            .set_slot_status(tx, kind, slot_id, status, now)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_material(
        &self,
        tx: &mut dyn TransactionHandle,
        file_id: i64,
        name: &str,
        kind: &str,
        group_id: Option<i64>,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<MaterialView, AppError> {
        self.repo
            .create_material(tx, file_id, name, kind, group_id, created_by, now)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn list_materials(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: Option<&str>,
        group_id: Option<i64>,
        ungrouped: bool,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<MaterialView>, i64), AppError> {
        self.repo
            .list_materials(tx, kind, group_id, ungrouped, page, page_size)
            .await
    }
    pub async fn find_material(
        &self,
        tx: &mut dyn TransactionHandle,
        material_id: i64,
    ) -> Result<Option<MaterialView>, AppError> {
        self.repo.find_material(tx, material_id).await
    }
    pub async fn update_material(
        &self,
        tx: &mut dyn TransactionHandle,
        material_id: i64,
        name: &str,
        kind: &str,
        group_change: MaterialGroupChange,
    ) -> Result<Option<MaterialView>, AppError> {
        self.repo
            .update_material(tx, material_id, name, kind, group_change)
            .await
    }
    pub async fn delete_material(
        &self,
        tx: &mut dyn TransactionHandle,
        material_id: i64,
    ) -> Result<Option<(MaterialView, String)>, AppError> {
        self.repo.delete_material(tx, material_id).await
    }
    pub async fn lock_material_group_share(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<bool, AppError> {
        self.repo.lock_material_group_share(tx, group_id).await
    }
    pub async fn create_material_group(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
        sort_no: i32,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> Result<MaterialGroupView, AppError> {
        self.repo
            .create_material_group(tx, name, sort_no, created_by, now)
            .await
    }
    pub async fn list_material_groups(
        &self,
        tx: &mut dyn TransactionHandle,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<MaterialGroupView>, i64), AppError> {
        self.repo.list_material_groups(tx, page, page_size).await
    }
    pub async fn find_material_group(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<Option<MaterialGroupView>, AppError> {
        self.repo.find_material_group(tx, group_id).await
    }
    pub async fn update_material_group(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
        name: Option<&str>,
        sort_no: Option<i32>,
    ) -> Result<Option<MaterialGroupView>, AppError> {
        self.repo
            .update_material_group(tx, group_id, name, sort_no)
            .await
    }
    pub async fn delete_material_group(
        &self,
        tx: &mut dyn TransactionHandle,
        group_id: i64,
    ) -> Result<Option<(MaterialGroupView, i64)>, AppError> {
        self.repo.delete_material_group(tx, group_id).await
    }
    pub async fn list_public_slots(
        &self,
        tx: &mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        now: DateTime<Utc>,
    ) -> Result<Vec<DecorationSlotView>, AppError> {
        self.repo.list_public_slots(tx, kind, now).await
    }
    pub async fn list_published_pages(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<PublishedPageSummary>, AppError> {
        self.repo.list_published_pages(tx).await
    }
    pub async fn find_published_page(
        &self,
        tx: &mut dyn TransactionHandle,
        slug: &str,
    ) -> Result<Option<PublishedPageView>, AppError> {
        self.repo.find_published_page(tx, slug).await
    }
}

fn validate_decoration_page(input: &DecorationPageInput) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let slug = input.slug.trim();
    if slug.len() < 2
        || slug.len() > 64
        || !slug
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        || !slug.starts_with(|ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit())
    {
        errors.push(FieldError::new(
            "slug",
            "slug 须为 2–64 位小写字母/数字/连字符，且以字母或数字开头",
        ));
    }
    if let Err(AppError::Validation(mut more)) =
        validate_page_save(&input.title, &input.remark, &input.components)
    {
        errors.append(&mut more);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 组件结构与排序校验（引用存在性在仓库事务内校验）。
pub fn validate_page_save(
    title: &str,
    remark: &str,
    components: &[DecorationComponentInput],
) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let trimmed = title.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 100 {
        errors.push(FieldError::new("title", "页面标题必填且不超过 100 字"));
    }
    if remark.chars().count() > 500 {
        errors.push(FieldError::new("remark", "备注不超过 500 字"));
    }
    if components.is_empty() || components.len() > 50 {
        errors.push(FieldError::new("components", "组件数量须在 1–50 之间"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (index, component) in components.iter().enumerate() {
        if !matches!(
            component.component_type.as_str(),
            "banner"
                | "notice"
                | "product_grid"
                | "category_grid"
                | "coupon_grid"
                | "rich_text"
                | "image"
        ) {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].component_type"),
                "组件类型不在闭集内",
            ));
        }
        if component.sort_no <= 0 || !seen.insert(component.sort_no) {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].sort_no"),
                "组件排序须为正整数且版本内不重复",
            ));
        }
        if component.title.chars().count() > 100 {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].title"),
                "组件标题不超过 100 字",
            ));
        }
        if !component.config.is_object() {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].config"),
                "组件 config 必须为 JSON 对象",
            ));
        }
        if component.ref_ids.len() > 100 {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].ref_ids"),
                "每个组件引用不超过 100 个",
            ));
        }
        if matches!(
            component.component_type.as_str(),
            "product_grid" | "category_grid" | "coupon_grid"
        ) && component.ref_ids.is_empty()
        {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].ref_ids"),
                "商品/分类/券组件至少引用一个对象",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 纯文本清洗：移除 `<...>` 标签与控制字符（保留换行/制表），按字符截断。
///
/// 写入侧与输出侧共用（公告 title/link_ref 防御性再清洗）。
#[must_use]
pub fn sanitize_plain_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            '\n' | '\t' => out.push(ch),
            c if c.is_control() => {}
            c => out.push(c),
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.chars().take(max_chars).collect()
}

fn validate_slot(input: &DecorationSlotInput, now: DateTime<Utc>) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let title = input.title.trim();
    if title.is_empty() || title.chars().count() > 100 {
        errors.push(FieldError::new("title", "标题必填且不超过 100 字"));
    }
    if !matches!(
        input.link_type.as_str(),
        "none" | "page" | "product" | "category" | "coupon" | "url"
    ) {
        errors.push(FieldError::new("link_type", "链接类型不在闭集内"));
    }
    if input.link_type != "none" && input.link_ref.trim().is_empty() {
        errors.push(FieldError::new("link_ref", "非 none 链接必须填写 link_ref"));
    }
    if input.link_ref.trim().chars().count() > 500 {
        errors.push(FieldError::new("link_ref", "链接不超过 500 字"));
    }
    if input.link_type == "url"
        && !(input.link_ref.starts_with("http://") || input.link_ref.starts_with("https://"))
    {
        errors.push(FieldError::new(
            "link_ref",
            "url 链接须以 http:// 或 https:// 开头",
        ));
    }
    if input.sort_no < 0 {
        errors.push(FieldError::new("sort_no", "排序不能为负"));
    }
    if !matches!(input.status.as_str(), "enabled" | "disabled") {
        errors.push(FieldError::new("status", "状态只支持 enabled / disabled"));
    }
    if let (Some(start), Some(end)) = (input.start_at, input.end_at) {
        if end <= start {
            errors.push(FieldError::new("end_at", "结束时间必须晚于开始时间"));
        }
    }
    if input.status == "enabled" && input.end_at.is_some_and(|end| end <= now) {
        errors.push(FieldError::new("end_at", "结束时间已过，不能上线"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 定向发放批次入参校验（目标类型与目标字段互斥）。
fn validate_coupon_batch(input: &NewCouponBatch) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if input.batch_no.trim().is_empty() {
        errors.push(FieldError::new("batch_no", "批次号不能为空"));
    }
    if let Err(AppError::Validation(target_errors)) = validate_coupon_batch_target(input) {
        errors.extend(target_errors);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 目标三选一校验（发放与只读预览共用；不校验批次号/签发人）。
fn validate_coupon_batch_target(input: &NewCouponBatch) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let target_ref = input.target_ref.trim();
    match input.target_type.as_str() {
        "customers" => {
            if input.customer_ids.is_empty() {
                errors.push(FieldError::new(
                    "customer_ids",
                    "按客户名单发放时 customer_ids 不能为空",
                ));
            }
            if input.customer_ids.iter().any(|id| *id <= 0) {
                errors.push(FieldError::new("customer_ids", "客户 id 必须为正整数"));
            }
            if !target_ref.is_empty() {
                errors.push(FieldError::new(
                    "target_ref",
                    "按客户名单发放时 target_ref 必须为空",
                ));
            }
        }
        "level" | "group" => {
            if target_ref.is_empty() {
                errors.push(FieldError::new(
                    "target_ref",
                    "按等级/分组发放时 target_ref 不能为空",
                ));
            }
            if !input.customer_ids.is_empty() {
                errors.push(FieldError::new(
                    "customer_ids",
                    "按等级/分组发放时不得传 customer_ids",
                ));
            }
        }
        _ => errors.push(FieldError::new(
            "target_type",
            "目标类型只支持 customers / level / group",
        )),
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 券配置校验（后台新建/编辑用；M2 只做基础校验）。
pub fn validate_coupon_config(
    face_cent: i64,
    threshold_cent: i64,
    per_user_limit: i32,
    total_qty: i32,
    valid_from: DateTime<Utc>,
    valid_to: DateTime<Utc>,
) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if face_cent <= 0 {
        errors.push(FieldError::new("face_cent", "面额必须大于零"));
    }
    if threshold_cent < 0 {
        errors.push(FieldError::new("threshold_cent", "门槛不能为负"));
    }
    if per_user_limit <= 0 {
        errors.push(FieldError::new("per_user_limit", "每人限领必须大于零"));
    }
    if total_qty < per_user_limit {
        errors.push(FieldError::new("total_qty", "总量不能小于每人限领数"));
    }
    if valid_to <= valid_from {
        errors.push(FieldError::new("valid_to", "有效期结束必须晚于开始"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}
