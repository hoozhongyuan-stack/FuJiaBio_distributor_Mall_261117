//! 后台订单路由（M2-07/M2-10）：列表与 COD 超期提醒清单。
//!
//! 授权与数据范围同时校验（AGENTS.md R12）：`order.view` 授权项 + 后台注入的四维范围；
//! 前端传入的 `salesperson_id` 只作筛选条件，不放宽范围。
//! `cod_overdue=true` 即 U27 的「第 8 天提醒清单」。

use axum::Json;
use axum::extract::{RawQuery, State};
use b2b_core::{AppError, FieldError};
use b2b_workflows::AdminOrderListRequest;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::admin::{customer_target, require_permission};
use crate::routes::extract::AuthedSession;
use crate::routes::orders::{decode_query_component, parse_query_i64};
use crate::state::AppState;

/// 后台订单列表查询（契约 `GET /admin/orders`）。
#[derive(Debug, Default)]
pub struct AdminOrderQuery {
    pub order_no: Option<String>,
    pub placed_from: Option<DateTime<Utc>>,
    pub placed_to: Option<DateTime<Utc>>,
    pub company: Option<String>,
    pub phone: Option<String>,
    pub salesperson_id: Option<i64>,
    pub warehouse_id: Option<i64>,
    pub payment_method: Option<String>,
    pub status: Option<String>,
    /// 打印轴筛选（M3-13 待打印队列）。
    pub print_status: Option<String>,
    pub cod_overdue: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// `GET /api/v1/admin/orders`
pub async fn list_orders(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    RawQuery(raw_query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = parse_admin_order_query(raw_query.as_deref())?;
    // 业务入口必须显式声明数据范围（客户归属维度），不能全放行。
    require_permission(&state, &view, "order.view", &customer_target(&view)).await?;

    let request = AdminOrderListRequest {
        order_no: query.order_no,
        placed_from: query.placed_from,
        placed_to: query.placed_to,
        company: query.company,
        phone: query.phone,
        salesperson_id: query.salesperson_id,
        warehouse_id: query.warehouse_id,
        payment_method: query.payment_method,
        status: query.status,
        print_status: query.print_status,
        cod_overdue: query.cod_overdue.unwrap_or(false),
        page: query.page.unwrap_or(1),
        page_size: query.page_size.unwrap_or(20),
    };

    let body = state
        .order_workflow()
        .admin_list(Some(&view), &request)
        .await
        .map_err(ApiError)?;
    Ok(Json(body))
}

/// 手工解析后台订单列表查询参数：重复键与非整数 `page/page_size` 统一返回 JSON 422，
/// 与 `GET /orders` 同口径（不走 axum 默认 400 纯文本）；越界仍由工作流夹紧为 200。
fn parse_admin_order_query(raw: Option<&str>) -> Result<AdminOrderQuery, ApiError> {
    let mut query = AdminOrderQuery::default();
    let Some(raw) = raw else {
        return Ok(query);
    };
    let mut seen = std::collections::BTreeSet::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode_query_component(raw_key);
        let value = decode_query_component(raw_value);
        let known = matches!(
            key.as_str(),
            "order_no"
                | "placed_from"
                | "placed_to"
                | "company"
                | "phone"
                | "salesperson_id"
                | "warehouse_id"
                | "payment_method"
                | "status"
                | "print_status"
                | "cod_overdue"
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
            "order_no" => query.order_no = Some(value),
            "placed_from" => query.placed_from = Some(parse_datetime(&value, "placed_from")?),
            "placed_to" => query.placed_to = Some(parse_datetime(&value, "placed_to")?),
            "company" => query.company = Some(value),
            "phone" => query.phone = Some(value),
            "salesperson_id" => {
                query.salesperson_id = Some(parse_query_i64(&value, "salesperson_id")?)
            }
            "warehouse_id" => query.warehouse_id = Some(parse_query_i64(&value, "warehouse_id")?),
            "payment_method" => query.payment_method = Some(value),
            "status" => query.status = Some(value),
            "print_status" => query.print_status = Some(value),
            "cod_overdue" => {
                query.cod_overdue = Some(match value.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(ApiError(AppError::Validation(vec![FieldError::new(
                            "cod_overdue",
                            "查询参数必须为 true/false",
                        )])));
                    }
                });
            }
            "page" => query.page = Some(parse_query_i64(&value, "page")?),
            "page_size" => query.page_size = Some(parse_query_i64(&value, "page_size")?),
            _ => {}
        }
    }
    Ok(query)
}

fn parse_datetime(value: &str, field: &str) -> Result<DateTime<Utc>, ApiError> {
    value.parse::<DateTime<Utc>>().map_err(|_| {
        ApiError(AppError::Validation(vec![FieldError::new(
            field,
            "查询参数必须为 RFC3339 时间",
        )]))
    })
}
