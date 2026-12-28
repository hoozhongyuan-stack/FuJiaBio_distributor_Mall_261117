//! trade 模块：报价、订单、状态机与客户侧派生状态（唯一写入主权）。
//!
//! 状态值域与迁移见 `design/state-machines.md` §1；订单只有 `orders.status` 一个主状态，
//! 客户侧 5 态由视图派生，任何一轴（打印/回单/代收）不得回写主状态（C04）。
//!
//! 订单写入只能经 [`OrderRepository`]；门面不自己开事务，事务句柄由用例层传入。
//!
//! M2-07 起本模块同时承担订单读模型（列表/详情）与未出库取消、超时关单、
//! 支付入账的订单侧迁移；所有状态迁移都是**条件更新**（AGENTS.md R6），
//! 受影响行数为 0 由用例层翻译成 409 `STATE_CONFLICT` / 跳过（关单任务）。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, CustomerId, DocumentNo, FundsTx, IdentityId, Money, OrderId, QuoteId,
    SkuId, SkuUnitId, TransactionHandle, UserId, WarehouseId,
};
use chrono::{DateTime, NaiveDate, Utc};

/// 收货快照：下单时从客户地址复制，之后改地址不影响已生成订单（§5.1）。
#[derive(Debug, Clone)]
pub struct OrderReceiver {
    pub name: String,
    pub phone: String,
    pub address: String,
    /// 配送区域（`customer_addresses.area_id` 快照）。
    pub area_id: Option<i64>,
}

/// `order_coupons` 的一行（`sort_no` 决定抵扣展示与退款回退顺序）。
#[derive(Debug, Clone)]
pub struct SubmitOrderCoupon {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
}

/// 提交订单入参（M2-06）。
#[derive(Debug, Clone)]
pub struct SubmitOrderInput {
    pub quote_id: QuoteId,
    pub customer_id: CustomerId,
    pub warehouse_id: WarehouseId,
    /// 报价渠道快照：`self`（客户自购）/ `assisted`（业务员代客）。
    pub channel: String,
    /// 支付方式：`online` / `cod`（必须落在店铺与客户授权的交集内）。
    pub payment_method: String,
    /// 下单归属快照：客户当前业务员（§4.3），与代客操作人无关。
    pub salesperson_id: Option<IdentityId>,
    pub placed_by_user_id: UserId,
    /// 初始主状态：在线待付款 `pending_payment`；COD 或券后应付 0 直接 `pending_print`。
    pub status: String,
    pub remark: String,
    pub expected_slot: Option<String>,
    pub receiver: OrderReceiver,
    pub goods_amount: Money,
    pub discount: Money,
    pub payable: Money,
    /// 在线支付截止时间（COD 与零元订单为 `None`）。
    pub pay_deadline_at: Option<DateTime<Utc>>,
    pub requested_date: Option<NaiveDate>,
    pub idempotency_key: String,
    /// 券抵扣明细；无券为空数组。
    pub coupons: Vec<SubmitOrderCoupon>,
    pub lines: Vec<SubmitOrderLine>,
}

/// 订单行：下单时的商品与价格快照（`order_items` 的一行）。
#[derive(Debug, Clone)]
pub struct SubmitOrderLine {
    pub sku_id: SkuId,
    pub sku_unit_id: SkuUnitId,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub qty: i64,
    /// 基础单位数量（`qty × factor_to_base`），库存预留按它扣。
    pub base_qty: i64,
    pub unit_price_cent: i64,
    pub price_source: String,
    pub line_amount_cent: i64,
    pub discount_share_cent: i64,
    /// `line_amount_cent - discount_share_cent`（库层 CHECK 同口径）。
    pub net_amount_cent: i64,
    pub commission_kind: String,
    pub commission_amount_cent: Option<i64>,
    pub commission_ratio_bps: Option<i32>,
    pub commission_cent: i64,
    /// 单位配送费（分）：行合计 = 单位费 × 数量，不进客户应付（C32）。
    pub delivery_fee_cent: i64,
}

/// 订单列表行的商品明细（契约 `OrderSummary.items[]`，订单卡展示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderSummaryItemView {
    pub order_item_id: i64,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub qty: i64,
    pub unit_price_cent: i64,
    pub line_amount_cent: i64,
}

/// 常购清单行（V2-B-05，`GET /customers/me/frequent-products`）。
///
/// 聚合口径：客户本人近 365 天有效订单按 `sku_unit_id` 去重聚合；
/// 仅返回当前可售项（商品/规格/销售单位均在售且 `sellable=true`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrequentProductView {
    pub product_id: i64,
    pub sku_id: i64,
    pub sku_unit_id: i64,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    /// 商品封面键（`products.image_keys[1]`；无图为 `None`）。
    pub cover_key: Option<String>,
    pub min_order_qty: i64,
    /// 去重订单数（有效订单）。
    pub order_count: i64,
    /// 累计件数（销售单位数量合计）。
    pub total_qty: i64,
    /// 最近有效订单行的成交单价（分）；价格不可见时由用例层置空。
    pub last_unit_price_cent: i64,
    pub last_ordered_at: DateTime<Utc>,
}

/// 业务员本人业绩汇总（`GET /salesman/performance`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SalespersonPerformanceView {
    pub today_sales_cent: i64,
    pub month_sales_cent: i64,
    pub today_order_count: i64,
    pub month_order_count: i64,
    pub today_new_customer_count: i64,
    pub month_new_customer_count: i64,
}

/// 订单列表的一行（契约 `OrderSummary`）。
#[derive(Debug, Clone)]
pub struct OrderSummaryView {
    pub order_id: OrderId,
    pub order_no: String,
    pub status: String,
    pub customer_status: String,
    pub channel: String,
    pub customer_id: CustomerId,
    pub company_name: String,
    pub salesperson_id: Option<IdentityId>,
    pub warehouse_id: WarehouseId,
    pub warehouse_name: String,
    pub payment_method: String,
    pub goods_amount_cent: i64,
    pub discount_cent: i64,
    pub payable_cent: i64,
    pub paid_cent: i64,
    /// COD 且已过第 8 天提醒阈值（U27 提醒清单）。
    pub cod_overdue: bool,
    pub pay_deadline_at: Option<DateTime<Utc>>,
    pub placed_at: DateTime<Utc>,
    /// 商品种数（订单行数）。
    pub item_kind_count: i64,
    /// 总件数（Σ 行数量，销售单位）。
    pub total_qty: i64,
    /// 打印轴只读状态（`pending`/`printed`/`failed`/`void`；无送货单为 `None`）。
    pub print_status: Option<String>,
    pub note_no: Option<String>,
    pub version_no: Option<i32>,
    /// 当前 active 版本已确认出纸次数（补打次数 = `print_count - 1`）。
    pub print_count: i64,
    pub last_printed_at: Option<DateTime<Utc>>,
    /// 商品明细行（B-04：订单卡展示；只含展示字段，不含成本/提成）。
    pub items: Vec<OrderSummaryItemView>,
}

/// 订单详情里的一行商品（契约 `Order.items[]`）。
#[derive(Debug, Clone)]
pub struct OrderLineView {
    pub order_item_id: i64,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    /// 基础单位名（如「瓶」）：送货单快照据此生成包装说明「12瓶/箱」。
    pub base_unit: String,
    pub factor_to_base: i64,
    pub qty: i64,
    pub unit_price_cent: i64,
    pub price_source: String,
    pub line_amount_cent: i64,
    pub discount_share_cent: i64,
    pub net_amount_cent: i64,
    pub delivery_fee_cent: i64,
    pub returned_qty: i64,
    /// 行级已成功退款金额（分），售后可退额计算用（M4-02）。
    pub refunded_cent: i64,
    /// 商品封面键（取 `products.image_keys[1]`；无图为 `None`，配送任务货物行展示用）。
    pub image_key: Option<String>,
}

/// 订单详情里的一张券（与 `order_coupons` 一一对应）。
#[derive(Debug, Clone)]
pub struct OrderCouponView {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
}

/// 时间线一条（`order_status_logs` 只追加）。
#[derive(Debug, Clone)]
pub struct OrderTimelineEntry {
    pub at: DateTime<Utc>,
    pub event: String,
    pub operator: Option<String>,
    pub result: String,
}

/// 订单详情的收货快照。
#[derive(Debug, Clone)]
pub struct OrderReceiverView {
    pub name: String,
    pub phone: String,
    pub address: String,
    pub delivery_area: Option<String>,
}

/// 订单详情（契约 `Order`）。
#[derive(Debug, Clone)]
pub struct OrderDetailView {
    pub order_id: OrderId,
    pub order_no: String,
    pub status: String,
    pub customer_status: String,
    pub channel: String,
    pub customer_id: CustomerId,
    pub company_name: String,
    /// 订单归属业务员快照（不是操作人）。
    pub salesperson_id: Option<IdentityId>,
    /// 客户档案当前归属业务员：后台「本人客户」范围的判定依据。
    pub customer_salesperson_id: Option<IdentityId>,
    pub warehouse_id: WarehouseId,
    pub payment_method: String,
    pub goods_amount_cent: i64,
    pub discount_cent: i64,
    pub payable_cent: i64,
    pub paid_cent: i64,
    pub refunded_cent: i64,
    pub recovery_cent: i64,
    pub remark: String,
    pub expected_slot: Option<String>,
    pub pay_deadline_at: Option<DateTime<Utc>>,
    pub placed_at: DateTime<Utc>,
    pub closed_reason: Option<String>,
    pub version: i64,
    pub receiver: OrderReceiverView,
    pub items: Vec<OrderLineView>,
    pub coupons: Vec<OrderCouponView>,
    pub timeline: Vec<OrderTimelineEntry>,
}

/// 订单状态快照（取消/关单/入账前 `FOR UPDATE` 读出的事实）。
#[derive(Debug, Clone)]
pub struct OrderSnapshot {
    pub order_id: OrderId,
    pub order_no: String,
    pub status: String,
    pub customer_id: CustomerId,
    pub customer_salesperson_id: Option<IdentityId>,
    pub salesperson_id: Option<IdentityId>,
    pub warehouse_id: WarehouseId,
    pub payment_method: String,
    pub payable_cent: i64,
    pub paid_cent: i64,
    /// 已退款金额（分）：验收关闭已支付订单时按 `paid_cent - refunded_cent` 落退款待办。
    pub refunded_cent: i64,
    /// 已代收金额（分）：出库后取消必须登记处置方式（M3-09）。
    pub collected_cent: i64,
    pub placed_at: DateTime<Utc>,
    pub pay_deadline_at: Option<DateTime<Utc>>,
}

/// 退款成功入账时逐订单行回写的退款退货事实（P3-9：同资金事务更新）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefundLineSettlement {
    pub order_item_id: i64,
    pub returned_qty: i64,
    pub refund_cent: i64,
}

/// 新建退款待办入参（验收关闭已实付订单时落 `refunds(status='pending')`）。
#[derive(Debug, Clone)]
pub struct NewPendingRefund {
    pub refund_no: String,
    pub out_refund_no: String,
    pub order_id: OrderId,
    pub amount_cent: i64,
    pub channel: String,
}

/// 取消单的一行应退明细（数量取自随单退货入库单的 `qty_expected`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancellationItemRecord {
    pub order_item_id: i64,
    pub qty: i64,
}

/// 出库后取消单（`cancellations` + 随单退货入库单的只读投影）。
#[derive(Debug, Clone, PartialEq)]
pub struct CancellationRecord {
    pub cancellation_id: i64,
    pub cancel_no: String,
    pub order_id: OrderId,
    pub order_no: String,
    pub status: String,
    pub reason: String,
    pub items: Vec<CancellationItemRecord>,
    pub collected_handling: Option<String>,
    pub initiated_by: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub withdrawn_at: Option<DateTime<Utc>>,
    pub order_status: String,
    pub order_warehouse_id: WarehouseId,
    pub order_customer_salesperson_id: Option<IdentityId>,
    /// 订单归属业务员快照（`salesperson_scope=self/assigned` 判定用）。
    pub order_salesperson_id: Option<IdentityId>,
    pub order_placed_at: DateTime<Utc>,
    pub return_inbound_no: Option<String>,
}

/// 新建取消单入参（`cancel_no` 由用例层取号）。
#[derive(Debug, Clone)]
pub struct NewCancellation {
    pub cancel_no: String,
    pub order_id: OrderId,
    pub reason: String,
    pub collected_handling: Option<String>,
    pub initiated_by: Option<UserId>,
}

/// 客户侧订单列表条件（5 态派生过滤 + 下单日期区间 + 关键词）。
#[derive(Debug, Clone)]
pub struct OrderListFilter {
    pub customer_status: Option<String>,
    /// 下单时间下界（含）；由业务日按店铺时区换算为 UTC。
    pub placed_from: Option<DateTime<Utc>>,
    /// 下单时间上界（不含）；业务日含当日 → 次日 00:00 的 UTC。
    pub placed_to_exclusive: Option<DateTime<Utc>>,
    /// 订单号 / 收货人 / 收货手机号关键词（已去空白，≤50 字）。
    pub keyword: Option<String>,
    /// COD 超期阈值：店铺业务日下「今天 − 6 天」的 00:00 对应 UTC（第 8 天命中）；
    /// `placed_at` 早于该时刻才标记 `cod_overdue`。
    pub cod_overdue_before: DateTime<Utc>,
    /// 员工按客户查订单时注入的仓库范围（`None` = 不限；`Some([])` fail-closed）。
    pub scope_warehouse_ids: Option<Vec<i64>>,
    /// 员工按客户查订单时注入的客户归属范围（`Own` 收敛为本人）。
    pub scope_owner_salesperson: Option<i64>,
    /// 员工按客户查订单时注入的订单归属范围（`salesperson_scope=self/assigned` 收敛为本人订单快照）。
    pub scope_order_salesperson: Option<i64>,
    /// 员工按客户查订单时注入的时间下界（近 N 月）。
    pub scope_placed_after: Option<DateTime<Utc>>,
    pub page: i64,
    pub page_size: i64,
}

/// 后台订单列表的数据范围（由 `DataScope` 注入，不得前端传入）。
#[derive(Debug, Clone, Default)]
pub struct OrderScope {
    /// `None` = 全部仓库；`Some([])` = 受限但为空，调用方必须 fail-closed。
    pub warehouse_ids: Option<Vec<i64>>,
    /// 客户归属：`Some(id)` 只返回该业务员名下客户的订单。
    pub owner_salesperson: Option<IdentityId>,
    /// 订单归属：`salesperson_scope=self/assigned` 时只返回该业务员快照订单。
    pub order_salesperson: Option<IdentityId>,
    /// 近 N 个月；`None` = 不限。
    pub months_limit: Option<i32>,
}

/// 后台订单列表条件（契约 `GET /admin/orders`）。
#[derive(Debug, Clone)]
pub struct AdminOrderFilter {
    pub order_no: Option<String>,
    pub placed_from: Option<DateTime<Utc>>,
    pub placed_to: Option<DateTime<Utc>>,
    pub company: Option<String>,
    pub phone: Option<String>,
    pub salesperson_id: Option<IdentityId>,
    pub warehouse_id: Option<WarehouseId>,
    pub payment_method: Option<String>,
    pub status: Option<String>,
    /// 打印轴筛选（M3-13 待打印队列）：`pending`/`printed`/`failed`/`reprint`/`void`。
    pub print_status: Option<String>,
    pub cod_overdue: bool,
    /// 指定订单 id 集合（`order_selected` 导出专用；`None` = 不按 id 过滤）。
    pub order_ids: Option<Vec<i64>>,
    /// 指定订单号集合（`order_selected` 导出专用；兼容列表行仅有 `order_no` 的场景）。
    pub order_nos: Option<Vec<String>>,
    /// COD 超期阈值（业务日口径，同 [`OrderListFilter::cod_overdue_before`]）。
    pub cod_overdue_before: DateTime<Utc>,
    pub scope: OrderScope,
    pub page: i64,
    pub page_size: i64,
}

/// 订单仓库端口（订单写入主权的唯一出口）。
pub trait OrderRepository: Send + Sync + std::fmt::Debug {
    /// 预分配订单 id：预留与订单行都要先引用它，因此必须在落单前拿到（M2 用序列分配）。
    fn allocate_order_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<OrderId, AppError>>;

    /// 落单：`order_id` 与已取到的 `order_no` 必须原样写入，不得在仓库内另行取号。
    fn submit_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        order_no: &'a DocumentNo,
        input: &'a SubmitOrderInput,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 客户侧列表：按派生状态过滤，`customer_id` 由调用方从会话解析。
    fn list_customer_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        filter: &'a OrderListFilter,
    ) -> BoxFuture<'a, Result<(Vec<OrderSummaryView>, i64), AppError>>;

    /// 常购清单聚合（V2-B-05）：客户本人 `since` 之后有效订单按销售单位聚合，
    /// 仅返回当前可售项（下架/停售/停用单位/已删除由 SQL 过滤），排序与分页在 SQL 内完成。
    fn list_frequent_products<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _customer_id: CustomerId,
        _since: DateTime<Utc>,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<FrequentProductView>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::list_frequent_products")) })
    }

    /// 业务员本人业绩汇总（仅本人订单归属；时间段由调用方按店铺时区换算；按允许仓库裁剪）。
    #[allow(clippy::too_many_arguments)]
    fn salesperson_performance<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _salesperson_id: IdentityId,
        _today_from: DateTime<Utc>,
        _today_to: DateTime<Utc>,
        _month_from: DateTime<Utc>,
        _month_to: DateTime<Utc>,
        _warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<SalespersonPerformanceView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::salesperson_performance")) })
    }

    /// 后台列表：四维范围（仓库/业务员/客户归属/时间）在 SQL 内注入，不在前端过滤。
    fn list_admin_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a AdminOrderFilter,
    ) -> BoxFuture<'a, Result<(Vec<OrderSummaryView>, i64), AppError>>;

    /// 详情（含商品、券、时间线）；不存在返回 `None`。
    fn find_order_detail<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<OrderDetailView>, AppError>>;

    /// 配送相关状态历史（B-16：仅配送事件；operator 取审计日志真实身份，避免按用户任取身份）。
    fn find_delivery_history<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<Vec<OrderTimelineEntry>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::find_delivery_history")) })
    }

    /// 按单号锁定订单行（`FOR UPDATE`），取消/发起支付前用。
    fn lock_order_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<OrderSnapshot>, AppError>>;

    /// 按 id 锁定订单行（`FOR UPDATE`），支付回调入账用。
    fn lock_order_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<OrderSnapshot>, AppError>>;

    /// 换仓回写订单出库仓（M4-08 评审 B1）：条件更新 `WHERE id = $1 AND warehouse_id = $2`，
    /// 0 行即冲突（订单仓已被别处改动）。出库确认的仓库范围校验以订单仓为准。
    fn set_order_warehouse<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _from_warehouse_id: WarehouseId,
        _to_warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 取消未出库订单（待付款/待打印/待出库）：
    /// 条件更新 `status = $2 AND status IN (...未出库三态...) AND paid_cent = 0` 并追加流水。
    /// 返回受影响行数（0 = 已被别处改动，调用方按当下状态决定 409 还是跳过）。
    #[allow(clippy::too_many_arguments)]
    fn cancel_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        reason: &'a str,
        operator_user_id: UserId,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 超时关单：条件更新 `status='pending_payment'` → `closed` + `closed_reason`。
    fn close_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        reason: &'a str,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 支付入账：条件更新 `status='pending_payment'` → `pending_print` 并累加实付。
    fn mark_paid<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        paid_cent: i64,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 确认出纸：条件更新 `status='pending_print'` → `pending_outbound` 并追加流水（PJ2）。
    ///
    /// 受影响行数为 0 表示订单已不在待打印（并发确认或状态被别处推进），
    /// 由用例层按当下状态决定是否忽略。
    fn mark_printed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 确认出库：条件更新 `status='pending_outbound'` → `pending_assign` 并追加流水。
    ///
    /// 受影响行数为 0 表示订单已不在待出库（已被并发出库或状态被别处改动），
    /// 由用例层按当下状态返回 409 `STATE_CONFLICT`。
    fn mark_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 配送轴条件迁移（M3-05 D2/D3/D4/D5/D6）：`WHERE id = $1 AND status = $2`，
    /// 成功时追加一条 `order_status_logs`。
    ///
    /// `from_status` 由用例层在持有订单行锁时读出，保证流水的前后状态真实；
    /// 受影响行数为 0 表示订单已被别处推进，用例层返回 409。
    #[allow(clippy::too_many_arguments)]
    fn mark_delivery_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        to_status: &'a str,
        event: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 签收（M3-07 D7/O13）：`delivering → completed`，累加代收与回收抵扣并追加流水。
    ///
    /// 只有条件更新命中（订单仍在配送中）才累加金额；受影响行数为 0 表示
    /// 订单已被并发推进（签收与驳回验收争同一把订单锁时由状态胜负决定）。
    #[allow(clippy::too_many_arguments)]
    fn mark_signed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        collected_cent: i64,
        recovery_cent: i64,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 整单拒收验收完成（M3-08 O14）：`delivering → closed` 并写 `closed_reason`。
    ///
    /// 只允许从 `delivering` 推进；0 行表示订单已被并发签收/关闭，用例层返回 409。
    /// 不写代收、不改券：拒收未收款，券按 M4 处理（§3.6）。
    fn close_after_rejection<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        reason: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 退款成功入账（M4-04 / P3-9）：订单 `refunded_cent` 累加，订单行
    /// `refunded_cent`/`returned_qty` 累加并追加时间线，全部为条件更新。
    #[allow(clippy::too_many_arguments)]
    fn apply_refund_success<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        refund_cent: i64,
        lines: &'a [RefundLineSettlement],
        operator_user_id: Option<UserId>,
        now: DateTime<Utc>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 已付款未出库订单全额退款成功（M4-04 B2 / D-05 / U138）：
    /// 条件更新 `pending_print` / `pending_outbound` → `closed` 并写
    /// `closed_reason='refunded_before_outbound'`，追加时间线。
    #[allow(clippy::too_many_arguments)]
    fn close_refunded_before_outbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        reason: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 出库后取消验收完成（M3-09 O15）：
    /// `pending_assign/pending_grab/pending_delivery/delivering → closed` 并写 `closed_reason`。
    ///
    /// 只允许从出库后四个在途状态推进；0 行表示订单已被并发签收/关闭，用例层返回 409。
    /// 这是取消单唯一回写订单主状态的位置（state-machines §1.4.4）。
    #[allow(clippy::too_many_arguments)]
    fn close_after_cancellation<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &'a str,
        reason: &'a str,
        operator_user_id: Option<UserId>,
        request_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 已过支付截止的待付款订单（关单任务扫描用，只读）。
    fn due_payment_order_ids<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        now: DateTime<Utc>,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<OrderId>, AppError>>;

    /// 该规格的历史销售订单数（按仓库分组，只读）。
    ///
    /// `warehouse_ids` 非空时只统计授权仓库；期初导入验收（U39）需要证明
    /// 「只导期初、不迁移历史订单」：导入后该值为空。
    fn historical_order_counts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        warehouse_ids: Option<&'a [i64]>,
    ) -> BoxFuture<'a, Result<Vec<(i64, i64)>, AppError>>;
}

/// 取消单仓库端口（`cancellations` 的唯一写出口）。
pub trait CancellationRepository: Send + Sync + std::fmt::Debug {
    /// 新建取消单（`awaiting_return`），返回取消单 id。
    fn create<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCancellation,
    ) -> BoxFuture<'a, Result<i64, AppError>>;

    /// 按单号只读（不存在返回 `None`）。
    fn find_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancel_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>>;

    /// 锁定取消单（`FOR UPDATE`），撤销时在退货入库单之后加锁。
    fn lock_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancel_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>>;

    /// 查该订单当前有效取消单（`status <> 'cancelled'`）。
    fn find_active_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<Option<CancellationRecord>, AppError>>;

    /// 条件迁移 `awaiting_return → completed`（验收完成）；0 行表示状态已变化。
    fn complete<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancellation_id: i64,
        completed_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 条件迁移 `awaiting_return → cancelled`（撤销）；0 行表示状态已变化。
    fn cancel<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        cancellation_id: i64,
        withdrawn_at: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>>;
}

/// 退款仓库端口（`refunds` 的写入出口；M3-09 只落 `pending` 待办，执行归 M4）。
pub trait RefundRepository: Send + Sync + std::fmt::Debug {
    /// 新建 `pending` 退款待办，返回退款单 id。
    fn create_pending<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewPendingRefund,
    ) -> BoxFuture<'a, Result<i64, AppError>>;
}

/// trade 门面。
#[derive(Debug, Clone)]
pub struct TradeFacade {
    orders: Arc<dyn OrderRepository>,
    cancellations: Arc<dyn CancellationRepository>,
    refunds: Arc<dyn RefundRepository>,
}

impl TradeFacade {
    #[must_use]
    pub fn new(
        orders: Arc<dyn OrderRepository>,
        cancellations: Arc<dyn CancellationRepository>,
        refunds: Arc<dyn RefundRepository>,
    ) -> Self {
        Self {
            orders,
            cancellations,
            refunds,
        }
    }

    /// 预分配订单 id，供库存预留与落单共用（order_id 贯穿整个用例）。
    pub async fn allocate_order_id(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<OrderId, AppError> {
        self.orders.allocate_order_id(tx).await
    }

    /// 提交订单。重复提交（同键同参）必须返回同一订单号。
    pub async fn submit_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        order_no: &DocumentNo,
        input: &SubmitOrderInput,
    ) -> Result<(), AppError> {
        self.orders
            .submit_order(tx, order_id, order_no, input)
            .await
    }

    /// 客户侧订单列表（5 态派生过滤）。
    pub async fn list_customer_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        filter: &OrderListFilter,
    ) -> Result<(Vec<OrderSummaryView>, i64), AppError> {
        self.orders
            .list_customer_orders(tx, customer_id, filter)
            .await
    }

    /// 常购清单聚合（V2-B-05）：客户本人近 `since` 之后有效订单按销售单位聚合。
    pub async fn list_frequent_products(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        since: DateTime<Utc>,
        page: i64,
        page_size: i64,
    ) -> Result<(Vec<FrequentProductView>, i64), AppError> {
        self.orders
            .list_frequent_products(tx, customer_id, since, page, page_size)
            .await
    }

    /// 后台订单列表（四维范围在 SQL 内注入）。
    pub async fn list_admin_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &AdminOrderFilter,
    ) -> Result<(Vec<OrderSummaryView>, i64), AppError> {
        self.orders.list_admin_orders(tx, filter).await
    }

    /// 业务员本人业绩汇总。
    #[allow(clippy::too_many_arguments)]
    pub async fn salesperson_performance(
        &self,
        tx: &mut dyn TransactionHandle,
        salesperson_id: IdentityId,
        today_from: DateTime<Utc>,
        today_to: DateTime<Utc>,
        month_from: DateTime<Utc>,
        month_to: DateTime<Utc>,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<SalespersonPerformanceView, AppError> {
        self.orders
            .salesperson_performance(
                tx,
                salesperson_id,
                today_from,
                today_to,
                month_from,
                month_to,
                warehouse_ids,
            )
            .await
    }

    /// 订单详情（含商品、券与时间线）。
    pub async fn find_order_detail(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
    ) -> Result<Option<OrderDetailView>, AppError> {
        self.orders.find_order_detail(tx, order_no).await
    }

    /// 配送相关状态历史（仅配送事件）。
    pub async fn find_delivery_history(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Vec<OrderTimelineEntry>, AppError> {
        self.orders.find_delivery_history(tx, order_id).await
    }

    /// 锁定订单行（取消/发起支付）。
    pub async fn lock_order_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &str,
    ) -> Result<Option<OrderSnapshot>, AppError> {
        self.orders.lock_order_by_no(tx, order_no).await
    }

    /// 锁定订单行（支付入账）。
    pub async fn lock_order_by_id(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Option<OrderSnapshot>, AppError> {
        self.orders.lock_order_by_id(tx, order_id).await
    }

    /// 换仓回写订单出库仓（评审 B1）；0 行即冲突。
    pub async fn set_order_warehouse(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        from_warehouse_id: WarehouseId,
        to_warehouse_id: WarehouseId,
    ) -> Result<bool, AppError> {
        if from_warehouse_id == to_warehouse_id {
            return Err(AppError::TransferSameWarehouse);
        }
        self.orders
            .set_order_warehouse(tx, order_id, from_warehouse_id, to_warehouse_id)
            .await
    }

    /// 取消未出库订单（条件更新 + 状态流水），返回受影响行数。
    #[allow(clippy::too_many_arguments)]
    pub async fn cancel_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &str,
        reason: &str,
        operator_user_id: UserId,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .cancel_order(
                tx,
                order_id,
                from_status,
                reason,
                operator_user_id,
                request_id,
            )
            .await
    }

    /// 超时关单，返回受影响行数（0 = 已被别处处理）。
    pub async fn close_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        reason: &str,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .close_order(tx, order_id, reason, request_id)
            .await
    }

    /// 支付入账：订单置待打印并累加实付。
    ///
    /// 只接受 [`FundsTx`]：入账属于四类资金事务之一，普通事务句柄在类型上就调不到
    /// （安全复核 L10）。
    pub async fn mark_paid(
        &self,
        tx: &mut FundsTx,
        order_id: OrderId,
        paid_cent: i64,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .mark_paid(
                tx.handle(),
                order_id,
                paid_cent,
                operator_user_id,
                request_id,
            )
            .await
    }

    /// 确认出纸：订单置待出库（条件更新），返回受影响行数（PJ2）。
    pub async fn mark_printed(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .mark_printed(tx, order_id, operator_user_id, request_id)
            .await
    }

    /// 确认出库：订单置待分配（条件更新），返回受影响行数。
    pub async fn mark_outbound(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .mark_outbound(tx, order_id, operator_user_id, request_id)
            .await
    }

    /// 配送轴条件迁移（D2/D3/D4/D5/D6），返回受影响行数（0 = 已被别处推进）。
    #[allow(clippy::too_many_arguments)]
    pub async fn mark_delivery_status(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &str,
        to_status: &str,
        event: &str,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .mark_delivery_status(
                tx,
                order_id,
                from_status,
                to_status,
                event,
                operator_user_id,
                request_id,
            )
            .await
    }

    /// 签收（M3-07 D7/O13）：`delivering → completed`，累加代收与回收抵扣。
    #[allow(clippy::too_many_arguments)]
    pub async fn mark_signed(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        collected_cent: i64,
        recovery_cent: i64,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .mark_signed(
                tx,
                order_id,
                collected_cent,
                recovery_cent,
                operator_user_id,
                request_id,
            )
            .await
    }

    /// 已付款未出库订单全额退款成功：条件更新 `pending_print`/`pending_outbound → closed`（M4-04 B2）。
    #[allow(clippy::too_many_arguments)]
    pub async fn close_refunded_before_outbound(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &str,
        reason: &str,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .close_refunded_before_outbound(
                tx,
                order_id,
                from_status,
                reason,
                operator_user_id,
                request_id,
            )
            .await
    }

    /// 整单拒收验收完成：`delivering → closed`（M3-08 O14）。
    pub async fn close_after_rejection(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        reason: &str,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .close_after_rejection(tx, order_id, reason, operator_user_id, request_id)
            .await
    }

    /// 退款成功入账（P3-9）：只接受 [`FundsTx`]，必须在退款资金事务内调用。
    #[allow(clippy::too_many_arguments)]
    pub async fn apply_refund_success_in_funds(
        &self,
        tx: &mut FundsTx,
        order_id: OrderId,
        refund_cent: i64,
        lines: &[RefundLineSettlement],
        operator_user_id: Option<UserId>,
        now: DateTime<Utc>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .apply_refund_success(
                tx.handle(),
                order_id,
                refund_cent,
                lines,
                operator_user_id,
                now,
                request_id,
            )
            .await
    }

    /// 出库后取消验收完成：出库后四态 → `closed`（M3-09 O15）。
    #[allow(clippy::too_many_arguments)]
    pub async fn close_after_cancellation(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        from_status: &str,
        reason: &str,
        operator_user_id: Option<UserId>,
        request_id: Option<&str>,
    ) -> Result<u64, AppError> {
        self.orders
            .close_after_cancellation(
                tx,
                order_id,
                from_status,
                reason,
                operator_user_id,
                request_id,
            )
            .await
    }

    /// 新建取消单，返回取消单 id。
    pub async fn create_cancellation(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewCancellation,
    ) -> Result<i64, AppError> {
        self.cancellations.create(tx, input).await
    }

    /// 按取消单号只读。
    pub async fn find_cancellation_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        cancel_no: &str,
    ) -> Result<Option<CancellationRecord>, AppError> {
        self.cancellations.find_by_no(tx, cancel_no).await
    }

    /// 锁定取消单行（撤销时在退货入库单之后加锁）。
    pub async fn lock_cancellation_by_no(
        &self,
        tx: &mut dyn TransactionHandle,
        cancel_no: &str,
    ) -> Result<Option<CancellationRecord>, AppError> {
        self.cancellations.lock_by_no(tx, cancel_no).await
    }

    /// 查该订单当前有效取消单（`status <> 'cancelled'`）。
    pub async fn find_active_cancellation(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<Option<CancellationRecord>, AppError> {
        self.cancellations.find_active_by_order(tx, order_id).await
    }

    /// 条件完成取消单（`awaiting_return → completed`），返回受影响行数。
    pub async fn complete_cancellation(
        &self,
        tx: &mut dyn TransactionHandle,
        cancellation_id: i64,
        completed_at: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.cancellations
            .complete(tx, cancellation_id, completed_at)
            .await
    }

    /// 条件撤销取消单（`awaiting_return → cancelled`），返回受影响行数。
    pub async fn cancel_cancellation(
        &self,
        tx: &mut dyn TransactionHandle,
        cancellation_id: i64,
        withdrawn_at: DateTime<Utc>,
    ) -> Result<u64, AppError> {
        self.cancellations
            .cancel(tx, cancellation_id, withdrawn_at)
            .await
    }

    /// 新建 `pending` 退款待办（M3-09：验收关闭已实付订单时落一条，执行归 M4）。
    pub async fn create_pending_refund(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &NewPendingRefund,
    ) -> Result<i64, AppError> {
        self.refunds.create_pending(tx, input).await
    }

    /// 已过支付截止的待付款订单 id（关单任务扫描）。
    pub async fn due_payment_order_ids(
        &self,
        tx: &mut dyn TransactionHandle,
        now: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<OrderId>, AppError> {
        self.orders.due_payment_order_ids(tx, now, limit).await
    }

    /// 历史销售订单数（按仓库分组，只读）。
    pub async fn historical_order_counts(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
        warehouse_ids: Option<&[i64]>,
    ) -> Result<Vec<(i64, i64)>, AppError> {
        self.orders
            .historical_order_counts(tx, sku_code, warehouse_ids)
            .await
    }
}

/// 客户侧 5 态派生（与 `v_order_customer_status` 同口径，客户端不得自行拼装）。
#[must_use]
pub fn customer_status_of(status: &str) -> &'static str {
    match status {
        "pending_payment" => "pending_payment",
        "pending_print" | "pending_outbound" => "pending_shipment",
        "pending_assign" | "pending_grab" | "pending_delivery" | "delivering" => "shipping",
        "completed" => "completed",
        "cancelled" | "closed" => "cancelled",
        // 未知状态按「未完成」收敛，不向前端编造新枚举。
        _ => "pending_shipment",
    }
}

/// 当前主状态下允许的动作（契约 409 的顶层 `allowed_actions`，由后端给出）。
#[must_use]
pub fn allowed_actions_for(status: &str) -> Vec<String> {
    match status {
        "pending_payment" => vec!["pay".to_owned(), "cancel".to_owned()],
        // 待打印：先确认出纸（M3-04），未出库可取消（M3-09）；直接出库一律 409（U87）。
        "pending_print" => vec!["confirm_print".to_owned(), "cancel".to_owned()],
        // 待出库：确认出库（M3-02），未出库可取消（M3-09）。
        "pending_outbound" => vec!["outbound".to_owned(), "cancel".to_owned()],
        // 待分配/待抢单/待配送（M3-05）：动作与配送任务状态一一对应；
        // 已出库订单只能走出库后取消单（M3-09），不再走 `/cancel`。
        "pending_assign" => vec![
            "publish".to_owned(),
            "assign".to_owned(),
            "create_cancellation".to_owned(),
        ],
        "pending_grab" => vec![
            "unpublish".to_owned(),
            "grab".to_owned(),
            "create_cancellation".to_owned(),
        ],
        "pending_delivery" => vec!["start".to_owned(), "create_cancellation".to_owned()],
        // 配送中：可签收（M3-07）、转单或拒收/异常重派（M3-08）、出库后取消（M3-09）。
        "delivering" => vec![
            "sign".to_owned(),
            "transfer".to_owned(),
            "reject".to_owned(),
            "create_cancellation".to_owned(),
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customer_status_matches_view_definition() {
        assert_eq!(customer_status_of("pending_payment"), "pending_payment");
        assert_eq!(customer_status_of("pending_print"), "pending_shipment");
        assert_eq!(customer_status_of("pending_outbound"), "pending_shipment");
        assert_eq!(customer_status_of("pending_grab"), "shipping");
        assert_eq!(customer_status_of("delivering"), "shipping");
        assert_eq!(customer_status_of("completed"), "completed");
        assert_eq!(customer_status_of("cancelled"), "cancelled");
        assert_eq!(customer_status_of("closed"), "cancelled");
    }

    #[test]
    fn only_pending_payment_offers_actions() {
        assert_eq!(
            allowed_actions_for("pending_payment"),
            vec!["pay".to_owned(), "cancel".to_owned()]
        );
        assert_eq!(
            allowed_actions_for("pending_print"),
            vec!["confirm_print".to_owned(), "cancel".to_owned()]
        );
        assert_eq!(
            allowed_actions_for("pending_outbound"),
            vec!["outbound".to_owned(), "cancel".to_owned()]
        );
        assert_eq!(
            allowed_actions_for("pending_assign"),
            vec![
                "publish".to_owned(),
                "assign".to_owned(),
                "create_cancellation".to_owned()
            ]
        );
        assert_eq!(
            allowed_actions_for("pending_grab"),
            vec![
                "unpublish".to_owned(),
                "grab".to_owned(),
                "create_cancellation".to_owned()
            ]
        );
        assert_eq!(
            allowed_actions_for("pending_delivery"),
            vec!["start".to_owned(), "create_cancellation".to_owned()]
        );
        assert_eq!(
            allowed_actions_for("delivering"),
            vec![
                "sign".to_owned(),
                "transfer".to_owned(),
                "reject".to_owned(),
                "create_cancellation".to_owned()
            ]
        );
        assert!(allowed_actions_for("completed").is_empty());
        assert!(allowed_actions_for("closed").is_empty());
    }
}
