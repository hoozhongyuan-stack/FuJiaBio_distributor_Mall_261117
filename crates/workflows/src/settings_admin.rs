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
use b2b_modules::{
    AuditEntry, AuditResult, IdempotencyOutcome, IdentityFacade, IdentityKind,
    PaymentSettingsUpdate, PlatformFacade, SecretRecord, SessionView, SettingsFacade,
    ShopInfoUpdate, ShopSettingsRecord, TradeSettingsUpdate,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::warn;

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
enum SettingsGroup {
    Shop,
    Trade,
    Payment,
}

impl SettingsGroup {
    fn parse(raw: &str) -> Result<Self, AppError> {
        match raw.trim() {
            "shop" => Ok(Self::Shop),
            "trade" => Ok(Self::Trade),
            "payment" => Ok(Self::Payment),
            other => Err(AppError::Validation(vec![FieldError::new(
                "group",
                format!("只支持 shop / trade / payment，收到 {other}"),
            )])),
        }
    }

    const fn as_str(self) -> &'static str {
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
#[derive(Debug, Clone)]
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

#[derive(Debug, Deserialize)]
struct PaymentValues {
    cod_enabled: bool,
    online_pay_enabled: bool,
    wechat_mch_id: String,
    notify_url: String,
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
    cipher: Option<Arc<SecretCipher>>,
}

impl SettingsAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        identity: Arc<IdentityFacade>,
        settings: Arc<SettingsFacade>,
        cipher: Option<Arc<SecretCipher>>,
    ) -> Self {
        Self {
            uow,
            platform,
            identity,
            settings,
            cipher,
        }
    }

    /// 读取店铺/交易/支付设置分组（`GET /admin/settings/shop?group=`）。
    pub async fn get_shop_settings(
        &self,
        session: Option<&SessionView>,
        group: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_settings_manage(session)?;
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
                    let secret = secret_view(cipher, secret, SECRET_WECHATPAY_API_V3_KEY)?;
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
        ensure_confirmed(request.confirm)?;
        ensure_idempotency_key(&request.idempotency_key)?;

        // 按分组解析与校验字段（不改库）。
        let parsed = match group {
            SettingsGroup::Shop => {
                ensure_no_clear(&request.clear)?;
                let values: ShopInfoValues = parse_values(&request.values)?;
                let input = validate_shop_info(values)?;
                ShopParsed::Shop(input)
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
                let input = validate_payment(values)?;
                ShopParsed::Payment {
                    input,
                    secret_value,
                }
            }
        };

        let request_hash = quote_version_hash(&json!({
            "group": group.as_str(),
            "values": request.values,
            "confirm": request.confirm,
            "clear": request.clear,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;

            // 支付设置段：二次确认必须输入当前登录口令（校验失败 422 字段级；不回显口令）。
            if group == SettingsGroup::Payment {
                let password = request
                    .current_password
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        AppError::Validation(vec![FieldError::new(
                            "current_password",
                            "支付设置保存必须输入当前登录密码",
                        )])
                    })?;
                let hash = self
                    .identity
                    .find_staff_password_hash(&mut *tx, session.session.identity_id)
                    .await?
                    .ok_or_else(|| {
                        AppError::Validation(vec![FieldError::new(
                            "current_password",
                            "当前登录密码不正确",
                        )])
                    })?;
                if !verify_password(password, &hash) {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "current_password",
                        "当前登录密码不正确",
                    )]));
                }
            }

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
                )?)
            } else {
                None
            };
            let before_values = group_values(group, &before, before_secret_view.as_ref())?;
            let (after, payment_secret_meta, secret_audit) = match parsed {
                ShopParsed::Shop(input) => {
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
                    input,
                    secret_value,
                } => {
                    let cipher = self.cipher()?;
                    let existing = existing_payment.as_ref();
                    let mut secret_audit = None;
                    if request
                        .clear
                        .iter()
                        .any(|name| name == SECRET_WECHATPAY_API_V3_KEY)
                    {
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
                    let after = self
                        .settings
                        .update_payment_settings(&mut *tx, &input)
                        .await?;
                    let cleared = request
                        .clear
                        .iter()
                        .any(|name| name == SECRET_WECHATPAY_API_V3_KEY);
                    let meta = if cleared {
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
                        match existing {
                            Some(record) => SecretView {
                                configured: true,
                                masked: Some(mask_secret(&cipher.decrypt(
                                    SECRET_WECHATPAY_API_V3_KEY,
                                    &record.cipher_text,
                                    &record.nonce,
                                    record.key_version,
                                )?)),
                                updated_at: Some(record.updated_at),
                            },
                            None => SecretView {
                                configured: false,
                                masked: None,
                                updated_at: None,
                            },
                        }
                    };
                    (after, Some(meta), secret_audit)
                }
            };

            let after_values = group_values(group, &after, payment_secret_meta.as_ref())?;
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
                    let secret = secret_view(cipher, records.first(), SECRET_WECHATPAY_API_V3_KEY)?;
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
        ensure_settings_manage(session)?;
        let cipher = self.cipher()?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let settings = self.settings.load_shop_settings(&mut *tx).await?;
            let records = self
                .settings
                .find_secrets(&mut *tx, &[SECRET_MINIPROGRAM_APP_SECRET.to_owned()])
                .await?;
            let secret = secret_view(cipher, records.first(), SECRET_MINIPROGRAM_APP_SECRET)?;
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
        ensure_confirmed(request.confirm)?;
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
            let secret = secret_view(cipher, records.first(), SECRET_MINIPROGRAM_APP_SECRET)?;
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
        ensure_settings_manage(session)?;
        let cipher = self.cipher()?;
        let names = map_secret_names();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let records = self.settings.find_secrets(&mut *tx, &names).await?;
            let amap_key = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_KEY),
                SECRET_AMAP_KEY,
            )?;
            let security_code = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_SECURITY_CODE),
                SECRET_AMAP_SECURITY_CODE,
            )?;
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
        ensure_confirmed(request.confirm)?;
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

            let existing = self
                .settings
                .find_secrets(&mut *tx, &map_secret_names())
                .await?;
            for name in &request.clear {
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
            )?;
            let security_view = secret_view(
                cipher,
                find_record(&records, SECRET_AMAP_SECURITY_CODE),
                SECRET_AMAP_SECURITY_CODE,
            )?;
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
}

enum ShopParsed {
    Shop(ShopInfoUpdate),
    Trade(TradeSettingsUpdate),
    Payment {
        input: PaymentSettingsUpdate,
        secret_value: Option<String>,
    },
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

fn secret_view(
    cipher: &SecretCipher,
    record: Option<&SecretRecord>,
    name: &str,
) -> Result<SecretView, AppError> {
    match record {
        Some(record) => {
            let plain =
                cipher.decrypt(name, &record.cipher_text, &record.nonce, record.key_version)?;
            Ok(SecretView {
                configured: true,
                masked: Some(mask_secret(&plain)),
                updated_at: Some(record.updated_at),
            })
        }
        None => Ok(SecretView {
            configured: false,
            masked: None,
            updated_at: None,
        }),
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

fn ensure_settings_manage(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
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

fn validate_shop_info(values: ShopInfoValues) -> Result<ShopInfoUpdate, AppError> {
    let shop_name = values.shop_name.trim().to_owned();
    let service_phone = values.service_phone.trim().to_owned();
    let service_note = values.service_note.trim().to_owned();
    let logo_key = values.logo_key.trim().to_owned();
    let address = values.address.trim().to_owned();
    let business_hours = values.business_hours.trim().to_owned();
    let notice = values.notice.trim().to_owned();
    let mut errors = Vec::new();
    check_chars(&mut errors, "shop_name", &shop_name, 0, 100, false);
    check_chars(&mut errors, "service_phone", &service_phone, 0, 30, false);
    check_chars(&mut errors, "service_note", &service_note, 0, 500, false);
    check_chars(&mut errors, "logo_key", &logo_key, 0, 255, false);
    check_chars(&mut errors, "address", &address, 0, 200, false);
    check_chars(
        &mut errors,
        "business_hours",
        &business_hours,
        0,
        100,
        false,
    );
    check_chars(&mut errors, "notice", &notice, 0, 1000, false);
    if errors.is_empty() {
        Ok(ShopInfoUpdate {
            shop_name,
            service_phone,
            service_note,
            logo_key,
            address,
            business_hours,
            notice,
        })
    } else {
        Err(AppError::Validation(errors))
    }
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

fn validate_payment(values: PaymentValues) -> Result<PaymentSettingsUpdate, AppError> {
    let wechat_mch_id = values.wechat_mch_id.trim().to_owned();
    let notify_url = values.notify_url.trim().to_owned();
    let mut errors = Vec::new();
    check_chars(&mut errors, "wechat_mch_id", &wechat_mch_id, 0, 64, false);
    check_chars(&mut errors, "notify_url", &notify_url, 0, 500, false);
    if errors.is_empty() {
        Ok(PaymentSettingsUpdate {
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
    check_chars(&mut errors, "app_id", &app_id, 0, MAX_APP_ID_CHARS, false);
    if errors.is_empty() {
        Ok(app_id)
    } else {
        Err(AppError::Validation(errors))
    }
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
