//! M1 后台路由：客户与定价、目录维护、期初导入、库存核对。
//!
//! 每个入口先做独立授权项判定（PRD §14.2：不能只靠前端隐藏按钮）：
//! `customer.view` / `customer.approve` / `customer.edit` / `price.view` / `price.edit`
//! / `catalog.edit` / `import.execute`。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use b2b_core::{
    AppError, BulkPriceMode, CategoryId, CustomerId, CustomerLevelId, IdentityId, ProductId,
    SkuUnitId,
};
use b2b_modules::{
    AccessTarget, CustomerFilter, CustomerLevel, CustomerLevelInput, CustomerProfile,
    CustomerProfileUpdate, CustomerScope, CustomerStatus, ImportKind, PaymentMethodSet,
    ProductFilter, ProductInput, ProductStatus, ProductUpdateInput, ReviewDecision, SkuInput,
    SkuUnitInput, SkuUnitUpdateInput, SkuUpdateInput,
};
use b2b_workflows::{AuditActor, category_json, product_json};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::request_id;
use crate::routes::admin::{
    customer_target, deny_customer_policy, deny_customer_scope, require_permission,
};
use crate::routes::extract::AuthedSession;
use crate::state::AppState;

/// 客户列表查询。
#[derive(Debug, Deserialize)]
pub struct CustomerListQuery {
    pub status: Option<String>,
    pub level_id: Option<i64>,
    pub salesperson_id: Option<i64>,
    pub unassigned: Option<bool>,
    pub keyword: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 审核请求。
#[derive(Debug, Deserialize)]
pub struct ReviewBody {
    pub decision: String,
    pub level_id: Option<i64>,
    #[serde(default)]
    pub payment_methods: Vec<String>,
    pub salesperson_id: Option<i64>,
    pub reject_reason: Option<String>,
}

/// 交接请求。
#[derive(Debug, Deserialize)]
pub struct TransferBody {
    pub to_salesperson_id: i64,
    #[serde(default)]
    pub reason: String,
}

/// 批量支付方式请求。
#[derive(Debug, Deserialize)]
pub struct PaymentMethodsBody {
    pub customer_ids: Vec<i64>,
    #[serde(default)]
    pub payment_methods: Vec<String>,
}

/// 等级维护请求。
#[derive(Debug, Deserialize)]
pub struct LevelBody {
    pub level_id: Option<i64>,
    pub name: String,
    pub discount_bps: i32,
    #[serde(default)]
    pub sort_no: i32,
    #[serde(default = "default_true")]
    pub active: bool,
}

/// 客户基础资料编辑请求。
#[derive(Debug, Deserialize)]
pub struct CustomerUpdateBody {
    pub company_name: String,
    #[serde(default)]
    pub store_short_name: String,
    #[serde(default)]
    pub group_name: String,
    pub contact_name: String,
    pub phone: String,
}

/// 客户启停请求。
#[derive(Debug, Deserialize)]
pub struct CustomerStatusBody {
    pub status: String,
}

/// 客户等级调整请求。
#[derive(Debug, Deserialize)]
pub struct CustomerLevelBody {
    pub level_id: i64,
}

fn default_true() -> bool {
    true
}

/// 客户专属价维护请求。
#[derive(Debug, Deserialize)]
pub struct CustomerPriceBody {
    pub sku_unit_id: i64,
    pub amount_cent: i64,
    #[serde(default = "default_true")]
    pub coupon_allowed: bool,
}

/// 批量改价请求。
#[derive(Debug, Deserialize)]
pub struct BulkPriceBody {
    pub mode: String,
    /// discount 模式为折数 bps（900 = 9 折）；decrease/fixed 为分。
    pub value: i64,
    #[serde(default)]
    pub include_existing: bool,
}

/// 分类创建/编辑请求（PUT 未传 `sort_no` / `hidden` 时保持原值）。
#[derive(Debug, Deserialize)]
pub struct CategoryBody {
    pub name: String,
    pub parent_id: Option<i64>,
    pub icon_key: Option<String>,
    pub sort_no: Option<i32>,
    pub hidden: Option<bool>,
}

/// 商品列表查询（后台）。
#[derive(Debug, Deserialize)]
pub struct AdminProductListQuery {
    pub category_id: Option<i64>,
    pub keyword: Option<String>,
    pub status: Option<String>,
    pub only_on_sale: Option<bool>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// 商品编辑请求（未提供的可选字段保持原值）。
#[derive(Debug, Deserialize)]
pub struct ProductUpdateBody {
    pub code: Option<String>,
    pub name: String,
    pub category_id: i64,
    pub status: Option<String>,
    pub detail_html: Option<String>,
    pub image_keys: Option<Vec<String>>,
    pub skus: Option<Vec<SkuUpdateBody>>,
}

/// 规格编辑请求。
#[derive(Debug, Deserialize)]
pub struct SkuUpdateBody {
    pub sku_id: Option<i64>,
    pub code: Option<String>,
    #[serde(default)]
    pub spec_text: String,
    pub base_unit: String,
    pub weight_kg: Option<f64>,
    pub units: Vec<UnitUpdateBody>,
}

/// 单位编辑请求。
#[derive(Debug, Deserialize)]
pub struct UnitUpdateBody {
    pub sku_unit_id: Option<i64>,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    #[serde(default = "default_qty")]
    pub min_order_qty: i64,
    #[serde(default = "default_true")]
    pub sellable: bool,
    #[serde(default)]
    pub level_prices: Vec<LevelPriceBody>,
}

/// 批量上下架请求。
#[derive(Debug, Deserialize)]
pub struct BatchProductStatusBody {
    pub items: Vec<BatchProductStatusItem>,
}

/// 批量上下架单条。
#[derive(Debug, Deserialize)]
pub struct BatchProductStatusItem {
    pub product_id: i64,
    pub status: String,
}

/// 商品创建请求。
#[derive(Debug, Deserialize)]
pub struct ProductBody {
    pub code: Option<String>,
    pub name: String,
    pub category_id: i64,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub detail_html: String,
    #[serde(default)]
    pub image_keys: Vec<String>,
    #[serde(default)]
    pub skus: Vec<SkuBody>,
}

fn default_status() -> String {
    "draft".to_owned()
}

/// 规格请求。
#[derive(Debug, Deserialize)]
pub struct SkuBody {
    pub code: Option<String>,
    #[serde(default)]
    pub spec_text: String,
    pub base_unit: String,
    pub weight_kg: Option<f64>,
    pub units: Vec<UnitBody>,
    #[serde(default)]
    pub level_prices: Vec<LevelPriceBody>,
}

/// 单位请求。
#[derive(Debug, Deserialize)]
pub struct UnitBody {
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    #[serde(default = "default_qty")]
    pub min_order_qty: i64,
    #[serde(default = "default_true")]
    pub sellable: bool,
}

fn default_qty() -> i64 {
    1
}

/// 等级价请求。
#[derive(Debug, Deserialize)]
pub struct LevelPriceBody {
    pub level_id: i64,
    pub amount_cent: Option<i64>,
    #[serde(default = "default_true")]
    pub coupon_allowed: bool,
}

/// 商品状态请求。
#[derive(Debug, Deserialize)]
pub struct ProductStatusBody {
    pub status: String,
}

/// 等级价维护请求。
#[derive(Debug, Deserialize)]
pub struct LevelPriceSetBody {
    pub amount_cent: Option<i64>,
    #[serde(default = "default_true")]
    pub coupon_allowed: bool,
}

/// 导入请求。
#[derive(Debug, Deserialize)]
pub struct ImportBody {
    pub kind: String,
    pub rows: Vec<Value>,
}

/// 库存查询。
#[derive(Debug, Deserialize)]
pub struct StockQuery {
    pub sku_code: String,
}

/// `GET /api/v1/admin/customer-levels`
pub async fn list_levels(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.view", &AccessTarget::scoped_rows()).await?;
    let active_only = query
        .get("active_only")
        .is_some_and(|raw| raw == "true" || raw == "1");
    let levels = state
        .customer_admin_workflow()
        .levels(active_only)
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": levels.iter().map(level_json).collect::<Vec<_>>()
    })))
}

/// `POST /api/v1/admin/customer-levels`
pub async fn upsert_level(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<LevelBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.edit", &AccessTarget::scoped_rows()).await?;
    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let level = state
        .customer_admin_workflow()
        .upsert_level(
            body.level_id.map(CustomerLevelId::new),
            &CustomerLevelInput {
                name: body.name,
                discount_bps: body.discount_bps,
                sort_no: body.sort_no,
                active: body.active,
            },
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(level_json(&level)))
}

/// `GET /api/v1/admin/customers`
pub async fn list_customers(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<CustomerListQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.view", &customer_target(&view)).await?;

    let status = match query.status.as_deref() {
        None => None,
        Some(raw) => Some(CustomerStatus::from_literal(raw).ok_or_else(|| {
            ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
                "status",
                "未知客户状态",
            )]))
        })?),
    };

    // 数据范围：本人客户时强制只看自己名下（不信任前端传的 salesperson_id）。
    let salesperson_id = match view.group.data.customer_scope {
        CustomerScope::Own => Some(view.session.identity_id),
        CustomerScope::All => query.salesperson_id.map(IdentityId::new),
    };

    let filter = CustomerFilter {
        status,
        level_id: query.level_id.map(CustomerLevelId::new),
        salesperson_id,
        unassigned_only: query.unassigned.unwrap_or(false),
        keyword: query.keyword,
        page: query.page.unwrap_or(1).clamp(1, MAX_CUSTOMER_PAGE),
        page_size: query.page_size.unwrap_or(20).clamp(1, 100),
    };

    let (items, total) = state
        .customer_admin_workflow()
        .list(&filter)
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "items": items.iter().map(customer_json).collect::<Vec<_>>(),
        "page": {
            "page": filter.page,
            "page_size": filter.page_size,
            "total": total,
        }
    })))
}

/// `GET /api/v1/admin/customers/{customer_id}`
pub async fn customer_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.view", &customer_target(&view)).await?;
    let detail = state
        .customer_admin_workflow()
        .detail(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    let (profile, addresses, changes) = detail;
    ensure_customer_in_scope(&state, &view, "customer.view", &profile).await?;
    let mut body = customer_json(&profile);
    body["addresses"] = json!(
        addresses
            .iter()
            .map(|address| json!({
                "address_id": address.address_id,
                "receiver": address.receiver,
                "phone": address.phone,
                "province": address.province,
                "city": address.city,
                "district": address.district,
                "detail": address.detail,
                "area_id": address.area_id,
                "is_default": address.is_default,
            }))
            .collect::<Vec<_>>()
    );
    body["ownership_changes"] = json!(
        changes
            .iter()
            .map(|change| json!({
                "from_salesperson_id": change.from_salesperson_id.map(IdentityId::get),
                "to_salesperson_id": change.to_salesperson_id.get(),
                "reason": change.reason,
                "created_at": change.created_at.to_rfc3339(),
            }))
            .collect::<Vec<_>>()
    );
    Ok(Json(body))
}

/// `PUT /api/v1/admin/customers/{customer_id}`
pub async fn update_customer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<CustomerUpdateBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.edit", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(&state, &view, "customer.edit", &existing).await?;

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let profile = state
        .customer_admin_workflow()
        .update_profile(
            CustomerId::new(customer_id),
            &CustomerProfileUpdate {
                company_name: body.company_name,
                store_short_name: body.store_short_name,
                group_name: body.group_name,
                contact_name: body.contact_name,
                phone: body.phone,
            },
            &actor,
            Some(request_id.as_str()),
            scope_owner(&view),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(customer_json(&profile)))
}

/// `POST /api/v1/admin/customers/{customer_id}/status`
pub async fn set_customer_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<CustomerStatusBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.edit", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(&state, &view, "customer.edit", &existing).await?;

    let target = match body.status.as_str() {
        "approved" => CustomerStatus::Approved,
        "disabled" => CustomerStatus::Disabled,
        _ => {
            return Err(ApiError(AppError::Validation(vec![
                b2b_core::FieldError::new("status", "只支持 approved / disabled"),
            ])));
        }
    };
    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let profile = state
        .customer_admin_workflow()
        .set_status(
            CustomerId::new(customer_id),
            target,
            &actor,
            Some(request_id.as_str()),
            scope_owner(&view),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(customer_json(&profile)))
}

/// `PUT /api/v1/admin/customers/{customer_id}/level`
pub async fn set_customer_level(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<CustomerLevelBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.edit", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(&state, &view, "customer.edit", &existing).await?;

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let profile = state
        .customer_admin_workflow()
        .assign_level(
            CustomerId::new(customer_id),
            CustomerLevelId::new(body.level_id),
            &actor,
            Some(request_id.as_str()),
            scope_owner(&view),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(customer_json(&profile)))
}

/// `POST /api/v1/admin/customers/{customer_id}/review`
pub async fn review_customer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<ReviewBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.approve", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_review_in_scope(&state, &view, &existing).await?;

    let decision = match body.decision.as_str() {
        "approve" => {
            let requested_salesperson = body.salesperson_id.map(IdentityId::new);
            let salesperson_id = match view.group.data.customer_scope {
                CustomerScope::Own => match requested_salesperson {
                    Some(target) if target.get() != view.session.identity_id.get() => {
                        return Err(deny_customer_policy(
                            &state,
                            &view,
                            "customer.approve",
                            customer_id,
                        )
                        .await);
                    }
                    _ => Some(view.session.identity_id),
                },
                CustomerScope::All => requested_salesperson,
            };
            ReviewDecision::Approve {
                level_id: CustomerLevelId::new(body.level_id.ok_or_else(|| {
                    ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
                        "level_id",
                        "审核通过必须指定客户等级",
                    )]))
                })?),
                payment: parse_payment(&body.payment_methods)?,
                salesperson_id,
            }
        }
        "reject" => ReviewDecision::Reject {
            reason: body.reject_reason.unwrap_or_default(),
        },
        _ => {
            return Err(ApiError(AppError::Validation(vec![
                b2b_core::FieldError::new("decision", "只支持 approve / reject"),
            ])));
        }
    };

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let outcome = state
        .customer_admin_workflow()
        .review(
            CustomerId::new(customer_id),
            &decision,
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "customer_id": outcome.customer_id.get(),
        "status": outcome.status.as_str(),
        "ownership_changed": outcome.ownership_changed,
        "before_status": outcome.before.status.as_str(),
        "reviewed_by": outcome.reviewed_by.map(b2b_core::UserId::get),
        "reviewed_by_name": outcome.reviewed_by_name,
        "reviewed_at": outcome.reviewed_at.map(|at| at.to_rfc3339()),
    })))
}

/// `POST /api/v1/admin/customers/{customer_id}/transfer`
pub async fn transfer_customer(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<TransferBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.edit", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(&state, &view, "customer.edit", &existing).await?;
    if view.group.data.customer_scope == CustomerScope::Own
        && body.to_salesperson_id != view.session.identity_id.get()
    {
        return Err(deny_customer_policy(&state, &view, "customer.edit", customer_id).await);
    }

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let profile = state
        .customer_admin_workflow()
        .transfer(
            CustomerId::new(customer_id),
            IdentityId::new(body.to_salesperson_id),
            &body.reason,
            &actor,
            Some(request_id.as_str()),
            scope_owner(&view),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "customer_id": profile.customer_id.get(),
        "salesperson_id": profile.salesperson_id.map(IdentityId::get),
    })))
}

/// `GET /api/v1/admin/customers/{customer_id}/ownership-changes`
pub async fn ownership_changes(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.view", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(&state, &view, "customer.view", &existing).await?;
    let changes = state
        .customer_admin_workflow()
        .ownership_changes(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": changes.iter().map(|change| json!({
            "from_salesperson_id": change.from_salesperson_id.map(IdentityId::get),
            "to_salesperson_id": change.to_salesperson_id.get(),
            "reason": change.reason,
            "created_at": change.created_at.to_rfc3339(),
        })).collect::<Vec<_>>()
    })))
}

/// `PUT /api/v1/admin/customers/payment-methods`
pub async fn replace_payment_methods(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<PaymentMethodsBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.edit", &customer_target(&view)).await?;
    const MAX_PAYMENT_METHODS_CUSTOMERS: usize = 200;
    if body.customer_ids.len() > MAX_PAYMENT_METHODS_CUSTOMERS {
        return Err(ApiError(AppError::Validation(vec![
            b2b_core::FieldError::new(
                "customer_ids",
                format!("单次最多设置 {MAX_PAYMENT_METHODS_CUSTOMERS} 个客户"),
            ),
        ])));
    }
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<CustomerId> = body
        .customer_ids
        .iter()
        .filter(|id| seen.insert(**id))
        .map(|id| CustomerId::new(*id))
        .collect();
    if !ids.is_empty() {
        let profiles = state
            .customer_admin_workflow()
            .profiles_by_ids(&ids)
            .await
            .map_err(ApiError)?;
        if profiles.len() != ids.len() {
            return Err(ApiError(AppError::NotFound));
        }
        if view.group.data.customer_scope == CustomerScope::Own {
            for profile in &profiles {
                if profile.salesperson_id != Some(view.session.identity_id) {
                    return Err(deny_customer_scope(
                        &state,
                        &view,
                        "customer.edit",
                        profile.customer_id.get(),
                    )
                    .await);
                }
            }
        }
    }
    let payment = parse_payment(&body.payment_methods)?;
    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let affected = state
        .customer_admin_workflow()
        .replace_payment_methods(
            &ids,
            payment,
            &actor,
            Some(request_id.as_str()),
            scope_owner(&view),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "affected": affected,
        "payment_methods": payment.methods(),
    })))
}

/// `GET /api/v1/admin/customers/{customer_id}/payment-methods`
pub async fn customer_payment_methods(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.view", &customer_target(&view)).await?;
    let existing = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(&state, &view, "customer.view", &existing).await?;
    let methods = state
        .customer_admin_workflow()
        .effective_payment_methods(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({ "payment_methods": methods.methods() })))
}

/// `GET /api/v1/admin/customers/stats`
pub async fn customer_stats(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "customer.view", &customer_target(&view)).await?;
    let group_name = query.get("group_name").cloned().unwrap_or_default();
    // 数据范围：受限组只能统计自己名下客户（安全复核 M1），不能把全部客户一次看光。
    let owner = view
        .group
        .data
        .customer_owner_filter(view.session.identity_id);
    let count = state
        .customer_admin_workflow()
        .count_by_group(&group_name, owner)
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "group_name": group_name,
        // 成交客户数按客户账号去重计数，不按分组计 1（U24）。
        "customer_count": count,
    })))
}

/// `GET /api/v1/admin/customers/{customer_id}/prices`
pub async fn price_overview(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "price.view", &customer_target(&view)).await?;
    ensure_customer_for_price(&state, &view, "price.view", customer_id).await?;
    let overview = state
        .customer_pricing_workflow()
        .overview(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": overview.effective.iter().map(|row| json!({
            "sku_unit_id": row.sku_unit_id.get(),
            "sku_code": row.sku_code,
            "unit_name": row.unit_name,
            "amount_cent": row.amount.cent(),
            "price_source": row.source.as_str(),
            "coupon_allowed": row.coupon_allowed,
            "has_customer_price": row.has_customer_price,
        })).collect::<Vec<_>>(),
        "customer_prices": overview.customer_prices.iter().map(|row| json!({
            "sku_unit_id": row.sku_unit_id.get(),
            "amount_cent": row.amount.cent(),
            "coupon_allowed": row.coupon_allowed,
        })).collect::<Vec<_>>(),
    })))
}

/// `PUT /api/v1/admin/customers/{customer_id}/prices`
pub async fn set_customer_price(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<CustomerPriceBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "price.edit", &customer_target(&view)).await?;
    ensure_customer_for_price(&state, &view, "price.edit", customer_id).await?;
    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    state
        .customer_pricing_workflow()
        .set_price(
            CustomerId::new(customer_id),
            SkuUnitId::new(body.sku_unit_id),
            body.amount_cent,
            body.coupon_allowed,
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "customer_id": customer_id,
        "sku_unit_id": body.sku_unit_id,
        "amount_cent": body.amount_cent,
        "price_source": "customer",
    })))
}

/// `DELETE /api/v1/admin/customers/{customer_id}/prices/{sku_unit_id}`
pub async fn clear_customer_price(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path((customer_id, sku_unit_id)): Path<(i64, i64)>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "price.edit", &customer_target(&view)).await?;
    ensure_customer_for_price(&state, &view, "price.edit", customer_id).await?;
    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let removed = state
        .customer_pricing_workflow()
        .clear_price(
            CustomerId::new(customer_id),
            SkuUnitId::new(sku_unit_id),
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({ "removed": removed })))
}

/// `POST /api/v1/admin/customers/{customer_id}/prices/bulk-preview`
pub async fn bulk_preview(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<BulkPriceBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "price.view", &customer_target(&view)).await?;
    ensure_customer_for_price(&state, &view, "price.view", customer_id).await?;
    let mode = parse_bulk_mode(&body)?;
    let preview = state
        .customer_pricing_workflow()
        .preview(CustomerId::new(customer_id), mode, body.include_existing)
        .await
        .map_err(ApiError)?;
    Ok(Json(preview_json(&preview)))
}

/// `POST /api/v1/admin/customers/{customer_id}/prices/bulk-apply`
pub async fn bulk_apply(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(customer_id): Path<i64>,
    Json(body): Json<BulkPriceBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "price.edit", &customer_target(&view)).await?;
    ensure_customer_for_price(&state, &view, "price.edit", customer_id).await?;
    let mode = parse_bulk_mode(&body)?;
    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let applied = state
        .customer_pricing_workflow()
        .apply(
            CustomerId::new(customer_id),
            mode,
            body.include_existing,
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    let mut body = preview_json(&applied.preview);
    body["written_count"] = json!(applied.written.len());
    Ok(Json(body))
}

/// `GET /api/v1/admin/categories`（两级分类，含隐藏/排序/商品数）
pub async fn list_categories(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let categories = state
        .catalog_admin_workflow()
        .categories()
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": categories.iter().map(category_json).collect::<Vec<_>>(),
    })))
}

/// `POST /api/v1/admin/categories`
pub async fn create_category(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<CategoryBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let request_id = request_id::current_or_unknown();
    let category = state
        .catalog_admin_workflow()
        .create_category(
            &view,
            &body.name,
            body.parent_id.map(CategoryId::new),
            body.icon_key.as_deref(),
            body.sort_no.unwrap_or(0),
            body.hidden.unwrap_or(false),
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(category_json(&category)))
}

/// `PUT /api/v1/admin/categories/{category_id}`
pub async fn update_category(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(category_id): Path<i64>,
    Json(body): Json<CategoryBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let request_id = request_id::current_or_unknown();
    let category = state
        .catalog_admin_workflow()
        .update_category(
            &view,
            CategoryId::new(category_id),
            &body.name,
            body.parent_id.map(CategoryId::new),
            body.icon_key.as_deref(),
            body.sort_no,
            body.hidden,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(category_json(&category)))
}

/// `DELETE /api/v1/admin/categories/{category_id}`
pub async fn delete_category(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(category_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let request_id = request_id::current_or_unknown();
    state
        .catalog_admin_workflow()
        .delete_category(
            &view,
            CategoryId::new(category_id),
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({"deleted": true, "category_id": category_id})))
}

/// `GET /api/v1/admin/products`（筛选 + 分页）
pub async fn list_products(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<AdminProductListQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    if let Some(status) = query.status.as_deref() {
        if ProductStatus::from_literal(status).is_none() {
            return Err(ApiError(AppError::Validation(vec![
                b2b_core::FieldError::new("status", "只支持 draft / on / off"),
            ])));
        }
    }
    let (page, page_size) = b2b_core::pagination::normalize_page(
        query.page.unwrap_or(1),
        query.page_size.unwrap_or(20),
    );
    let filter = ProductFilter {
        category_id: query.category_id.map(CategoryId::new),
        keyword: query.keyword,
        ids: None,
        only_on_sale: query.only_on_sale.unwrap_or(false),
        status: query.status,
        page,
        page_size,
    };
    let (items, total) = state
        .catalog_admin_workflow()
        .products(&filter)
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "items": items.iter().map(product_json).collect::<Vec<_>>(),
        "meta": { "page": page, "page_size": page_size, "total": total },
    })))
}

/// `GET /api/v1/admin/products/{product_id}`
pub async fn product_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(product_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let product = state
        .catalog_admin_workflow()
        .product(ProductId::new(product_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    Ok(Json(product_json(&product)))
}

/// `PUT /api/v1/admin/products/{product_id}`
pub async fn update_product(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(product_id): Path<i64>,
    Json(body): Json<ProductUpdateBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let status = match body.status.as_deref() {
        Some(raw) => Some(ProductStatus::from_literal(raw).ok_or_else(|| {
            ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
                "status",
                "只支持 draft / on / off",
            )]))
        })?),
        None => None,
    };
    let skus = body.skus.map(|skus| {
        skus.into_iter()
            .map(|sku| SkuUpdateInput {
                sku_id: sku.sku_id.map(b2b_core::SkuId::new),
                code: sku.code,
                spec_text: sku.spec_text,
                base_unit: sku.base_unit,
                weight_kg_milli: sku.weight_kg.map(|kg| (kg * 1000.0).round() as i64),
                units: sku
                    .units
                    .into_iter()
                    .map(|unit| SkuUnitUpdateInput {
                        sku_unit_id: unit.sku_unit_id.map(SkuUnitId::new),
                        unit_name: unit.unit_name,
                        factor_to_base: unit.factor_to_base,
                        base_price_cent: unit.base_price_cent,
                        min_order_qty: unit.min_order_qty,
                        sellable: unit.sellable,
                        level_prices: unit
                            .level_prices
                            .into_iter()
                            .map(|price| b2b_modules::LevelPriceInput {
                                level_id: CustomerLevelId::new(price.level_id),
                                amount_cent: price.amount_cent,
                                coupon_allowed: price.coupon_allowed,
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect()
    });
    let input = ProductUpdateInput {
        code: body.code,
        name: body.name,
        category_id: CategoryId::new(body.category_id),
        status,
        detail_html: body.detail_html,
        image_keys: body.image_keys,
        skus,
    };
    let request_id = request_id::current_or_unknown();
    let product = state
        .catalog_admin_workflow()
        .update_product(
            &view,
            ProductId::new(product_id),
            &input,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(product_json(&product)))
}

/// `POST /api/v1/admin/products/batch-status`（逐条结果、部分成功）
pub async fn batch_product_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    headers: axum::http::HeaderMap,
    Json(body): Json<BatchProductStatusBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let idempotency_key =
        crate::routes::platform::parse_idempotency_key(&headers)?.ok_or_else(|| {
            ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
                "Idempotency-Key",
                "批量上下架必须携带 Idempotency-Key",
            )]))
        })?;
    let items: Vec<(i64, String)> = body
        .items
        .into_iter()
        .map(|item| (item.product_id, item.status))
        .collect();
    let request_id = request_id::current_or_unknown();
    let (_, response) = state
        .catalog_admin_workflow()
        .batch_status(&view, &items, &idempotency_key, Some(request_id.as_str()))
        .await
        .map_err(ApiError)?;
    Ok(Json(response))
}

/// `POST /api/v1/admin/products`
pub async fn create_product(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<ProductBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let status = ProductStatus::from_literal(&body.status).ok_or_else(|| {
        ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
            "status",
            "只支持 draft / on / off",
        )]))
    })?;

    let mut skus = Vec::with_capacity(body.skus.len());
    for sku in body.skus {
        skus.push(SkuInput {
            code: sku.code,
            spec_text: sku.spec_text,
            base_unit: sku.base_unit,
            weight_kg_milli: sku.weight_kg.map(|kg| (kg * 1000.0).round() as i64),
            units: sku
                .units
                .into_iter()
                .map(|unit| SkuUnitInput {
                    unit_name: unit.unit_name,
                    factor_to_base: unit.factor_to_base,
                    base_price_cent: unit.base_price_cent,
                    min_order_qty: unit.min_order_qty,
                    sellable: unit.sellable,
                })
                .collect(),
            level_prices: sku
                .level_prices
                .into_iter()
                .map(|price| b2b_modules::LevelPriceInput {
                    level_id: CustomerLevelId::new(price.level_id),
                    amount_cent: price.amount_cent,
                    coupon_allowed: price.coupon_allowed,
                })
                .collect(),
        });
    }

    let request_id = request_id::current_or_unknown();
    let product = state
        .catalog_admin_workflow()
        .create_product(
            &view,
            &ProductInput {
                code: body.code,
                name: body.name,
                category_id: CategoryId::new(body.category_id),
                status,
                detail_html: body.detail_html,
                image_keys: body.image_keys,
                skus,
            },
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "product_id": product.product_id.get(),
        "code": product.code,
        "status": product.status.as_str(),
    })))
}

/// `PUT /api/v1/admin/products/{product_id}/status`
pub async fn set_product_status(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(product_id): Path<i64>,
    Json(body): Json<ProductStatusBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "catalog.edit", &AccessTarget::scoped_rows()).await?;
    let request_id = request_id::current_or_unknown();
    let product = state
        .catalog_admin_workflow()
        .set_product_status(
            &view,
            ProductId::new(product_id),
            &body.status,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "product_id": product.product_id.get(),
        "status": product.status.as_str(),
    })))
}

/// `PUT /api/v1/admin/sku-units/{sku_unit_id}/level-prices/{level_id}`
pub async fn set_level_price(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path((sku_unit_id, level_id)): Path<(i64, i64)>,
    Json(body): Json<LevelPriceSetBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "price.edit", &AccessTarget::scoped_rows()).await?;
    state
        .catalog_admin_workflow()
        .set_level_price(
            SkuUnitId::new(sku_unit_id),
            CustomerLevelId::new(level_id),
            body.amount_cent,
            body.coupon_allowed,
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "sku_unit_id": sku_unit_id,
        "level_id": level_id,
        "amount_cent": body.amount_cent,
    })))
}

/// `GET /api/v1/admin/inventory/stock?sku_code=`
///
/// 数据范围：受限仓库的组只返回 `warehouse_ids` 内的余额与流水，空集合 fail-closed（403）；
/// 成本字段必须「`can_view_cost` 列 + `cost.view` 授权项」同时满足才返回（R12）。
pub async fn stock_report(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Query(query): Query<StockQuery>,
) -> Result<Json<Value>, ApiError> {
    require_permission(&state, &view, "cost.view", &AccessTarget::scoped_rows()).await?;
    require_permission(&state, &view, "price.view", &AccessTarget::scoped_rows()).await?;
    let report = state
        .inventory_report_workflow()
        .stock(&query.sku_code, &view.group.data)
        .await
        .map_err(ApiError)?;
    let cost_visible = view.group.cost_visible();
    Ok(Json(json!({
        "sku_code": query.sku_code,
        "on_hand_total": report.on_hand_total(),
        "cost_value_cent_total": cost_visible.then(|| report.cost_value_cent_total()),
        "sales_order_count": report.sales_order_count,
        "sales_order_counts": report.sales_order_counts.iter().map(|(warehouse_id, count)| json!({
            "warehouse_id": warehouse_id,
            "count": count,
        })).collect::<Vec<_>>(),
        "balances": report.balance.iter().map(|row| json!({
            "warehouse_id": row.warehouse_id.get(),
            "warehouse_name": row.warehouse_name,
            "on_hand": row.on_hand,
            "reserved": row.reserved,
            "cost_value_cent": cost_visible.then_some(row.cost_value_cent),
        })).collect::<Vec<_>>(),
        "movements": report.movements.iter().map(|row| json!({
            "movement_id": row.movement_id,
            "warehouse_id": row.warehouse_id.get(),
            "kind": row.kind,
            "qty_delta": row.qty_delta,
            "amount_cent": cost_visible.then_some(row.amount_cent),
            "ref_type": row.ref_type,
            "ref_no": row.ref_no,
        })).collect::<Vec<_>>(),
    })))
}

/// `POST /api/v1/admin/imports`
pub async fn run_import(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<ImportBody>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "import.execute",
        &AccessTarget::scoped_rows(),
    )
    .await?;
    let kind = ImportKind::from_literal(&body.kind).ok_or_else(|| {
        ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
            "kind",
            "只支持 customer / product / opening_stock / receivable",
        )]))
    })?;

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let outcome = state
        .import_workflow()
        .run(kind, &body.rows, &actor, Some(request_id.as_str()))
        .await
        .map_err(ApiError)?;

    Ok(Json(json!({
        "batch_no": outcome.batch_no,
        "kind": outcome.kind.as_str(),
        "total_rows": outcome.total_rows,
        "success_rows": outcome.success_rows,
        "failed_rows": outcome.failed.len(),
        "succeeded": outcome.succeeded(),
        "failed": outcome.failed.iter().map(|failure| json!({
            "row_no": failure.row_no,
            "reason": failure.reason,
            "payload": failure.payload,
        })).collect::<Vec<_>>(),
    })))
}

/// `GET /api/v1/admin/imports/{batch_no}`
pub async fn import_detail(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(batch_no): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &view,
        "import.execute",
        &AccessTarget::scoped_rows(),
    )
    .await?;
    let (batch, rows) = state
        .import_workflow()
        .batch(&batch_no)
        .await
        .map_err(ApiError)?;
    Ok(Json(json!({
        "batch_no": batch.batch_no,
        "kind": batch.kind,
        "status": batch.status,
        "total_rows": batch.total_rows,
        "success_rows": batch.success_rows,
        "failed_rows": batch.failed_rows,
        "failed": rows.iter().map(|row| json!({
            "row_no": row.row_no,
            "reason": row.error_reason,
            "payload": row.payload,
        })).collect::<Vec<_>>(),
    })))
}

/// `GET /api/v1/admin/imports/{batch_no}/failed-rows.csv`
pub async fn failed_rows_csv(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(batch_no): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    require_permission(
        &state,
        &view,
        "import.execute",
        &AccessTarget::scoped_rows(),
    )
    .await?;
    let (batch, rows) = state
        .import_workflow()
        .batch(&batch_no)
        .await
        .map_err(ApiError)?;

    let mut csv = String::from("row_no,reason,payload\n");
    for row in &rows {
        csv.push_str(&csv_field(&row.row_no.to_string()));
        csv.push(',');
        csv.push_str(&csv_field(row.error_reason.as_deref().unwrap_or("")));
        csv.push(',');
        csv.push_str(&csv_field(&row.payload.to_string()));
        csv.push('\n');
    }

    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"{}-failed-rows.csv\"",
                    batch.batch_no
                ),
            ),
        ],
        csv,
    ))
}

fn csv_field(raw: &str) -> String {
    if raw.contains(',') || raw.contains('"') || raw.contains('\n') {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_owned()
    }
}

fn parse_payment(methods: &[String]) -> Result<PaymentMethodSet, ApiError> {
    let mut payment = PaymentMethodSet::default();
    for method in methods {
        match method.as_str() {
            "cod" => payment.cod = true,
            "online" => payment.online = true,
            other => {
                return Err(ApiError(AppError::Validation(vec![
                    b2b_core::FieldError::new("payment_methods", format!("未知支付方式：{other}")),
                ])));
            }
        }
    }
    if payment.is_empty() {
        return Err(ApiError(AppError::Validation(vec![
            b2b_core::FieldError::new("payment_methods", "至少选择一种支付方式"),
        ])));
    }
    Ok(payment)
}

fn parse_bulk_mode(body: &BulkPriceBody) -> Result<BulkPriceMode, ApiError> {
    match body.mode.as_str() {
        "discount" => Ok(BulkPriceMode::Discount {
            discount_bps: i32::try_from(body.value).map_err(|_| {
                ApiError(AppError::Validation(vec![b2b_core::FieldError::new(
                    "value",
                    "折扣折数超出范围",
                )]))
            })?,
        }),
        "decrease" => Ok(BulkPriceMode::Decrease {
            amount_cent: body.value,
        }),
        "fixed" => Ok(BulkPriceMode::Fixed {
            amount_cent: body.value,
        }),
        _ => Err(ApiError(AppError::Validation(vec![
            b2b_core::FieldError::new("mode", "只支持 discount / decrease / fixed"),
        ]))),
    }
}

fn preview_json(preview: &b2b_modules::BulkChangePreview) -> Value {
    json!({
        "customer_id": preview.customer_id.get(),
        "mode": preview.mode,
        "include_existing": preview.include_existing,
        "changed_count": preview.changed_count,
        "skipped_count": preview.skipped_count,
        "rows": preview.rows.iter().map(|row| json!({
            "sku_unit_id": row.sku_unit_id.get(),
            "sku_code": row.sku_code,
            "unit_name": row.unit_name,
            "original_amount_cent": row.current_amount.cent(),
            "original_source": row.current_source.as_str(),
            "new_amount_cent": row.new_amount.map(|amount| amount.cent()),
            "new_source": row.new_source.map(|source| source.as_str()),
            "has_customer_price": row.has_customer_price,
            "skipped": row.skipped,
            "skip_reason": row.skip_reason,
        })).collect::<Vec<_>>(),
    })
}

fn customer_json(profile: &CustomerProfile) -> Value {
    json!({
        "customer_id": profile.customer_id.get(),
        "identity_code": profile.identity_code,
        "company_name": profile.company_name,
        "store_short_name": profile.store_short_name,
        "group_name": profile.group_name,
        "contact_name": profile.contact_name,
        "phone": profile.phone,
        "status": profile.status.as_str(),
        "level_id": profile.level_id.map(|id| id.get()),
        "level_name": profile.level_name,
        "salesperson_id": profile.salesperson_id.map(|id| id.get()),
        "payment_methods": profile.payment.methods(),
        "reject_reason": profile.reject_reason,
        "first_approved_at": profile.first_approved_at.map(|at| at.to_rfc3339()),
        "reviewed_by": profile.reviewed_by.map(b2b_core::UserId::get),
        "reviewed_by_name": profile.reviewed_by_name,
        "reviewed_at": profile.reviewed_at.map(|at| at.to_rfc3339()),
        "created_at": profile.created_at.to_rfc3339(),
    })
}

fn level_json(level: &CustomerLevel) -> Value {
    json!({
        "level_id": level.level_id.get(),
        "name": level.name,
        "discount_bps": level.discount_bps,
        "sort_no": level.sort_no,
        "active": level.active,
        "customer_count": level.customer_count,
        "level_price_count": level.level_price_count,
    })
}

const MAX_CUSTOMER_PAGE: i64 = 10_000;

/// 本人客户范围：详情/编辑/启停/审核/交接/价格/支付方式/归属记录只能操作自己名下客户。
/// 越权拒绝写 `access.denied`（带对象 `customers` 与 `object_id`）。
async fn ensure_customer_in_scope(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
    profile: &CustomerProfile,
) -> Result<(), ApiError> {
    if view.group.data.customer_scope == CustomerScope::Own
        && profile.salesperson_id != Some(view.session.identity_id)
    {
        return Err(deny_customer_scope(state, view, permission, profile.customer_id.get()).await);
    }
    Ok(())
}

/// 审核入口的本人范围：允许「未分配 pending」由 own 审核人接手（缺省归属自己）；
/// 已分配给其他业务员的客户仍拒绝。
async fn ensure_review_in_scope(
    state: &AppState,
    view: &b2b_modules::SessionView,
    profile: &CustomerProfile,
) -> Result<(), ApiError> {
    if view.group.data.customer_scope == CustomerScope::Own {
        let allowed_owner = profile.salesperson_id == Some(view.session.identity_id);
        let unassigned_pending =
            profile.salesperson_id.is_none() && profile.status == CustomerStatus::Pending;
        if !allowed_owner && !unassigned_pending {
            return Err(deny_customer_scope(
                state,
                view,
                "customer.approve",
                profile.customer_id.get(),
            )
            .await);
        }
    }
    Ok(())
}

async fn ensure_customer_for_price(
    state: &AppState,
    view: &b2b_modules::SessionView,
    permission: &str,
    customer_id: i64,
) -> Result<(), ApiError> {
    let profile = state
        .customer_admin_workflow()
        .profile(CustomerId::new(customer_id))
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    ensure_customer_in_scope(state, view, permission, &profile).await
}

fn actor_of(view: &b2b_modules::SessionView) -> AuditActor {
    AuditActor {
        user_id: Some(view.session.user_id),
        identity: Some(format!(
            "{}:{}",
            view.session.identity_kind.as_str(),
            view.session.identity_code
        )),
    }
}

/// 写事务内的归属复核条件：受限组固定为本人，全部范围不做归属限制。
fn scope_owner(view: &b2b_modules::SessionView) -> Option<IdentityId> {
    match view.group.data.customer_scope {
        CustomerScope::Own => Some(view.session.identity_id),
        CustomerScope::All => None,
    }
}
