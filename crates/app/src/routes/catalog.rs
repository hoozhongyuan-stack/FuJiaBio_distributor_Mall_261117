//! 商品浏览路由：分类、列表、搜索、详情、分享、报价、购物车。
//!
//! 五个入口都走同一个 [`CatalogQueryWorkflow`]，处理函数不判断「能不能看价」：
//! 价格是否出现由 `ViewerResolver` 在用例层决定（PRD §3.2 五处一致脱敏）。

use axum::Json;
use axum::extract::{Path, Query, State};
use b2b_core::{AppError, ProductId, SkuUnitId};
use b2b_modules::ProductFilter;
use b2b_workflows::CategoryView;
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
    /// 默认可加购销售单位（首个上架规格的可售单位）；无可用单位时为 null。
    pub sku_unit_id: Option<i64>,
    pub sku_id: Option<i64>,
    pub unit_name: Option<String>,
    pub min_order_qty: Option<i64>,
    pub can_add_to_cart: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_range_cent: Option<PriceRangeBody>,
}

/// 仓库响应（契约 `GET /warehouses`）。
#[derive(Debug, Serialize)]
pub struct WarehouseBody {
    pub warehouse_id: i64,
    pub code: String,
    pub name: String,
    pub is_default: bool,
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
    pub category_id: i64,
    pub category_name: String,
    pub status: &'static str,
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
    pub base_price_cent: Option<i64>,
    pub min_order_qty: i64,
    pub price_cent: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coupon_allowed: Option<bool>,
    pub stock_available: Option<i64>,
    pub can_add_to_cart: bool,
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

/// `GET /api/v1/warehouses`（报价/下单取默认仓，客户端不再写死仓库 id）
///
/// 契约声明了 401：仓库属于经营数据，不向匿名游客开放（与 `/products` 的游客口径不同），
/// 因此这里用 [`AuthedSession`]，未登录或旧会话失效一律 401。
pub async fn warehouses(
    State(state): State<AppState>,
    AuthedSession(_view): AuthedSession,
) -> Result<Json<Vec<WarehouseBody>>, ApiError> {
    let rows = state
        .catalog_query_workflow()
        .warehouses()
        .await
        .map_err(ApiError)?;
    Ok(Json(
        rows.into_iter()
            .map(|row| WarehouseBody {
                warehouse_id: row.warehouse_id,
                code: row.code,
                name: row.name,
                is_default: row.is_default,
            })
            .collect(),
    ))
}

/// `GET /api/v1/products`（搜索即 keyword）
pub async fn products(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    ActingCustomer(acting): ActingCustomer,
    Query(query): Query<ProductQuery>,
) -> Result<Json<ProductListResponse>, ApiError> {
    let (page, normalized_size) = b2b_core::pagination::normalize_page(
        query.page.unwrap_or(1),
        query.page_size.unwrap_or(20),
    );
    let page_size = normalized_size.min(50);
    let is_staff = session
        .as_ref()
        .is_some_and(|view| view.session.identity_kind != b2b_modules::IdentityKind::Customer);

    let filter = ProductFilter {
        category_id: query.category_id.map(b2b_core::CategoryId::new),
        keyword: query.keyword,
        only_on_sale: !(is_staff && query.include_off_sale.unwrap_or(false)),
        status: None,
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
                sku_unit_id: item.sku_unit_id,
                sku_id: item.sku_id,
                unit_name: item.unit_name,
                min_order_qty: item.min_order_qty,
                can_add_to_cart: item.can_add_to_cart,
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
        category_id: detail.category_id,
        category_name: detail.category_name,
        status: detail.status,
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
                        can_add_to_cart: unit.can_add_to_cart,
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
