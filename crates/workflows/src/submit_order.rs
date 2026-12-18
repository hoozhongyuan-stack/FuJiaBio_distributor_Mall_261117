//! 「提交订单」用例编排（M2-06）。
//!
//! 顺序（docs/M2-方案与验收用例.md M2-06）：请求幂等占位 → 报价校验（状态/过期/版本）
//! → 多券逐张占用（`coupon_instance_id` 升序）→ 锁库 → 取号 → 落单 + `order_coupons`
//! → 报价置 `consumed` → `order_status_logs` → outbox `order.submitted` → 幂等回填 → 提交。
//!
//! 事务语义：**全流程一个事务**。任一步失败整单回滚——订单、预留、券占用、券明细与
//! outbox 一起消失，因此这里**不再**调用 `InventoryFacade::release`：在未提交的事务里
//! 释放预留既没有业务意义（回滚已撤销），也会掩盖真正的失败原因（M0 的旧路径已删除）。
//!
//! 锁序（AGENTS.md R3）：报价行（`FOR UPDATE`）→ 券实例（id 升序）→ 库存行（`sku_id` 升序）
//! → 订单（INSERT）→ `order_coupons`；同一张报价的并发提交在报价行锁上排队，
//! 后到者读到 `consumed` 返回 409，`orders.quote_id` 唯一约束只做最后兜底。

use std::sync::Arc;

use b2b_core::ports::{TransactionHandle, UnitOfWork};
use b2b_core::quote::quote_version_hash;
use b2b_core::{AppError, Clock, CustomerId, FieldError, Money, QuoteId, ShopTimeZone};
use b2b_modules::{
    CouponFacade, CustomerFacade, IdempotencyOutcome, InventoryFacade, NewOutboxEvent,
    OrderReceiver, PlatformFacade, PriceQueryLine, PricingFacade, QuoteChannel, QuoteFacade,
    ReservationLine, SessionView, SubmitOrderCoupon, SubmitOrderInput, SubmitOrderLine,
    TradeFacade,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tracing::warn;

use crate::quote::{ComputeQuoteContext, compute_quote};
use crate::viewer::ViewerResolver;

/// 幂等作用域（与契约 `/orders` 提交一致）。
pub const SUBMIT_ORDER_SCOPE: &str = "order.submit";

/// 提交订单请求（HTTP 层已做形状校验；幂等键必填）。
#[derive(Debug, Clone)]
pub struct SubmitOrderRequest {
    pub quote_id: QuoteId,
    pub payment_method: String,
    /// 前端确认过的报价版本；与库里的 `version_hash` 不一致即 `QUOTE_CHANGED`。
    pub quote_version: Option<String>,
    pub remark: Option<String>,
    pub expected_slot: Option<String>,
    pub idempotency_key: String,
}

/// 提交结果：首个请求按 201 返回，幂等重放按 200 返回首次响应体。
#[derive(Debug, Clone)]
pub struct SubmitOrderResult {
    pub replayed: bool,
    pub response: Value,
}

/// 提交订单用例。
#[derive(Clone)]
pub struct SubmitOrderWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    viewer: ViewerResolver,
    platform: Arc<PlatformFacade>,
    inventory: Arc<InventoryFacade>,
    trade: Arc<TradeFacade>,
    customer: Arc<CustomerFacade>,
    pricing: Arc<PricingFacade>,
    quotes: Arc<QuoteFacade>,
    coupons: Arc<CouponFacade>,
}

impl SubmitOrderWorkflow {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
        inventory: Arc<InventoryFacade>,
        trade: Arc<TradeFacade>,
        customer: Arc<CustomerFacade>,
        pricing: Arc<PricingFacade>,
        quotes: Arc<QuoteFacade>,
        coupons: Arc<CouponFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            viewer: ViewerResolver::new(Arc::clone(&customer)),
            platform,
            inventory,
            trade,
            customer,
            pricing,
            quotes,
            coupons,
        }
    }

    /// 执行提交订单：事务边界在这里，门面只在句柄上写。
    pub async fn execute(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        request: &SubmitOrderRequest,
    ) -> Result<SubmitOrderResult, AppError> {
        let mut tx = self.uow.begin().await?;

        match self
            .run(&mut *tx, session, acting_customer_id, request)
            .await
        {
            Ok(result) => {
                tx.commit().await?;
                Ok(result)
            }
            Err(err) => {
                // 回滚失败不能覆盖业务错误，但必须留痕（否则连接状态异常会被忽视）。
                if let Err(rollback_err) = tx.rollback().await {
                    warn!(error = %rollback_err, "提交订单失败后回滚也失败");
                }
                Err(err)
            }
        }
    }

    async fn run(
        &self,
        tx: &mut dyn TransactionHandle,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        request: &SubmitOrderRequest,
    ) -> Result<SubmitOrderResult, AppError> {
        let Some(session) = session else {
            return Err(AppError::Forbidden);
        };
        validate_request(request)?;
        let now = self.clock.now();

        // 1) 谁在下单：客户本人或归属业务员代客（越权在这里收敛成 403）。
        let viewer = self
            .viewer
            .resolve(tx, Some(session), acting_customer_id)
            .await?;
        let customer_id = viewer.customer_id().ok_or(AppError::CustomerDisabled)?;
        let profile = self
            .customer
            .find_by_id(tx, customer_id)
            .await?
            .filter(|profile| profile.status.can_purchase())
            .ok_or(AppError::CustomerDisabled)?;

        // 2) 请求级幂等：同键同参重放首次响应，同键不同参 409。
        let request_hash = request_hash(customer_id, request);
        match self
            .platform
            .claim_idempotency(
                tx,
                session.session.identity_id,
                SUBMIT_ORDER_SCOPE,
                &request.idempotency_key,
                &request_hash,
            )
            .await?
        {
            IdempotencyOutcome::Replay { response_body, .. } => {
                return Ok(SubmitOrderResult {
                    replayed: true,
                    response: response_body,
                });
            }
            IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
            IdempotencyOutcome::Proceed => {}
        }

        // 3) 锁定报价并校验状态/归属/支付方式。
        let quote = self
            .quotes
            .lock(tx, request.quote_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if quote.customer_id != customer_id {
            return Err(AppError::Forbidden);
        }
        match quote.status.as_str() {
            "open" => {}
            "expired" => return Err(AppError::quote_expired()),
            "consumed" => {
                return Err(AppError::StateConflict {
                    current_status: "consumed".to_owned(),
                    allowed_actions: vec!["requote".to_owned()],
                });
            }
            other => return Err(AppError::Internal(format!("未知的报价状态：{other}"))),
        }
        if quote.expires_at <= now {
            return Err(AppError::quote_expired());
        }
        if !quote
            .payment_methods
            .iter()
            .any(|method| method == &request.payment_method)
        {
            return Err(AppError::PaymentChannelDisabled {
                payment_method: request.payment_method.clone(),
            });
        }

        // 4) 重算报价并比对版本：价格/等级/支付权限/券集合任一变化都判 QUOTE_CHANGED。
        let items: Vec<PriceQueryLine> = quote
            .lines
            .iter()
            .map(|line| PriceQueryLine {
                sku_unit_id: line.sku_unit_id,
                qty: line.qty,
            })
            .collect();
        let coupon_instance_ids: Vec<i64> = quote
            .coupons
            .iter()
            .map(|coupon| coupon.coupon_instance_id)
            .collect();
        let computation = compute_quote(
            tx,
            &ComputeQuoteContext {
                customer_id,
                level_id: profile.level_id,
                channel: parse_channel(&quote.channel)?,
                acting_user_id: Some(session.session.user_id),
                warehouse_id: quote.warehouse_id,
                // 版本比对只看内容：地址与时段沿用报价当时的快照。
                address_id: quote.address_id,
                expected_slot: quote.expected_slot.clone(),
                payment: profile.payment,
                items: &items,
                coupon_instance_ids: &coupon_instance_ids,
                now,
            },
            self.customer.as_ref(),
            self.pricing.as_ref(),
            self.coupons.as_ref(),
        )
        .await?;
        let recomputed = quote_version_hash(&computation.draft.snapshot()?);
        if recomputed != quote.version_hash {
            return Err(AppError::quote_changed());
        }
        if let Some(client_version) = &request.quote_version {
            if client_version != &quote.version_hash {
                return Err(AppError::quote_changed());
            }
        }

        // 5) 收货快照：订单落库后不再随客户地址编辑变化。
        let address_id = quote.address_id.ok_or_else(|| {
            AppError::Validation(vec![FieldError::new(
                "address_id",
                "提交订单前请先选择收货地址",
            )])
        })?;
        let address = self
            .customer
            .addresses(tx, customer_id)
            .await?
            .into_iter()
            .find(|address| address.address_id == address_id)
            .ok_or(AppError::Validation(vec![FieldError::new(
                "address_id",
                "收货地址不存在或不属于该客户",
            )]))?;
        let receiver = OrderReceiver {
            name: address.receiver.clone(),
            phone: address.phone.clone(),
            address: format!(
                "{}{}{}{}",
                address.province, address.city, address.district, address.detail
            ),
            area_id: address.area_id,
        };

        // 6) 订单行快照：价格、分摊、提成与单位配送费都按下单当时的配置固化（C14）。
        let mut lines = Vec::with_capacity(computation.priced.lines.len());
        for (index, line) in computation.priced.lines.iter().enumerate() {
            let share = computation
                .draft
                .lines
                .get(index)
                .map(|draft| draft.discount_share)
                .ok_or_else(|| AppError::Internal("报价行与抵扣分摊不一致".to_owned()))?;
            let net = line
                .line_amount
                .checked_sub(share)
                .ok_or_else(|| AppError::Internal("行净额计算溢出".to_owned()))?;
            let base_qty = line
                .qty
                .checked_mul(line.factor_to_base)
                .ok_or_else(|| AppError::Internal("订单行基础数量溢出".to_owned()))?;
            let commission_cent = commission_cent(
                &line.commission_kind,
                line.commission_amount_cent,
                line.commission_ratio_bps,
                line.qty,
                net.cent(),
            )?;
            lines.push(SubmitOrderLine {
                sku_id: line.sku_id,
                sku_unit_id: line.sku_unit_id,
                product_name: line.product_name.clone(),
                spec_text: line.spec_text.clone(),
                unit_name: line.unit_name.clone(),
                factor_to_base: line.factor_to_base,
                qty: line.qty,
                base_qty,
                unit_price_cent: line.unit_price.cent(),
                price_source: line.source.as_str().to_owned(),
                line_amount_cent: line.line_amount.cent(),
                discount_share_cent: share.cent(),
                net_amount_cent: net.cent(),
                commission_kind: line.commission_kind.clone(),
                commission_amount_cent: line.commission_amount_cent,
                commission_ratio_bps: line.commission_ratio_bps,
                commission_cent,
                delivery_fee_cent: line.delivery_fee_unit_cent,
            });
        }
        let coupons: Vec<SubmitOrderCoupon> = computation
            .draft
            .coupons
            .iter()
            .map(|coupon| SubmitOrderCoupon {
                coupon_instance_id: coupon.coupon_instance_id,
                coupon_id: coupon.coupon_id,
                face_cent: coupon.face_cent,
                discount_cent: coupon.discount_cent,
                sort_no: coupon.sort_no,
            })
            .collect();

        // 7) 初始状态：COD 与券后应付 0 直达待打印；在线且应付 > 0 才进待付款（O1/O2/O3）。
        let payable = computation.draft.payable;
        let status = if payable.is_zero() || request.payment_method == "cod" {
            "pending_print"
        } else {
            "pending_payment"
        };
        let pay_deadline_at = if status == "pending_payment" {
            let minutes = self.customer.shop_pay_timeout_minutes(tx).await?;
            Some(micros(now + chrono::Duration::minutes(minutes)))
        } else {
            None
        };
        // 券后应付 0 时券当场核销（O3 / U45），否则保持占用（COD 收款或支付成功后再核销）。
        let consume_coupons_now = payable.is_zero();

        let order_id = self.trade.allocate_order_id(tx).await?;
        if order_id.get() <= 0 {
            // 真实断言：id 非正数说明序列/装配有问题，直接失败，不带着脏 id 继续写。
            return Err(AppError::Internal(format!("订单 id 分配异常：{order_id}")));
        }

        // 8) 多券逐张占用（id 升序）；任一张失败由事务整体回滚。
        //
        // 此时订单行还没落库（锁序要求券先于库存与订单），因此只置 `occupied`，
        // 落单后立刻回填 `occupied_order_id`（同一个事务，外部看不到中间态）。
        if !coupon_instance_ids.is_empty() {
            let occupied = self
                .coupons
                .occupy(tx, customer_id, None, &coupon_instance_ids, now)
                .await?;
            if occupied.len() != coupon_instance_ids.len() {
                return Err(AppError::CouponUnavailable(
                    "优惠券可用状态已变化，请重新确认".to_owned(),
                ));
            }
        }

        // 9) 整单锁库：任一行不足则整单失败（STOCK_INSUFFICIENT + 逐行缺口）。
        let reservation_lines: Vec<ReservationLine> = lines
            .iter()
            .map(|line| ReservationLine {
                sku_id: line.sku_id,
                qty: b2b_core::Quantity::new(line.base_qty),
            })
            .collect();
        self.inventory
            .reserve(tx, order_id, quote.warehouse_id, &reservation_lines)
            .await?;

        // 10) 取号与落单同事务；单号只有一个来源（本层），落单不再自己取号。
        let business_date = self.shop_tz.business_date(now);
        let order_no = self
            .platform
            .next_document_no(tx, "XS", business_date)
            .await?;
        let input = SubmitOrderInput {
            quote_id: request.quote_id,
            customer_id,
            warehouse_id: quote.warehouse_id,
            channel: quote.channel.clone(),
            payment_method: request.payment_method.clone(),
            salesperson_id: profile.salesperson_id,
            placed_by_user_id: session.session.user_id,
            status: status.to_owned(),
            remark: request.remark.clone().unwrap_or_default(),
            expected_slot: request
                .expected_slot
                .clone()
                .or_else(|| quote.expected_slot.clone()),
            receiver: receiver.clone(),
            goods_amount: computation.draft.goods_amount,
            discount: computation.draft.discount,
            payable,
            pay_deadline_at,
            requested_date: None,
            idempotency_key: request.idempotency_key.clone(),
            coupons: coupons.clone(),
            lines: lines.clone(),
        };
        self.trade
            .submit_order(tx, order_id, &order_no, &input)
            .await?;

        // 订单已存在：把第 8 步占用的券回填到这单上（同事务，失败即整单回滚）。
        if !coupon_instance_ids.is_empty() {
            self.coupons
                .attach_order(tx, order_id, &coupon_instance_ids)
                .await?;
        }

        // 11) 报价置 consumed：并发提交的后者在这里读到 0 行（条件更新，R6）。
        if !self.quotes.consume(tx, request.quote_id).await? {
            return Err(AppError::StateConflict {
                current_status: "consumed".to_owned(),
                allowed_actions: vec!["requote".to_owned()],
            });
        }

        // 12) 券后应付 0：当场核销（O3）；COD/在线保留 occupied，等收款或支付回调。
        if consume_coupons_now && !coupons.is_empty() {
            let used = self.coupons.consume(tx, order_id, now).await?;
            if used != coupons.len() as u64 {
                return Err(AppError::Internal(
                    "券核销数量与订单券明细不一致".to_owned(),
                ));
            }
        }

        // 13) outbox 事件与业务同事务；`dedupe_key` 兜底重复入队。
        let dedupe_key = format!("order:{}:submitted", order_id.get());
        self.platform
            .enqueue_event(
                tx,
                NewOutboxEvent {
                    event_type: "order.submitted",
                    aggregate_type: "order",
                    aggregate_id: order_id.get(),
                    payload: json!({
                        "order_no": order_no.as_str(),
                        "customer_id": customer_id.get(),
                        "warehouse_id": quote.warehouse_id.get(),
                        "status": status,
                        "channel": quote.channel,
                        "salesperson_id": profile.salesperson_id.map(|id| id.get()),
                        "payment_method": request.payment_method,
                        "payable_cent": payable.cent(),
                    }),
                    dedupe_key: Some(&dedupe_key),
                },
            )
            .await?;

        // 14) 回填幂等响应：同键同参的重试直接拿到这份响应体。
        let response = build_response(&ResponseFacts {
            order_no: order_no.as_str(),
            status,
            channel: &quote.channel,
            payment_method: &request.payment_method,
            warehouse_id: quote.warehouse_id,
            goods_amount: computation.draft.goods_amount,
            discount: computation.draft.discount,
            payable,
            lines: &lines,
            coupons: &coupons,
            receiver: &receiver,
            expected_slot: request
                .expected_slot
                .clone()
                .or_else(|| quote.expected_slot.clone()),
            pay_deadline_at,
            placed_at: now,
            operator: &session.session.identity_code,
        });
        self.platform
            .save_idempotent_response(
                tx,
                session.session.identity_id,
                SUBMIT_ORDER_SCOPE,
                &request.idempotency_key,
                201,
                &response,
            )
            .await?;

        Ok(SubmitOrderResult {
            replayed: false,
            response,
        })
    }
}

/// 订单响应所需的字段（与契约 `Order` 一一对应）。
struct ResponseFacts<'a> {
    order_no: &'a str,
    status: &'a str,
    channel: &'a str,
    payment_method: &'a str,
    warehouse_id: b2b_core::WarehouseId,
    goods_amount: Money,
    discount: Money,
    payable: Money,
    lines: &'a [SubmitOrderLine],
    coupons: &'a [SubmitOrderCoupon],
    receiver: &'a OrderReceiver,
    expected_slot: Option<String>,
    pay_deadline_at: Option<DateTime<Utc>>,
    placed_at: DateTime<Utc>,
    operator: &'a str,
}

fn build_response(facts: &ResponseFacts<'_>) -> Value {
    // 客户侧 5 态由主状态派生（契约 `customer_status`，§3.2）。
    let customer_status = match facts.status {
        "pending_payment" => "pending_payment",
        "cancelled" | "closed" => "cancelled",
        _ => "pending_shipment",
    };
    json!({
        "order_no": facts.order_no,
        "status": facts.status,
        "customer_status": customer_status,
        "channel": facts.channel,
        "payment_method": facts.payment_method,
        "warehouse_id": facts.warehouse_id.get(),
        "goods_amount_cent": facts.goods_amount.cent(),
        "discount_cent": facts.discount.cent(),
        "payable_cent": facts.payable.cent(),
        "paid_cent": 0,
        "refunded_cent": 0,
        "recovery_cent": 0,
        "items": facts.lines.iter().map(|line| json!({
            "product_name": line.product_name,
            "spec_text": line.spec_text,
            "unit_name": line.unit_name,
            "factor_to_base": line.factor_to_base,
            "qty": line.qty,
            "unit_price_cent": line.unit_price_cent,
            "price_source": line.price_source,
            "line_amount_cent": line.line_amount_cent,
            "discount_share_cent": line.discount_share_cent,
            "net_amount_cent": line.net_amount_cent,
            "delivery_fee_cent": line.delivery_fee_cent,
            "returned_qty": 0,
        })).collect::<Vec<_>>(),
        "coupons": facts.coupons.iter().map(|coupon| json!({
            "coupon_instance_id": coupon.coupon_instance_id,
            "coupon_id": coupon.coupon_id,
            "face_cent": coupon.face_cent,
            "discount_cent": coupon.discount_cent,
            "sort_no": coupon.sort_no,
        })).collect::<Vec<_>>(),
        "receiver": {
            "name": facts.receiver.name,
            "phone": facts.receiver.phone,
            "address": facts.receiver.address,
            "delivery_area": Value::Null,
        },
        "expected_slot": facts.expected_slot,
        "pay_deadline_at": facts.pay_deadline_at,
        "timeline": [{
            "at": facts.placed_at,
            "event": "submitted",
            "operator": facts.operator,
            "result": "ok",
        }],
        "version": 1,
    })
}

/// 请求形状：支付方式与时段是枚举，备注限 500 字。
fn validate_request(request: &SubmitOrderRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if !matches!(request.payment_method.as_str(), "online" | "cod") {
        errors.push(FieldError::new(
            "payment_method",
            "支付方式只能是 online 或 cod",
        ));
    }
    if let Some(slot) = request.expected_slot.as_deref() {
        if !matches!(slot, "am" | "pm") {
            errors.push(FieldError::new("expected_slot", "期望时段只能是 am 或 pm"));
        }
    }
    if request
        .remark
        .as_deref()
        .is_some_and(|remark| remark.chars().count() > 500)
    {
        errors.push(FieldError::new("remark", "备注不能超过 500 字"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 请求摘要：同键不同参必须判为 409，因此把全部影响结果的入参都放进来。
fn request_hash(customer_id: CustomerId, request: &SubmitOrderRequest) -> String {
    let facts = json!({
        "customer_id": customer_id.get(),
        "quote_id": request.quote_id.get(),
        "payment_method": request.payment_method,
        "quote_version": request.quote_version,
        "remark": request.remark,
        "expected_slot": request.expected_slot,
    });
    quote_version_hash(&facts)
}

/// 报价渠道只认两种值；脏数据按 500 处理，不放行。
fn parse_channel(channel: &str) -> Result<QuoteChannel, AppError> {
    match channel {
        "self" => Ok(QuoteChannel::SelfPurchase),
        "assisted" => Ok(QuoteChannel::Assisted),
        other => Err(AppError::Internal(format!("未知的报价渠道：{other}"))),
    }
}

/// 行提成（C14，按实际下单单位）：`fixed` 按数量计提，`ratio` 按行净额计提。
fn commission_cent(
    kind: &str,
    amount_cent: Option<i64>,
    ratio_bps: Option<i32>,
    qty: i64,
    net_cent: i64,
) -> Result<i64, AppError> {
    match kind {
        "none" => Ok(0),
        "fixed" => {
            let unit = amount_cent.ok_or_else(|| {
                AppError::Internal("固定提成缺少金额配置（commission_rules）".to_owned())
            })?;
            unit.checked_mul(qty)
                .ok_or_else(|| AppError::Internal("固定提成计算溢出".to_owned()))
        }
        "ratio" => {
            let bps = i64::from(ratio_bps.ok_or_else(|| {
                AppError::Internal("比例提成缺少 bps 配置（commission_rules）".to_owned())
            })?);
            net_cent
                .checked_mul(bps)
                .map(|value| value / 10_000)
                .ok_or_else(|| AppError::Internal("比例提成计算溢出".to_owned()))
        }
        other => Err(AppError::Internal(format!("未知的提成类型：{other}"))),
    }
}

/// 截到微秒：`timestamptz` 只存微秒，避免同一时刻两次序列化差纳秒尾数。
fn micros(instant: DateTime<Utc>) -> DateTime<Utc> {
    use chrono::Timelike;
    instant
        .with_nanosecond(instant.nanosecond() / 1_000 * 1_000)
        .unwrap_or(instant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_hash_changes_with_every_effective_field() {
        // U65：同键不同参必须被识别为冲突，所以摘要必须覆盖支付方式等全部入参。
        let base = SubmitOrderRequest {
            quote_id: QuoteId::new(7),
            payment_method: "cod".to_owned(),
            quote_version: Some("v1".to_owned()),
            remark: None,
            expected_slot: None,
            idempotency_key: "idem-1".to_owned(),
        };
        let hash = request_hash(CustomerId::new(1), &base);
        assert_eq!(hash.len(), 64);

        let mut changed = base.clone();
        changed.payment_method = "online".to_owned();
        assert_ne!(hash, request_hash(CustomerId::new(1), &changed));

        // 幂等键本身不进摘要：同一请求换键是允许的（会生成新单，由报价唯一约束拦住）。
        let mut rekeyed = base.clone();
        rekeyed.idempotency_key = "idem-2".to_owned();
        assert_eq!(hash, request_hash(CustomerId::new(1), &rekeyed));
    }

    #[test]
    fn commission_follows_configured_kind() {
        assert_eq!(commission_cent("none", None, None, 10, 5200).unwrap(), 0);
        assert_eq!(
            commission_cent("fixed", Some(120), None, 10, 5200).unwrap(),
            1200
        );
        // 比例按行净额，整数分向下取整（与金额一律整数分一致）。
        assert_eq!(
            commission_cent("ratio", None, Some(500), 10, 5201).unwrap(),
            260
        );
        assert!(commission_cent("fixed", None, None, 1, 100).is_err());
        assert!(commission_cent("unknown", None, None, 1, 100).is_err());
    }

    #[test]
    fn customer_status_is_derived_from_main_status() {
        assert_eq!(
            build_response(&sample_facts("pending_payment"))["customer_status"],
            "pending_payment"
        );
        assert_eq!(
            build_response(&sample_facts("pending_print"))["customer_status"],
            "pending_shipment"
        );
        assert_eq!(
            build_response(&sample_facts("closed"))["customer_status"],
            "cancelled"
        );
    }

    fn sample_facts(status: &str) -> ResponseFacts<'_> {
        // 借用静态切片，避免在测试里引入堆分配之外的依赖。
        let lines: &'static [SubmitOrderLine] = &[];
        let coupons: &'static [SubmitOrderCoupon] = &[];
        let receiver = Box::leak(Box::new(OrderReceiver {
            name: "甲老板".to_owned(),
            phone: "13900020001".to_owned(),
            address: "上海市".to_owned(),
            area_id: None,
        }));
        ResponseFacts {
            order_no: "XS202612180001",
            status,
            channel: "self",
            payment_method: "cod",
            warehouse_id: b2b_core::WarehouseId::new(3),
            goods_amount: Money::from_cent(5200),
            discount: Money::ZERO,
            payable: Money::from_cent(5200),
            lines,
            coupons,
            receiver,
            expected_slot: None,
            pay_deadline_at: None,
            placed_at: DateTime::from_timestamp(1_800_000_000, 0).expect("合法时间"),
            operator: "KH000001",
        }
    }
}
