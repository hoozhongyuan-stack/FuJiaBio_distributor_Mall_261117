//! trade 模块：报价、订单、状态机与客户侧派生状态（唯一写入主权）。
//!
//! 状态值域与迁移见 `design/state-machines.md` §1；订单只有 `orders.status` 一个主状态，
//! 客户侧 5 态由视图派生，任何一轴（打印/回单/代收）不得回写主状态（C04）。
//!
//! 订单写入只能经 [`OrderRepository`]；门面不自己开事务，事务句柄由用例层传入。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, CustomerId, DocumentNo, IdentityId, Money, OrderId, QuoteId, SkuId,
    SkuUnitId, TransactionHandle, UserId, WarehouseId,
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

    /// 取消订单：未出库走状态迁移，已出库必须拒绝（`CANCELLATION_NOT_ALLOWED`）。
    fn cancel_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a DocumentNo,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 该规格的历史销售订单数（只读）。
    ///
    /// 期初导入验收（U39）需要证明「只导期初、不迁移历史订单」：导入后该值为 0。
    fn count_historical_orders<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>>;
}

/// trade 门面。
#[derive(Debug, Clone)]
pub struct TradeFacade {
    orders: Arc<dyn OrderRepository>,
}

impl TradeFacade {
    #[must_use]
    pub fn new(orders: Arc<dyn OrderRepository>) -> Self {
        Self { orders }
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

    /// 未出库取消；已出库订单必须走取消单入口，直接调用返回 409 `CANCELLATION_NOT_ALLOWED`。
    pub async fn cancel_order(
        &self,
        tx: &mut dyn TransactionHandle,
        order_no: &DocumentNo,
        reason: &str,
    ) -> Result<(), AppError> {
        self.orders.cancel_order(tx, order_no, reason).await
    }

    /// 历史销售订单数（只读）。
    pub async fn count_historical_orders(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
    ) -> Result<i64, AppError> {
        self.orders.count_historical_orders(tx, sku_code).await
    }
}
