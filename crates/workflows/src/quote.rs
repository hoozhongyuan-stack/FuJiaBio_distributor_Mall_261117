//! 报价用例（M2-03）：把试算固化成「只算不占」的报价单。
//!
//! 规则（PRD §7.1 第 3 条、架构 6.1、D-10）：
//! - 取价复用 `PricingFacade::quote`，不写第二套取价；
//! - 快照记录价格/等级/支付权限/地址/券集合，`quote_version` 为快照摘要；
//! - 有效期 15 分钟，与 `shop_settings` 解耦；
//! - 生成报价不动库存余额、库存流水、预留与券实例（只算不占）；
//! - 起送额在报价阶段就拦住：不生成用户提交不了的报价（U49 口径）。
//!
//! 失效口径（D-10）：**时间到点 → `QUOTE_EXPIRED`；内容变化 → `QUOTE_CHANGED`**
//! （后者由提交订单时比对 `quote_version` 判定，本切片只保证摘要可复算）。
//!
//! 已知限制（评审 N2/N5/N6 登记）：
//! - 报价不做「到期写回」：`status` 保持 `open`，过期一律按 `expires_at` 判定；
//!   按 `(expires_at, status)` 的扫描索引见迁移 `0005`，后台过期/关单任务在 M2-10 接入。
//! - `status` 只有 `open/consumed/expired` 三种（0001 CHECK），未知值按 500 处理，不放行。
//! - 券抵扣走 marketing 门面，券一张都用不了时明确返回 422，不静默按无券计算。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{
    AppError, Clock, CustomerId, FieldError, Money, QUOTE_TTL_MINUTES, QuoteId, TransactionHandle,
    WarehouseId,
};
use b2b_modules::{
    CouponFacade, CouponQuoteContext, CouponableLine, CustomerFacade, IdentityKind, PriceQueryLine,
    PricingFacade, QuoteChannel, QuoteCoupon, QuoteDraft, QuoteDraftLine, QuoteFacade, QuoteView,
    SessionView, effective_payment_methods,
};
use chrono::Timelike;

use crate::viewer::ViewerResolver;

/// 生成报价的入参（HTTP 层已做形状校验）。
#[derive(Debug, Clone)]
pub struct CreateQuoteRequest {
    pub warehouse_id: WarehouseId,
    pub address_id: Option<i64>,
    pub expected_slot: Option<String>,
    pub items: Vec<PriceQueryLine>,
    /// 多券选择（D-01）；同一活动券重复勾选返回 422 `COUPON_DUPLICATE`。
    pub coupon_instance_ids: Vec<i64>,
}

/// 报价用例。
#[derive(Clone)]
pub struct QuoteWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    viewer: ViewerResolver,
    customer: Arc<CustomerFacade>,
    pricing: Arc<PricingFacade>,
    quotes: Arc<QuoteFacade>,
    coupons: Arc<CouponFacade>,
}

impl QuoteWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        customer: Arc<CustomerFacade>,
        pricing: Arc<PricingFacade>,
        quotes: Arc<QuoteFacade>,
        coupons: Arc<CouponFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            viewer: ViewerResolver::new(customer.clone()),
            customer,
            pricing,
            quotes,
            coupons,
        }
    }

    /// 生成报价：未登录 403；未审核通过 403 `CUSTOMER_DISABLED`。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        request: &CreateQuoteRequest,
    ) -> Result<QuoteView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let Some(session) = session else {
                return Err(AppError::Forbidden);
            };
            validate_slot(request.expected_slot.as_deref())?;

            let viewer = self
                .viewer
                .resolve(&mut *tx, Some(session), acting_customer_id)
                .await?;
            let customer_id = viewer.customer_id().ok_or(AppError::CustomerDisabled)?;

            let profile = self
                .customer
                .find_by_id(&mut *tx, customer_id)
                .await?
                .filter(|profile| profile.status.can_purchase())
                .ok_or(AppError::CustomerDisabled)?;

            if let Some(address_id) = request.address_id {
                let owned = self
                    .customer
                    .addresses(&mut *tx, customer_id)
                    .await?
                    .iter()
                    .any(|address| address.address_id == address_id);
                if !owned {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "address_id",
                        "收货地址不存在或不属于该客户",
                    )]));
                }
            }

            let computation = compute_quote(
                &mut *tx,
                &ComputeQuoteContext {
                    customer_id,
                    level_id: profile.level_id,
                    channel: match session.session.identity_kind {
                        IdentityKind::Customer => QuoteChannel::SelfPurchase,
                        _ => QuoteChannel::Assisted,
                    },
                    acting_user_id: Some(session.session.user_id),
                    warehouse_id: request.warehouse_id,
                    address_id: request.address_id,
                    expected_slot: request.expected_slot.clone(),
                    payment: profile.payment,
                    items: &request.items,
                    coupon_instance_ids: &request.coupon_instance_ids,
                    now: self.clock.now(),
                },
                self.customer.as_ref(),
                self.pricing.as_ref(),
                self.coupons.as_ref(),
            )
            .await?;

            self.quotes.create(&mut *tx, &computation.draft).await
        }
        .await;
        finish(tx, result).await
    }

    /// 查询报价：仅客户本人可见（登录身份为 customer 且档案归属本人，忽略代客头）；
    /// 员工/业务员（含带代客头）一律 403；过期与已消费按 409 处理。
    pub async fn get(
        &self,
        session: Option<&SessionView>,
        quote_id: QuoteId,
    ) -> Result<QuoteView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let Some(session) = session else {
                return Err(AppError::Forbidden);
            };
            if session.session.identity_kind != IdentityKind::Customer {
                return Err(AppError::Forbidden);
            }
            let profile = self
                .customer
                .find_by_identity(&mut *tx, session.session.identity_id)
                .await?
                .ok_or(AppError::CustomerDisabled)?;
            if !profile.status.can_purchase() {
                return Err(AppError::CustomerDisabled);
            }
            let customer_id = profile.customer_id;

            let quote = self
                .quotes
                .get(&mut *tx, quote_id)
                .await?
                .ok_or(AppError::NotFound)?;
            // 越权一律 403 且不返回任何报价摘要（R12）。
            if quote.customer_id != customer_id {
                return Err(AppError::Forbidden);
            }

            // 报价状态只有 open/consumed/expired 三种（0001 的 CHECK）。这里穷举，
            // 未知值直接 500，避免脏数据被当成「可用报价」放行。
            match quote.status.as_str() {
                "open" => {}
                "expired" => return Err(AppError::quote_expired()),
                // `consumed` 由提交订单（M2-06）置位；历史上已消费的报价也走同一分支。
                "consumed" => {
                    return Err(AppError::StateConflict {
                        current_status: "consumed".to_owned(),
                        allowed_actions: vec!["requote".to_owned()],
                    });
                }
                other => {
                    return Err(AppError::Internal(format!("未知的报价状态：{other}")));
                }
            }
            if quote.expires_at <= self.clock.now() {
                return Err(AppError::quote_expired());
            }
            Ok(quote)
        }
        .await;
        finish(tx, result).await
    }
}

/// 报价计算上下文（生成与提交重算共用，保证两处是同一套取价与分摊）。
pub(crate) struct ComputeQuoteContext<'a> {
    pub customer_id: CustomerId,
    pub level_id: Option<b2b_core::CustomerLevelId>,
    pub channel: QuoteChannel,
    pub acting_user_id: Option<b2b_core::UserId>,
    pub warehouse_id: WarehouseId,
    pub address_id: Option<i64>,
    pub expected_slot: Option<String>,
    /// 客户获准的支付方式（店铺开关交给门面求交集）。
    pub payment: b2b_modules::PaymentMethodSet,
    pub items: &'a [PriceQueryLine],
    pub coupon_instance_ids: &'a [i64],
    pub now: chrono::DateTime<chrono::Utc>,
}

/// 计算结果：报价草稿（含快照与券明细）+ 逐行取价事实（下单快照用）。
pub(crate) struct QuoteComputation {
    pub draft: QuoteDraft,
    pub priced: b2b_modules::PriceQuote,
}

/// 报价重算：取价 → 券分摊 → 起送额 → 草稿（不写库）。
///
/// 提交订单时用同一函数重算，再比对 `version_hash`；两处逻辑分叉就等于没做版本校验。
pub(crate) async fn compute_quote(
    tx: &mut dyn TransactionHandle,
    context: &ComputeQuoteContext<'_>,
    customer: &CustomerFacade,
    pricing: &PricingFacade,
    coupons: &CouponFacade,
) -> Result<QuoteComputation, AppError> {
    let shop_payment = customer.shop_payment_methods(tx).await?;
    let payment_methods = effective_payment_methods(shop_payment, context.payment)
        .methods()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    let priced = pricing
        .quote(tx, context.customer_id, context.items)
        .await?;
    let min_order_cent = customer.shop_min_order_cent(tx).await?;

    // 多券抵扣（M2-05A）：逐券独立校验 → 抵扣顺序 → 分摊到分。
    let couponable = priced
        .lines
        .iter()
        .map(|line| CouponableLine {
            sku_id: line.sku_id.get(),
            category_id: line.category_id,
            amount_cent: line.line_amount.cent(),
            coupon_allowed: line.coupon_allowed,
        })
        .collect::<Vec<_>>();
    let plan = coupons
        .plan_quote(
            tx,
            context.customer_id,
            context.coupon_instance_ids,
            &CouponQuoteContext {
                level_id: context.level_id.map(b2b_core::CustomerLevelId::get),
                now: context.now,
                lines: couponable,
            },
        )
        .await?;
    let discount = Money::from_cent(plan.discount_cent);
    let payable = priced
        .goods_amount
        .checked_sub(discount)
        .ok_or_else(|| AppError::Internal("应付金额计算溢出".to_owned()))?;
    if payable.cent() < min_order_cent {
        return Err(AppError::MinOrderNotMet {
            gap_cent: min_order_cent - payable.cent(),
        });
    }

    let lines = priced
        .lines
        .iter()
        .enumerate()
        .map(|(index, line)| QuoteDraftLine {
            sku_unit_id: line.sku_unit_id,
            factor_to_base: line.factor_to_base,
            qty: line.qty,
            unit_price: line.unit_price,
            source: line.source,
            coupon_allowed: line.coupon_allowed,
            line_amount: line.line_amount,
            discount_share: Money::from_cent(plan.line_shares.get(index).copied().unwrap_or(0)),
        })
        .collect::<Vec<_>>();

    let coupons = plan
        .coupons
        .iter()
        .map(|coupon| QuoteCoupon {
            coupon_instance_id: coupon.coupon_instance_id,
            coupon_id: coupon.coupon_id,
            name: coupon.name.clone(),
            face_cent: coupon.face_cent,
            discount_cent: coupon.discount_cent,
            sort_no: coupon.sort_no,
        })
        .collect::<Vec<_>>();

    let draft = QuoteDraft {
        customer_id: context.customer_id,
        acting_user_id: context.acting_user_id,
        channel: context.channel,
        warehouse_id: context.warehouse_id,
        address_id: context.address_id,
        expected_slot: context.expected_slot.clone(),
        goods_amount: priced.goods_amount,
        discount,
        payable,
        payment_methods,
        min_order_cent,
        expires_at: micros(context.now + chrono::Duration::minutes(QUOTE_TTL_MINUTES)),
        lines,
        coupons,
    };

    Ok(QuoteComputation { draft, priced })
}

/// 截到微秒：`timestamptz` 只存微秒，避免「生成响应」与「查询响应」差一个纳秒尾数。
fn micros(instant: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
    instant
        .with_nanosecond(instant.nanosecond() / 1_000 * 1_000)
        .unwrap_or(instant)
}

/// 期望时段只接受 `am`/`pm`（契约枚举）。
fn validate_slot(slot: Option<&str>) -> Result<(), AppError> {
    match slot {
        None | Some("am" | "pm") => Ok(()),
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            "expected_slot",
            "期望时段只能是 am 或 pm",
        )])),
    }
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "报价用例回滚失败");
            }
            Err(err)
        }
    }
}
