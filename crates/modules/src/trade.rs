//! trade 模块：报价、订单、状态机与客户侧派生状态（唯一写入主权）。
//!
//! 状态值域与迁移见 `design/state-machines.md` §1；订单只有 `orders.status` 一个主状态，
//! 客户侧 5 态由视图派生，任何一轴（打印/回单/代收）不得回写主状态（C04）。

use b2b_core::{
    AppError, CustomerId, DocumentNo, IdentityId, Money, OrderId, Quantity, QuoteId, SkuId,
    WarehouseId,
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

/// trade 门面。
#[derive(Debug, Clone, Default)]
pub struct TradeFacade;

impl TradeFacade {
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// 提交订单。重复提交（同键同参）必须返回同一订单号。
    pub async fn submit_order(
        &self,
        _order_id: OrderId,
        _input: &SubmitOrderInput,
    ) -> Result<DocumentNo, AppError> {
        Err(AppError::NotImplemented("trade::submit_order"))
    }

    /// 未出库取消；已出库订单必须走取消单入口，直接调用返回 409 `CANCELLATION_NOT_ALLOWED`。
    pub async fn cancel_order(
        &self,
        _order_no: &DocumentNo,
        _reason: &str,
    ) -> Result<(), AppError> {
        Err(AppError::NotImplemented("trade::cancel_order"))
    }
}
