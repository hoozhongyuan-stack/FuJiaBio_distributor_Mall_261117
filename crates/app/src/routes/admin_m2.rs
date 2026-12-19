//! 后台订单路由（M2-07/M2-10）：列表与 COD 超期提醒清单。
//!
//! 授权与数据范围同时校验（AGENTS.md R12）：`order.view` 授权项 + 后台注入的四维范围；
//! 前端传入的 `salesperson_id` 只作筛选条件，不放宽范围。
//! `cod_overdue=true` 即 U27 的「第 8 天提醒清单」。

use axum::Json;
use axum::extract::{Query, State};
use b2b_workflows::AdminOrderListRequest;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::error::ApiError;
use crate::routes::admin::{customer_target, require_permission};
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 后台订单列表查询（契约 `GET /admin/orders`）。
#[derive(Debug, Deserialize)]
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
    Query(query): Query<AdminOrderQuery>,
) -> Result<Json<Value>, ApiError> {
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
