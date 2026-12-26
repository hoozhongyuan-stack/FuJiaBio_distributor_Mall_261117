//! 订单路由（M2-06 提交 / M2-07 查询与取消）。
//!
//! 幂等三层（契约 `/orders`）：请求级 `Idempotency-Key`（**必填**）+ `orders.quote_id` 唯一
//! + 库存条件更新。同键同参重放首次响应（200），同键不同参 409 `IDEMPOTENCY_KEY_REUSED`。
//!
//! 提交与取消只做编排：价格、券、库存、单号全部由用例层经门面完成，HTTP 层不出现表名与 SQL。

use axum::Json;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use b2b_core::{AppError, CustomerId, FieldError, QuoteId};
use b2b_modules::{AccessEntry, CustomerScope, IdentityKind, SalespersonScope};
use b2b_workflows::{
    CancelOrderRequest, CancellationItemInput, CreateCancellationRequest, OrderListRequest,
    SubmitOrderRequest, WithdrawCancellationRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{customer_target, deny_customer_scope, require_permission_with_entry};
use crate::routes::customer::require_customer_profile;
use crate::routes::extract::{ActingCustomer, AuthedSession};
use crate::routes::platform::parse_idempotency_key;
use crate::state::AppState;

/// 提交订单请求体（契约 `/orders` POST）。
#[derive(Debug, Deserialize)]
pub struct SubmitOrderBody {
    pub quote_id: i64,
    pub payment_method: String,
    pub quote_version: Option<String>,
    pub remark: Option<String>,
    pub expected_slot: Option<String>,
}

/// 客户侧订单列表查询（契约 `GET /orders`）。
#[derive(Debug, Deserialize)]
pub struct OrderListQuery {
    pub customer_status: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub keyword: Option<String>,
    /// 按客户筛选（B-15）：业务员/员工查归属客户订单；客户身份只可填本人。
    /// 以字符串接收后手工解析，保证非法值返回统一 JSON 422 信封（不是 axum 默认 400 文本）。
    pub customer_id: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 取消订单请求体（契约 `POST /orders/{order_no}/cancel`）。
#[derive(Debug, Deserialize)]
pub struct CancelOrderBody {
    pub reason: String,
}

/// 出库后取消请求体（契约 `POST /orders/{order_no}/cancellations`）。
#[derive(Debug, Deserialize)]
pub struct CreateCancellationBody {
    pub reason: String,
    /// 契约要求必填：缺失与空数组都交给用例层按 422 `VALIDATION_FAILED` 拒绝。
    pub items: Option<Vec<CancellationItemBody>>,
    pub collected_handling: Option<String>,
}

/// 取消单应退明细（销售单位）。
#[derive(Debug, Deserialize)]
pub struct CancellationItemBody {
    pub order_item_id: i64,
    pub qty: i64,
}

/// `POST /api/v1/orders`
pub async fn create(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    headers: HeaderMap,
    Json(body): Json<SubmitOrderBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    // 契约把 Idempotency-Key 标为 required：缺失按 422 明确拒绝，不偷偷当首次请求。
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "提交订单必须携带 Idempotency-Key",
        )]))
    })?;

    let request = SubmitOrderRequest {
        quote_id: QuoteId::new(body.quote_id),
        payment_method: body.payment_method,
        quote_version: body.quote_version,
        remark: body.remark,
        expected_slot: body.expected_slot,
        idempotency_key,
    };

    let result = state
        .submit_order_workflow()
        .execute(Some(&view), acting, &request)
        .await
        .map_err(ApiError)?;

    // 首次创建 201；幂等重放 200（响应体是首次那次的，不再执行任何写入）。
    let status = if result.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/orders`（客户侧 5 态列表；员工/业务员按客户范围查询）
pub async fn list(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    RawQuery(raw_query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = parse_order_list_query(raw_query.as_deref())?;
    let parsed_customer_id = parse_customer_id(query.customer_id.as_deref())?;
    // 只有登录身份是 Customer 才走客户本人分支；员工/业务员（无论是否带代客头）一律走员工分支：
    // `order.view` 预检 + 四维范围 + 不存在/越范围统一 404 并写 `access.denied`。
    let effective_customer_id = if view.session.identity_kind == IdentityKind::Customer {
        parsed_customer_id
    } else {
        require_permission_with_entry(
            &state,
            &view,
            "order.view",
            &customer_target(&view),
            AccessEntry::List,
        )
        .await?;
        let acting_id = acting.map(CustomerId::get);
        let target = match (parsed_customer_id, acting_id) {
            (Some(from_query), Some(from_acting)) if from_query != from_acting => {
                return Err(ApiError(AppError::Validation(vec![FieldError::new(
                    "customer_id",
                    "customer_id 与 X-Acting-Customer-Id 不一致",
                )])));
            }
            (Some(from_query), _) => Some(from_query),
            (None, Some(from_acting)) => Some(from_acting),
            (None, None) => None,
        };
        if let Some(cid) = target {
            if cid <= 0 {
                return Err(ApiError(AppError::Validation(vec![FieldError::new(
                    "customer_id",
                    "customer_id 必须为正整数",
                )])));
            }
            let profile = state
                .customer_admin_workflow()
                .profile(CustomerId::new(cid))
                .await
                .map_err(ApiError)?;
            let Some(profile) = profile else {
                return Err(deny_customer_scope(&state, &view, "order.view", cid).await);
            };
            let data = &view.group.data;
            let empty_warehouses = matches!(data.visible_warehouses(), Some(ids) if ids.is_empty());
            let owner_restricted = data.customer_scope == CustomerScope::Own
                || data.salesperson_scope != SalespersonScope::All;
            if empty_warehouses
                || (owner_restricted && profile.salesperson_id != Some(view.session.identity_id))
            {
                return Err(deny_customer_scope(&state, &view, "order.view", cid).await);
            }
        }
        target
    };
    let request = OrderListRequest {
        customer_status: query.customer_status,
        date_from: query.date_from,
        date_to: query.date_to,
        keyword: query.keyword,
        customer_id: effective_customer_id,
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };
    let body = state
        .order_workflow()
        .list(Some(&view), acting, &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// 常购清单查询参数（契约 `GET /customers/me/frequent-products`）。
#[derive(Debug, Deserialize)]
pub struct FrequentProductsQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// `GET /api/v1/customers/me/frequent-products`（V2-B-05：仅客户本人历史订单聚合）
pub async fn frequent_products(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<FrequentProductsQuery>,
) -> Result<Json<Value>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let (page, normalized_size) = b2b_core::pagination::normalize_page(
        query.page.unwrap_or(1),
        query.page_size.unwrap_or(20),
    );
    let page_size = normalized_size.min(50);
    let body = state
        .order_workflow()
        .frequent_products(Some(&view), customer_id, page, page_size)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `GET /api/v1/orders/{order_no}`（客户本人或后台 `order.view` + 数据范围）
pub async fn detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(order_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .order_workflow()
        .detail(Some(&view), acting, &order_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/orders/{order_no}/cancel`（未支付取消，O5）
pub async fn cancel(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    ActingCustomer(acting): ActingCustomer,
    Path(order_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CancelOrderBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "取消订单必须携带 Idempotency-Key",
        )]))
    })?;
    let request_id = request_id::current();
    let request = CancelOrderRequest {
        order_no,
        reason: body.reason,
        idempotency_key,
    };
    let result = state
        .order_workflow()
        .cancel(Some(&view), acting, &request, request_id.as_deref())
        .await
        .map_err(ApiError)?;

    // 契约：取消成功统一 200（幂等重放也是 200，响应体为首次那次）。
    Ok((StatusCode::OK, Json(result.response)))
}

/// 手工解析订单列表查询参数：重复键、非法整数统一返回 JSON 422 信封（不走 axum 默认 400 纯文本）。
fn parse_order_list_query(raw: Option<&str>) -> Result<OrderListQuery, ApiError> {
    let mut query = OrderListQuery {
        customer_status: None,
        date_from: None,
        date_to: None,
        keyword: None,
        customer_id: None,
        page: None,
        page_size: None,
    };
    let mut seen = std::collections::BTreeSet::new();
    let Some(raw) = raw else {
        return Ok(query);
    };
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode_query_component(raw_key);
        let value = decode_query_component(raw_value);
        let known = matches!(
            key.as_str(),
            "customer_status"
                | "date_from"
                | "date_to"
                | "keyword"
                | "customer_id"
                | "page"
                | "page_size"
        );
        if !known {
            continue;
        }
        if !seen.insert(key.clone()) {
            return Err(ApiError(AppError::Validation(vec![FieldError::new(
                key,
                "查询参数不得重复",
            )])));
        }
        match key.as_str() {
            "customer_status" => query.customer_status = Some(value),
            "date_from" => query.date_from = Some(value),
            "date_to" => query.date_to = Some(value),
            "keyword" => query.keyword = Some(value),
            "customer_id" => query.customer_id = Some(value),
            "page" => query.page = Some(parse_query_i64(&value, "page")?),
            "page_size" => query.page_size = Some(parse_query_i64(&value, "page_size")?),
            _ => {}
        }
    }
    Ok(query)
}

pub(crate) fn parse_query_i64(value: &str, field: &str) -> Result<i64, ApiError> {
    value.parse::<i64>().map_err(|_| {
        ApiError(AppError::Validation(vec![FieldError::new(
            field,
            "查询参数必须为整数",
        )]))
    })
}

pub(crate) fn decode_query_component(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let high = hex_value(bytes[index + 1]);
                let low = hex_value(bytes[index + 2]);
                match (high, low) {
                    (Some(high), Some(low)) => {
                        out.push((high << 4) | low);
                        index += 3;
                    }
                    _ => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 解析 `customer_id` 查询参数：严格 `^[0-9]+$`（空串/前后空白/`+12`/非正整数均 422 JSON 信封）。
fn parse_customer_id(raw: Option<&str>) -> Result<Option<i64>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ApiError(AppError::Validation(vec![FieldError::new(
            "customer_id",
            "customer_id 必须为正整数",
        )])));
    }
    let parsed = raw.parse::<i64>().map_err(|_| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "customer_id",
            "customer_id 必须为正整数",
        )]))
    })?;
    if parsed <= 0 {
        return Err(ApiError(AppError::Validation(vec![FieldError::new(
            "customer_id",
            "customer_id 必须为正整数",
        )])));
    }
    Ok(Some(parsed))
}

/// `POST /api/v1/orders/{order_no}/cancellations`（出库后取消，M3-09）
pub async fn create_cancellation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(order_no): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CreateCancellationBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "出库后取消必须携带 Idempotency-Key",
        )]))
    })?;
    let request = CreateCancellationRequest {
        order_no,
        reason: body.reason,
        items: body
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| CancellationItemInput {
                order_item_id: item.order_item_id,
                qty: item.qty,
            })
            .collect(),
        collected_handling: body.collected_handling,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .cancellation_workflow()
        .create(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    // 首次创建 201；同键重放 200（返回同一取消单）。
    let status = if result.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(result.response)))
}

/// `GET /api/v1/cancellations/{cancel_no}`（取消单与入库单进度）
pub async fn get_cancellation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(cancel_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let body = state
        .cancellation_workflow()
        .get(Some(&view), &cancel_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// `POST /api/v1/cancellations/{cancel_no}/withdraw`（撤销取消，M3-09）
pub async fn withdraw_cancellation(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(cancel_no): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let idempotency_key = parse_idempotency_key(&headers)?.ok_or_else(|| {
        ApiError(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "撤销取消必须携带 Idempotency-Key",
        )]))
    })?;
    let request = WithdrawCancellationRequest {
        cancel_no,
        idempotency_key,
        request_id: request_id::current(),
    };
    let result = state
        .cancellation_workflow()
        .withdraw(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(result.response))
}
