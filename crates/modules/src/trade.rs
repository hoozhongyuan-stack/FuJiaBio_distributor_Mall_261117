//! trade 模块：报价、订单、状态机与客户侧派生状态（唯一写入主权）。
//!
//! 状态值域与迁移见 `design/state-machines.md` §1；订单只有 `orders.status` 一个主状态，
//! 客户侧 5 态由视图派生，任何一轴（打印/回单/代收）不得回写主状态（C04）。
//!
//! 订单写入只能经 [`OrderRepository`]；门面不自己开事务，事务句柄由用例层传入。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, CustomerId, DocumentNo, IdentityId, Money, OrderId, Quantity, QuoteId,
    SkuId, TransactionHandle, WarehouseId,
};
use chrono::NaiveDate;

/// 提交订单入参（M0 只落结构，字段随 M2 补全）。
#[derive(Debug, Clone)]
pub struct SubmitOrderInput {
    pub quote_id: QuoteId,
    pub customer_id: CustomerId,
    pub warehouse_id: WarehouseId,
    /// 代客下单时的操作业务员身份；客户自购为 `None`（C01、§4.3）。
    pub acting_identity_id: Option<IdentityId>,
    pub idempotency_key: String,
    pub goods_amount: Money,
    pub payable: Money,
    pub requested_date: Option<NaiveDate>,
    pub lines: Vec<SubmitOrderLine>,
}

#[derive(Debug, Clone)]
pub struct SubmitOrderLine {
    pub sku_id: SkuId,
    pub qty: Quantity,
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
