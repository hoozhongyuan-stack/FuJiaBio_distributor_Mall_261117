//! 后台设置与加密凭据用例（B3/S6、S7）。
//!
//! - 授权：读写统一 `settings.manage`（非客户身份 + 授权项；拒绝 403 由路由层写 `access.denied`）；
//! - 设置分组：`shop` / `trade` / `payment` 一次提交一段；写操作要求 `Idempotency-Key` 必填、
//!   显式二次确认字段 `confirm=true`，支付段额外校验当前登录口令（`current_password`）；
//! - 审计：设置写 `settings.updated`（before/after 只含该分组非密钥快照与确认方式）；
//!   凭据写 `secret.updated`（只记字段名、操作、掩码与配置状态，**绝不记明文**）；
//! - 凭据：`app_secrets` 只存 AEAD 密文；后台任何接口只回掩码/已配置，明文只在
//!   [`SettingsAdminWorkflow::reveal_secret_internal`] 服务端内部路径解密（不挂 HTTP 路由）；
//! - 关单时长写 `shop_settings.pay_timeout_minutes`，不触碰既有订单 `orders.pay_deadline_at`
//!   （下单快照，只影响新单）。
//!
//! 锁序：单行 `shop_settings`（`FOR UPDATE`）→ `app_secrets` 单行 upsert/delete；
//! 不申请订单/库存锁。

use std::sync::Arc;

use b2b_core::auth::verify_password;
use b2b_core::ports::UnitOfWork;
use b2b_core::quote_version_hash;
use b2b_core::{AppError, FieldError, SecretCipher, TransactionHandle, mask_secret};
use b2b_modules::settings_audit::{ConfigAuditDTO, ConfirmDenyReason};
use b2b_modules::{
    AuditEntry, AuditResult, IdempotencyOutcome, IdentityFacade, IdentityKind, InvoiceFacade,
    PaymentSettingsUpdate, PlatformFacade, SecretRecord, SessionView, SettingsFacade,
    ShopInfoUpdate, ShopSettingsRecord, TradeSettingsUpdate,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::warn;

use crate::login::{LOGIN_FAILURE_LIMIT, LOGIN_WINDOW_SECONDS, is_locked_out, lock_seconds};
use crate::update_permissions::SETTINGS_MANAGE_PERMISSION;

/// 幂等作用域：店铺设置写（按分组共用，请求摘要含分组）。
pub const SETTINGS_SHOP_UPDATE_SCOPE: &str = "settings.shop.update";
/// 幂等作用域：小程序设置/凭据写。
pub const SETTINGS_MINIPROGRAM_UPDATE_SCOPE: &str = "settings.miniprogram.update";
/// 幂等作用域：地图凭据写。
pub const SETTINGS_MAP_UPDATE_SCOPE: &str = "settings.map.update";

/// 凭据名称：小程序 AppSecret。
pub const SECRET_MINIPROGRAM_APP_SECRET: &str = "miniprogram_app_secret";
/// 凭据名称：高德地图 Web 服务 Key。
pub const SECRET_AMAP_KEY: &str = "amap_key";
/// 凭据名称：高德地图安全密钥。
pub const SECRET_AMAP_SECURITY_CODE: &str = "amap_security_code";
/// 凭据名称：微信支付 APIv3 密钥。
pub const SECRET_WECHATPAY_API_V3_KEY: &str = "wechatpay_api_v3_key";

const MAX_SECRET_CHARS: usize = 1024;
const MAX_APP_ID_CHARS: usize = 64;

/// 设置分组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsGroup {
    Shop,
    Trade,
    Payment,
}

impl SettingsGroup {
    /// 仅接受精确 `shop` / `trade` / `payment`（不做 trim，首尾空白一律拒绝）。
    #[must_use]
    pub fn parse_exact(raw: &str) -> Option<Self> {
        match raw {
            "shop" => Some(Self::Shop),
            "trade" => Some(Self::Trade),
            "payment" => Some(Self::Payment),
            _ => None,
        }
    }

    fn parse(raw: &str) -> Result<Self, AppError> {
        Self::parse_exact(raw).ok_or_else(|| {
            AppError::Validation(vec![FieldError::new(
                "group",
                format!("只支持精确 shop / trade / payment，收到 {raw}"),
            )])
        })
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shop => "shop",
            Self::Trade => "trade",
            Self::Payment => "payment",
        }
    }
}

/// 更新店铺/交易/支付设置请求（`PUT /admin/settings/shop`）。
#[derive(Clone)]
pub struct UpdateShopSettingsRequest {
    pub group: String,
    pub values: Value,
    pub confirm: bool,
    pub current_password: Option<String>,
    pub clear: Vec<String>,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 更新小程序设置/凭据请求（`PUT /admin/settings/miniprogram`）。
#[derive(Clone)]
pub struct UpdateMiniprogramSettingsRequest {
    pub app_id: Option<String>,
    pub app_secret: Option<String>,
    pub clear: Vec<String>,
    pub confirm: bool,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

/// 更新地图凭据请求（`PUT /admin/settings/map`）。
#[derive(Clone)]
pub struct UpdateMapSettingsRequest {
    pub amap_key: Option<String>,
    pub amap_security_code: Option<String>,
    pub clear: Vec<String>,
    pub confirm: bool,
    pub idempotency_key: String,
    pub request_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ShopInfoValues {
    shop_name: String,
    service_phone: String,
    service_note: String,
    logo_key: String,
    address: String,
    business_hours: String,
    notice: String,
}

#[derive(Debug, Deserialize)]
struct TradeValues {
    min_order_cent: i64,
    pay_timeout_minutes: i32,
    after_sale_days: i32,
    auto_confirm_days: i32,
    cod_reminder_days: i32,
}

#[derive(Deserialize)]
struct PaymentValues {
    cod_enabled: Option<bool>,
    online_pay_enabled: Option<bool>,
    wechat_mch_id: Option<String>,
    notify_url: Option<String>,
    #[serde(default)]
    wechatpay_api_v3_key: Option<String>,
}

/// 设置与加密凭据用例。
#[derive(Clone)]
pub struct SettingsAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    identity: Arc<IdentityFacade>,
    settings: Arc<SettingsFacade>,
    invoices: Arc<InvoiceFacade>,
    cipher: Option<Arc<SecretCipher>>,
}

impl SettingsAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        identity: Arc<IdentityFacade>,
        settings: Arc<SettingsFacade>,
        invoices: Arc<InvoiceFacade>,
        cipher: Option<Arc<SecretCipher>>,
    ) -> Self {
        Self {
            uow,
            platform,
            identity,
            settings,
            invoices,
            cipher,
        }
    }

    /// 公开店铺信息（B-12：`GET /shop-info`，匿名只读）。
    ///
    /// 只下发小程序展示所需的非敏感字段；不含密钥、商户号、回调地址与内部配置。
    pub async fn public_shop_info(&self) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let settings = self.settings.load_shop_settings(&mut *tx).await?;
            Ok(json!({
                "shop_name": settings.shop_name,
                "service_phone": settings.service_phone,
                "service_note": settings.service_note,
                "logo_key": settings.logo_key,
                "address": settings.address,
                "business_hours": settings.business_hours,
                "notice": settings.notice,
                "min_order_cent": settings.min_order_cent,
                "cod_enabled": settings.cod_enabled,
                "online_pay_enabled": settings.online_pay_enabled,
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 读取店铺/交易/支付设置分组（`GET /admin/settings/shop?group=`）。
    pub async fn get_shop_settings(
        &self,
        session: Option<&SessionView>,
        group: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_read(session)?;
        let group = SettingsGroup::parse(group)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let settings = self.settings.load_shop_settings(&mut *tx).await?;
            let body = match group {
                SettingsGroup::Shop | SettingsGroup::Trade => {
                    group_response(group, &settings, None)?
                }
                SettingsGroup::Payment => {
                    let cipher = self.cipher()?;
                    let records = self
                        .settings
                        .find_secrets(&mut *tx, &[SECRET_WECHATPAY_API_V3_KEY.to_owned()])
                        .await?;
                    let secret = records.first();
                    let secret = secret_view(cipher, secret, SECRET_WECHATPAY_API_V3_KEY);
                    group_response(group, &settings, Some(&secret))?
                }
            };
            Ok(body)
        }
        .await;
        finish(tx, result).await
    }

    /// 更新店铺/交易/支付设置分组（`PUT /admin/settings/shop`）。
    pub async fn update_shop_settings(
        &self,
        session: Option<&SessionView>,
        request: &UpdateShopSettingsRequest,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_manage(session)?;
        let group = SettingsGroup::parse(&request.group)?;
        if !request.confirm {
            self.audit_rejected(
                session,
                "settings.updated",
                "shop_settings",
                Some(1),
                json!({
                    "group": group.as_str(),
                    "reason": "confirmation_required",
                    "confirmation": if group == SettingsGroup::Payment { "password" } else { "explicit" },
                }),
                request.request_id.as_deref(),
            )
            .await;
            ensure_confirmed(request.confirm)?;
        }
        ensure_idempotency_key(&request.idempotency_key)?;

        // 按分组解析与校验字段（不改库）。
        let parsed = match group {
            SettingsGroup::Shop => {
                ensure_no_clear(&request.clear)?;
                let values: ShopInfoValues = parse_values(&request.values)?;
                let (input, logo_file_id) = validate_shop_info(values)?;
                ShopParsed::Shop {
                    input,
                    logo_file_id,
                }
            }
            SettingsGroup::Trade => {
                ensure_no_clear(&request.clear)?;
                let values: TradeValues = parse_values(&request.values)?;
                let input = validate_trade(values)?;
                ShopParsed::Trade(input)
            }
            SettingsGroup::Payment => {
                let values: PaymentValues = parse_values(&request.values)?;
                validate_clear_names(&request.clear, &[SECRET_WECHATPAY_API_V3_KEY])?;
                let secret_value = validate_optional_secret(
                    "wechatpay_api_v3_key",
                    values.wechatpay_api_v3_key.as_deref(),
                )?;
                if secret_value.is_some()
                    && request
                        .clear
                        .iter()
                        .any(|n| n == SECRET_WECHATPAY_API_V3_KEY)
                {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "clear",
                        "同一凭据不能同时写入与清除",
                    )]));
                }
                let patch = validate_payment(values)?;
                if secret_value.is_none() && request.clear.is_empty() && !patch.has_any() {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "values",
                        "至少提交一项变更（非密钥字段 / 新密钥 / clear）",
                    )]));
                }
                ShopParsed::Payment {
                    patch,
                    secret_value,
                }
            }
        };

        // 支付设置段：二次确认在事务外校验（Argon2 不占事务连接），失败写脱敏审计并接入限频。
        if group == SettingsGroup::Payment {
            self.confirm_current_password(
                session,
                request.current_password.as_deref(),
                request.request_id.as_deref(),
            )
            .await?;
        }

        let request_hash = quote_version_hash(&json!({
            "group": group.as_str(),
            "values": request.values,
            "confirm": request.confirm,
            "clear": request.clear,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;

            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    SETTINGS_SHOP_UPDATE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let before = self.settings.lock_shop_settings(&mut *tx).await?;
            let existing_payment = if group == SettingsGroup::Payment {
                self.settings
                    .find_secrets(&mut *tx, &[SECRET_WECHATPAY_API_V3_KEY.to_owned()])
                    .await?
                    .into_iter()
                    .next()
            } else {
                None
            };
            let before_secret_view = if group == SettingsGroup::Payment {
                let cipher = self.cipher()?;
                Some(secret_view(
                    cipher,
                    existing_payment.as_ref(),
                    SECRET_WECHATPAY_API_V3_KEY,
                ))
            } else {
                None
            };
            let before_values = audit_group_values(group, &before, before_secret_view.as_ref())?;
            let (after, payment_secret_meta, secret_audit) = match parsed {
                ShopParsed::Shop {
                    mut input,
                    logo_file_id,
                } => {
                    if let Some(file_id) = logo_file_id {
                        let file = self
                            .invoices
                            .find_file_basic(&mut *tx, file_id)
                            .await?
                            .ok_or_else(|| {
                                AppError::Validation(vec![FieldError::new(
                                    "logo_key",
                                    format!("Logo 文件不存在：/api/v1/files/{file_id}"),
                                )])
                            })?;
                        if file.visibility != "public"
                            || !file.mime.to_ascii_lowercase().starts_with("image/")
                        {
                            return Err(AppError::Validation(vec![FieldError::new(
                                "logo_key",
                                "logo_key 只接受公开的 image/* 文件",
                            )]));
                        }
                        input.logo_key = format!("/api/v1/files/{file_id}");
                    }
                    let after = self.settings.update_shop_info(&mut *tx, &input).await?;
                    (after, None, None)
                }
                ShopParsed::Trade(input) => {
                    let after = self
                        .settings
                        .update_trade_settings(&mut *tx, &input)
                        .await?;
                    (after, None, None)
                }
                ShopParsed::Payment {
                    patch,
                    secret_value,
                } => {
                    let cipher = self.cipher()?;
                    let existing = existing_payment.as_ref();
                    let clearing = request
                        .clear
                        .iter()
                        .any(|name| name == SECRET_WECHATPAY_API_V3_KEY);
                    let mut secret_audit = None;
                    if clearing {
                        let deleted = self
                            .settings
                            .delete_secret(&mut *tx, SECRET_WECHATPAY_API_V3_KEY)
                            .await?;
                        secret_audit = Some(SecretAudit {
                            field: SECRET_WECHATPAY_API_V3_KEY.to_owned(),
                            operation: if deleted { "cleared" } else { "cleared_noop" }.to_owned(),
                            masked: None,
                            configured: false,
                        });
                    } else if let Some(plain) = secret_value {
                        let encrypted = cipher.encrypt(SECRET_WECHATPAY_API_V3_KEY, &plain)?;
                        self.settings
                            .upsert_secret(
                                &mut *tx,
                                SECRET_WECHATPAY_API_V3_KEY,
                                &encrypted.cipher_text,
                                &encrypted.nonce,
                                encrypted.key_version,
                                Some(session.session.user_id.get()),
                            )
                            .await?;
                        secret_audit = Some(SecretAudit {
                            field: SECRET_WECHATPAY_API_V3_KEY.to_owned(),
                            operation: if existing.is_some() {
                                "replaced"
                            } else {
                                "set"
                            }
                            .to_owned(),
                            masked: Some(mask_secret(&plain)),
                            configured: true,
                        });
                    }
                    // clear 非空且没有新密钥时不动非密钥列；其余按可选补丁合并。
                    let has_new_secret =
                        secret_audit.as_ref().is_some_and(|audit| audit.configured);
                    let after = if clearing && !has_new_secret {
                        before.clone()
                    } else if patch.has_any() {
                        let input = patch.merge(&before);
                        self.settings
                            .update_payment_settings(&mut *tx, &input)
                            .await?
                    } else {
                        before.clone()
                    };
                    let meta = if clearing {
                        SecretView {
                            configured: false,
                            masked: None,
                            updated_at: None,
                        }
                    } else if let Some(audit) = secret_audit.as_ref() {
                        SecretView {
                            configured: audit.configured,
                            masked: audit.masked.clone(),
                            updated_at: None,
                        }
                    } else {
                        secret_view(cipher, existing, SECRET_WECHATPAY_API_V3_KEY)
                    };
                    (after, Some(meta), secret_audit)
                }
            };

            let after_values = audit_group_values(group, &after, payment_secret_meta.as_ref())?;
            let confirmation = if group == SettingsGroup::Payment {
                "password"
            } else {
                "explicit"
            };
            let mut audit = AuditEntry::ok("settings.updated", "shop_settings", Some(1));
            fill_actor(&mut audit, session, request.request_id.as_deref());
            audit.before_data = Some(json!({
                "group": group.as_str(),
                "values": before_values,
            }));
            audit.after_data = Some(json!({
                "group": group.as_str(),
                "values": after_values,
                "confirmation": confirmation,
            }));
            self.platform.append_audit(&mut *tx, &audit).await?;

            if let Some(secret_audit) = secret_audit {
                self.append_secret_audit(
                    &mut *tx,
                    session,
                    request.request_id.as_deref(),
                    &secret_audit,
                )
                .await?;
            }

            let body = match group {
                SettingsGroup::Shop | SettingsGroup::Trade => group_response(group, &after, None)?,
                SettingsGroup::Payment => {
                    let cipher = self.cipher()?;
                    let records = self
                        .settings
                        .find_secrets(&mut *tx, &[SECRET_WECHATPAY_API_V3_KEY.to_owned()])
                        .await?;
                    let secret = secret_view(cipher, records.first(), SECRET_WECHATPAY_API_V3_KEY);
                    group_response(group, &after, Some(&secret))?
                }
            };
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    SETTINGS_SHOP_UPDATE_SCOPE,
                    &request.idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        finish_value(tx, result).await
    }

    /// 读取小程序设置（`GET /admin/settings/miniprogram`）：AppID 明文 + AppSecret 掩码。
    pub async fn get_miniprogram_settings(
        &self,
        session: Option<&SessionView>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_read(session)?;
        let cipher = self.cipher()?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let settings = self.settings.load_shop_settings(&mut *tx).await?;
            let records = self
                .settings
                .find_secrets(&mut *tx, &[SECRET_MINIPROGRAM_APP_SECRET.to_owned()])
                .await?;
            let secret = secret_view(cipher, records.first(), SECRET_MINIPROGRAM_APP_SECRET);
            Ok(miniprogram_response(&settings, &secret))
        }
        .await;
        finish(tx, result).await
    }

    /// 写入/替换/清除小程序设置与凭据（`PUT /admin/settings/miniprogram`）。
    pub async fn update_miniprogram_settings(
        &self,
        session: Option<&SessionView>,
        request: &UpdateMiniprogramSettingsRequest,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_manage(session)?;
        if !request.confirm {
            self.audit_rejected(
                session,
                "settings.updated",
                "shop_settings",
                Some(1),
                json!({
                    "group": "miniprogram",
                    "reason": "confirmation_required",
                    "confirmation": "explicit",
                }),
                request.request_id.as_deref(),
            )
            .await;
            ensure_confirmed(request.confirm)?;
        }
        ensure_idempotency_key(&request.idempotency_key)?;
        let cipher = self.cipher()?;

        validate_clear_names(&request.clear, &["app_secret"])?;
        let app_id = match request.app_id.as_deref() {
            Some(raw) => Some(validate_app_id(raw)?),
            None => None,
        };
        let app_secret = validate_optional_secret("app_secret", request.app_secret.as_deref())?;
        if app_secret.is_some() && request.clear.iter().any(|name| name == "app_secret") {
            return Err(AppError::Validation(vec![FieldError::new(
                "clear",
                "同一凭据不能同时写入与清除",
            )]));
        }
        if app_id.is_none() && app_secret.is_none() && request.clear.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "values",
                "至少提交一项变更（app_id / app_secret / clear）",
            )]));
        }

        let request_hash = quote_version_hash(&json!({
            "app_id": request.app_id,
            "app_secret": request.app_secret,
            "clear": request.clear,
            "confirm": request.confirm,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    SETTINGS_MINIPROGRAM_UPDATE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let before = self.settings.lock_shop_settings(&mut *tx).await?;
            let existing = self
                .settings
                .find_secrets(&mut *tx, &[SECRET_MINIPROGRAM_APP_SECRET.to_owned()])
                .await?
                .into_iter()
                .next();

            if let Some(app_id) = app_id {
                let after = self
                    .settings
                    .update_miniprogram_app_id(&mut *tx, &app_id)
                    .await?;
                let mut audit = AuditEntry::ok("settings.updated", "shop_settings", Some(1));
                fill_actor(&mut audit, session, request.request_id.as_deref());
                audit.before_data = Some(json!({
                    "group": "miniprogram",
                    "values": { "app_id": before.miniprogram_app_id },
                }));
                audit.after_data = Some(json!({
                    "group": "miniprogram",
                    "values": { "app_id": after.miniprogram_app_id },
                    "confirmation": "explicit",
                }));
                self.platform.append_audit(&mut *tx, &audit).await?;
            }

            if request.clear.iter().any(|name| name == "app_secret") {
                let deleted = self
                    .settings
                    .delete_secret(&mut *tx, SECRET_MINIPROGRAM_APP_SECRET)
                    .await?;
                self.append_secret_audit(
                    &mut *tx,
                    session,
                    request.request_id.as_deref(),
                    &SecretAudit {
                        field: SECRET_MINIPROGRAM_APP_SECRET.to_owned(),
                        operation: if deleted { "cleared" } else { "cleared_noop" }.to_owned(),
                        masked: None,
                        configured: false,
                    },
                )
                .await?;
            } else if let Some(plain) = app_secret {
                let encrypted = cipher.encrypt(SECRET_MINIPROGRAM_APP_SECRET, &plain)?;
                self.settings
                    .upsert_secret(
                        &mut *tx,
                        SECRET_MINIPROGRAM_APP_SECRET,
                        &encrypted.cipher_text,
                        &encrypted.nonce,
                        encrypted.key_version,
                        Some(session.session.user_id.get()),
                    )
                    .await?;
                self.append_secret_audit(
                    &mut *tx,
                    session,
                    request.request_id.as_deref(),
                    &SecretAudit {
                        field: SECRET_MINIPROGRAM_APP_SECRET.to_owned(),
                        operation: if existing.is_some() {
                            "replaced"
                        } else {
                            "set"
                        }
                        .to_owned(),
                        masked: Some(mask_secret(&plain)),
                        configured: true,
                    },
                )
                .await?;
            }

            let settings = self.settings.load_shop_settings(&mut *tx).await?;
            let records = self
                .settings
                .find_secrets(&mut *tx, &[SECRET_MINIPROGRAM_APP_SECRET.to_owned()])
                .await?;
            let secret = secret_view(cipher, records.first(), SECRET_MINIPROGRAM_APP_SECRET);
            let body = miniprogram_response(&settings, &secret);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    SETTINGS_MINIPROGRAM_UPDATE_SCOPE,
                    &request.idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        finish_value(tx, result).await
    }

    /// 读取地图凭据（`GET /admin/settings/map`）：只回掩码/已配置。
    pub async fn get_map_settings(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_read(session)?;
        let cipher = self.cipher()?;
        let names = map_secret_names();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let records = self.settings.find_secrets(&mut *tx, &names).await?;
            let amap_key = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_KEY),
                SECRET_AMAP_KEY,
            );
            let security_code = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_SECURITY_CODE),
                SECRET_AMAP_SECURITY_CODE,
            );
            Ok(map_response(&amap_key, &security_code))
        }
        .await;
        finish(tx, result).await
    }

    /// 写入/替换/清除地图凭据（`PUT /admin/settings/map`）。
    pub async fn update_map_settings(
        &self,
        session: Option<&SessionView>,
        request: &UpdateMapSettingsRequest,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_manage(session)?;
        if !request.confirm {
            self.audit_rejected(
                session,
                "secret.updated",
                "app_secret",
                None,
                json!({
                    "group": "map",
                    "reason": "confirmation_required",
                    "confirmation": "explicit",
                }),
                request.request_id.as_deref(),
            )
            .await;
            ensure_confirmed(request.confirm)?;
        }
        ensure_idempotency_key(&request.idempotency_key)?;
        let cipher = self.cipher()?;

        let allowed = [SECRET_AMAP_KEY, SECRET_AMAP_SECURITY_CODE];
        validate_clear_names(&request.clear, &allowed)?;
        let amap_key = validate_optional_secret(SECRET_AMAP_KEY, request.amap_key.as_deref())?;
        let security_code = validate_optional_secret(
            SECRET_AMAP_SECURITY_CODE,
            request.amap_security_code.as_deref(),
        )?;
        for (name, value) in [
            (SECRET_AMAP_KEY, amap_key.as_ref()),
            (SECRET_AMAP_SECURITY_CODE, security_code.as_ref()),
        ] {
            if value.is_some() && request.clear.iter().any(|cleared| cleared == name) {
                return Err(AppError::Validation(vec![FieldError::new(
                    "clear",
                    format!("凭据 {name} 不能同时写入与清除"),
                )]));
            }
        }
        if amap_key.is_none() && security_code.is_none() && request.clear.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "values",
                "至少提交一项变更（amap_key / amap_security_code / clear）",
            )]));
        }

        let request_hash = quote_version_hash(&json!({
            "amap_key": request.amap_key,
            "amap_security_code": request.amap_security_code,
            "clear": request.clear,
            "confirm": request.confirm,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    SETTINGS_MAP_UPDATE_SCOPE,
                    &request.idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let _locked = self.settings.lock_shop_settings(&mut *tx).await?;
            let existing = self
                .settings
                .find_secrets(&mut *tx, &map_secret_names())
                .await?;
            // 多行 app_secrets 操作统一按 name 字典序（在 shop_settings 统一锁下串行，避免 40P01）。
            let mut clear_sorted = request.clear.clone();
            clear_sorted.sort();
            for name in &clear_sorted {
                let deleted = self.settings.delete_secret(&mut *tx, name).await?;
                self.append_secret_audit(
                    &mut *tx,
                    session,
                    request.request_id.as_deref(),
                    &SecretAudit {
                        field: name.clone(),
                        operation: if deleted { "cleared" } else { "cleared_noop" }.to_owned(),
                        masked: None,
                        configured: false,
                    },
                )
                .await?;
            }
            for (name, value) in [
                (SECRET_AMAP_KEY, amap_key),
                (SECRET_AMAP_SECURITY_CODE, security_code),
            ] {
                if let Some(plain) = value {
                    let encrypted = cipher.encrypt(name, &plain)?;
                    self.settings
                        .upsert_secret(
                            &mut *tx,
                            name,
                            &encrypted.cipher_text,
                            &encrypted.nonce,
                            encrypted.key_version,
                            Some(session.session.user_id.get()),
                        )
                        .await?;
                    self.append_secret_audit(
                        &mut *tx,
                        session,
                        request.request_id.as_deref(),
                        &SecretAudit {
                            field: name.to_owned(),
                            operation: if find_record(&existing, name).is_some() {
                                "replaced"
                            } else {
                                "set"
                            }
                            .to_owned(),
                            masked: Some(mask_secret(&plain)),
                            configured: true,
                        },
                    )
                    .await?;
                }
            }

            let records = self
                .settings
                .find_secrets(&mut *tx, &map_secret_names())
                .await?;
            let amap_key_view = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_KEY),
                SECRET_AMAP_KEY,
            );
            let security_view = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_SECURITY_CODE),
                SECRET_AMAP_SECURITY_CODE,
            );
            let body = map_response(&amap_key_view, &security_view);
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    SETTINGS_MAP_UPDATE_SCOPE,
                    &request.idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        finish_value(tx, result).await
    }

    /// 服务端内部解密路径（小程序登录 / 地图代理等内部调用使用）。
    ///
    /// **禁止挂到任何 HTTP 路由**：后台接口只能回掩码/已配置。
    pub async fn reveal_secret_internal(&self, name: &str) -> Result<String, AppError> {
        if !all_secret_names().contains(&name) {
            return Err(AppError::NotFound);
        }
        let cipher = self.cipher()?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let records = self
                .settings
                .find_secrets(&mut *tx, &[name.to_owned()])
                .await?;
            let record = records.first().ok_or(AppError::NotFound)?;
            cipher.decrypt(name, &record.cipher_text, &record.nonce, record.key_version)
        }
        .await;
        finish(tx, result).await
    }

    fn cipher(&self) -> Result<&SecretCipher, AppError> {
        self.cipher
            .as_deref()
            .ok_or_else(|| AppError::Internal("未配置凭据主密钥".to_owned()))
    }

    async fn append_secret_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        audit: &SecretAudit,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok("secret.updated", "app_secret", None);
        fill_actor(&mut entry, session, request_id);
        // 只记字段名、操作、掩码与配置状态；绝不放明文（也不放密文）。
        entry.after_data = Some(json!({
            "field": audit.field,
            "operation": audit.operation,
            "masked": audit.masked,
            "configured": audit.configured,
        }));
        entry.result = AuditResult::Ok;
        self.platform.append_audit(tx, &entry).await
    }

    /// 支付段当前登录密码二次确认：
    /// - Argon2 校验在 `uow.begin()` 之外执行，不占事务连接；
    /// - 复用登录失败限频口径（60s 窗口 / 10 次上限，超限 429 + Retry-After）；
    /// - 失败写独立事务脱敏审计 `settings.confirm.denied`（只记操作者、目标与原因，绝不记口令）。
    async fn confirm_current_password(
        &self,
        session: &SessionView,
        password: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        confirm_current_password_shared(
            self.uow.as_ref(),
            self.platform.as_ref(),
            self.identity.as_ref(),
            session,
            password,
            request_id,
        )
        .await
    }

    /// 二次确认失败（confirm=false / 密码错）写拒绝审计：独立事务提交，
    /// 只记分组与原因，绝不含口令、凭据或设置值。
    async fn audit_rejected(
        &self,
        session: &SessionView,
        action: &str,
        object_type: &str,
        object_id: Option<i64>,
        after_data: Value,
        request_id: Option<&str>,
    ) {
        let mut tx = match self.uow.begin().await {
            Ok(tx) => tx,
            Err(err) => {
                warn!(error = %err, action, "写二次确认拒绝审计时开启事务失败");
                return;
            }
        };
        let mut entry = AuditEntry::ok(action, object_type, object_id);
        fill_actor(&mut entry, session, request_id);
        entry.result = AuditResult::Failed;
        entry.after_data = Some(after_data);
        if let Err(err) = self.platform.append_audit(&mut *tx, &entry).await {
            warn!(error = %err, action, "写二次确认拒绝审计失败");
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "拒绝审计失败后回滚也失败");
            }
            return;
        }
        if let Err(err) = tx.commit().await {
            warn!(error = %err, action, "提交二次确认拒绝审计失败");
        }
    }
}

enum ShopParsed {
    Shop {
        input: ShopInfoUpdate,
        logo_file_id: Option<i64>,
    },
    Trade(TradeSettingsUpdate),
    Payment {
        patch: PaymentPatch,
        secret_value: Option<String>,
    },
}

#[derive(Default)]
struct PaymentPatch {
    cod_enabled: Option<bool>,
    online_pay_enabled: Option<bool>,
    wechat_mch_id: Option<String>,
    notify_url: Option<String>,
}

impl PaymentPatch {
    fn has_any(&self) -> bool {
        self.cod_enabled.is_some()
            || self.online_pay_enabled.is_some()
            || self.wechat_mch_id.is_some()
            || self.notify_url.is_some()
    }

    fn merge(&self, current: &ShopSettingsRecord) -> PaymentSettingsUpdate {
        PaymentSettingsUpdate {
            cod_enabled: self.cod_enabled.unwrap_or(current.cod_enabled),
            online_pay_enabled: self
                .online_pay_enabled
                .unwrap_or(current.online_pay_enabled),
            wechat_mch_id: self
                .wechat_mch_id
                .clone()
                .unwrap_or_else(|| current.wechat_mch_id.clone()),
            notify_url: self
                .notify_url
                .clone()
                .unwrap_or_else(|| current.notify_url.clone()),
        }
    }
}

struct SecretAudit {
    field: String,
    operation: String,
    masked: Option<String>,
    configured: bool,
}

#[derive(Debug, Clone)]
struct SecretView {
    configured: bool,
    masked: Option<String>,
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// 凭据只读视图：解密失败（例如轮换后旧密钥已移除）时降级为
/// `configured=true, masked=None`，不 500、不泄漏、不阻断 clear / 非凭据字段写入。
fn secret_view(cipher: &SecretCipher, record: Option<&SecretRecord>, name: &str) -> SecretView {
    match record {
        Some(record) => {
            let masked = cipher
                .decrypt(name, &record.cipher_text, &record.nonce, record.key_version)
                .ok()
                .map(|plain| mask_secret(&plain));
            SecretView {
                configured: true,
                masked,
                updated_at: Some(record.updated_at),
            }
        }
        None => SecretView {
            configured: false,
            masked: None,
            updated_at: None,
        },
    }
}

fn find_record<'a>(records: &'a [SecretRecord], name: &str) -> Option<&'a SecretRecord> {
    records.iter().find(|record| record.name == name)
}

fn all_secret_names() -> [&'static str; 4] {
    [
        SECRET_MINIPROGRAM_APP_SECRET,
        SECRET_AMAP_KEY,
        SECRET_AMAP_SECURITY_CODE,
        SECRET_WECHATPAY_API_V3_KEY,
    ]
}

fn map_secret_names() -> Vec<String> {
    vec![
        SECRET_AMAP_KEY.to_owned(),
        SECRET_AMAP_SECURITY_CODE.to_owned(),
    ]
}

fn ensure_settings_read(session: &SessionView) -> Result<(), AppError> {
    // R1.1：旧 GET 只读允许 settings.manage 或 settings.credentials.manage（任一），仅限 Staff。
    if session.session.identity_kind != IdentityKind::Staff
        || (!session.group.has_permission(SETTINGS_MANAGE_PERMISSION)
            && !session.group.has_permission("settings.credentials.manage"))
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn ensure_settings_manage(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Staff
        || !session.group.has_permission(SETTINGS_MANAGE_PERMISSION)
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn ensure_confirmed(confirm: bool) -> Result<(), AppError> {
    if !confirm {
        return Err(AppError::Validation(vec![FieldError::new(
            "confirm",
            "写操作必须显式二次确认（confirm=true）",
        )]));
    }
    Ok(())
}

fn ensure_idempotency_key(key: &str) -> Result<(), AppError> {
    if key.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "Idempotency-Key",
            "写操作必须携带 Idempotency-Key",
        )]));
    }
    Ok(())
}

fn ensure_no_clear(clear: &[String]) -> Result<(), AppError> {
    if !clear.is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "clear",
            "该设置分组不含凭据项，不支持 clear",
        )]));
    }
    Ok(())
}

fn validate_clear_names(clear: &[String], allowed: &[&str]) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for name in clear {
        if !allowed.contains(&name.as_str()) {
            errors.push(FieldError::new(
                "clear",
                format!("不支持的凭据名称：{name}"),
            ));
        } else if !seen.insert(name.as_str()) {
            errors.push(FieldError::new("clear", format!("凭据名称重复：{name}")));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn parse_values<T: for<'de> Deserialize<'de>>(value: &Value) -> Result<T, AppError> {
    serde_json::from_value(value.clone())
        .map_err(|_| AppError::Validation(vec![FieldError::new("values", "字段缺失或类型非法")]))
}

fn validate_shop_info(values: ShopInfoValues) -> Result<(ShopInfoUpdate, Option<i64>), AppError> {
    let shop_name = values.shop_name.trim().to_owned();
    let service_phone = values.service_phone.trim().to_owned();
    let service_note = values.service_note.trim().to_owned();
    let logo_key = values.logo_key.trim().to_owned();
    let address = values.address.trim().to_owned();
    let business_hours = values.business_hours.trim().to_owned();
    let notice = values.notice.trim().to_owned();
    let mut errors = Vec::new();
    check_chars(&mut errors, "shop_name", &shop_name, 0, 100, true);
    check_chars(&mut errors, "service_phone", &service_phone, 0, 30, true);
    check_chars(&mut errors, "service_note", &service_note, 0, 500, true);
    check_chars(&mut errors, "address", &address, 0, 200, true);
    check_chars(&mut errors, "business_hours", &business_hours, 0, 100, true);
    check_chars(&mut errors, "notice", &notice, 0, 1000, true);
    let logo_file_id = match parse_logo_key(&logo_key) {
        Ok(file_id) => file_id,
        Err(err) => {
            errors.push(err);
            None
        }
    };
    if errors.is_empty() {
        Ok((
            ShopInfoUpdate {
                shop_name,
                service_phone,
                service_note,
                logo_key,
                address,
                business_hours,
                notice,
            },
            logo_file_id,
        ))
    } else {
        Err(AppError::Validation(errors))
    }
}

/// Logo 键对齐商品图口径：只接受空串或 `/api/v1/files/<正整数>`；
/// 禁 `..`、反斜杠、控制字符、非白名单 scheme；文件存在性与 image/* 在事务内校验。
fn parse_logo_key(raw: &str) -> Result<Option<i64>, FieldError> {
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.chars().any(|ch| ch.is_control())
        || raw.contains('\0')
        || raw.contains("..")
        || raw.contains('\\')
    {
        return Err(FieldError::new("logo_key", "Logo 键包含非法字符或路径"));
    }
    let Some(id_raw) = raw.strip_prefix("/api/v1/files/") else {
        return Err(FieldError::new(
            "logo_key",
            "Logo 键只接受 /api/v1/files/<文件id>",
        ));
    };
    if id_raw.is_empty() || !id_raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(FieldError::new(
            "logo_key",
            "Logo 键只接受 /api/v1/files/<正整数文件id>",
        ));
    }
    let file_id = id_raw
        .parse::<i64>()
        .map_err(|_| FieldError::new("logo_key", "Logo 键只接受 /api/v1/files/<正整数文件id>"))?;
    if file_id <= 0 {
        return Err(FieldError::new(
            "logo_key",
            "Logo 键只接受 /api/v1/files/<正整数文件id>",
        ));
    }
    Ok(Some(file_id))
}

fn validate_trade(values: TradeValues) -> Result<TradeSettingsUpdate, AppError> {
    let mut errors = Vec::new();
    if values.min_order_cent < 0 {
        errors.push(FieldError::new("min_order_cent", "起送额不能为负数"));
    }
    if !(1..=1440).contains(&values.pay_timeout_minutes) {
        errors.push(FieldError::new(
            "pay_timeout_minutes",
            "关单时长必须在 1 到 1440 分钟之间",
        ));
    }
    if !(0..=365).contains(&values.after_sale_days) {
        errors.push(FieldError::new(
            "after_sale_days",
            "售后天数必须在 0 到 365 天之间",
        ));
    }
    if !(0..=365).contains(&values.auto_confirm_days) {
        errors.push(FieldError::new(
            "auto_confirm_days",
            "自动确认收货天数必须在 0 到 365 天之间",
        ));
    }
    if !(1..=365).contains(&values.cod_reminder_days) {
        errors.push(FieldError::new(
            "cod_reminder_days",
            "代收未出库提醒天数必须在 1 到 365 天之间",
        ));
    }
    if errors.is_empty() {
        Ok(TradeSettingsUpdate {
            min_order_cent: values.min_order_cent,
            pay_timeout_minutes: values.pay_timeout_minutes,
            after_sale_days: values.after_sale_days,
            auto_confirm_days: values.auto_confirm_days,
            cod_reminder_days: values.cod_reminder_days,
        })
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_payment(values: PaymentValues) -> Result<PaymentPatch, AppError> {
    let mut errors = Vec::new();
    let wechat_mch_id = match values.wechat_mch_id.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            validate_identifier_field(&mut errors, "wechat_mch_id", trimmed, 64);
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let notify_url = match values.notify_url.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if let Err(message) = validate_notify_url(trimmed) {
                errors.push(FieldError::new("notify_url", message));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    if errors.is_empty() {
        Ok(PaymentPatch {
            cod_enabled: values.cod_enabled,
            online_pay_enabled: values.online_pay_enabled,
            wechat_mch_id,
            notify_url,
        })
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_app_id(raw: &str) -> Result<String, AppError> {
    let app_id = raw.trim().to_owned();
    let mut errors = Vec::new();
    validate_identifier_field(&mut errors, "app_id", &app_id, MAX_APP_ID_CHARS);
    if errors.is_empty() {
        Ok(app_id)
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 标识类字段（app_id / wechat_mch_id）：长度上限 + ASCII 字母数字与 `_ -` + 禁控制字符/NUL。
fn validate_identifier_field(errors: &mut Vec<FieldError>, field: &str, value: &str, max: usize) {
    if value.chars().count() > max {
        errors.push(FieldError::new(field, format!("长度不能超过 {max} 个字符")));
        return;
    }
    if value
        .chars()
        .any(|ch| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
    {
        errors.push(FieldError::new(
            field,
            "只允许 ASCII 字母、数字与 _ -，不得包含控制字符或空格",
        ));
    }
}

/// 回调地址：仅 https、合法 URL、禁控制字符/NUL、预检内网/回环/链路本地地址。
fn validate_notify_url(raw: &str) -> Result<(), String> {
    if raw.is_empty() {
        return Ok(());
    }
    if raw.chars().any(char::is_control)
        || raw.contains('\0')
        || raw.chars().any(char::is_whitespace)
    {
        return Err("回调地址不得包含控制字符或空白".to_owned());
    }
    if raw.len() > 500 {
        return Err("回调地址长度不能超过 500 个字符".to_owned());
    }
    let parsed = url::Url::parse(raw).map_err(|_| "回调地址不是合法 URL".to_owned())?;
    if parsed.scheme() != "https" {
        return Err("回调地址只允许 https://".to_owned());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("回调地址不得包含用户信息".to_owned());
    }
    let Some(host) = parsed.host() else {
        return Err("回调地址缺少主机名".to_owned());
    };
    match host {
        url::Host::Domain(domain) => {
            // 尾点域名统一口径：去尾点、小写、拒绝空标签/连续点（`localhost.` 与 `localhost` 同判）。
            let Some(lowered) = normalize_domain_host(domain) else {
                return Err("回调地址域名不合法".to_owned());
            };
            if lowered == "localhost" || lowered.ends_with(".localhost") || !lowered.contains('.') {
                return Err("回调地址不得指向本机或内网域名".to_owned());
            }
        }
        url::Host::Ipv4(ip) => {
            if is_blocked_ipv4(ip) {
                return Err("回调地址不得指向内网/回环/链路本地地址".to_owned());
            }
        }
        url::Host::Ipv6(ip) => {
            if is_blocked_ipv6(ip) {
                return Err("回调地址不得指向内网/回环/链路本地地址".to_owned());
            }
        }
    }
    Ok(())
}

/// 域名统一口径：去尾点（含多个）、小写；空串、首点、连续空标签一律视为非法。
fn normalize_domain_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if lowered.starts_with('.') || lowered.contains("..") {
        return None;
    }
    Some(lowered)
}

fn is_blocked_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || octets[0] == 0
        || (octets[0] == 100 && (64..=127).contains(&octets[1])) // CGNAT 100.64.0.0/10
        || (octets[0] == 198 && (18..=19).contains(&octets[1])) // 基准测试 198.18.0.0/15
}

fn is_blocked_ipv6(ip: std::net::Ipv6Addr) -> bool {
    let segments = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (segments[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (segments[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        || (segments[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local（已弃用保留段）
        || segments[0] == 0x2002 // 6to4 2002::/16（内嵌 IPv4）
        || (segments[0] == 0x0064
            && segments[1] == 0xff9b
            && segments[2..6].iter().all(|segment| *segment == 0)) // NAT64 64:ff9b::/96
        || (segments[0] == 0x0064
            && segments[1] == 0xff9b
            && segments[2] == 0x0001) // RFC 8215 本地翻译前缀 64:ff9b:1::/48
        // RFC 8215 / RFC 2765 IPv4-translated 前缀 ::ffff:0:0:0/96（内嵌 IPv4 位于末 32 位）
        || (segments[..4].iter().all(|segment| *segment == 0)
            && segments[4] == 0xffff
            && segments[5] == 0)
        // ::a.b.c.d（IPv4-compatible）与 ::ffff:a.b.c.d（IPv4-mapped）统一按内嵌 IPv4 判定
        // （`to_ipv4()` 同时覆盖两者，不只 `to_ipv4_mapped()`）。
        || ip.to_ipv4().is_some_and(is_blocked_ipv4)
}

fn validate_optional_secret(field: &str, raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            field,
            "凭据内容不能为空；清除请使用 clear",
        )]));
    }
    let mut errors = Vec::new();
    check_chars(&mut errors, field, trimmed, 1, MAX_SECRET_CHARS, true);
    if errors.is_empty() {
        Ok(Some(trimmed.to_owned()))
    } else {
        Err(AppError::Validation(errors))
    }
}

fn check_chars(
    errors: &mut Vec<FieldError>,
    field: &str,
    value: &str,
    min: usize,
    max: usize,
    reject_control: bool,
) {
    if value.contains('\0') {
        errors.push(FieldError::new(field, "包含非法空字符 U+0000"));
        return;
    }
    let count = value.chars().count();
    if count < min || count > max {
        errors.push(FieldError::new(
            field,
            format!("长度必须在 {min} 到 {max} 个字符之间"),
        ));
        return;
    }
    if reject_control && value.chars().any(char::is_control) {
        errors.push(FieldError::new(field, "包含非法控制字符"));
    }
}

fn group_values(
    group: SettingsGroup,
    settings: &ShopSettingsRecord,
    payment_secret: Option<&SecretView>,
) -> Result<Value, AppError> {
    match group {
        SettingsGroup::Shop => Ok(json!({
            "shop_name": settings.shop_name,
            "service_phone": settings.service_phone,
            "service_note": settings.service_note,
            "logo_key": settings.logo_key,
            "address": settings.address,
            "business_hours": settings.business_hours,
            "notice": settings.notice,
        })),
        SettingsGroup::Trade => Ok(json!({
            "min_order_cent": settings.min_order_cent,
            "pay_timeout_minutes": settings.pay_timeout_minutes,
            "after_sale_days": settings.after_sale_days,
            "auto_confirm_days": settings.auto_confirm_days,
            "cod_reminder_days": settings.cod_reminder_days,
        })),
        SettingsGroup::Payment => {
            let secret = payment_secret.cloned().unwrap_or(SecretView {
                configured: false,
                masked: None,
                updated_at: None,
            });
            Ok(json!({
                "cod_enabled": settings.cod_enabled,
                "online_pay_enabled": settings.online_pay_enabled,
                "wechat_mch_id": settings.wechat_mch_id,
                "notify_url": settings.notify_url,
                "wechatpay_api_v3_key_configured": secret.configured,
                "wechatpay_api_v3_key_masked": secret.masked,
                "wechatpay_api_v3_key_updated_at": secret.updated_at,
            }))
        }
    }
}

/// 审计用分组快照：支付段 `notify_url` 只留 host（路径/查询掩掉）、`wechat_mch_id` 掩码；
/// 响应仍返回完整非密钥值供后台编辑。
fn audit_group_values(
    group: SettingsGroup,
    settings: &ShopSettingsRecord,
    payment_secret: Option<&SecretView>,
) -> Result<Value, AppError> {
    let mut values = group_values(group, settings, payment_secret)?;
    if group == SettingsGroup::Payment {
        if let Some(object) = values.as_object_mut() {
            let notify_url = settings.notify_url.trim();
            object.insert(
                "notify_url".to_owned(),
                Value::String(mask_notify_url_host(notify_url)),
            );
            object.insert(
                "wechat_mch_id".to_owned(),
                Value::String(mask_mch_id(&settings.wechat_mch_id)),
            );
        }
    }
    Ok(values)
}

fn mask_notify_url_host(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    url::Url::parse(raw)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .map(|host| {
            // 与校验同口径：尾点域名去尾点并小写，避免审计里同一 host 出现两种写法。
            host.trim_end_matches('.').to_ascii_lowercase()
        })
        .unwrap_or_else(|| "***".to_owned())
}

fn mask_mch_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    mask_secret(trimmed)
}

fn group_response(
    group: SettingsGroup,
    settings: &ShopSettingsRecord,
    payment_secret: Option<&SecretView>,
) -> Result<Value, AppError> {
    Ok(json!({
        "group": group.as_str(),
        "values": group_values(group, settings, payment_secret)?,
        "updated_at": settings.updated_at,
    }))
}

fn miniprogram_response(settings: &ShopSettingsRecord, secret: &SecretView) -> Value {
    json!({
        "app_id": settings.miniprogram_app_id,
        "app_secret_configured": secret.configured,
        "app_secret_masked": secret.masked,
        "app_secret_updated_at": secret.updated_at,
    })
}

fn map_response(amap_key: &SecretView, security_code: &SecretView) -> Value {
    json!({
        "amap_key_configured": amap_key.configured,
        "amap_key_masked": amap_key.masked,
        "amap_key_updated_at": amap_key.updated_at,
        "amap_security_code_configured": security_code.configured,
        "amap_security_code_masked": security_code.masked,
        "amap_security_code_updated_at": security_code.updated_at,
    })
}

fn fill_actor(audit: &mut AuditEntry, session: &SessionView, request_id: Option<&str>) {
    audit.actor_user_id = Some(session.session.user_id);
    audit.actor_identity = Some(format!(
        "{}:{}",
        session.session.identity_kind.as_str(),
        session.session.identity_code
    ));
    audit.result = AuditResult::Ok;
    audit.request_id = request_id.map(str::to_owned);
}

/// 支付段当前登录密码二次确认（供设置直写与新草稿/发布链路共用）：
/// - Argon2 校验在事务外执行，不占事务连接；
/// - 复用登录失败限频口径（60s 窗口 / 10 次上限，超限 429 + Retry-After）；
/// - 失败写独立事务 `settings.confirm.denied` 审计（绝不记口令明文）。
pub async fn confirm_current_password_shared(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    identity: &IdentityFacade,
    session: &SessionView,
    password: Option<&str>,
    request_id: Option<&str>,
) -> Result<(), AppError> {
    let subject = format!("settings.confirm:{}", session.session.identity_code);
    if let Some(state) = platform
        .peek_rate_limit(&subject, "settings.confirm", LOGIN_WINDOW_SECONDS)
        .await?
    {
        if is_locked_out(state.hits) {
            let retry_after_seconds = lock_seconds(state.hits, state.retry_after_seconds);
            write_confirm_denied_audit(
                uow,
                platform,
                session,
                ConfirmDenyReason::Locked,
                Some(retry_after_seconds),
                request_id,
            )
            .await;
            return Err(AppError::RateLimited {
                retry_after_seconds,
            });
        }
    }

    // 与登录口径对齐：口令不做 trim（首尾空白属于口令本身）。
    let Some(password) = password.filter(|value| !value.is_empty()) else {
        write_confirm_denied_audit(
            uow,
            platform,
            session,
            ConfirmDenyReason::Required,
            None,
            request_id,
        )
        .await;
        return Err(AppError::Validation(vec![FieldError::new(
            "current_password",
            "required",
        )]));
    };

    // 只读事务取口令摘要，随后立即回滚释放连接；Argon2 校验在事务外执行。
    let hash = {
        let mut tx = uow.begin().await?;
        let result = identity
            .find_staff_password_hash(&mut *tx, session.session.identity_id)
            .await;
        if let Err(err) = tx.rollback().await {
            warn!(error = %err, "读取口令摘要后回滚失败");
        }
        result?
    };
    let valid = hash
        .as_deref()
        .is_some_and(|hash| verify_password(password, hash));
    if !valid {
        let outcome = platform
            .hit_rate_limit(
                &subject,
                "settings.confirm",
                LOGIN_WINDOW_SECONDS,
                LOGIN_FAILURE_LIMIT,
            )
            .await?;
        if is_locked_out(outcome.hits) {
            let retry_after_seconds = lock_seconds(outcome.hits, outcome.retry_after_seconds);
            write_confirm_denied_audit(
                uow,
                platform,
                session,
                ConfirmDenyReason::Locked,
                Some(retry_after_seconds),
                request_id,
            )
            .await;
            return Err(AppError::RateLimited {
                retry_after_seconds,
            });
        }
        write_confirm_denied_audit(
            uow,
            platform,
            session,
            ConfirmDenyReason::Incorrect,
            None,
            request_id,
        )
        .await;
        return Err(AppError::Validation(vec![FieldError::new(
            "current_password",
            "incorrect",
        )]));
    }
    platform
        .clear_rate_limit(&subject, "settings.confirm")
        .await?;
    Ok(())
}

async fn write_confirm_denied_audit(
    uow: &dyn UnitOfWork,
    platform: &PlatformFacade,
    session: &SessionView,
    reason_code: ConfirmDenyReason,
    retry_after_seconds: Option<u64>,
    request_id: Option<&str>,
) {
    let dto = ConfigAuditDTO::SettingsConfirmDenied {
        reason_code,
        retry_after_seconds,
    };
    let payload = match dto.to_audit_json("failed") {
        Ok(value) => value,
        Err(err) => {
            warn!(error = err, "构造 settings.confirm.denied 审计载荷失败");
            return;
        }
    };

    let mut tx = match uow.begin().await {
        Ok(tx) => tx,
        Err(err) => {
            warn!(error = %err, "写口令确认拒绝审计时开启事务失败");
            return;
        }
    };
    let mut entry = AuditEntry::ok("settings.confirm.denied", "shop_settings", Some(1));
    fill_actor(&mut entry, session, request_id);
    entry.result = AuditResult::Failed;
    entry.after_data = Some(payload);
    if let Err(err) = platform.append_audit(&mut *tx, &entry).await {
        warn!(error = %err, "写口令确认拒绝审计失败");
        if let Err(rollback_err) = tx.rollback().await {
            warn!(error = %rollback_err, "口令确认拒绝审计回滚也失败");
        }
        return;
    }
    if let Err(err) = tx.commit().await {
        warn!(error = %err, "提交口令确认拒绝审计失败");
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
                warn!(error = %rollback_err, "设置用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

async fn finish_value<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<(T, bool), AppError>,
) -> Result<(T, bool), AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "设置写入用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notify_url_only_accepts_public_https() {
        assert!(validate_notify_url("").is_ok());
        assert!(validate_notify_url("https://mall.example.com/api/v1/cb").is_ok());
        // 尾点域名与无尾点同判（公网域名通过、localhost. 拒绝）
        assert!(validate_notify_url("https://mall.example.com./api/v1/cb").is_ok());
        assert!(validate_notify_url("https://LOCALHOST./cb").is_err());
        assert!(validate_notify_url("https://mall..example.com/cb").is_err());
        for bad in [
            "http://mall.example.com/cb",
            "https://127.0.0.1/cb",
            "https://10.0.0.1/cb",
            "https://192.168.1.10/cb",
            "https://169.254.169.254/latest",
            "https://198.18.0.1/cb",
            "https://198.19.255.254/cb",
            "https://[::1]/cb",
            "https://localhost/cb",
            "https://singlelabel/cb",
            "https://mall.example.com/\u{0000}",
            "https://mall.example.com/cb?x=1 2",
            // IPv6 内嵌 IPv4 与保留段
            "https://[::127.0.0.1]/cb",
            "https://[::10.0.0.1]/cb",
            "https://[::ffff:127.0.0.1]/cb",
            "https://[::ffff:192.168.1.10]/cb",
            "https://[::ffff:0:127.0.0.1]/cb",
            "https://[64:ff9b::127.0.0.1]/cb",
            "https://[64:ff9b::10.0.0.1]/cb",
            "https://[64:ff9b:1::127.0.0.1]/cb",
            "https://[2002:7f00:1::]/cb",
            "https://[2002:a00:1::]/cb",
            "https://[fec0::1]/cb",
        ] {
            assert!(validate_notify_url(bad).is_err(), "应拒绝：{bad}");
        }
        // 公网 IPv6 仍允许（不误伤全局单播）
        assert!(validate_notify_url("https://[2001:4860:4860::8888]/cb").is_ok());
    }

    #[test]
    fn trailing_dot_domain_normalization_is_uniform() {
        assert_eq!(
            normalize_domain_host("Mall.Example.COM."),
            Some("mall.example.com".to_owned())
        );
        assert_eq!(
            normalize_domain_host("mall.example.com.."),
            Some("mall.example.com".to_owned())
        );
        assert_eq!(normalize_domain_host("."), None);
        assert_eq!(normalize_domain_host(".example.com"), None);
        assert_eq!(normalize_domain_host("a..b.com"), None);
    }

    #[test]
    fn logo_key_accepts_only_controlled_file_path() {
        assert_eq!(parse_logo_key("").unwrap(), None);
        assert_eq!(parse_logo_key("/api/v1/files/42").unwrap(), Some(42));
        for bad in [
            "https://evil.example/logo.png",
            "../secret.png",
            "/api/v1/files/../1",
            "/api/v1/files/1\\2",
            "/api/v1/files/abc",
            "/api/v1/files/0",
            "/files/42",
        ] {
            assert!(parse_logo_key(bad).is_err(), "应拒绝：{bad}");
        }
    }

    #[test]
    fn audit_masks_notify_url_and_mch_id() {
        assert_eq!(
            mask_notify_url_host("https://mall.example.com/api/v1/callbacks/wechatpay/order?a=1"),
            "mall.example.com"
        );
        assert_eq!(mask_notify_url_host(""), "");
        assert_eq!(mask_mch_id("1900000025"), "****0025");
        assert_eq!(mask_mch_id("1234"), "****");
        assert_eq!(mask_mch_id(""), "");
    }

    #[test]
    fn identifier_fields_reject_control_and_non_ascii() {
        let mut errors = Vec::new();
        validate_identifier_field(&mut errors, "app_id", "wx1234_ab-C", 64);
        assert!(errors.is_empty());
        for bad in ["wx 123", "wx\u{0000}", "wx!@#", "wx中文"] {
            let mut errors = Vec::new();
            validate_identifier_field(&mut errors, "app_id", bad, 64);
            assert!(!errors.is_empty(), "应拒绝：{bad}");
        }
    }
}
