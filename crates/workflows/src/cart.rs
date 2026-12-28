//! 购物车用例：读取、加购合并、改量/换单位、删除（M2-02）。
//!
//! 写入只改「哪一行、多少数量、用哪个单位」，价格永远在读取路径按当前客户重新取
//! （PRD §5.2 取价顺序只实现一次）。因此换单位不需要在写路径复制任何金额算法。
//!
//! 代客隔离：客户身份调用代客头无效（购物车归属仍按本人账号）；业务员按
//! `(本人账号, 代客客户)` 读写，切客户后自然读不到上一客户的行。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, Money, SkuUnitId, TransactionHandle};
use b2b_modules::{
    CartFacade, CustomerFacade, IdentityKind, PriceQueryLine, PricingFacade, SessionView,
};

use crate::catalog_view::{CartLineView, CartView};
use crate::viewer::ViewerResolver;

/// 购物车用例。
#[derive(Clone)]
pub struct CartWorkflow {
    uow: Arc<dyn UnitOfWork>,
    viewer: ViewerResolver,
    cart: Arc<CartFacade>,
    pricing: Arc<PricingFacade>,
}

impl CartWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        customer: Arc<CustomerFacade>,
        cart: Arc<CartFacade>,
        pricing: Arc<PricingFacade>,
    ) -> Self {
        Self {
            uow,
            viewer: ViewerResolver::new(customer),
            cart,
            pricing,
        }
    }

    /// 读购物车。
    pub async fn view(
        &self,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<CartView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.view_in(&mut *tx, session, acting_customer_id).await;
        finish(tx, result).await
    }

    /// 加购（同规格同单位合并）。
    pub async fn add(
        &self,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
        sku_unit_id: SkuUnitId,
        qty: i64,
    ) -> Result<CartView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (owner, acting) = self.scope(&mut *tx, session, acting_customer_id).await?;
            self.cart
                .add(&mut *tx, owner, acting, sku_unit_id, qty)
                .await?;
            self.view_in(&mut *tx, session, acting_customer_id).await
        }
        .await;
        finish(tx, result).await
    }

    /// 改量/换单位：返回重新取价后的购物车。
    pub async fn update(
        &self,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
        qty: Option<i64>,
        sku_unit_id: Option<SkuUnitId>,
    ) -> Result<CartView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (owner, acting) = self.scope(&mut *tx, session, acting_customer_id).await?;
            self.cart
                .update(&mut *tx, owner, acting, item_id, qty, sku_unit_id)
                .await?;
            self.view_in(&mut *tx, session, acting_customer_id).await
        }
        .await;
        finish(tx, result).await
    }

    /// 删除一行；删不到也返回成功（幂等，不泄露他人行的存在性）。
    pub async fn remove(
        &self,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (owner, acting) = self.scope(&mut *tx, session, acting_customer_id).await?;
            self.cart
                .remove(&mut *tx, owner, acting, item_id)
                .await
                .map(|_| ())
        }
        .await;
        finish(tx, result).await
    }

    /// 归属与范围：客户身份忽略代客头；业务员代客需通过归属校验（U58）。
    async fn scope(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<(b2b_core::UserId, Option<CustomerId>), AppError> {
        let viewer = self
            .viewer
            .resolve(tx, Some(session), acting_customer_id)
            .await?;
        let acting = match session.session.identity_kind {
            IdentityKind::Customer => None,
            _ => viewer.customer_id(),
        };
        Ok((session.session.user_id, acting))
    }

    /// 读购物车 + 按当前客户重新取价（与列表/详情同一套判定）。
    async fn view_in(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<CartView, AppError> {
        let viewer = self
            .viewer
            .resolve(tx, Some(session), acting_customer_id)
            .await?;
        let acting = match session.session.identity_kind {
            IdentityKind::Customer => None,
            _ => viewer.customer_id(),
        };

        let snapshot = self.cart.load(tx, session.session.user_id, acting).await?;

        // 失效行不参与取价：既不该显示价格，也不该进合计（契约 `invalid_reason`）。
        let line_items: Vec<PriceQueryLine> = snapshot
            .items
            .iter()
            .filter(|item| item.invalid_reason.is_none())
            .map(|item| PriceQueryLine {
                sku_unit_id: item.sku_unit_id,
                qty: item.qty,
            })
            .collect();

        let quote = match viewer.customer_id() {
            Some(customer_id) if !line_items.is_empty() => {
                Some(self.pricing.quote(tx, customer_id, &line_items).await?)
            }
            _ => None,
        };

        let mut items = Vec::with_capacity(snapshot.items.len());
        let mut total = Money::ZERO;
        for item in &snapshot.items {
            let priced = quote.as_ref().and_then(|quote| {
                quote
                    .lines
                    .iter()
                    .find(|line| line.sku_unit_id == item.sku_unit_id)
            });
            if let Some(priced) = priced {
                total = total
                    .checked_add(priced.line_amount)
                    .ok_or_else(|| AppError::Internal("购物车金额溢出".to_owned()))?;
            }
            items.push(CartLineView {
                item_id: item.item_id,
                sku_unit_id: item.sku_unit_id.get(),
                product_name: item.product_name.clone(),
                spec_text: item.spec_text.clone(),
                cover_key: item.cover_key.clone(),
                unit_name: priced
                    .map(|line| line.unit_name.clone())
                    .unwrap_or_default(),
                factor_to_base: item.factor_to_base,
                qty: item.qty,
                min_order_qty: priced.map_or(1, |line| line.min_order_qty),
                price_cent: priced.map(|line| line.unit_price.cent()),
                price_source: priced.map(|line| line.source.as_str()),
                line_amount_cent: priced.map(|line| line.line_amount.cent()),
                invalid_reason: item.invalid_reason.clone(),
            });
        }

        Ok(CartView {
            cart_id: snapshot.cart_id,
            acting_customer_id: snapshot.acting_customer_id,
            price_visible: quote.is_some(),
            items,
            goods_amount_cent: quote.as_ref().map(|_| total.cent()),
        })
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
                tracing::warn!(error = %rollback_err, "购物车用例回滚失败");
            }
            Err(err)
        }
    }
}
