//! 商品浏览用例：分类、列表、搜索、详情、分享、购物车。
//!
//! 五处（列表 / 搜索 / 详情 / 分享 / 购物车）共用同一个 [`ViewerResolver`] 与 `pricing` 取价，
//! 所以「谁能看到价」与「看到多少」不会在各渠道之间漂移（PRD §3.2 完成判定）。
//! 分享页就是「无会话的详情」，不需要额外接口，也不会因为带 token 就泄露他人专属价。

use std::collections::HashMap;
use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, Money, ProductId, SkuId, SkuUnitId, TransactionHandle};
use b2b_modules::{
    CartFacade, CatalogFacade, CustomerFacade, IdentityKind, InventoryFacade, PriceQueryLine,
    PricingFacade, ProductFilter, ProductView, SessionView,
};

use crate::viewer::{PriceViewer, ViewerResolver};

/// 分类视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryView {
    pub category_id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub icon_key: Option<String>,
    pub sort_no: i32,
    pub product_count: i64,
}

/// 商品列表行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductSummaryView {
    pub product_id: i64,
    pub code: String,
    pub name: String,
    pub cover_key: Option<String>,
    pub status: &'static str,
    pub sku_count: usize,
    /// 未获准看价时为 `None`（连字段都不返回）。
    pub price_range_cent: Option<(i64, i64)>,
}

/// 销售单位视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductUnitView {
    pub sku_unit_id: i64,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    pub min_order_qty: i64,
    pub price_cent: Option<i64>,
    pub price_source: Option<&'static str>,
    pub coupon_allowed: Option<bool>,
    pub stock_available: Option<i64>,
    /// 估重（克）；重量未配置为 `None`（显示「—」，C15）。
    pub estimated_weight_gram: Option<i64>,
}

/// 规格视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductSkuView {
    pub sku_id: i64,
    pub code: String,
    pub spec_text: String,
    pub base_unit: String,
    pub weight_kg_milli: Option<i64>,
    pub units: Vec<ProductUnitView>,
}

/// 商品详情（分享页同一份数据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductDetailView {
    pub product_id: i64,
    pub code: String,
    pub name: String,
    pub category_id: i64,
    pub category_name: String,
    pub status: &'static str,
    pub detail_html: String,
    pub image_keys: Vec<String>,
    pub skus: Vec<ProductSkuView>,
}

/// 购物车行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CartLineView {
    pub item_id: i64,
    pub sku_unit_id: i64,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub qty: i64,
    pub min_order_qty: i64,
    pub price_cent: Option<i64>,
    pub price_source: Option<&'static str>,
    pub line_amount_cent: Option<i64>,
}

/// 购物车视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CartView {
    pub cart_id: Option<i64>,
    pub acting_customer_id: Option<CustomerId>,
    pub price_visible: bool,
    pub items: Vec<CartLineView>,
    pub goods_amount_cent: Option<i64>,
}

/// 商品浏览用例。
#[derive(Clone)]
pub struct CatalogQueryWorkflow {
    uow: Arc<dyn UnitOfWork>,
    viewer: ViewerResolver,
    catalog: Arc<CatalogFacade>,
    pricing: Arc<PricingFacade>,
    inventory: Arc<InventoryFacade>,
    cart: Arc<CartFacade>,
}

impl CatalogQueryWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        customer: Arc<CustomerFacade>,
        catalog: Arc<CatalogFacade>,
        pricing: Arc<PricingFacade>,
        inventory: Arc<InventoryFacade>,
        cart: Arc<CartFacade>,
    ) -> Self {
        Self {
            uow,
            viewer: ViewerResolver::new(customer),
            catalog,
            pricing,
            inventory,
            cart,
        }
    }

    /// 分类树：游客可访问，不含价格。
    pub async fn categories(
        &self,
        _session: Option<&SessionView>,
        include_hidden: bool,
    ) -> Result<Vec<CategoryView>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let nodes = self.catalog.categories(&mut *tx, include_hidden).await?;
            Ok(nodes
                .into_iter()
                .map(|node| CategoryView {
                    category_id: node.category_id.get(),
                    name: node.name,
                    parent_id: node.parent_id.map(|id| id.get()),
                    icon_key: node.icon_key,
                    sort_no: node.sort_no,
                    product_count: node.product_count,
                })
                .collect())
        }
        .await;
        finish(tx, result).await
    }

    /// 列表与搜索共用（搜索就是带 `keyword` 的列表）。
    pub async fn products(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        filter: &ProductFilter,
    ) -> Result<(Vec<ProductSummaryView>, i64), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let viewer = self
                .viewer
                .resolve(&mut *tx, session, acting_customer_id)
                .await?;
            let (products, total) = self.catalog.products(&mut *tx, filter).await?;

            let mut items = Vec::with_capacity(products.len());
            for product in &products {
                let prices = self.product_unit_prices(&mut *tx, viewer, product).await?;
                let range = if viewer.can_view_price() {
                    let mut range: Option<(i64, i64)> = None;
                    for unit in prices.values() {
                        let cent = unit.0;
                        range = Some(match range {
                            None => (cent, cent),
                            Some((min, max)) => (min.min(cent), max.max(cent)),
                        });
                    }
                    range
                } else {
                    None
                };
                items.push(ProductSummaryView {
                    product_id: product.product_id.get(),
                    code: product.code.clone(),
                    name: product.name.clone(),
                    cover_key: product.image_keys.first().cloned(),
                    status: product.status.as_str(),
                    sku_count: product.skus.len(),
                    price_range_cent: range,
                });
            }
            Ok((items, total))
        }
        .await;
        finish(tx, result).await
    }

    /// 详情与分享共用（分享 = 无会话调用同一接口）。
    pub async fn product(
        &self,
        session: Option<&SessionView>,
        acting_customer_id: Option<CustomerId>,
        product_id: ProductId,
    ) -> Result<ProductDetailView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let viewer = self
                .viewer
                .resolve(&mut *tx, session, acting_customer_id)
                .await?;
            let product = self
                .catalog
                .product(&mut *tx, product_id)
                .await?
                .ok_or(AppError::NotFound)?;

            let prices = self.product_unit_prices(&mut *tx, viewer, &product).await?;

            let sku_ids: Vec<SkuId> = product.skus.iter().map(|sku| sku.sku_id).collect();
            let stock: HashMap<i64, i64> = if viewer.can_view_price() {
                self.inventory
                    .available_stock(&mut *tx, &sku_ids)
                    .await?
                    .into_iter()
                    .map(|(sku_id, qty)| (sku_id.get(), qty))
                    .collect()
            } else {
                HashMap::new()
            };

            let skus = product
                .skus
                .iter()
                .map(|sku| ProductSkuView {
                    sku_id: sku.sku_id.get(),
                    code: sku.code.clone(),
                    spec_text: sku.spec_text.clone(),
                    base_unit: sku.base_unit.clone(),
                    weight_kg_milli: sku.weight_kg_milli,
                    units: sku
                        .units
                        .iter()
                        .filter(|unit| unit.sellable)
                        .map(|unit| {
                            let priced = prices.get(&unit.sku_unit_id);
                            ProductUnitView {
                                sku_unit_id: unit.sku_unit_id.get(),
                                unit_name: unit.unit_name.clone(),
                                factor_to_base: unit.factor_to_base,
                                base_price_cent: unit.base_price_cent,
                                min_order_qty: unit.min_order_qty,
                                price_cent: priced.map(|(cent, _, _)| *cent),
                                price_source: priced.map(|(_, source, _)| *source),
                                coupon_allowed: priced.map(|(_, _, coupon)| *coupon),
                                stock_available: stock.get(&sku.sku_id.get()).copied(),
                                estimated_weight_gram: b2b_core::pricing::estimated_weight_gram(
                                    sku.weight_kg_milli,
                                    unit.factor_to_base,
                                    1,
                                ),
                            }
                        })
                        .collect(),
                })
                .collect();

            Ok(ProductDetailView {
                product_id: product.product_id.get(),
                code: product.code,
                name: product.name,
                category_id: product.category_id.get(),
                category_name: product.category_name,
                status: product.status.as_str(),
                detail_html: product.detail_html,
                image_keys: product.image_keys,
                skus,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 购物车：本人或代客，价格与详情页同一套判定。
    pub async fn cart(
        &self,
        session: &SessionView,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<CartView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let viewer = self
                .viewer
                .resolve(&mut *tx, Some(session), acting_customer_id)
                .await?;

            // 客户身份调用代客头无效：购物车归属仍按本人账号。
            let acting = match session.session.identity_kind {
                IdentityKind::Customer => None,
                _ => viewer.customer_id(),
            };

            let snapshot = self
                .cart
                .load(&mut *tx, session.session.user_id, acting)
                .await?;

            let line_items: Vec<PriceQueryLine> = snapshot
                .items
                .iter()
                .map(|item| PriceQueryLine {
                    sku_unit_id: item.sku_unit_id,
                    qty: item.qty,
                })
                .collect();

            let quote = match viewer.customer_id() {
                Some(customer_id) if !line_items.is_empty() => Some(
                    self.pricing
                        .quote(&mut *tx, customer_id, &line_items)
                        .await?,
                ),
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
                    unit_name: priced
                        .map(|line| line.unit_name.clone())
                        .unwrap_or_default(),
                    factor_to_base: item.factor_to_base,
                    qty: item.qty,
                    min_order_qty: priced.map_or(1, |line| line.min_order_qty),
                    price_cent: priced.map(|line| line.unit_price.cent()),
                    price_source: priced.map(|line| line.source.as_str()),
                    line_amount_cent: priced.map(|line| line.line_amount.cent()),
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
        .await;
        finish(tx, result).await
    }

    /// 单次取价：`sku_unit_id → (金额, 来源, 用券开关)`。
    ///
    /// 未获准看价 → 空；后台未指定代客 → 只给基础价；客户 → 走统一取价顺序。
    async fn product_unit_prices(
        &self,
        tx: &mut dyn TransactionHandle,
        viewer: PriceViewer,
        product: &ProductView,
    ) -> Result<HashMap<SkuUnitId, (i64, &'static str, bool)>, AppError> {
        let mut out = HashMap::new();
        if !viewer.can_view_price() {
            return Ok(out);
        }

        if viewer.base_only() {
            for (_, unit) in product.purchasable_units() {
                out.insert(unit.sku_unit_id, (unit.base_price_cent, "base", true));
            }
            return Ok(out);
        }

        let customer_id = viewer.customer_id().ok_or(AppError::Forbidden)?;
        let lines: Vec<PriceQueryLine> = product
            .purchasable_units()
            .map(|(_, unit)| PriceQueryLine {
                sku_unit_id: unit.sku_unit_id,
                qty: 1,
            })
            .collect();
        if lines.is_empty() {
            return Ok(out);
        }
        let quote = self.pricing.quote(tx, customer_id, &lines).await?;
        for line in quote.lines {
            out.insert(
                line.sku_unit_id,
                (
                    line.unit_price.cent(),
                    line.source.as_str(),
                    line.coupon_allowed,
                ),
            );
        }
        Ok(out)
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
                tracing::warn!(error = %rollback_err, "只读用例回滚失败");
            }
            Err(err)
        }
    }
}
