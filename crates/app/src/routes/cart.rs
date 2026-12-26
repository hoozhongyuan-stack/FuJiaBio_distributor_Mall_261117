//! 购物车路由（M2-02）：读取、加购合并、改量/换单位、删除。
//!
//! 归属与价格全部由用例层决定，处理函数只做形状转换：
//! 客户端传 `item_id` 与数量/单位，服务端按「本人账号 + 代客客户」定位购物车，
//! 不信任客户端给的归属信息（代客隔离见 PRD §4.3）。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use b2b_core::{CustomerId, SkuUnitId};
use b2b_workflows::CartView;
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::routes::extract::{ActingCustomer, AuthedSession};
use crate::state::AppState;

/// 购物车行响应。
#[derive(Debug, Serialize)]
pub struct CartItemBody {
    pub item_id: i64,
    pub sku_unit_id: i64,
    pub product_name: String,
    pub spec_text: String,
    pub unit_name: String,
    /// 商品封面键（B-13；无图为 null，前端按公开文件路径拼图）。
    pub cover_key: Option<String>,
    pub factor_to_base: i64,
    pub qty: i64,
    pub unit_price_cent: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_source: Option<&'static str>,
    pub line_amount_cent: Option<i64>,
    pub min_order_met: bool,
    /// 下架/停售原因；非空时不可结算（契约 `invalid_reason`）。
    pub invalid_reason: Option<String>,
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

/// 加购请求。
#[derive(Debug, Deserialize)]
pub struct AddItemBody {
    pub sku_unit_id: i64,
    pub qty: i64,
}

/// 改量/换单位请求：两个字段至少给一个。
#[derive(Debug, Deserialize)]
pub struct UpdateItemBody {
    pub qty: Option<i64>,
    pub sku_unit_id: Option<i64>,
}

/// `GET /api/v1/cart`
pub async fn cart(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
) -> Result<Json<CartResponse>, ApiError> {
    let cart = state
        .cart_workflow()
        .view(&view, acting)
        .await
        .map_err(ApiError)?;
    Ok(Json(cart_response(cart)))
}

/// `POST /api/v1/cart/items`（同规格同单位合并）
pub async fn add_item(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Json(body): Json<AddItemBody>,
) -> Result<Json<CartResponse>, ApiError> {
    let cart = state
        .cart_workflow()
        .add(&view, acting, SkuUnitId::new(body.sku_unit_id), body.qty)
        .await
        .map_err(ApiError)?;
    Ok(Json(cart_response(cart)))
}

/// `PATCH /api/v1/cart/items/{item_id}`
pub async fn update_item(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(item_id): Path<i64>,
    Json(body): Json<UpdateItemBody>,
) -> Result<Json<CartResponse>, ApiError> {
    let cart = state
        .cart_workflow()
        .update(
            &view,
            acting,
            item_id,
            body.qty,
            body.sku_unit_id.map(SkuUnitId::new),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(cart_response(cart)))
}

/// `DELETE /api/v1/cart/items/{item_id}`（幂等：删不到也返回 204）
pub async fn remove_item(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(item_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .cart_workflow()
        .remove(&view, acting, item_id)
        .await
        .map_err(ApiError)?;
    Ok(StatusCode::NO_CONTENT)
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
                cover_key: item.cover_key,
                factor_to_base: item.factor_to_base,
                qty: item.qty,
                unit_price_cent: item.price_cent,
                price_source: item.price_source,
                line_amount_cent: item.line_amount_cent,
                min_order_met: item.qty >= item.min_order_qty,
                invalid_reason: item.invalid_reason,
            })
            .collect(),
        goods_amount_cent: cart.goods_amount_cent,
    }
}
