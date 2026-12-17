//! 商品浏览路由：分类、列表、搜索、详情、分享、报价、购物车。
//!
//! 五个入口都走同一个 [`CatalogQueryWorkflow`]，处理函数不判断「能不能看价」：
//! 价格是否出现由 `ViewerResolver` 在用例层决定（PRD §3.2 五处一致脱敏）。

use axum::Json;
use axum::extract::{Path, Query, State};
use b2b_core::{AppError, CustomerId, ProductId, SkuUnitId};
use b2b_modules::ProductFilter;
use b2b_workflows::{CartView, CategoryView};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::routes::extract::{ActingCustomer, AuthedSession, OptionalSession};
use crate::state::AppState;

/// 商品列表查询参数。
#[derive(Debug, Deserialize)]
pub struct ProductQuery {
    pub category_id: Option<i64>,
    pub keyword: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
    /// 后台列表用：包含已下架/草稿。
    pub include_off_sale: Option<bool>,
}

/// 分页元信息。
#[derive(Debug, Serialize)]
pub struct PageMeta {
    pub page: i64,
    pub page_size: i64,
    pub total: i64,
}

/// 商品列表响应。
#[derive(Debug, Serialize)]
pub struct ProductListResponse {
    pub items: Vec<ProductSummaryBody>,
    pub page: PageMeta,
}

/// 价格区间。
#[derive(Debug, Serialize)]
pub struct PriceRangeBody {
    pub min: i64,
    pub max: i64,
}

/// 商品列表行。
#[derive(Debug, Serialize)]
pub struct ProductSummaryBody {
    pub product_id: i64,
    pub name: String,
    pub code: String,
    pub cover_url: Option<String>,
    pub status: &'static str,
    pub sku_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_range_cent: Option<PriceRangeBody>,
}

/// 分类响应。
#[derive(Debug, Serialize)]
pub struct CategoryBody {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub icon_url: Option<String>,
    pub sort_no: i32,
    pub product_count: i64,
}

/// 商品详情响应。
#[derive(Debug, Serialize)]
pub struct ProductDetailBody {
    pub product_id: i64,
    pub name: String,
    pub code: String,
    pub detail_html: String,
    pub images: Vec<String>,
    pub skus: Vec<SkuBody>,
}

/// 规格响应。
#[derive(Debug, Serialize)]
pub struct SkuBody {
    pub sku_id: i64,
    pub code: String,
    pub spec_text: String,
    pub base_unit: String,
    pub weight_kg: Option<f64>,
    pub units: Vec<UnitBody>,
}

/// 销售单位响应。
#[derive(Debug, Serialize)]
pub struct UnitBody {
    pub sku_unit_id: i64,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    pub min_order_qty: i64,
    pub price_cent: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coupon_allowed: Option<bool>,
    pub stock_available: Option<i64>,
    pub estimated_weight_gram: Option<i64>,
}

/// 报价请求。
#[derive(Debug, Deserialize)]
pub struct QuoteRequest {
    pub items: Vec<QuoteItemBody>,
}

/// 报价行请求。
#[derive(Debug, Deserialize)]
pub struct QuoteItemBody {
    pub sku_unit_id: i64,
    pub qty: i64,
}

/// 报价行响应。
#[derive(Debug, Serialize)]
pub struct QuoteLineBody {
    pub sku_unit_id: i64,
    pub unit_price_cent: i64,
    pub price_source: &'static str,
    pub coupon_allowed: bool,
    pub min_order_qty: i64,
    pub qty: i64,
    pub line_amount_cent: i64,
}

/// 报价响应。
#[derive(Debug, Serialize)]
pub struct QuoteResponse {
    pub items: Vec<QuoteLineBody>,
    pub goods_amount_cent: i64,
}

/// 购物车行响应。
#[derive(Debug, Serialize)]
pub struct CartItemBody {
    pub item_id: i64,
    pub sku_unit_id: i64,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub qty: i64,
    pub unit_price_cent: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_source: Option<&'static str>,
    pub line_amount_cent: Option<i64>,
    pub min_order_met: bool,
}

/// 购物车响应。
#[derive(Debug, Serialize)]
pub struct CartResponse {
    pub cart_id: Option<i64>,
    pub acting_customer_id: Option<i64>,
    pub price_visible: bool,
    pub items: Vec<CartItemBody>,
    pub goods_amount_cent: Option<i64>,
}

/// `GET /api/v1/categories`
pub async fn categories(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
) -> Result<Json<Vec<CategoryBody>>, ApiError> {
    let include_hidden = session
        .as_ref()
        .is_some_and(|view| view.session.identity_kind != b2b_modules::IdentityKind::Customer);

    let nodes = state
        .catalog_query_workflow()
        .categories(session.as_ref(), include_hidden)
        .await
        .map_err(ApiError)?;

    Ok(Json(nodes.into_iter().map(category_body).collect()))
}

/// `GET /api/v1/products`（搜索即 keyword）
pub async fn products(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    ActingCustomer(acting): ActingCustomer,
    Query(query): Query<ProductQuery>,
) -> Result<Json<ProductListResponse>, ApiError> {
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 50);
    let is_staff = session
        .as_ref()
        .is_some_and(|view| view.session.identity_kind != b2b_modules::IdentityKind::Customer);

    let filter = ProductFilter {
        category_id: query.category_id.map(b2b_core::CategoryId::new),
        keyword: query.keyword,
        only_on_sale: !(is_staff && query.include_off_sale.unwrap_or(false)),
        page,
        page_size,
    };

    let (items, total) = state
        .catalog_query_workflow()
        .products(session.as_ref(), acting, &filter)
        .await
        .map_err(ApiError)?;

    Ok(Json(ProductListResponse {
        items: items
            .into_iter()
            .map(|item| ProductSummaryBody {
                product_id: item.product_id,
                name: item.name,
                code: item.code,
                cover_url: item.cover_key,
                status: item.status,
                sku_count: item.sku_count,
                price_range_cent: item
                    .price_range_cent
                    .map(|(min, max)| PriceRangeBody { min, max }),
            })
            .collect(),
        page: PageMeta {
            page,
            page_size,
            total,
        },
    }))
}

/// `GET /api/v1/products/{product_id}`（分享页 = 无会话调用同一接口）
pub async fn product(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    ActingCustomer(acting): ActingCustomer,
    Path(product_id): Path<i64>,
) -> Result<Json<ProductDetailBody>, ApiError> {
    let detail = state
        .catalog_query_workflow()
        .product(session.as_ref(), acting, ProductId::new(product_id))
        .await
        .map_err(ApiError)?;

    Ok(Json(ProductDetailBody {
        product_id: detail.product_id,
        name: detail.name,
        code: detail.code,
        detail_html: detail.detail_html,
        images: detail.image_keys,
        skus: detail
            .skus
            .into_iter()
            .map(|sku| SkuBody {
                sku_id: sku.sku_id,
                code: sku.code,
                spec_text: sku.spec_text,
                base_unit: sku.base_unit,
                weight_kg: sku.weight_kg_milli.map(|milli| milli as f64 / 1000.0),
                units: sku
                    .units
                    .into_iter()
                    .map(|unit| UnitBody {
                        sku_unit_id: unit.sku_unit_id,
                        unit_name: unit.unit_name,
                        factor_to_base: unit.factor_to_base,
                        base_price_cent: unit.base_price_cent,
                        min_order_qty: unit.min_order_qty,
                        price_cent: unit.price_cent,
                        price_source: unit.price_source,
                        coupon_allowed: unit.coupon_allowed,
                        stock_available: unit.stock_available,
                        estimated_weight_gram: unit.estimated_weight_gram,
                    })
                    .collect(),
            })
            .collect(),
    }))
}

/// `POST /api/v1/pricing/quote`
pub async fn quote(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    ActingCustomer(acting): ActingCustomer,
    Json(body): Json<QuoteRequest>,
) -> Result<Json<QuoteResponse>, ApiError> {
    let lines: Vec<b2b_modules::PriceQueryLine> = body
        .items
        .into_iter()
        .map(|item| b2b_modules::PriceQueryLine {
            sku_unit_id: SkuUnitId::new(item.sku_unit_id),
            qty: item.qty,
        })
        .collect();

    let quote = state
        .price_quote_workflow()
        .quote(session.as_ref(), acting, &lines)
        .await
        .map_err(ApiError)?;

    Ok(Json(QuoteResponse {
        items: quote
            .lines
            .into_iter()
            .map(|line| QuoteLineBody {
                sku_unit_id: line.sku_unit_id.get(),
                unit_price_cent: line.unit_price.cent(),
                price_source: line.source.as_str(),
                coupon_allowed: line.coupon_allowed,
                min_order_qty: line.min_order_qty,
                qty: line.qty,
                line_amount_cent: line.line_amount.cent(),
            })
            .collect(),
        goods_amount_cent: quote.goods_amount.cent(),
    }))
}

/// `GET /api/v1/cart`
pub async fn cart(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
) -> Result<Json<CartResponse>, ApiError> {
    let cart = state
        .catalog_query_workflow()
        .cart(&view, acting)
        .await
        .map_err(ApiError)?;

    Ok(Json(cart_response(cart)))
}

fn cart_response(cart: CartView) -> CartResponse {
    CartResponse {
        cart_id: cart.cart_id,
        acting_customer_id: cart.acting_customer_id.map(CustomerId::get),
        price_visible: cart.price_visible,
        items: cart
            .items
            .into_iter()
            .map(|item| CartItemBody {
                item_id: item.item_id,
                sku_unit_id: item.sku_unit_id,
                product_name: item.product_name,
                spec_text: item.spec_text,
                unit_name: item.unit_name,
                factor_to_base: item.factor_to_base,
                qty: item.qty,
                unit_price_cent: item.price_cent,
                price_source: item.price_source,
                line_amount_cent: item.line_amount_cent,
                min_order_met: item.qty >= item.min_order_qty,
            })
            .collect(),
        goods_amount_cent: cart.goods_amount_cent,
    }
}

fn category_body(node: CategoryView) -> CategoryBody {
    CategoryBody {
        id: node.category_id,
        name: node.name,
        parent_id: node.parent_id,
        icon_url: node.icon_key,
        sort_no: node.sort_no,
        product_count: node.product_count,
    }
}

/// 供路由层组装的 422（参数错误统一走 AppError）。
pub fn invalid(field: &str, reason: &str) -> ApiError {
    ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
        field, reason,
    )]))
}
