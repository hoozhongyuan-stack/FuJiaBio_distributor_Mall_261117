//! 小程序客户登录（M1 开发期形态）。
//!
//! 微信 `code2Session` 换取 openid 属 V4 登录集成，M1 验收需要可复现的客户会话，
//! 因此这里先按**手机号**建立账号 + 客户身份并签发小程序会话：
//! - 若该手机号仅绑定 `courier` 身份（M3-14 配送员端），激活该身份签发会话，
//!   身份停用返回 403 `IDENTITY_DISABLED`（与后台登录同口径）；
//! - 若该手机号绑定 `salesperson` 身份（业务员端；允许同时绑定 `customer`），且该
//!   `salesperson` 为 active，则激活 `salesperson` 身份签发会话并返回对应权限组与
//!   数据范围；停用返回 403 `IDENTITY_DISABLED`，未配置权限组返回 422（不签发空权限）；
//!   含 `staff` 的混合绑定仍按原规则 422；
//! - 只在小程序渠道（Bearer 不透明令牌）使用；
//! - 生产环境由接口层拒绝（`Environment::Production` 返回 403），不会成为登录旁路；
//! - 令牌只落摘要，明文只在响应里出现一次（与后台登录同口径）。

use std::sync::Arc;

use b2b_core::ports::{UnitOfWork, WechatAuthGateway};
use b2b_core::{AppError, Clock, FieldError, IdentityId, UserId, auth};
use b2b_modules::settings_audit::{ConfigAuditDTO, MiniLoginAuditResultCode};
use b2b_modules::{
    AuditEntry, AuditResult, DeliveryFacade, IdentityFacade, IdentityKind, PermissionGroupView,
    PhoneIdentityRecord, PlatformFacade, SessionChannel,
};
use chrono::Duration;

/// 小程序会话时长（与后台登录保持一致的 12 小时）。
const MINI_SESSION_HOURS: i64 = 12;

/// 小程序登录结果。
///
/// L9：明文令牌是凭据，不得经 `Debug` 外泄，因此**不 derive `Debug`**，
/// 手写实现把它替换成 `<redacted>`。
#[derive(Clone, PartialEq, Eq)]
pub struct MiniLoginResult {
    pub token: String,
    pub user_id: UserId,
    pub identity_id: IdentityId,
    pub identity_kind: IdentityKind,
    pub group: PermissionGroupView,
    pub expires_in_seconds: i64,
}

impl std::fmt::Debug for MiniLoginResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiniLoginResult")
            .field("token", &"<redacted>")
            .field("user_id", &self.user_id)
            .field("identity_id", &self.identity_id)
            .field("identity_kind", &self.identity_kind)
            .field("group_name", &self.group.name)
            .field("expires_in_seconds", &self.expires_in_seconds)
            .finish()
    }
}

/// 小程序登录用例。
#[derive(Clone)]
pub struct MiniLoginWorkflow {
    uow: Arc<dyn UnitOfWork>,
    identity: Arc<IdentityFacade>,
    delivery: Arc<DeliveryFacade>,
    clock: Arc<dyn Clock>,
}

impl MiniLoginWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        identity: Arc<IdentityFacade>,
        delivery: Arc<DeliveryFacade>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            uow,
            identity,
            delivery,
            clock,
        }
    }

    pub async fn execute(&self, phone: &str) -> Result<MiniLoginResult, AppError> {
        let phone = phone.trim();
        if phone.len() < 6 || !phone.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "phone",
                "手机号必须是数字",
            )]));
        }

        let token = auth::generate_session_token()?;
        let token_hash = auth::session_token_hash(&token);
        let expires_at = self.clock.now() + Duration::hours(MINI_SESSION_HOURS);

        let mut tx = self.uow.begin().await?;
        let result = async {
            let existing = self
                .identity
                .find_identities_by_phone(&mut *tx, phone)
                .await?;
            // 仅绑定 courier / salesperson 身份的手机号激活对应身份；其他情况沿用客户身份。
            // 业务员账号允许同时带 customer 身份（客户+业务员混合）：按 active salesperson
            // 激活业务员会话；staff 混合、courier 混合仍走原 422 守卫。
            let (user_id, identity_id, identity_kind) =
                if !existing.is_empty() && existing.iter().all(|row| row.kind == "courier") {
                    let row = &existing[0];
                    if row.status != "active" {
                        return Err(AppError::IdentityDisabled);
                    }
                    // 档案停用同样按停用身份拒绝登录（与 `current_courier` 的可用性口径一致）。
                    let archive_available = match self
                        .delivery
                        .find_courier_by_identity(&mut *tx, row.identity_id)
                        .await?
                    {
                        Some(courier) => courier.is_available(),
                        None => true,
                    };
                    if !archive_available {
                        return Err(AppError::IdentityDisabled);
                    }
                    (row.user_id, row.identity_id, IdentityKind::Courier)
                } else if !existing.is_empty()
                    && existing.iter().any(|row| row.kind == "salesperson")
                    && existing
                        .iter()
                        .all(|row| row.kind == "salesperson" || row.kind == "customer")
                {
                    let row = existing
                        .iter()
                        .find(|row| row.kind == "salesperson")
                        .ok_or_else(|| AppError::Internal("业务员身份行缺失".to_owned()))?;
                    if row.status != "active" {
                        return Err(AppError::IdentityDisabled);
                    }
                    (row.user_id, row.identity_id, IdentityKind::Salesperson)
                } else {
                    let (user_id, identity_id, _) = self
                        .identity
                        .ensure_customer_identity(&mut *tx, phone)
                        .await?;
                    (user_id, identity_id, IdentityKind::Customer)
                };
            let loaded_group = self
                .identity
                .load_permission_group(&mut *tx, identity_id)
                .await?;
            // 业务员必须有权限组：缺失时不得签发空权限会话（与客户/配送员无组兜底区分）。
            let group = if identity_kind == IdentityKind::Salesperson {
                loaded_group.ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "phone",
                        "该业务员未配置权限组，不能登录",
                    )])
                })?
            } else {
                loaded_group.unwrap_or_else(PermissionGroupView::without_group)
            };
            let auth_version = self.identity.auth_version(&mut *tx, identity_id).await?;
            self.identity
                .create_session(
                    &mut *tx,
                    b2b_modules::NewSession {
                        user_id,
                        identity_id,
                        channel: SessionChannel::Mini,
                        token_hash: &token_hash,
                        auth_version,
                        expires_at,
                    },
                )
                .await?;
            Ok(MiniLoginResult {
                token,
                user_id,
                identity_id,
                identity_kind,
                group,
                expires_in_seconds: MINI_SESSION_HOURS * 3600,
            })
        }
        .await;

        match result {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(err) => {
                tx.rollback().await.ok();
                Err(err)
            }
        }
    }
}

/// B-14 微信 `code` 登录输入（不含任何可打印明文的 `Debug`）。
pub struct MiniWechatLoginRequest {
    pub app_id: String,
    /// 小程序 `app_secret`；手写 `Debug` 遮蔽，禁止日志输出。
    pub app_secret: Option<String>,
    /// `wx.login` 凭证（一次性）。
    pub code: String,
    /// 客户端明文手机号：仅非生产用于首次绑号辅助或已绑定核对；生产不作绑号依据。
    pub phone: Option<String>,
    /// 微信 `getPhoneNumber` 动态码（生产首次绑定唯一凭据）。
    pub phone_code: Option<String>,
    pub is_production: bool,
    pub request_id: Option<String>,
}

impl std::fmt::Debug for MiniWechatLoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiniWechatLoginRequest")
            .field("app_id", &self.app_id)
            .field("app_secret", &"<redacted>")
            .field("code", &"<redacted>")
            .field("phone_present", &self.phone.is_some())
            .field("phone_code_present", &self.phone_code.is_some())
            .field("is_production", &self.is_production)
            .field("request_id", &self.request_id)
            .finish()
    }
}

struct WechatTxContext<'a> {
    request: &'a MiniWechatLoginRequest,
    openid: &'a str,
    unionid: Option<&'a str>,
    verified_phone: Option<String>,
    plain_phone: Option<String>,
}

struct BindingPlan {
    user_id: UserId,
    identity_id: IdentityId,
    identity_kind: IdentityKind,
    binding_created: bool,
}

fn is_valid_code_text(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && !value.chars().any(char::is_whitespace)
        && !value.chars().any(char::is_control)
}

fn is_valid_plain_phone(phone: &str) -> bool {
    (6..=20).contains(&phone.len()) && phone.bytes().all(|b| b.is_ascii_digit())
}

fn phone_field_error(message: &str) -> AppError {
    AppError::Validation(vec![FieldError::new("phone", message)])
}

/// 首次绑定可选手机号来源：生产只认服务端 `getPhoneNumber` 换号结果，绝不认明文 `phone`。
fn select_first_bind_phone(
    is_production: bool,
    verified_phone: Option<&str>,
    plain_phone: Option<&str>,
) -> Option<String> {
    if is_production {
        verified_phone.map(str::to_owned)
    } else {
        verified_phone
            .map(str::to_owned)
            .or_else(|| plain_phone.map(str::to_owned))
    }
}

/// 已存在手机号身份的白名单角色选择（纯函数，不建账号、不补身份、不写库）。
fn select_existing_role_plan(
    existing: &[PhoneIdentityRecord],
) -> Result<(UserId, IdentityId, IdentityKind), AppError> {
    let Some(first) = existing.first() else {
        return Err(AppError::WechatPhoneUnbound);
    };
    if existing.iter().any(|row| row.user_id != first.user_id) {
        return Err(AppError::WechatBindingConflict);
    }
    if existing.iter().all(|row| row.kind == "courier") {
        if first.status != "active" {
            return Err(AppError::IdentityDisabled);
        }
        return Ok((first.user_id, first.identity_id, IdentityKind::Courier));
    }
    if existing.iter().any(|row| row.kind == "salesperson")
        && existing
            .iter()
            .all(|row| row.kind == "salesperson" || row.kind == "customer")
    {
        let row = existing
            .iter()
            .find(|row| row.kind == "salesperson")
            .ok_or(AppError::WechatBindingConflict)?;
        if row.status != "active" {
            return Err(AppError::IdentityDisabled);
        }
        return Ok((row.user_id, row.identity_id, IdentityKind::Salesperson));
    }
    if existing.iter().all(|row| row.kind == "customer") {
        if first.status != "active" {
            return Err(AppError::IdentityDisabled);
        }
        return Ok((first.user_id, first.identity_id, IdentityKind::Customer));
    }
    Err(phone_field_error(
        "该手机号已关联其他身份，不能创建或登录客户身份",
    ))
}

impl MiniLoginWorkflow {
    /// B-14 生产微信登录：`code` 换 `openid` 后按 `wechat_user_bindings` 与已有身份绑定登录。
    ///
    /// 与 [`Self::execute`] 不共用入口：`code` 分支一旦 `code2Session` 失败即返回 401，
    /// 绝不回退手机号直登。`session_key` 在本函数外层块结束时立即 `Zeroizing` 清零，
    /// 不进入事务、不进审计/日志、不写 `users.openid`。`platform` 只用于独立短事务写审计。
    pub async fn execute_wechat(
        &self,
        gateway: &dyn WechatAuthGateway,
        platform: Option<&PlatformFacade>,
        request: MiniWechatLoginRequest,
    ) -> Result<MiniLoginResult, AppError> {
        let result = self.run_wechat(gateway, &request).await;
        match &result {
            Ok((value, _)) => {
                self.audit_wechat_best_effort(platform, &request, Some(value), None)
                    .await;
            }
            Err(err) => {
                self.audit_wechat_best_effort(platform, &request, None, Some(err))
                    .await;
            }
        }
        result.map(|(value, _)| value)
    }

    async fn run_wechat(
        &self,
        gateway: &dyn WechatAuthGateway,
        request: &MiniWechatLoginRequest,
    ) -> Result<(MiniLoginResult, bool), AppError> {
        let code = request.code.trim();
        if !is_valid_code_text(code, 128) {
            return Err(AppError::MiniCodeInvalid);
        }
        let app_secret = request.app_secret.as_deref().unwrap_or("");

        // 所有外部微信 HTTP 调用都在数据库事务外完成；session_key 出块即销毁。
        let (openid, unionid) = {
            let session = gateway
                .code2session(&request.app_id, app_secret, code)
                .await
                .map_err(|_| AppError::MiniCodeInvalid)?;
            (session.openid.clone(), session.unionid.clone())
        };

        let verified_phone = match request
            .phone_code
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(phone_code) => {
                if !is_valid_code_text(phone_code, 128) {
                    return Err(AppError::MiniCodeInvalid);
                }
                let phone = gateway
                    .phone_number(&request.app_id, app_secret, phone_code)
                    .await
                    .map_err(|_| AppError::MiniCodeInvalid)?;
                if !is_valid_plain_phone(&phone) {
                    return Err(AppError::MiniCodeInvalid);
                }
                Some(phone)
            }
            None => None,
        };

        let plain_phone = match request
            .phone
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(phone) => {
                if !is_valid_plain_phone(phone) {
                    return Err(phone_field_error("手机号必须是 6–20 位数字"));
                }
                Some(phone.to_owned())
            }
            None => None,
        };

        let ctx = WechatTxContext {
            request,
            openid: &openid,
            unionid: unionid.as_deref(),
            verified_phone,
            plain_phone,
        };
        let mut tx = self.uow.begin().await?;
        let result = self.run_wechat_in_tx(&mut *tx, &ctx).await;
        match result {
            Ok((value, binding_created)) => {
                tx.commit().await?;
                Ok((value, binding_created))
            }
            Err(err) => {
                tx.rollback().await.ok();
                Err(err)
            }
        }
    }

    async fn run_wechat_in_tx(
        &self,
        tx: &mut dyn b2b_core::ports::TransactionHandle,
        ctx: &WechatTxContext<'_>,
    ) -> Result<(MiniLoginResult, bool), AppError> {
        let request = ctx.request;
        let scope_key = format!("b2b-mini-wechat-bind:{}:{}", request.app_id, ctx.openid);
        self.identity.lock_wechat_binding(tx, &scope_key).await?;

        let existing_binding = self
            .identity
            .find_wechat_binding(tx, &request.app_id, ctx.openid)
            .await?;

        let plan = if let Some(binding) = existing_binding {
            // 已绑定 openid 直接按绑定 identity_id 登录；附带的手机号只用于一致性核对。
            for phone in [ctx.verified_phone.as_deref(), ctx.plain_phone.as_deref()]
                .into_iter()
                .flatten()
            {
                let owners = self.identity.find_identities_by_phone(tx, phone).await?;
                if owners.is_empty() || owners.iter().any(|row| row.user_id != binding.user_id) {
                    return Err(AppError::WechatBindingConflict);
                }
            }
            let row = self
                .identity
                .find_identity_by_id(tx, binding.identity_id)
                .await?
                .ok_or(AppError::IdentityDisabled)?;
            if row.user_id != binding.user_id {
                return Err(AppError::WechatBindingConflict);
            }
            if row.status != "active" {
                return Err(AppError::IdentityDisabled);
            }
            let identity_kind = match row.kind.as_str() {
                "courier" => IdentityKind::Courier,
                "salesperson" => IdentityKind::Salesperson,
                "customer" => IdentityKind::Customer,
                _ => return Err(phone_field_error("该身份不支持小程序登录")),
            };
            self.identity
                .touch_wechat_binding(
                    tx,
                    &request.app_id,
                    ctx.openid,
                    ctx.unionid,
                    self.clock.now(),
                )
                .await?;
            BindingPlan {
                user_id: binding.user_id,
                identity_id: binding.identity_id,
                identity_kind,
                binding_created: false,
            }
        } else {
            let Some(phone) = select_first_bind_phone(
                request.is_production,
                ctx.verified_phone.as_deref(),
                ctx.plain_phone.as_deref(),
            ) else {
                return Err(AppError::WechatPhoneUnbound);
            };
            let existing = self.identity.find_identities_by_phone(tx, &phone).await?;
            let (user_id, identity_id, identity_kind) = select_existing_role_plan(&existing)?;
            let inserted = self
                .identity
                .insert_wechat_binding(
                    tx,
                    &request.app_id,
                    ctx.openid,
                    user_id,
                    identity_id,
                    ctx.unionid,
                    self.clock.now(),
                )
                .await?;
            if inserted {
                BindingPlan {
                    user_id,
                    identity_id,
                    identity_kind,
                    binding_created: true,
                }
            } else {
                // 并发或非锁路径撞唯一键：重读已提交归属，归属一致幂等，不一致 409，绝不 500。
                let current = self
                    .identity
                    .find_wechat_binding(tx, &request.app_id, ctx.openid)
                    .await?
                    .ok_or(AppError::WechatBindingConflict)?;
                if current.user_id != user_id || current.identity_id != identity_id {
                    return Err(AppError::WechatBindingConflict);
                }
                self.identity
                    .touch_wechat_binding(
                        tx,
                        &request.app_id,
                        ctx.openid,
                        ctx.unionid,
                        self.clock.now(),
                    )
                    .await?;
                BindingPlan {
                    user_id: current.user_id,
                    identity_id: current.identity_id,
                    identity_kind,
                    binding_created: false,
                }
            }
        };

        if plan.identity_kind == IdentityKind::Courier {
            let available = self
                .delivery
                .find_courier_by_identity(tx, plan.identity_id)
                .await?
                .is_some_and(|courier| courier.is_available());
            if !available {
                return Err(AppError::IdentityDisabled);
            }
        }
        let loaded_group = self
            .identity
            .load_permission_group(tx, plan.identity_id)
            .await?;
        let group = if plan.identity_kind == IdentityKind::Salesperson {
            loaded_group.ok_or_else(|| phone_field_error("该业务员未配置权限组，不能登录"))?
        } else {
            loaded_group.unwrap_or_else(PermissionGroupView::without_group)
        };

        let token = auth::generate_session_token()?;
        let token_hash = auth::session_token_hash(&token);
        let expires_at = self.clock.now() + Duration::hours(MINI_SESSION_HOURS);
        let auth_version = self.identity.auth_version(tx, plan.identity_id).await?;
        self.identity
            .create_session(
                tx,
                b2b_modules::NewSession {
                    user_id: plan.user_id,
                    identity_id: plan.identity_id,
                    channel: SessionChannel::Mini,
                    token_hash: &token_hash,
                    auth_version,
                    expires_at,
                },
            )
            .await?;

        Ok((
            MiniLoginResult {
                token,
                user_id: plan.user_id,
                identity_id: plan.identity_id,
                identity_kind: plan.identity_kind,
                group,
                expires_in_seconds: MINI_SESSION_HOURS * 3600,
            },
            plan.binding_created,
        ))
    }

    /// 审计独立短事务写入、失败只记录不阻塞主结果。
    /// 载荷严格对齐 `auth.mini_login` 的 `ConfigAuditDTO` 白名单（E8 读侧不落 `legacy_unparsed`），
    /// 不含 openid / session_key / code / 明文手机号。
    async fn audit_wechat_best_effort(
        &self,
        platform: Option<&PlatformFacade>,
        request: &MiniWechatLoginRequest,
        success: Option<&MiniLoginResult>,
        failure: Option<&AppError>,
    ) {
        use sha2::{Digest, Sha256};

        let Some(platform) = platform else { return };
        let Ok(mut tx) = self.uow.begin().await else {
            return;
        };
        let (mut entry, result_str, dto) = match (success, failure) {
            (Some(value), _) => {
                let mut entry =
                    AuditEntry::ok("auth.mini_login", "identity", Some(value.identity_id.get()));
                entry.actor_user_id = Some(value.user_id);
                entry.actor_identity = Some(format!(
                    "{}:{}",
                    value.identity_kind.as_str(),
                    value.identity_id.get()
                ));
                let user_id_hash = format!(
                    "{:x}",
                    Sha256::digest(value.user_id.get().to_string().as_bytes())
                );
                let dto = ConfigAuditDTO::AuthMiniLogin {
                    app_id: request.app_id.clone(),
                    identity_id: Some(value.identity_id.get()),
                    user_id_hash: Some(user_id_hash),
                    result_code: None,
                    rate_bucket: None,
                };
                (entry, "ok", dto)
            }
            (_, Some(err)) => {
                let mut entry = AuditEntry::ok("auth.mini_login", "identity", None);
                entry.result = AuditResult::Failed;
                let result_code = match err.code() {
                    "AUTH_MINI_CODE_INVALID" => Some(MiniLoginAuditResultCode::AuthMiniCodeInvalid),
                    "AUTH_MINI_PHONE_LOGIN_DISABLED" => {
                        Some(MiniLoginAuditResultCode::AuthMiniPhoneLoginDisabled)
                    }
                    "IDENTITY_DISABLED" => Some(MiniLoginAuditResultCode::IdentityDisabled),
                    _ => None,
                };
                let dto = ConfigAuditDTO::AuthMiniLogin {
                    app_id: request.app_id.clone(),
                    identity_id: None,
                    user_id_hash: None,
                    result_code,
                    rate_bucket: None,
                };
                (entry, "failed", dto)
            }
            (None, None) => return,
        };
        let Ok(data) = dto.to_audit_json(result_str) else {
            tx.rollback().await.ok();
            return;
        };
        entry.request_id = request.request_id.clone();
        entry.after_data = Some(data);
        if platform.append_audit(&mut *tx, &entry).await.is_ok() {
            tx.commit().await.ok();
        } else {
            tx.rollback().await.ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_login_result_debug_never_prints_the_token() {
        let result = MiniLoginResult {
            token: "opaque-mini-session-token".to_owned(),
            user_id: UserId::new(7),
            identity_id: IdentityId::new(3),
            identity_kind: IdentityKind::Salesperson,
            group: PermissionGroupView::without_group(),
            expires_in_seconds: 43_200,
        };

        let rendered = format!("{result:?}");
        assert!(
            !rendered.contains("opaque-mini-session-token"),
            "明文令牌不得进 Debug 输出：{rendered}"
        );
        assert!(
            rendered.contains("<redacted>"),
            "应显式标注脱敏：{rendered}"
        );
    }

    fn row(user_id: i64, identity_id: i64, kind: &str, status: &str) -> PhoneIdentityRecord {
        PhoneIdentityRecord {
            user_id: UserId::new(user_id),
            identity_id: IdentityId::new(identity_id),
            kind: kind.to_owned(),
            status: status.to_owned(),
        }
    }

    #[test]
    fn first_bind_phone_is_production_fail_closed_for_plaintext() {
        assert_eq!(
            select_first_bind_phone(true, None, Some("13800138000")),
            None,
            "生产环境绝不接受明文手机号直接绑号"
        );
        assert_eq!(
            select_first_bind_phone(true, Some("13900139000"), Some("13800138000")),
            Some("13900139000".to_owned()),
            "生产优先且仅采信服务端换号手机号"
        );
        assert_eq!(
            select_first_bind_phone(false, None, Some("13800138000")),
            Some("13800138000".to_owned())
        );
        assert_eq!(
            select_first_bind_phone(false, Some("13900139000"), Some("13800138000")),
            Some("13900139000".to_owned())
        );
        assert_eq!(select_first_bind_phone(false, None, None), None);
    }

    #[test]
    fn existing_role_plan_covers_courier_salesperson_customer_and_rejects_mixed() {
        let (user_id, courier_id, courier_kind) =
            select_existing_role_plan(&[row(1, 11, "courier", "active")])
                .expect("active courier must be selected");
        assert_eq!(
            (user_id.get(), courier_id.get(), courier_kind),
            (1, 11, IdentityKind::Courier)
        );
        let c_err = select_existing_role_plan(&[row(1, 11, "courier", "disabled")])
            .expect_err("disabled courier must fail");
        assert_eq!(c_err.http_status(), 403);
        assert_eq!(c_err.code(), "IDENTITY_DISABLED");

        let (_, sales_id, sales_kind) = select_existing_role_plan(&[
            row(2, 21, "customer", "active"),
            row(2, 22, "salesperson", "active"),
        ])
        .expect("salesperson+customer must select salesperson");
        assert_eq!(
            (sales_id.get(), sales_kind),
            (22, IdentityKind::Salesperson)
        );

        let (_, cust_id, cust_kind) =
            select_existing_role_plan(&[row(3, 31, "customer", "active")])
                .expect("pure customer must be selected");
        assert_eq!((cust_id.get(), cust_kind), (31, IdentityKind::Customer));
        assert_eq!(
            select_existing_role_plan(&[row(3, 31, "customer", "disabled")])
                .map(|_| ())
                .map_err(|e| e.http_status()),
            Err(403)
        );

        for mixed in [
            vec![row(4, 41, "staff", "active")],
            vec![
                row(4, 41, "staff", "active"),
                row(4, 42, "customer", "active"),
            ],
            vec![
                row(4, 41, "courier", "active"),
                row(4, 42, "customer", "active"),
            ],
        ] {
            let err = select_existing_role_plan(&mixed).expect_err("mixed role must fail");
            assert_eq!(err.http_status(), 422);
            assert_eq!(err.code(), "VALIDATION_FAILED");
        }

        let unbound = select_existing_role_plan(&[]).expect_err("empty identities must fail");
        assert_eq!(unbound.http_status(), 422);
        assert_eq!(unbound.code(), "WECHAT_PHONE_UNBOUND");

        let cross_user = select_existing_role_plan(&[
            row(1, 11, "customer", "active"),
            row(9, 12, "customer", "active"),
        ])
        .expect_err("cross user must fail");
        assert_eq!(cross_user.http_status(), 409);
        assert_eq!(cross_user.code(), "WECHAT_BINDING_CONFLICT");
    }

    #[test]
    fn wechat_login_request_debug_redacts_code_and_app_secret() {
        let request = MiniWechatLoginRequest {
            app_id: "wx04619aa796c2188f".to_owned(),
            app_secret: Some("app-secret-LEAK-ME-123".to_owned()),
            code: "wx-code-LEAK-ME-456".to_owned(),
            phone: Some("13800138000".to_owned()),
            phone_code: Some("phone-code-LEAK-ME".to_owned()),
            is_production: true,
            request_id: Some("req-1".to_owned()),
        };
        let rendered = format!("{request:?}");
        for secret in [
            "app-secret-LEAK-ME-123",
            "wx-code-LEAK-ME-456",
            "13800138000",
            "phone-code-LEAK-ME",
        ] {
            assert!(!rendered.contains(secret), "泄露 {secret}：{rendered}");
        }
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn phone_format_guard_matches_6_to_20_digits() {
        assert!(!is_valid_plain_phone("12345"));
        assert!(is_valid_plain_phone("123456"));
        assert!(is_valid_plain_phone("13800138000"));
        assert!(is_valid_plain_phone(&"1".repeat(20)));
        assert!(!is_valid_plain_phone(&"1".repeat(21)));
        assert!(!is_valid_plain_phone("1380013800a"));
        assert!(!is_valid_code_text("", 128));
        assert!(!is_valid_code_text("has space", 128));
        assert!(is_valid_code_text("0a1B2cCode", 128));
    }
}
