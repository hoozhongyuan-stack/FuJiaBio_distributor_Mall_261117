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

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, IdentityId, UserId, auth};
use b2b_modules::{
    DeliveryFacade, IdentityFacade, IdentityKind, PermissionGroupView, SessionChannel,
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
}
