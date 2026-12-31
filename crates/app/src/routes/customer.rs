//! 客户侧路由：小程序登录、我的档案、注册申请、地址、扫码来源、支付方式。
//!
//! 客户只能操作自己的档案与地址：客户 id 一律从会话推导，不接受请求体指定他人 id。

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use b2b_core::{AppError, CustomerId};
use b2b_modules::{AddressInput, CustomerApplicationInput, CustomerProfile, IdentityKind};
use b2b_workflows::{AuditActor, MiniWechatLoginRequest};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::request_id;
use crate::routes::auth::DataScopeBody;
use crate::routes::extract::{AuthedSession, OptionalSession};
use crate::state::AppState;

/// 小程序登录请求：生产走 `code`（微信 `wx.login`），非生产可只传 `phone` 直登。
#[derive(Deserialize)]
pub struct MiniLoginBody {
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub phone_code: Option<String>,
}

impl std::fmt::Debug for MiniLoginBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiniLoginBody")
            .field("phone_present", &self.phone.is_some())
            .field("code", &"<redacted>")
            .field("phone_code", &"<redacted>")
            .finish()
    }
}

/// 小程序登录响应。
///
/// L9：`token` 是凭据，不得经 `Debug` 外泄，因此**不 derive `Debug`**。
#[derive(Serialize)]
pub struct MiniLoginResponse {
    pub token: String,
    pub identity_id: i64,
    pub expires_in_seconds: i64,
    pub identity_kind: &'static str,
    pub group_name: String,
    pub permissions: Vec<String>,
    pub data_scope: DataScopeBody,
    pub can_view_cost: bool,
}

impl std::fmt::Debug for MiniLoginResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiniLoginResponse")
            .field("token", &"<redacted>")
            .field("identity_id", &self.identity_id)
            .field("expires_in_seconds", &self.expires_in_seconds)
            .field("identity_kind", &self.identity_kind)
            .field("group_name", &self.group_name)
            .field("permissions", &self.permissions)
            .field("data_scope", &self.data_scope)
            .field("can_view_cost", &self.can_view_cost)
            .finish()
    }
}

/// 注册/重新申请请求。
#[derive(Deserialize)]
pub struct ApplicationBody {
    pub company_name: String,
    #[serde(default)]
    pub store_short_name: String,
    #[serde(default)]
    pub group_name: String,
    pub contact_name: String,
    pub phone: String,
    /// 可选业务员邀请 token（分享路径带入）；无效/过期时忽略，不阻断注册。
    #[serde(default)]
    pub invite_token: Option<String>,
}

impl std::fmt::Debug for ApplicationBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApplicationBody")
            .field("company_name", &self.company_name)
            .field("store_short_name", &self.store_short_name)
            .field("group_name", &self.group_name)
            .field("contact_name", &self.contact_name)
            .field("phone", &self.phone)
            .field("invite_token", &"<redacted>")
            .finish()
    }
}

/// 注册结果。
#[derive(Debug, Serialize)]
pub struct ApplicationResponse {
    pub customer_id: i64,
    pub status: &'static str,
    /// D10：邀请是否真正写入归属（业务员停用/非业务员/未建档/无效 token 时为 `false`，
    /// 但注册仍可完成、不写归属）。
    pub attribution_applied: bool,
}

/// 我的档案。
#[derive(Debug, Serialize)]
pub struct ProfileResponse {
    pub customer_id: i64,
    pub status: &'static str,
    pub company_name: String,
    pub store_short_name: String,
    pub group_name: String,
    pub contact_name: String,
    pub phone: String,
    pub level_id: Option<i64>,
    pub level_name: Option<String>,
    pub discount_bps: Option<i32>,
    pub payment_methods: Vec<&'static str>,
    pub reject_reason: Option<String>,
}

/// 地址请求。
#[derive(Debug, Deserialize)]
pub struct AddressBody {
    pub receiver: String,
    pub phone: String,
    pub province: String,
    pub city: String,
    pub district: String,
    pub detail: String,
    pub area_id: Option<i64>,
    #[serde(default)]
    pub is_default: bool,
}

/// 地址响应。
#[derive(Debug, Serialize)]
pub struct AddressResponse {
    pub address_id: i64,
    pub receiver: String,
    pub phone: String,
    pub province: String,
    pub city: String,
    pub district: String,
    pub detail: String,
    pub area_id: Option<i64>,
    pub is_default: bool,
}

/// 扫码结果。
#[derive(Debug, Serialize)]
pub struct InviteResolutionResponse {
    pub salesperson_id: i64,
    pub salesperson_name: Option<String>,
    pub ownership_changed: bool,
    pub current_owner_id: Option<i64>,
    /// D10：该邀请现在是否可归因到来源业务员（业务员存在、kind=salesperson 且启用）。
    pub attributable: bool,
    /// 不可归因原因码（不含敏感信息）：`inactive_salesperson`；可归因时为 `null`。
    pub attribution_blocked_reason: Option<&'static str>,
}

/// 支付方式响应。
#[derive(Debug, Serialize)]
pub struct PaymentMethodsResponse {
    pub payment_methods: Vec<&'static str>,
}

/// `POST /api/v1/auth/mini/login`（生产微信 `code` 登录；非生产兼容手机号直登）
pub async fn mini_login(
    State(state): State<AppState>,
    Json(body): Json<MiniLoginBody>,
) -> Result<Json<MiniLoginResponse>, ApiError> {
    let is_production = state.environment.is_production();
    let code = body
        .code
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let result = if let Some(code) = code {
        let snapshot = state.settings_snapshot_holder().current();
        let app_id = snapshot.miniprogram.app_id.clone();
        crate::mini_wechat::rate_limit_code(&state.platform, &app_id, code)
            .await
            .map_err(ApiError)?;
        let app_secret = snapshot
            .miniprogram
            .app_secret
            .as_ref()
            .map(|secret| secret.as_str().to_owned());
        let gateway = crate::mini_wechat::resolve_gateway().map_err(ApiError)?;
        let request = MiniWechatLoginRequest {
            app_id,
            app_secret,
            code: code.to_owned(),
            phone: body.phone,
            phone_code: body.phone_code,
            is_production,
            request_id: Some(request_id::current_or_unknown()),
        };
        state
            .mini_login_workflow()
            .execute_wechat(gateway.as_ref(), Some(state.platform.as_ref()), request)
            .await
            .map_err(ApiError)?
    } else {
        if is_production {
            // 保持生产手机号直登 fail-closed（403 FORBIDDEN）。
            return Err(ApiError(AppError::Forbidden));
        }
        state
            .mini_login_workflow()
            .execute(body.phone.as_deref().unwrap_or(""))
            .await
            .map_err(ApiError)?
    };

    let group = result.group;
    Ok(Json(MiniLoginResponse {
        token: result.token,
        identity_id: result.identity_id.get(),
        expires_in_seconds: result.expires_in_seconds,
        identity_kind: result.identity_kind.as_str(),
        group_name: group.name.clone(),
        permissions: group.permissions.clone(),
        data_scope: DataScopeBody {
            warehouse_ids: group.data.warehouse_ids.clone(),
            all_warehouses: group.data.all_warehouses,
            salesperson_scope: group.data.salesperson_scope.as_str(),
            customer_scope: group.data.customer_scope.as_str(),
            months_limit: group.data.months_limit,
        },
        can_view_cost: group.cost_visible(),
    }))
}

/// `POST /api/v1/customers/applications`
pub async fn submit_application(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<ApplicationBody>,
) -> Result<Json<ApplicationResponse>, ApiError> {
    require_customer(&view)?;

    let actor = actor_of(&view);
    let request_id = request_id::current_or_unknown();
    let outcome = state
        .customer_admin_workflow()
        .submit_application(
            view.session.identity_id,
            &CustomerApplicationInput {
                company_name: body.company_name,
                store_short_name: body.store_short_name,
                group_name: body.group_name,
                contact_name: body.contact_name,
                phone: body.phone,
                invite_token: body.invite_token,
            },
            &actor,
            Some(request_id.as_str()),
        )
        .await
        .map_err(ApiError)?;

    Ok(Json(ApplicationResponse {
        customer_id: outcome.customer_id.get(),
        status: outcome.status.as_str(),
        attribution_applied: outcome.attribution_applied,
    }))
}

/// `GET /api/v1/customers/me`
pub async fn me(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<ProfileResponse>, ApiError> {
    require_customer(&view)?;
    let profile = state
        .customer_admin_workflow()
        .profile_by_identity(view.session.identity_id)
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    Ok(Json(profile_body(profile)))
}

/// `GET /api/v1/customers/me/payment-methods`
pub async fn my_payment_methods(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<PaymentMethodsResponse>, ApiError> {
    require_customer(&view)?;
    let profile = state
        .customer_admin_workflow()
        .profile_by_identity(view.session.identity_id)
        .await
        .map_err(ApiError)?
        .ok_or(ApiError(AppError::NotFound))?;
    let methods = state
        .customer_admin_workflow()
        .effective_payment_methods(profile.customer_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(PaymentMethodsResponse {
        payment_methods: methods.methods(),
    }))
}

/// `GET /api/v1/customers/me/addresses`
pub async fn addresses(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
) -> Result<Json<Vec<AddressResponse>>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let addresses = state
        .customer_admin_workflow()
        .addresses(customer_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(addresses.into_iter().map(address_body).collect()))
}

/// `POST /api/v1/customers/me/addresses`
pub async fn create_address(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Json(body): Json<AddressBody>,
) -> Result<Json<AddressResponse>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let address = state
        .customer_admin_workflow()
        .save_address(customer_id, None, &address_input(body))
        .await
        .map_err(ApiError)?;
    Ok(Json(address_body(address)))
}

/// `PUT /api/v1/customers/me/addresses/{address_id}`
pub async fn update_address(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(address_id): Path<i64>,
    Json(body): Json<AddressBody>,
) -> Result<Json<AddressResponse>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let address = state
        .customer_admin_workflow()
        .save_address(customer_id, Some(address_id), &address_input(body))
        .await
        .map_err(ApiError)?;
    Ok(Json(address_body(address)))
}

/// `DELETE /api/v1/customers/me/addresses/{address_id}`
pub async fn delete_address(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(address_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let removed = state
        .customer_admin_workflow()
        .delete_address(customer_id, address_id)
        .await
        .map_err(ApiError)?;
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(AppError::NotFound))
    }
}

/// `POST /api/v1/customers/me/addresses/{address_id}/default`
pub async fn set_default_address(
    State(state): State<AppState>,
    AuthedSession(view): AuthedSession,
    Path(address_id): Path<i64>,
) -> Result<Json<AddressResponse>, ApiError> {
    let customer_id = require_customer_profile(&state, &view).await?;
    let address = state
        .customer_admin_workflow()
        .set_default_address(customer_id, address_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(address_body(address)))
}

/// `POST /api/v1/invites/{token}/resolve`（扫码只记录来源，不改归属）
pub async fn resolve_invite(
    State(state): State<AppState>,
    OptionalSession(session): OptionalSession,
    Path(token): Path<String>,
) -> Result<Json<InviteResolutionResponse>, ApiError> {
    let (user_id, customer_id) = match session.as_ref() {
        Some(view) => {
            let customer_id = state
                .customer_admin_workflow()
                .profile_by_identity(view.session.identity_id)
                .await
                .map_err(ApiError)?
                .map(|profile| profile.customer_id);
            (Some(view.session.user_id), customer_id)
        }
        None => (None, None),
    };

    let resolution = state
        .customer_admin_workflow()
        .resolve_invite(&token, user_id, customer_id)
        .await
        .map_err(ApiError)?;

    Ok(Json(InviteResolutionResponse {
        salesperson_id: resolution.salesperson_id.get(),
        salesperson_name: resolution.salesperson_name,
        ownership_changed: resolution.ownership_changed,
        current_owner_id: resolution.current_owner_id.map(|id| id.get()),
        attributable: resolution.attributable,
        attribution_blocked_reason: resolution.attribution_blocked_reason,
    }))
}

fn require_customer(view: &b2b_modules::SessionView) -> Result<(), ApiError> {
    if view.session.identity_kind == IdentityKind::Customer {
        Ok(())
    } else {
        Err(ApiError(AppError::Forbidden))
    }
}

pub(crate) async fn require_customer_profile(
    state: &AppState,
    view: &b2b_modules::SessionView,
) -> Result<CustomerId, ApiError> {
    require_customer(view)?;
    state
        .customer_admin_workflow()
        .profile_by_identity(view.session.identity_id)
        .await
        .map_err(ApiError)?
        .map(|profile| profile.customer_id)
        .ok_or(ApiError(AppError::NotFound))
}

fn profile_body(profile: CustomerProfile) -> ProfileResponse {
    ProfileResponse {
        customer_id: profile.customer_id.get(),
        status: profile.status.as_str(),
        company_name: profile.company_name,
        store_short_name: profile.store_short_name,
        group_name: profile.group_name,
        contact_name: profile.contact_name,
        phone: profile.phone,
        level_id: profile.level_id.map(|id| id.get()),
        level_name: profile.level_name,
        discount_bps: profile.discount_bps,
        payment_methods: profile.payment.methods(),
        reject_reason: profile.reject_reason,
    }
}

fn address_body(address: b2b_modules::CustomerAddress) -> AddressResponse {
    AddressResponse {
        address_id: address.address_id,
        receiver: address.receiver,
        phone: address.phone,
        province: address.province,
        city: address.city,
        district: address.district,
        detail: address.detail,
        area_id: address.area_id,
        is_default: address.is_default,
    }
}

fn address_input(body: AddressBody) -> AddressInput {
    AddressInput {
        receiver: body.receiver,
        phone: body.phone,
        province: body.province,
        city: body.city,
        district: body.district,
        detail: body.detail,
        area_id: body.area_id,
        is_default: body.is_default,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_login_response_debug_never_prints_the_token() {
        let response = MiniLoginResponse {
            token: "opaque-mini-session-token".to_owned(),
            identity_id: 3,
            expires_in_seconds: 43_200,
            identity_kind: "salesperson",
            group_name: "业务员组".to_owned(),
            permissions: vec!["order.view".to_owned()],
            data_scope: DataScopeBody {
                warehouse_ids: vec![],
                all_warehouses: false,
                salesperson_scope: "self",
                customer_scope: "own",
                months_limit: Some(12),
            },
            can_view_cost: false,
        };

        let rendered = format!("{response:?}");
        assert!(
            !rendered.contains("opaque-mini-session-token"),
            "明文令牌不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }
}
