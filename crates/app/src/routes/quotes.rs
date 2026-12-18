//! 报价路由（M2-03）：生成与查询。
//!
//! 报价只算不占：生成不动库存与券；查询按有效期返回 409（契约 `/quotes`）。
//! `quote_version` 是快照摘要，提交订单时用于判 `QUOTE_CHANGED`。

use axum::Json;
use axum::extract::{Path, State};
use b2b_core::{QuoteId, SkuUnitId, WarehouseId};
use b2b_modules::QuoteView;
use b2b_workflows::CreateQuoteRequest;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::routes::extract::{ActingCustomer, OptionalSession};
use crate::state::AppState;

/// 报价行请求。
#[derive(Debug, Deserialize)]
pub struct QuoteItemBody {
    pub sku_unit_id: i64,
    pub qty: i64,
}

/// 生成报价请求（契约 `QuoteRequest`）。
#[derive(Debug, Deserialize)]
pub struct QuoteRequestBody {
    pub warehouse_id: i64,
    pub address_id: Option<i64>,
    pub items: Vec<QuoteItemBody>,
    /// 多券选择（D-01）。M2-03 尚未接券：非空时明确拒绝，不静默忽略。
    #[serde(default)]
    pub coupon_instance_ids: Vec<i64>,
    pub expected_slot: Option<String>,
}

/// 报价中的单张券响应（契约 `Quote.coupons[]`）。
#[derive(Debug, Serialize)]
pub struct QuoteCouponBody {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
    pub unavailable_reason: Option<String>,
}

/// 报价行响应。
#[derive(Debug, Serialize)]
pub struct QuoteLineBody {
    pub sku_unit_id: i64,
    pub qty: i64,
    pub base_qty: i64,
    pub unit_price_cent: i64,
    pub price_source: String,
    pub coupon_allowed: bool,
    pub line_amount_cent: i64,
    pub discount_share_cent: i64,
}

/// 报价响应（契约 `Quote`）。
#[derive(Debug, Serialize)]
pub struct QuoteResponse {
    pub quote_id: i64,
    pub quote_version: String,
    pub warehouse_id: i64,
    pub address_id: Option<i64>,
    pub expected_slot: Option<String>,
    pub items: Vec<QuoteLineBody>,
    pub goods_amount_cent: i64,
    pub discount_cent: i64,
    pub payable_cent: i64,
    /// 逐张券抵扣（M2-05A 多券）；无券为空数组。
    pub coupons: Vec<QuoteCouponBody>,
    pub payment_methods: Vec<String>,
    pub min_order_gap_cent: i64,
    pub expires_at: DateTime<Utc>,
}

/// `POST /api/v1/quotes`
pub async fn create(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    ActingCustomer(acting): ActingCustomer,
    Json(body): Json<QuoteRequestBody>,
) -> Result<Json<QuoteResponse>, ApiError> {
    let request = CreateQuoteRequest {
        warehouse_id: WarehouseId::new(body.warehouse_id),
        address_id: body.address_id,
        expected_slot: body.expected_slot,
        coupon_instance_ids: body.coupon_instance_ids,
        items: body
            .items
            .into_iter()
            .map(|item| b2b_modules::PriceQueryLine {
                sku_unit_id: SkuUnitId::new(item.sku_unit_id),
                qty: item.qty,
            })
            .collect(),
    };

    let quote = state
        .quote_workflow()
        .create(session.as_ref(), acting, &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(quote_response(quote)))
}

/// `GET /api/v1/quotes/{quote_id}`
pub async fn get(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    ActingCustomer(acting): ActingCustomer,
    Path(quote_id): Path<i64>,
) -> Result<Json<QuoteResponse>, ApiError> {
    let quote = state
        .quote_workflow()
        .get(session.as_ref(), acting, QuoteId::new(quote_id))
        .await
        .map_err(ApiError)?;
    Ok(Json(quote_response(quote)))
}

fn quote_response(quote: QuoteView) -> QuoteResponse {
    let min_order_gap_cent = (quote.min_order_cent - quote.payable_cent).max(0);
    QuoteResponse {
        quote_id: quote.quote_id,
        quote_version: quote.version_hash,
        warehouse_id: quote.warehouse_id.get(),
        address_id: quote.address_id,
        expected_slot: quote.expected_slot,
        items: quote
            .lines
            .into_iter()
            .map(|line| QuoteLineBody {
                sku_unit_id: line.sku_unit_id.get(),
                qty: line.qty,
                base_qty: line.base_qty,
                unit_price_cent: line.unit_price_cent,
                price_source: line.price_source,
                coupon_allowed: line.coupon_allowed,
                line_amount_cent: line.line_amount_cent,
                discount_share_cent: line.discount_share_cent,
            })
            .collect(),
        goods_amount_cent: quote.goods_amount_cent,
        discount_cent: quote.discount_cent,
        payable_cent: quote.payable_cent,
        coupons: quote
            .coupons
            .into_iter()
            .map(|coupon| QuoteCouponBody {
                coupon_instance_id: coupon.coupon_instance_id,
                coupon_id: coupon.coupon_id,
                name: coupon.name,
                face_cent: coupon.face_cent,
                discount_cent: coupon.discount_cent,
                sort_no: coupon.sort_no,
                unavailable_reason: None,
            })
            .collect(),
        payment_methods: quote.payment_methods,
        min_order_gap_cent,
        expires_at: quote.expires_at,
    }
}
