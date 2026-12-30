//! 配置中心 M1 核心用例：草稿/丢弃/回滚生成草稿/发布/env 回切、状态读模型与快照同步。
//!
//! 只使用领域端口与门面（`UnitOfWork`、`SettingsConfigFacade`、`PlatformFacade` 等），
//! 不直接依赖任何数据库驱动或连接类型。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock, Mutex};

use b2b_core::settings_config::{
    ConfigSnapshot, SecretName, SettingsSnapshotHolder, SnapshotSync, SourceMode, WriteFenceMode,
    canonical_callback_url, check_attestations_known, draft_aad, draft_secret_active_name,
    far_future_retired_after, filter_value_keys, group_clear_allowlist, group_secret_short_fields,
    group_value_allowlist, is_valid_idempotency_key, masked_tail_of, require_attestations,
    settings_request_hash, sha256_hex, validate_group_values_patch, validate_secret_plaintext,
};
use b2b_core::{
    AppError, BoxFuture, Clock, FieldError, SecretCipher, TransactionHandle, UnitOfWork,
};
use b2b_modules::settings_audit::{
    ConfigAuditDTO, GroupKey, LegacyDenyReasonCode, RequiredStaffTag, RevertOnlineFalse,
    RevertReasonCode, RevertSourceModeTag, SecretClearReason, SecretFingerprintItem,
};
use b2b_modules::settings_config::{
    EnvLeaseDefaults, GroupStateRow, InsertPlatformKeyInput, InsertRevisionInput,
    PaymentShopColumns, PlatformKeyRow, SecretWriteInput, ShopSettingsConfigRow,
    assemble_snapshot_from_bundle,
};
use b2b_modules::{
    AuditEntry, AuditResult, IdentityFacade, IdentityKind, PlatformFacade, SessionView,
    SettingsConfigFacade, SettingsIdempotencyClaim,
};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};

pub const PERMISSION_SETTINGS_MANAGE: &str = "settings.manage";
pub const PERMISSION_CREDENTIALS_MANAGE: &str = "settings.credentials.manage";
pub const CALLBACK_PATH_ORDER: &str = b2b_core::settings_config::ORDER_CALLBACK_PATH;
pub const CALLBACK_PATH_REFUND: &str = b2b_core::settings_config::REFUND_CALLBACK_PATH;
pub const SUN_CODE_TTL_SECONDS_CONST: i64 = 2_592_000;

static LEGACY_DENIED_TOTAL: LazyLock<Mutex<BTreeMap<(String, String), u64>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// `settings_legacy_denied_total{route,reason}` 只读快照（`route` 仅路由模板，`reason` 固定枚举）。
pub fn legacy_denied_metrics_snapshot() -> Vec<(String, String, u64)> {
    LEGACY_DENIED_TOTAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|((route, reason), count)| (route.clone(), reason.clone(), *count))
        .collect()
}

pub fn increment_legacy_denied_metric(route_template: &str, reason: &str) {
    let safe_reason = match reason {
        "group_mismatch"
        | "query_group_present"
        | "body_group_payment"
        | "nested_payment_key"
        | "secret_clear_name"
        | "legacy_removed" => reason,
        _ => "legacy_removed",
    };
    let mut guard = LEGACY_DENIED_TOTAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard
        .entry((route_template.to_owned(), safe_reason.to_owned()))
        .or_insert(0) += 1;
}

/// 配置权限要求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigPermission {
    SettingsManage,
    CredentialsManage,
    AnyManageOrCredentials,
}

impl ConfigPermission {
    fn missing_code(self) -> &'static str {
        match self {
            Self::SettingsManage => PERMISSION_SETTINGS_MANAGE,
            Self::CredentialsManage | Self::AnyManageOrCredentials => PERMISSION_CREDENTIALS_MANAGE,
        }
    }

    fn satisfied_by(self, perms: &[String]) -> bool {
        let has_manage = perms.iter().any(|p| p == PERMISSION_SETTINGS_MANAGE);
        let has_cred = perms.iter().any(|p| p == PERMISSION_CREDENTIALS_MANAGE);
        match self {
            Self::SettingsManage => has_manage,
            Self::CredentialsManage => has_cred,
            Self::AnyManageOrCredentials => has_manage || has_cred,
        }
    }
}

fn group_perm_requirement(group: &str) -> ConfigPermission {
    if group == "sun_code" {
        ConfigPermission::SettingsManage
    } else {
        ConfigPermission::CredentialsManage
    }
}

/// E2-D/E2-X 路由与用例共用的组权限要求（R1.1：sun_code 允许 settings.manage）。
#[must_use]
pub fn group_permission_requirement(group: &str) -> ConfigPermission {
    group_perm_requirement(group)
}

/// E2 端点 Staff 检查（供路由层与用例层各调用一次）。
pub fn ensure_staff_session(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Staff {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

#[derive(Clone)]
pub struct SettingsConfigWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    platform: Arc<PlatformFacade>,
    identity: Arc<IdentityFacade>,
    settings_config: Arc<SettingsConfigFacade>,
    cipher: Arc<SecretCipher>,
    holder: Arc<SettingsSnapshotHolder>,
    env_defaults: EnvLeaseDefaults,
    public_base_url: String,
    production: bool,
    breaker_on: bool,
    fence_mode: WriteFenceMode,
    hmac_keys: Vec<String>,
    last_bundle_fingerprint: Arc<Mutex<Option<String>>>,
    last_throttled_at: Arc<Mutex<Option<std::time::Instant>>>,
}

impl std::fmt::Debug for SettingsConfigWorkflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsConfigWorkflow")
            .field("production", &self.production)
            .field("breaker_on", &self.breaker_on)
            .field("fence_mode", &self.fence_mode)
            .field("hmac_keys", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl SettingsConfigWorkflow {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        platform: Arc<PlatformFacade>,
        identity: Arc<IdentityFacade>,
        settings_config: Arc<SettingsConfigFacade>,
        cipher: Arc<SecretCipher>,
        holder: Arc<SettingsSnapshotHolder>,
        env_defaults: EnvLeaseDefaults,
        public_base_url: String,
        production: bool,
        breaker_on: bool,
        hmac_keys: Vec<String>,
    ) -> Self {
        Self {
            uow,
            clock,
            platform,
            identity,
            settings_config,
            cipher,
            holder,
            env_defaults,
            public_base_url,
            production,
            breaker_on,
            fence_mode: WriteFenceMode::Off,
            hmac_keys,
            last_bundle_fingerprint: Arc::new(Mutex::new(None)),
            last_throttled_at: Arc::new(Mutex::new(None)),
        }
    }

    #[must_use]
    pub fn with_fence_mode(mut self, mode: WriteFenceMode) -> Self {
        self.fence_mode = mode;
        self
    }

    pub fn fence_mode(&self) -> WriteFenceMode {
        self.fence_mode
    }

    pub fn snapshot_holder(&self) -> Arc<SettingsSnapshotHolder> {
        Arc::clone(&self.holder)
    }

    fn group_key(group: &str) -> Result<GroupKey, AppError> {
        GroupKey::from_name(group).ok_or_else(|| AppError::RequestFieldUnknown {
            details: vec![FieldError::new("group", "unknown_group")],
        })
    }

    fn draft_aad_str(group: &str, short: &str) -> &'static str {
        draft_aad(group, short)
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or("")
    }

    fn decrypt_draft_secret(
        &self,
        group: &str,
        row: &b2b_modules::settings_config::DraftSecretRow,
    ) -> Result<String, AppError> {
        self.cipher.decrypt(
            Self::draft_aad_str(group, &row.field),
            &row.cipher_text,
            &row.nonce,
            row.key_version,
        )
    }

    fn decrypt_active_row(
        &self,
        row: &b2b_modules::settings_config::ActiveSecretRow,
    ) -> Option<String> {
        self.cipher
            .decrypt(&row.name, &row.cipher_text, &row.nonce, row.key_version)
            .ok()
    }

    async fn begin_read_tx(&self) -> Result<Box<dyn TransactionHandle>, AppError> {
        self.uow.begin_repeatable_read().await
    }

    pub(crate) fn bundle_fingerprint(
        bundle: &b2b_modules::settings_config::SnapshotBundle,
    ) -> String {
        let s = &bundle.shop;
        let shop_part = json!([
            s.version,
            s.online_pay_enabled,
            s.cod_enabled,
            s.min_order_cent,
            s.pay_timeout_minutes,
            s.after_sale_days,
            s.auto_confirm_days,
            s.cod_reminder_days,
            s.shop_name,
            s.service_phone,
            s.service_note,
            s.logo_key,
            s.address,
            s.business_hours,
            s.notice,
            s.payment_source_mode,
            s.wechat_mch_id,
            s.wechat_pay_app_id,
            s.wechat_mch_serial_no,
            s.notify_url,
            s.refund_notify_url,
            s.payment_identity_locked,
            s.locked_mch_id,
            s.locked_effective_appid,
            s.miniprogram_app_id,
            s.apiv3_previous_expires_at
        ]);
        let mut secrets: Vec<Value> = bundle
            .active_secrets
            .iter()
            .map(|r| json!([r.name, r.key_version, sha256_hex(&r.cipher_text)]))
            .collect();
        secrets.sort_by_key(std::string::ToString::to_string);
        let mut keys: Vec<Value> = bundle
            .platform_keys
            .iter()
            .map(|k| {
                json!([
                    k.key_id,
                    k.status,
                    k.fingerprint,
                    k.not_before.timestamp(),
                    k.retired_after.timestamp(),
                    k.emergency_retired
                ])
            })
            .collect();
        keys.sort_by_key(std::string::ToString::to_string);
        sha256_hex(format!("{shop_part}|{secrets:?}|{keys:?}").as_bytes()).to_owned()
    }

    async fn sync_snapshot_now_inner(&self) -> Result<Arc<ConfigSnapshot>, AppError> {
        self.cleanup_expired_previous_key().await;
        let mut tx = self.begin_read_tx().await?;
        let bundle_result = self.settings_config.load_snapshot_bundle(&mut *tx).await;
        let _ = tx.rollback().await;
        let bundle = bundle_result?;
        let fp = Self::bundle_fingerprint(&bundle);
        {
            let cached = self
                .last_bundle_fingerprint
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let current = self.holder.current();
            if cached.as_deref() == Some(fp.as_str())
                && current.config_version == bundle.shop.version
                && current.gateway_disabled == self.breaker_on
            {
                self.holder
                    .mark_confirmed_at_db_version(bundle.shop.version);
                return Ok(current);
            }
        }
        let next = assemble_snapshot_from_bundle(
            &bundle,
            Some(self.cipher.as_ref()),
            &self.env_defaults,
            self.breaker_on,
            self.clock.now(),
        );
        self.holder.replace_monotonic(next);
        let snap = self.holder.current();
        self.holder
            .mark_confirmed_at_db_version(bundle.shop.version);
        *self
            .last_bundle_fingerprint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fp);
        Ok(snap)
    }

    async fn sync_throttled_inner(&self) -> Result<Arc<ConfigSnapshot>, AppError> {
        {
            let guard = self
                .last_throttled_at
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(t) = *guard {
                if t.elapsed() < std::time::Duration::from_secs(5) {
                    return Ok(self.holder.current());
                }
            }
        }
        let mut tx = self.begin_read_tx().await?;
        let version_res = self.settings_config.db_shop_version(&mut *tx).await;
        let _ = tx.rollback().await;
        let db_version = version_res?;
        let snap = if db_version != self.holder.current().config_version {
            self.sync_snapshot_now_inner().await?
        } else {
            self.holder.mark_confirmed_at_db_version(db_version);
            self.holder.current()
        };
        *self
            .last_throttled_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::time::Instant::now());
        Ok(snap)
    }

    pub async fn sync_now(&self) -> Result<Arc<ConfigSnapshot>, AppError> {
        self.sync_snapshot_now_inner().await
    }

    /// 写审计（事务内，直接走配置仓储插入以绕开通用键名脱敏对指纹字段的误伤）。
    #[allow(clippy::too_many_arguments)]
    pub async fn write_audit_tx(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: Option<&SessionView>,
        request_id: Option<&str>,
        dto: &ConfigAuditDTO,
        result: AuditResult,
        object_type: &str,
        object_id: Option<i64>,
    ) -> Result<(), AppError> {
        let result_str = match result {
            AuditResult::Ok => "ok",
            AuditResult::Failed => "failed",
        };
        let payload = dto
            .to_audit_json(result_str)
            .map_err(|e| AppError::Internal(format!("audit dto whitelist failed: {e}")))?;
        let entry = AuditEntry {
            actor_user_id: actor.map(|a| a.session.user_id),
            actor_identity: actor.map(|a| {
                format!(
                    "{}:{}",
                    a.session.identity_kind.as_str(),
                    a.session.identity_code
                )
            }),
            action: dto.action().as_str().to_owned(),
            object_type: object_type.to_owned(),
            object_id,
            before_data: None,
            after_data: Some(payload),
            result,
            request_id: request_id.map(str::to_owned),
        };
        self.settings_config.insert_settings_audit(tx, &entry).await
    }

    async fn write_failed_audit_best_effort(
        &self,
        actor: Option<&SessionView>,
        dto: &ConfigAuditDTO,
        object_type: &str,
        object_id: Option<i64>,
        request_id: Option<&str>,
    ) {
        if !dto.action().allows_result("failed") {
            return;
        }
        let res = async {
            let mut tx = self.uow.begin().await?;
            self.write_audit_tx(
                &mut *tx,
                actor,
                request_id,
                dto,
                AuditResult::Failed,
                object_type,
                object_id,
            )
            .await?;
            tx.commit().await
        }
        .await;
        if let Err(err) = res {
            tracing::warn!(action = dto.action().as_str(), error = %err, "失败审计写入失败（best-effort 已忽略）");
        }
    }

    pub async fn record_access_denied(
        &self,
        session: &SessionView,
        endpoint_template: &str,
        permission_code: Option<&str>,
        request_id: Option<&str>,
    ) {
        let code = match permission_code {
            Some(PERMISSION_SETTINGS_MANAGE) => Some(PERMISSION_SETTINGS_MANAGE.to_owned()),
            Some(PERMISSION_CREDENTIALS_MANAGE) => Some(PERMISSION_CREDENTIALS_MANAGE.to_owned()),
            _ => None,
        };
        let dto = ConfigAuditDTO::AccessDenied {
            endpoint_template: endpoint_template.chars().take(200).collect(),
            required_identity_kind: RequiredStaffTag::Staff,
            permission_code: code,
        };
        self.write_failed_audit_best_effort(Some(session), &dto, "endpoint", None, request_id)
            .await;
    }

    pub async fn authorize(
        &self,
        session: &SessionView,
        endpoint_template: &str,
        requirement: ConfigPermission,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        if session.session.identity_kind != IdentityKind::Staff {
            self.record_access_denied(session, endpoint_template, None, request_id)
                .await;
            return Err(AppError::Forbidden);
        }
        if !requirement.satisfied_by(&session.group.permissions) {
            self.record_access_denied(
                session,
                endpoint_template,
                Some(requirement.missing_code()),
                request_id,
            )
            .await;
            return Err(AppError::Forbidden);
        }
        Ok(())
    }

    pub async fn confirm_password(
        &self,
        session: &SessionView,
        password: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        crate::settings_admin::confirm_current_password_shared(
            self.uow.as_ref(),
            self.platform.as_ref(),
            self.identity.as_ref(),
            session,
            password,
            request_id,
        )
        .await
    }

    pub async fn record_legacy_denied(
        &self,
        session: Option<&SessionView>,
        route_template: &str,
        group: Option<GroupKey>,
        rejected_fields: Vec<String>,
        reason_code: Option<LegacyDenyReasonCode>,
        request_id: Option<&str>,
    ) {
        let metric_reason = match reason_code {
            Some(LegacyDenyReasonCode::GroupMismatch) => "group_mismatch",
            Some(LegacyDenyReasonCode::QueryGroupPresent) => "query_group_present",
            Some(LegacyDenyReasonCode::BodyGroupPayment) => "body_group_payment",
            Some(LegacyDenyReasonCode::NestedPaymentKey) => "nested_payment_key",
            Some(LegacyDenyReasonCode::SecretClearName) => "secret_clear_name",
            None => "legacy_removed",
        };
        increment_legacy_denied_metric(route_template, metric_reason);
        let Some(actor) = session.filter(|s| s.session.identity_kind == IdentityKind::Staff) else {
            return;
        };
        let mut sorted = rejected_fields;
        sorted.sort();
        sorted.dedup();
        if sorted.is_empty() {
            sorted.push("*".to_owned());
        }
        let dto = ConfigAuditDTO::SettingsLegacyWriteDenied {
            route_template: route_template.to_owned(),
            group,
            rejected_fields: sorted,
            reason_code,
        };
        self.write_failed_audit_best_effort(
            Some(actor),
            &dto,
            "shop_settings",
            Some(1),
            request_id,
        )
        .await;
    }

    fn idempotency_key_checked(idem_header: Option<&str>) -> Result<String, AppError> {
        match idem_header {
            None => Err(AppError::Validation(vec![FieldError::new(
                "Idempotency-Key",
                "required",
            )])),
            Some(k) if is_valid_idempotency_key(k) => Ok(k.to_owned()),
            Some(_) => Err(AppError::Validation(vec![FieldError::new(
                "Idempotency-Key",
                "invalid",
            )])),
        }
    }

    fn compute_request_hash(&self, body: &Value) -> Result<String, AppError> {
        let key = self
            .hmac_keys
            .first()
            .ok_or_else(|| AppError::Internal("缺少 IDEMPOTENCY_HMAC_KEY 配置".to_owned()))?;
        Ok(settings_request_hash(key.as_bytes(), body))
    }

    async fn begin_idem(
        &self,
        tx: &mut dyn TransactionHandle,
        actor_identity_id: i64,
        scope: &str,
        idem_key: &str,
        req_hash: &str,
    ) -> Result<Option<Value>, AppError> {
        self.settings_config
            .lock_settings_idempotency(tx, actor_identity_id, scope, idem_key)
            .await?;
        match self
            .settings_config
            .claim_settings_idempotency(tx, actor_identity_id, scope, idem_key, req_hash)
            .await?
        {
            SettingsIdempotencyClaim::Replay { body, .. } => Ok(Some(body)),
            SettingsIdempotencyClaim::Proceed => Ok(None),
        }
    }

    async fn finish_idem_tx(
        &self,
        tx: Box<dyn TransactionHandle>,
        result: Result<Value, AppError>,
    ) -> Result<Value, AppError> {
        match result {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }
}

/// 共享配置快照同步器：不依赖主密钥即可提供非密 `trade`/开关/熔断快照；有密钥环时同步解密凭据字段。
pub struct ConfigSnapshotSync {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    settings_config: Arc<SettingsConfigFacade>,
    holder: Arc<SettingsSnapshotHolder>,
    env_defaults: EnvLeaseDefaults,
    breaker_on: bool,
    cipher_slot: Arc<std::sync::RwLock<Option<Arc<SecretCipher>>>>,
    last_bundle_fingerprint: std::sync::Mutex<Option<String>>,
}

impl std::fmt::Debug for ConfigSnapshotSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigSnapshotSync")
            .field("breaker_on", &self.breaker_on)
            .finish_non_exhaustive()
    }
}

impl ConfigSnapshotSync {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        settings_config: Arc<SettingsConfigFacade>,
        holder: Arc<SettingsSnapshotHolder>,
        env_defaults: EnvLeaseDefaults,
        breaker_on: bool,
        cipher_slot: Arc<std::sync::RwLock<Option<Arc<SecretCipher>>>>,
    ) -> Self {
        Self {
            uow,
            clock,
            settings_config,
            holder,
            env_defaults,
            breaker_on,
            cipher_slot,
            last_bundle_fingerprint: std::sync::Mutex::new(None),
        }
    }

    async fn refresh_on_tx(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Arc<ConfigSnapshot>, AppError> {
        let bundle = self.settings_config.load_snapshot_bundle(tx).await?;
        let fp = SettingsConfigWorkflow::bundle_fingerprint(&bundle);
        let current = self.holder.current();
        let cached_fp = self
            .last_bundle_fingerprint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if cached_fp.as_deref() == Some(fp.as_str())
            && current.config_version == bundle.shop.version
            && current.gateway_disabled == self.breaker_on
        {
            self.holder
                .mark_confirmed_at_db_version(bundle.shop.version);
            return Ok(current);
        }
        let cipher_arc = self
            .cipher_slot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let next = assemble_snapshot_from_bundle(
            &bundle,
            cipher_arc.as_deref(),
            &self.env_defaults,
            self.breaker_on,
            self.clock.now(),
        );
        self.holder.replace_monotonic(next);
        let snap = self.holder.current();
        self.holder
            .mark_confirmed_at_db_version(snap.config_version);
        *self
            .last_bundle_fingerprint
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fp);
        Ok(snap)
    }
}

impl SnapshotSync for ConfigSnapshotSync {
    fn sync_now(&self) -> BoxFuture<'_, Result<Arc<ConfigSnapshot>, AppError>> {
        Box::pin(async move {
            // B5：后台周期同步路径先执行 previous APIv3 到期清理（独立短事务 + secret.cleared 审计，失败不影响快照刷新）。
            if let Err(err) = cleanup_expired_previous_standalone(
                self.uow.as_ref(),
                self.clock.as_ref(),
                &self.settings_config,
            )
            .await
            {
                tracing::warn!(error = %err, "后台同步 previous APIv3 到期清理失败（继续刷新快照）");
            }
            let mut tx = self.uow.begin_repeatable_read().await?;
            let res = self.refresh_on_tx(&mut *tx).await;
            let _ = tx.rollback().await;
            res
        })
    }

    fn sync_throttled(&self) -> BoxFuture<'_, Result<Arc<ConfigSnapshot>, AppError>> {
        self.sync_now()
    }

    fn sync_throttled_with_tx<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Arc<ConfigSnapshot>, AppError>> {
        Box::pin(async move {
            // N1：业务事务内的节流同步严格只读，不做 previous 到期写清理（避免锁序反转、
            // 写冲突死锁及吞 SQL 错误后复用已进入 aborted 状态的 tx 触发 25P02）。
            // DB 清理只放独立短事务（后台 sync_now / 周期同步）与已先锁 shop_settings 的发布事务。
            self.refresh_on_tx(tx).await
        })
    }

    fn holder(&self) -> Arc<SettingsSnapshotHolder> {
        Arc::clone(&self.holder)
    }
}

impl SnapshotSync for SettingsConfigWorkflow {
    fn sync_now(&self) -> BoxFuture<'_, Result<Arc<ConfigSnapshot>, AppError>> {
        Box::pin(self.sync_snapshot_now_inner())
    }

    fn sync_throttled(&self) -> BoxFuture<'_, Result<Arc<ConfigSnapshot>, AppError>> {
        Box::pin(self.sync_throttled_inner())
    }

    fn holder(&self) -> Arc<SettingsSnapshotHolder> {
        Arc::clone(&self.holder)
    }
}

const DRAFT_BODY_KEYS: [&str; 9] = [
    "expected_draft_revision",
    "expected_version",
    "confirm",
    "current_password",
    "values",
    "secrets",
    "clears",
    "attestations",
    "change_summary",
];
const DISCARD_BODY_KEYS: [&str; 4] = [
    "expected_draft_revision",
    "expected_version",
    "confirm",
    "current_password",
];
const ROLLBACK_BODY_KEYS: [&str; 7] = [
    "target_revision_no",
    "target_config_version",
    "reason",
    "expected_draft_revision",
    "expected_version",
    "confirm",
    "current_password",
];
const PUBLISH_BODY_KEYS: [&str; 12] = [
    "group",
    "groups",
    "draft_revisions",
    "expected_version",
    "confirm",
    "current_password",
    "attestations",
    "retire_window_hours",
    "extended_retire",
    "previous_window_hours",
    "emergency_retire_key_ids",
    "change_summary",
];
const REVERT_ENV_BODY_KEYS: [&str; 4] = [
    "expected_version",
    "reason_code",
    "confirm",
    "current_password",
];

fn ensure_object(body: &Value) -> Result<&Map<String, Value>, AppError> {
    body.as_object()
        .ok_or_else(|| AppError::Validation(vec![FieldError::new("body", "invalid_type")]))
}

fn check_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> Result<(), AppError> {
    let mut unknown: Vec<String> = obj
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(AppError::RequestFieldUnknown {
            details: unknown
                .iter()
                .map(|k| FieldError::new(k, "unknown_field"))
                .collect(),
        })
    }
}

fn req_i64_field(obj: &Map<String, Value>, key: &str) -> Result<i64, AppError> {
    match obj.get(key) {
        None | Some(Value::Null) => {
            Err(AppError::Validation(vec![FieldError::new(key, "required")]))
        }
        Some(v) => v
            .as_i64()
            .ok_or_else(|| AppError::Validation(vec![FieldError::new(key, "invalid_type")])),
    }
}

fn opt_i64_field(obj: &Map<String, Value>, key: &str) -> Result<Option<i64>, AppError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| AppError::Validation(vec![FieldError::new(key, "invalid_type")])),
    }
}

fn opt_str_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, AppError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            key,
            "invalid_type",
        )])),
    }
}

fn check_confirm_field(obj: &Map<String, Value>) -> Result<(), AppError> {
    if obj.get("confirm").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(AppError::Validation(vec![FieldError::new(
            "confirm", "required",
        )]))
    }
}

fn parse_change_summary(obj: &Map<String, Value>) -> Result<String, AppError> {
    match opt_str_field(obj, "change_summary")? {
        None => Ok(String::new()),
        Some(s) if s.chars().count() <= 500 => Ok(s.to_owned()),
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            "change_summary",
            "out_of_range",
        )])),
    }
}

fn parse_attestations_optional(obj: &Map<String, Value>) -> Result<Vec<String>, AppError> {
    match obj.get("attestations") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(v) => check_attestations_known(v),
    }
}

fn active_pks_nonsecret(active_keys: &[PlatformKeyRow]) -> Value {
    let mut rows: Vec<&PlatformKeyRow> = active_keys
        .iter()
        .filter(|k| k.status == "active")
        .collect();
    rows.sort_by(|a, b| a.key_id.cmp(&b.key_id));
    Value::Array(
        rows.into_iter()
            .map(|k| json!({"key_id": k.key_id, "public_key_pem": k.public_key_pem}))
            .collect(),
    )
}

fn group_default_values(
    group: &str,
    shop: &ShopSettingsConfigRow,
    active_keys: &[PlatformKeyRow],
) -> Value {
    match group {
        "payment" => json!({
            "wechat_mch_id": shop.wechat_mch_id,
            "wechat_pay_app_id": shop.wechat_pay_app_id,
            "wechat_mch_serial_no": shop.wechat_mch_serial_no,
            "notify_url": shop.notify_url,
            "refund_notify_url": shop.refund_notify_url,
            "online_pay_enabled": shop.online_pay_enabled,
            "platform_keys": active_pks_nonsecret(active_keys),
        }),
        "miniprogram" => json!({"miniprogram_app_id": shop.miniprogram_app_id}),
        "sun_code" => json!({
            "sun_code_width": 430,
            "line_color": "#000000",
            "is_hyaline": false,
            "env_version": "release",
        }),
        _ => json!({}),
    }
}

fn merge_nonsecret_values(group: &str, base: &Value, overlay: &Value) -> Map<String, Value> {
    let mut out = filter_value_keys(group, base)
        .as_object()
        .cloned()
        .unwrap_or_default();
    for k in group_value_allowlist(group) {
        if let Some(v) = overlay.as_object().and_then(|o| o.get(*k)) {
            out.insert((*k).to_owned(), v.clone());
        }
    }
    out
}

/// E1/E7 环境标识与当前环境基础所需 attestation（操作级追加项仍由 E2-P 发布校验决定）。
fn environment_and_required_attestations(production: bool) -> (&'static str, Vec<&'static str>) {
    let env = if production {
        "production"
    } else {
        "development"
    };
    let required = if production {
        Vec::new()
    } else {
        vec!["trial_warning_confirmed"]
    };
    (env, required)
}

fn pending_clears_from_payload(group: &str, payload: &Value) -> Vec<String> {
    let allowed = group_clear_allowlist(group);
    let mut out = Vec::new();
    if let Some(arr) = payload.get("clears").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str() {
                if allowed.contains(&s) {
                    out.push(s.to_owned());
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn build_secrets_state(
    group: &str,
    cipher: &SecretCipher,
    draft_secrets: &[b2b_modules::settings_config::DraftSecretRow],
    active_secrets: &[b2b_modules::settings_config::ActiveSecretRow],
    pending_clears: &[String],
) -> Vec<Value> {
    group_secret_short_fields(group)
        .iter()
        .map(|short| {
            let clear_flag = format!("{short}_clear");
            let clear_pending = pending_clears.contains(&clear_flag);
            let draft_row = draft_secrets.iter().find(|r| &r.field == short);
            let active_name = draft_secret_active_name(group, short).unwrap_or("");
            let active_row = active_secrets.iter().find(|r| r.name == active_name);
            let pair: Option<(String, i16)> = if let Some(d) = draft_row {
                cipher
                    .decrypt(
                        SettingsConfigWorkflow::draft_aad_str(group, &d.field),
                        &d.cipher_text,
                        &d.nonce,
                        d.key_version,
                    )
                    .ok()
                    .map(|pt| (pt, d.key_version))
            } else if clear_pending {
                None
            } else {
                active_row.and_then(|a| {
                    cipher
                        .decrypt(&a.name, &a.cipher_text, &a.nonce, a.key_version)
                        .ok()
                        .map(|pt| (pt, a.key_version))
                })
            };
            match pair {
                Some((pt, kv)) => json!({
                    "field": short,
                    "configured": true,
                    "masked_tail": masked_tail_of(&pt).as_str(),
                    "fingerprint_sha256": sha256_hex(pt.as_bytes()),
                    "key_version": kv,
                }),
                None => json!({"field": short, "configured": false}),
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn draft_view_json(
    group: &str,
    draft_revision: i64,
    draft_dirty: bool,
    expected_version_hint: i64,
    draft_payload: &Value,
    secrets_state: Vec<Value>,
    clears_pending: Vec<String>,
    now: DateTime<Utc>,
    unchanged: bool,
) -> Value {
    json!({
        "group": group,
        "draft_revision": draft_revision,
        "draft_dirty": draft_dirty,
        "expected_version_hint": expected_version_hint,
        "values": filter_value_keys(group, draft_payload),
        "secrets_state": secrets_state,
        "clears_pending": clears_pending,
        "updated_at": now,
        "unchanged": unchanged,
    })
}

impl SettingsConfigWorkflow {
    pub async fn save_draft(
        &self,
        session: &SessionView,
        group: &str,
        body: &Value,
        idem_header: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        const ENDPOINT: &str = "/api/v1/admin/settings/drafts/{group}";
        if !b2b_core::settings_config::SETTINGS_GROUPS.contains(&group) {
            self.authorize(
                session,
                ENDPOINT,
                ConfigPermission::AnyManageOrCredentials,
                request_id,
            )
            .await?;
            return Err(AppError::RequestFieldUnknown {
                details: vec![FieldError::new("group", "unknown_group")],
            });
        }
        self.authorize(session, ENDPOINT, group_perm_requirement(group), request_id)
            .await?;
        let obj = ensure_object(body)?;
        check_allowed_keys(obj, &DRAFT_BODY_KEYS)?;
        let expected_draft_rev = req_i64_field(obj, "expected_draft_revision")?;
        let _ = opt_i64_field(obj, "expected_version")?;
        check_confirm_field(obj)?;
        let change_summary = parse_change_summary(obj)?;
        let _ = change_summary;
        let current_password = opt_str_field(obj, "current_password")?;
        let idem_key = Self::idempotency_key_checked(idem_header)?;
        let _attestations = parse_attestations_optional(obj)?;

        if group != "sun_code" {
            self.confirm_password(session, current_password, request_id)
                .await?;
        }

        let actor_identity_id = session.session.identity_id.get();
        let user_id = session.session.user_id.get();
        let gk = Self::group_key(group)?;
        let mut tx = self.uow.begin().await?;
        let result: Result<Value, AppError> = async {
            let req_hash = self.compute_request_hash(body)?;
            if let Some(replay) = self
                .begin_idem(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2d",
                    &idem_key,
                    &req_hash,
                )
                .await?
            {
                return Ok(replay);
            }
            let state = self
                .settings_config
                .get_group_state(&mut *tx, group, true)
                .await?;
            if state.draft_revision != expected_draft_rev {
                return Err(AppError::DraftRevisionConflict {
                    current_draft_revision: state.draft_revision,
                });
            }
            let shop = self
                .settings_config
                .load_shop_config(&mut *tx, false)
                .await?;
            let draft = self
                .settings_config
                .get_draft(&mut *tx, group, true)
                .await?;
            let patch_values = match obj.get("values") {
                None => Map::new(),
                Some(v) => {
                    validate_group_values_patch(group, v, &self.public_base_url, self.production)?
                }
            };
            let mut secrets_patch: BTreeMap<String, String> = BTreeMap::new();
            if let Some(sv) = obj.get("secrets") {
                let smap = sv.as_object().ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("secrets", "invalid_type")])
                })?;
                for (k, val) in smap {
                    if !group_secret_short_fields(group).contains(&k.as_str()) {
                        return Err(AppError::RequestFieldUnknown {
                            details: vec![FieldError::new(k, "unknown_field")],
                        });
                    }
                    let pt = val.as_str().ok_or_else(|| {
                        AppError::Validation(vec![FieldError::new(k, "invalid_type")])
                    })?;
                    validate_secret_plaintext(k, pt)?;
                    secrets_patch.insert(k.clone(), pt.to_owned());
                }
            }
            let mut clear_flags_ordered: Vec<String> = Vec::new();
            let mut clear_shorts: Vec<String> = Vec::new();
            if let Some(cv) = obj.get("clears") {
                let arr = cv.as_array().ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("clears", "invalid_type")])
                })?;
                for (i, item) in arr.iter().enumerate() {
                    let s = item.as_str().ok_or_else(|| {
                        AppError::Validation(vec![FieldError::at(i, "clears", "invalid_type")])
                    })?;
                    if !group_clear_allowlist(group).contains(&s) {
                        return Err(AppError::RequestFieldUnknown {
                            details: vec![FieldError::at(i, "clears", "unknown_field")],
                        });
                    }
                    let short = s.strip_suffix("_clear").unwrap_or(s).to_owned();
                    clear_flags_ordered.push(s.to_owned());
                    clear_shorts.push(short);
                }
            }
            let mut conflict_details = Vec::new();
            for (i, short) in clear_shorts.iter().enumerate() {
                if secrets_patch.contains_key(short.as_str()) {
                    conflict_details.push(FieldError::at(
                        i,
                        "clears",
                        "conflict_with_secret_value",
                    ));
                }
            }
            if !conflict_details.is_empty() {
                return Err(AppError::Validation(conflict_details));
            }

            let existing_ds = self
                .settings_config
                .list_draft_secrets(&mut *tx, group)
                .await?;
            let active_secrets = self
                .settings_config
                .load_snapshot_bundle(&mut *tx)
                .await?
                .active_secrets;
            let mut existing_plain: BTreeMap<String, String> = BTreeMap::new();
            for row in &existing_ds {
                let pt = self.decrypt_draft_secret(group, row)?;
                existing_plain.insert(row.field.clone(), pt);
            }
            let mut new_plain = existing_plain.clone();
            for (k, pt) in &secrets_patch {
                new_plain.insert(k.clone(), pt.clone());
            }
            for short in &clear_shorts {
                new_plain.remove(short.as_str());
            }

            let new_non_secret =
                merge_nonsecret_values(group, &draft.payload, &Value::Object(patch_values.clone()));
            let old_non_secret = filter_value_keys(group, &draft.payload);
            let values_same =
                b2b_core::settings_config::canonical_json_string(&Value::Object(
                    new_non_secret.clone(),
                )) == b2b_core::settings_config::canonical_json_string(&old_non_secret);
            let mut old_fp: BTreeMap<String, String> = BTreeMap::new();
            let mut new_fp: BTreeMap<String, String> = BTreeMap::new();
            for (k, v) in &existing_plain {
                old_fp.insert(k.clone(), sha256_hex(v.as_bytes()));
            }
            for (k, v) in &new_plain {
                new_fp.insert(k.clone(), sha256_hex(v.as_bytes()));
            }
            let secrets_same = old_fp == new_fp;

            let existing_pending = pending_clears_from_payload(group, &draft.payload);
            let mut pending_set: BTreeSet<String> = existing_pending.iter().cloned().collect();
            for flag in &clear_flags_ordered {
                pending_set.insert(flag.clone());
            }
            for short in secrets_patch.keys() {
                pending_set.remove(&format!("{short}_clear"));
            }
            let new_pending_clears: Vec<String> = pending_set.into_iter().collect();
            let clears_same = new_pending_clears == existing_pending;

            let now = self.clock.now();
            if values_same && secrets_same && clears_same {
                let st = build_secrets_state(
                    group,
                    &self.cipher,
                    &existing_ds,
                    &active_secrets,
                    &existing_pending,
                );
                let view = draft_view_json(
                    group,
                    state.draft_revision,
                    state.draft_dirty,
                    shop.version,
                    &draft.payload,
                    st,
                    existing_pending,
                    now,
                    true,
                );
                self.settings_config
                    .complete_settings_idempotency(
                        &mut *tx,
                        actor_identity_id,
                        "settings:e2d",
                        &idem_key,
                        200,
                        &view,
                    )
                    .await?;
                return Ok(view);
            }

            for (short, pt) in &secrets_patch {
                let enc = self.cipher.encrypt(Self::draft_aad_str(group, short), pt)?;
                self.settings_config
                    .upsert_draft_secret(
                        &mut *tx,
                        SecretWriteInput {
                            name: draft_secret_active_name(group, short)
                                .unwrap_or("")
                                .to_owned(),
                            cipher_text: enc.cipher_text,
                            nonce: enc.nonce,
                            key_version: enc.key_version,
                            updated_by: user_id,
                            now,
                        },
                        group,
                        short,
                    )
                    .await?;
            }
            for short in &clear_shorts {
                self.settings_config
                    .delete_draft_secret(&mut *tx, group, short)
                    .await?;
            }

            let mut new_payload_map = new_non_secret;
            if !new_pending_clears.is_empty() {
                new_payload_map.insert("clears".to_owned(), json!(new_pending_clears));
            }
            let new_payload = Value::Object(new_payload_map);
            let new_draft_rev = state.draft_revision + 1;
            self.settings_config
                .save_draft_state(
                    &mut *tx,
                    group,
                    &new_payload,
                    new_draft_rev,
                    true,
                    user_id,
                    now,
                )
                .await?;

            let mut changed_fields: BTreeSet<String> = BTreeSet::new();
            for (k, v) in &patch_values {
                if draft.payload.get(k) != Some(v) {
                    changed_fields.insert(k.clone());
                }
            }
            for short in secrets_patch.keys() {
                changed_fields.insert(short.clone());
            }
            for short in &clear_shorts {
                if !changed_fields.contains(short) {
                    changed_fields.insert(format!("{short}_clear"));
                }
            }
            let secret_fps: Vec<SecretFingerprintItem> = secrets_patch
                .iter()
                .map(|(short, pt)| SecretFingerprintItem {
                    field: short.clone(),
                    fingerprint_sha256: sha256_hex(pt.as_bytes()),
                })
                .collect();
            let dto = ConfigAuditDTO::SettingsDraftSaved {
                group: gk,
                draft_revision: new_draft_rev,
                changed_fields: changed_fields.into_iter().collect(),
                secret_fingerprints: if secret_fps.is_empty() {
                    None
                } else {
                    Some(secret_fps)
                },
            };
            self.write_audit_tx(
                &mut *tx,
                Some(session),
                request_id,
                &dto,
                AuditResult::Ok,
                "settings_draft",
                None,
            )
            .await?;

            let updated_ds = self
                .settings_config
                .list_draft_secrets(&mut *tx, group)
                .await?;
            let st = build_secrets_state(
                group,
                &self.cipher,
                &updated_ds,
                &active_secrets,
                &new_pending_clears,
            );
            let view = draft_view_json(
                group,
                new_draft_rev,
                true,
                shop.version,
                &new_payload,
                st,
                new_pending_clears,
                now,
                false,
            );
            self.settings_config
                .complete_settings_idempotency(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2d",
                    &idem_key,
                    200,
                    &view,
                )
                .await?;
            Ok(view)
        }
        .await;
        self.finish_idem_tx(tx, result).await
    }

    pub async fn discard_draft(
        &self,
        session: &SessionView,
        group: &str,
        body: &Value,
        idem_header: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        const ENDPOINT: &str = "/api/v1/admin/settings/drafts/{group}/discard";
        if !b2b_core::settings_config::SETTINGS_GROUPS.contains(&group) {
            self.authorize(
                session,
                ENDPOINT,
                ConfigPermission::AnyManageOrCredentials,
                request_id,
            )
            .await?;
            return Err(AppError::RequestFieldUnknown {
                details: vec![FieldError::new("group", "unknown_group")],
            });
        }
        self.authorize(session, ENDPOINT, group_perm_requirement(group), request_id)
            .await?;
        let obj = ensure_object(body)?;
        check_allowed_keys(obj, &DISCARD_BODY_KEYS)?;
        let expected_draft_rev = req_i64_field(obj, "expected_draft_revision")?;
        let expected_version = req_i64_field(obj, "expected_version")?;
        check_confirm_field(obj)?;
        let current_password = opt_str_field(obj, "current_password")?;
        let idem_key = Self::idempotency_key_checked(idem_header)?;

        if group != "sun_code" {
            self.confirm_password(session, current_password, request_id)
                .await?;
        }

        let actor_identity_id = session.session.identity_id.get();
        let user_id = session.session.user_id.get();
        let gk = Self::group_key(group)?;
        let mut tx = self.uow.begin().await?;
        let result: Result<Value, AppError> = async {
            let req_hash = self.compute_request_hash(body)?;
            if let Some(replay) = self
                .begin_idem(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2x",
                    &idem_key,
                    &req_hash,
                )
                .await?
            {
                return Ok(replay);
            }
            let shop = self
                .settings_config
                .load_shop_config(&mut *tx, true)
                .await?;
            let state = self
                .settings_config
                .get_group_state(&mut *tx, group, true)
                .await?;
            if state.draft_revision != expected_draft_rev {
                return Err(AppError::DraftRevisionConflict {
                    current_draft_revision: state.draft_revision,
                });
            }
            if shop.version != expected_version {
                return Err(AppError::ConfigVersionConflict {
                    current_version: shop.version,
                });
            }
            self.settings_config
                .delete_group_draft_secrets(&mut *tx, group)
                .await?;
            let reset_payload = if state.active_revision >= 1 {
                let active_rev = self
                    .settings_config
                    .get_revision_by_no(&mut *tx, group, state.active_revision)
                    .await?;
                match active_rev {
                    Some(r) => filter_value_keys(group, &r.payload),
                    None => json!({}),
                }
            } else {
                json!({})
            };
            let new_draft_rev = state.draft_revision + 1;
            let now = self.clock.now();
            self.settings_config
                .save_draft_state(
                    &mut *tx,
                    group,
                    &reset_payload,
                    new_draft_rev,
                    false,
                    user_id,
                    now,
                )
                .await?;
            let dto = ConfigAuditDTO::SettingsDraftDiscarded {
                group: gk,
                draft_revision: new_draft_rev,
            };
            self.write_audit_tx(
                &mut *tx,
                Some(session),
                request_id,
                &dto,
                AuditResult::Ok,
                "settings_draft",
                None,
            )
            .await?;
            let view = json!({"draft_revision": new_draft_rev, "draft_dirty": false});
            self.settings_config
                .complete_settings_idempotency(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2x",
                    &idem_key,
                    200,
                    &view,
                )
                .await?;
            Ok(view)
        }
        .await;
        self.finish_idem_tx(tx, result).await
    }

    pub async fn rollback_draft(
        &self,
        session: &SessionView,
        group: &str,
        body: &Value,
        idem_header: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        const ENDPOINT: &str = "/api/v1/admin/settings/drafts/{group}/rollback";
        if !b2b_core::settings_config::SETTINGS_GROUPS.contains(&group) {
            self.authorize(
                session,
                ENDPOINT,
                ConfigPermission::AnyManageOrCredentials,
                request_id,
            )
            .await?;
            return Err(AppError::RequestFieldUnknown {
                details: vec![FieldError::new("group", "unknown_group")],
            });
        }
        self.authorize(
            session,
            ENDPOINT,
            ConfigPermission::CredentialsManage,
            request_id,
        )
        .await?;
        let obj = ensure_object(body)?;
        check_allowed_keys(obj, &ROLLBACK_BODY_KEYS)?;
        let target_rev_no = opt_i64_field(obj, "target_revision_no")?;
        let target_cv = opt_i64_field(obj, "target_config_version")?;
        if target_rev_no.is_some() == target_cv.is_some() {
            return Err(AppError::Validation(vec![FieldError::new(
                "target_revision_no",
                "invalid",
            )]));
        }
        let reason = match opt_str_field(obj, "reason")? {
            Some(r) if (1..=500).contains(&r.chars().count()) => r.to_owned(),
            Some(_) => {
                return Err(AppError::Validation(vec![FieldError::new(
                    "reason",
                    "out_of_range",
                )]));
            }
            None => {
                return Err(AppError::Validation(vec![FieldError::new(
                    "reason", "required",
                )]));
            }
        };
        let expected_draft_rev = req_i64_field(obj, "expected_draft_revision")?;
        let _ = opt_i64_field(obj, "expected_version")?;
        check_confirm_field(obj)?;
        let current_password = opt_str_field(obj, "current_password")?;
        let idem_key = Self::idempotency_key_checked(idem_header)?;

        self.confirm_password(session, current_password, request_id)
            .await?;

        let actor_identity_id = session.session.identity_id.get();
        let user_id = session.session.user_id.get();
        let gk = Self::group_key(group)?;
        let mut tx = self.uow.begin().await?;
        let result: Result<Value, AppError> = async {
            let req_hash = self.compute_request_hash(body)?;
            if let Some(replay) = self
                .begin_idem(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2r",
                    &idem_key,
                    &req_hash,
                )
                .await?
            {
                return Ok(replay);
            }
            let shop = self
                .settings_config
                .load_shop_config(&mut *tx, false)
                .await?;
            let state = self
                .settings_config
                .get_group_state(&mut *tx, group, true)
                .await?;
            if state.draft_revision != expected_draft_rev {
                return Err(AppError::DraftRevisionConflict {
                    current_draft_revision: state.draft_revision,
                });
            }
            let target_rev = match (target_rev_no, target_cv) {
                (Some(no), None) => {
                    self.settings_config
                        .get_revision_by_no(&mut *tx, group, no)
                        .await?
                }
                (None, Some(cv)) => {
                    self.settings_config
                        .get_revision_by_config_version(&mut *tx, group, cv)
                        .await?
                }
                _ => None,
            }
            .ok_or(AppError::NotFound)?;

            let reset_values = filter_value_keys(group, &target_rev.payload);
            let active_names: Vec<String> = self
                .settings_config
                .list_active_secret_versions(&mut *tx)
                .await?
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            let mut missing: Vec<String> = Vec::new();
            for short in group_secret_short_fields(group) {
                let active_name = draft_secret_active_name(group, short).unwrap_or("");
                let referenced_in_target = target_rev
                    .payload
                    .get(*short)
                    .is_some_and(|v| v.is_object());
                let missing_in_active = !active_names.iter().any(|n| n == active_name);
                if referenced_in_target || missing_in_active {
                    missing.push((*short).to_owned());
                }
            }
            missing.sort();
            missing.dedup();

            let new_draft_rev = state.draft_revision + 1;
            let now = self.clock.now();
            self.settings_config
                .save_draft_state(
                    &mut *tx,
                    group,
                    &reset_values,
                    new_draft_rev,
                    true,
                    user_id,
                    now,
                )
                .await?;
            let dto = ConfigAuditDTO::SettingsDraftRollbackGenerated {
                group: gk,
                target_revision_no: target_rev.revision_no,
                target_config_version: Some(target_rev.config_version),
                missing_secret_fields: missing.clone(),
            };
            self.write_audit_tx(
                &mut *tx,
                Some(session),
                request_id,
                &dto,
                AuditResult::Ok,
                "settings_draft",
                None,
            )
            .await?;

            let _ = reason;
            let bundle = self.settings_config.load_snapshot_bundle(&mut *tx).await?;
            let ds = self
                .settings_config
                .list_draft_secrets(&mut *tx, group)
                .await?;
            let st = build_secrets_state(group, &self.cipher, &ds, &bundle.active_secrets, &[]);
            let mut view = draft_view_json(
                group,
                new_draft_rev,
                true,
                shop.version,
                &reset_values,
                st,
                Vec::new(),
                now,
                false,
            );
            if let Value::Object(map) = &mut view {
                map.insert("missing_secret_fields".to_owned(), json!(missing));
            }
            self.settings_config
                .complete_settings_idempotency(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2r",
                    &idem_key,
                    200,
                    &view,
                )
                .await?;
            Ok(view)
        }
        .await;
        self.finish_idem_tx(tx, result).await
    }
}

#[derive(Debug, Clone)]
struct PublishParams {
    groups: Vec<String>,
    draft_revisions: Option<BTreeMap<String, i64>>,
    expected_version: i64,
    attestations: Vec<String>,
    retire_window_hours: i64,
    emergency_retire_key_ids: Vec<String>,
    previous_window_hours: i64,
    change_summary: String,
}

fn opt_bool_field(obj: &Map<String, Value>, key: &str) -> Result<Option<bool>, AppError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(AppError::Validation(vec![FieldError::new(
            key,
            "invalid_type",
        )])),
    }
}

impl SettingsConfigWorkflow {
    pub async fn publish(
        &self,
        session: &SessionView,
        body: &Value,
        idem_header: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        const ENDPOINT: &str = "/api/v1/admin/settings/publish";
        self.authorize(
            session,
            ENDPOINT,
            ConfigPermission::AnyManageOrCredentials,
            request_id,
        )
        .await?;
        let obj = ensure_object(body)?;
        check_allowed_keys(obj, &PUBLISH_BODY_KEYS)?;

        let group_opt = opt_str_field(obj, "group")?;
        let groups_opt: Option<Vec<String>> = match obj.get("groups") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let arr = v.as_array().ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("groups", "invalid_type")])
                })?;
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    out.push(
                        item.as_str()
                            .ok_or_else(|| {
                                AppError::Validation(vec![FieldError::new(
                                    "groups",
                                    "invalid_type",
                                )])
                            })?
                            .to_owned(),
                    );
                }
                Some(out)
            }
        };
        let mut raw_groups = match (group_opt, groups_opt) {
            (None, None) => {
                return Err(AppError::Validation(vec![FieldError::new(
                    "groups", "required",
                )]));
            }
            (Some(g), None) => vec![g.to_owned()],
            (None, Some(gs)) => {
                if gs.is_empty() || gs.len() > 2 {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "groups",
                        "out_of_range",
                    )]));
                }
                gs
            }
            (Some(g), Some(gs)) => {
                if !(gs.len() == 1 && gs[0] == g) {
                    return Err(AppError::RequestFieldUnknown {
                        details: vec![FieldError::new("groups", "conflicts_with_group")],
                    });
                }
                vec![g.to_owned()]
            }
        };
        for g in &raw_groups {
            if !b2b_core::settings_config::SETTINGS_GROUPS.contains(&g.as_str()) {
                return Err(AppError::RequestFieldUnknown {
                    details: vec![FieldError::new("groups", "unknown_group")],
                });
            }
        }
        raw_groups.sort_by_key(|g| {
            b2b_core::settings_config::SETTINGS_GROUPS
                .iter()
                .position(|x| x == g)
                .unwrap_or(99)
        });
        raw_groups.dedup();
        let groups = raw_groups;

        let group_perm = if groups.as_slice() == ["sun_code"] {
            ConfigPermission::SettingsManage
        } else {
            ConfigPermission::CredentialsManage
        };
        self.authorize(session, ENDPOINT, group_perm, request_id)
            .await?;

        // R3.1.5：draft_revisions 可选；传了则按目标组逐个比对存在的键，不要求键集与 groups 全等。
        let draft_revisions: Option<BTreeMap<String, i64>> = match obj.get("draft_revisions") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let map = v.as_object().ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new("draft_revisions", "invalid_type")])
                })?;
                let mut out = BTreeMap::new();
                for (k, val) in map {
                    out.insert(
                        k.clone(),
                        val.as_i64().ok_or_else(|| {
                            AppError::Validation(vec![FieldError::new(
                                "draft_revisions",
                                "invalid_type",
                            )])
                        })?,
                    );
                }
                Some(out)
            }
        };
        let expected_version = req_i64_field(obj, "expected_version")?;
        check_confirm_field(obj)?;
        let attestations = parse_attestations_optional(obj)?;
        let retire_window_hours = opt_i64_field(obj, "retire_window_hours")?.unwrap_or(24);
        if !(1..=72).contains(&retire_window_hours) {
            return Err(AppError::RetireWindowOutOfRange);
        }
        let extended_retire = opt_bool_field(obj, "extended_retire")?.unwrap_or(false);
        if retire_window_hours > 24 && !extended_retire {
            return Err(AppError::RetireWindowConfirmRequired);
        }
        let previous_window_hours = opt_i64_field(obj, "previous_window_hours")?.unwrap_or(24);
        if !(1..=24).contains(&previous_window_hours) {
            return Err(AppError::RetireWindowOutOfRange);
        }
        let emergency_retire_key_ids: Vec<String> = match obj.get("emergency_retire_key_ids") {
            None | Some(Value::Null) => Vec::new(),
            Some(v) => {
                let arr = v.as_array().ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "emergency_retire_key_ids",
                        "invalid_type",
                    )])
                })?;
                let mut ids = Vec::with_capacity(arr.len());
                for item in arr {
                    ids.push(
                        item.as_str()
                            .ok_or_else(|| {
                                AppError::Validation(vec![FieldError::new(
                                    "emergency_retire_key_ids",
                                    "invalid_type",
                                )])
                            })?
                            .to_owned(),
                    );
                }
                ids.sort();
                ids.dedup();
                ids
            }
        };
        let change_summary = parse_change_summary(obj)?;
        let current_password = opt_str_field(obj, "current_password")?;
        let idem_key = Self::idempotency_key_checked(idem_header)?;

        if groups.iter().any(|g| g != "sun_code") {
            self.confirm_password(session, current_password, request_id)
                .await?;
        }

        let params = PublishParams {
            groups,
            draft_revisions,
            expected_version,
            attestations,
            retire_window_hours,
            emergency_retire_key_ids,
            previous_window_hours,
            change_summary,
        };
        let actor_identity_id = session.session.identity_id.get();
        let mut tx = self.uow.begin().await?;
        let result: Result<Value, AppError> = async {
            let req_hash = self.compute_request_hash(body)?;
            if let Some(replay) = self
                .begin_idem(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2p",
                    &idem_key,
                    &req_hash,
                )
                .await?
            {
                return Ok(replay);
            }
            let view = self
                .execute_publish_tx(&mut *tx, session, request_id, &params)
                .await?;
            self.settings_config
                .complete_settings_idempotency(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2p",
                    &idem_key,
                    200,
                    &view,
                )
                .await?;
            Ok(view)
        }
        .await;
        let committed = self.finish_idem_tx(tx, result).await?;
        if let Err(err) = self.sync_now().await {
            tracing::warn!(error = %err, "E2-P 提交后本地快照首次刷新失败，重试一次");
            if let Err(err2) = self.sync_now().await {
                tracing::warn!(error = %err2, "E2-P 提交后本地快照重试仍失败，交由后台轮询收敛");
            }
        }
        Ok(committed)
    }
}

struct GroupPlan {
    group: String,
    state: GroupStateRow,
    desired_values: Map<String, Value>,
    secret_writes: BTreeMap<String, String>,
    secret_clears: Vec<String>,
    platform_add: Vec<(String, String, DateTime<Utc>)>,
    platform_remove: Vec<(String, DateTime<Utc>, bool, &'static str)>,
    unchanged: bool,
}

fn str_from_map(map: &Map<String, Value>, key: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn bool_from_map(map: &Map<String, Value>, key: &str, fallback: bool) -> bool {
    map.get(key).and_then(Value::as_bool).unwrap_or(fallback)
}

/// B5/N1：执行 previous APIv3 到期清理（删除 previous 密文行、清空到期时间、按需写 `secret.cleared`）。
///
/// 锁序固定先 `shop_settings FOR UPDATE` 再删 `app_secrets`（与发布事务一致）；并发清理在同一行锁上串行，
/// 后到者在 READ COMMITTED 下读到 `exp = NULL` 直接提前返回。`secret.cleared` 仅在 `deleted == true` 时写。
/// 所有 SQL 错误一律返回调用方回滚整个短事务，绝不吞错后继续复用同一 `tx`。
async fn cleanup_expired_previous_in_tx(
    tx: &mut dyn TransactionHandle,
    now: DateTime<Utc>,
    settings_config: &SettingsConfigFacade,
) -> Result<bool, AppError> {
    let shop = settings_config.load_shop_config(tx, true).await?;
    if shop.apiv3_previous_expires_at.is_none_or(|exp| exp > now) {
        return Ok(false);
    }
    let deleted = settings_config
        .delete_active_secret(tx, "wechatpay_api_v3_key_previous")
        .await?;
    settings_config.set_apiv3_previous_expiry(tx, None).await?;
    if !deleted {
        return Ok(false);
    }
    let dto = ConfigAuditDTO::SecretCleared {
        name: SecretName::new("wechatpay_api_v3_key_previous")?,
        reason_code: SecretClearReason::PreviousWindowExpired,
    };
    let payload = dto
        .to_audit_json("ok")
        .map_err(|e| AppError::Internal(format!("audit dto whitelist failed: {e}")))?;
    let entry = AuditEntry {
        actor_user_id: None,
        actor_identity: None,
        action: dto.action().as_str().to_owned(),
        object_type: "app_secrets".to_owned(),
        object_id: None,
        before_data: None,
        after_data: Some(payload),
        result: AuditResult::Ok,
        request_id: None,
    };
    settings_config.insert_settings_audit(tx, &entry).await?;
    Ok(true)
}

/// B5：独立短事务执行 previous APIv3 到期清理，返回是否删除了 previous 密文行。
async fn cleanup_expired_previous_standalone(
    uow: &dyn UnitOfWork,
    clock: &dyn Clock,
    settings_config: &SettingsConfigFacade,
) -> Result<bool, AppError> {
    let now = clock.now();
    let mut tx = uow.begin().await?;
    match cleanup_expired_previous_in_tx(&mut *tx, now, settings_config).await {
        Ok(deleted) => {
            tx.commit().await?;
            Ok(deleted)
        }
        Err(err) => {
            if let Err(rb_err) = tx.rollback().await {
                tracing::warn!(error = %rb_err, "previous APIv3 到期清理失败后回滚也失败");
            }
            Err(err)
        }
    }
}

impl SettingsConfigWorkflow {
    async fn cleanup_expired_previous_key(&self) {
        if let Err(err) = cleanup_expired_previous_standalone(
            self.uow.as_ref(),
            self.clock.as_ref(),
            &self.settings_config,
        )
        .await
        {
            tracing::warn!(error = %err, "previous APIv3 到期清理失败（不影响主流程）");
        }
    }

    async fn execute_publish_tx(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        params: &PublishParams,
    ) -> Result<Value, AppError> {
        let now = self.clock.now();
        let user_id = session.session.user_id.get();
        let shop = self.settings_config.load_shop_config(tx, true).await?;
        self.settings_config
            .lock_payment_identity_exclusive(tx)
            .await?;
        if shop.version != params.expected_version {
            return Err(AppError::ConfigVersionConflict {
                current_version: shop.version,
            });
        }

        let bundle = self.settings_config.load_snapshot_bundle(tx).await?;
        let all_keys = bundle.platform_keys.clone();
        let mut active_plain: BTreeMap<String, (String, i16)> = BTreeMap::new();
        let mut active_fp: BTreeMap<String, String> = BTreeMap::new();
        for row in &bundle.active_secrets {
            if let Some(pt) = self.decrypt_active_row(row) {
                active_fp.insert(row.name.clone(), sha256_hex(pt.as_bytes()));
                active_plain.insert(row.name.clone(), (pt, row.key_version));
            }
        }
        let mut active_names: BTreeSet<String> = bundle
            .active_secrets
            .iter()
            .map(|r| r.name.clone())
            .collect();

        let mut plans: Vec<GroupPlan> = Vec::new();
        for group in &params.groups {
            let state = self
                .settings_config
                .get_group_state(tx, group, true)
                .await?;
            let draft = self.settings_config.get_draft(tx, group, true).await?;
            if let Some(map) = &params.draft_revisions {
                if let Some(expected_dr) = map.get(group) {
                    if state.draft_revision != *expected_dr {
                        return Err(AppError::DraftRevisionConflict {
                            current_draft_revision: state.draft_revision,
                        });
                    }
                }
            }
            let active_rev_payload = if state.active_revision >= 1 {
                self.settings_config
                    .get_revision_by_no(tx, group, state.active_revision)
                    .await?
                    .map(|r| filter_value_keys(group, &r.payload))
                    .unwrap_or_else(|| json!({}))
            } else {
                json!({})
            };
            let defaults = group_default_values(group, &shop, &all_keys);
            let active_base = merge_nonsecret_values(
                group,
                &defaults,
                &filter_value_keys(group, &active_rev_payload),
            );
            let desired_values =
                merge_nonsecret_values(group, &Value::Object(active_base.clone()), &draft.payload);

            let mut desired_no_pk = desired_values.clone();
            desired_no_pk.remove("platform_keys");
            let mut active_no_pk = active_base.clone();
            active_no_pk.remove("platform_keys");
            let nonsecret_changed =
                b2b_core::settings_config::canonical_json_string(&Value::Object(desired_no_pk))
                    != b2b_core::settings_config::canonical_json_string(&Value::Object(
                        active_no_pk,
                    ));

            let mut platform_add: Vec<(String, String, DateTime<Utc>)> = Vec::new();
            let mut platform_remove: Vec<(String, DateTime<Utc>, bool, &'static str)> = Vec::new();
            if group == "payment" {
                if let Some(arr) = desired_values
                    .get("platform_keys")
                    .and_then(Value::as_array)
                {
                    for item in arr {
                        let key_id = item.get("key_id").and_then(Value::as_str).unwrap_or("");
                        let pem = item
                            .get("public_key_pem")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if key_id.is_empty() || pem.is_empty() {
                            continue;
                        }
                        let fp = b2b_core::settings_config::platform_key_fingerprint(pem)?;
                        if let Some(existing) = all_keys.iter().find(|r| r.key_id == key_id) {
                            let existing_fp = b2b_core::settings_config::platform_key_fingerprint(
                                &existing.public_key_pem,
                            )?;
                            if existing_fp != fp {
                                return Err(AppError::PlatformKeyConflict {
                                    details: vec![FieldError::new(
                                        "public_key_pem",
                                        "immutable_pem",
                                    )],
                                });
                            }
                        } else {
                            let not_before = item
                                .get("not_before")
                                .and_then(Value::as_str)
                                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                                .map(|dt| dt.with_timezone(&Utc))
                                .unwrap_or(now);
                            platform_add.push((key_id.to_owned(), pem.to_owned(), not_before));
                        }
                    }
                }
                let desired_ids: BTreeSet<&str> = desired_values
                    .get("platform_keys")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.get("key_id").and_then(Value::as_str))
                    .collect();
                let window_end = now + Duration::hours(params.retire_window_hours);
                for row in all_keys
                    .iter()
                    .filter(|r| r.status == "active" && !desired_ids.contains(r.key_id.as_str()))
                {
                    let emergency = params
                        .emergency_retire_key_ids
                        .iter()
                        .any(|k| k == &row.key_id);
                    if emergency {
                        // B4：所有 status='active' 的省略 key（含已进入常规窗口、retired_after 非远期的 key）
                        // 命中紧急退役立即退役；差异写入 platform_remove 使 unchanged 判定反映实际退役。
                        platform_remove.push((row.key_id.clone(), now, true, "retired"));
                        continue;
                    }
                    // 非紧急窗口逻辑不变：仅尚未进入退役窗口的 active key 计算常规退役窗口，已在窗口内的不延长。
                    if row.retired_after < far_future_retired_after() {
                        continue;
                    }
                    let (retire_after, target_status) = if window_end <= row.not_before {
                        (window_end, "retired")
                    } else {
                        (window_end, "active")
                    };
                    if row.retired_after.timestamp() != retire_after.timestamp()
                        || row.status != target_status
                    {
                        platform_remove.push((
                            row.key_id.clone(),
                            retire_after,
                            false,
                            target_status,
                        ));
                    }
                }
            }

            let draft_ds = self.settings_config.list_draft_secrets(tx, group).await?;
            let draft_secret_map: BTreeMap<&str, &b2b_modules::settings_config::DraftSecretRow> =
                draft_ds.iter().map(|r| (r.field.as_str(), r)).collect();
            let pending_clears = pending_clears_from_payload(group, &draft.payload);
            let clear_shorts: BTreeSet<String> = pending_clears
                .iter()
                .filter_map(|f| f.strip_suffix("_clear").map(str::to_owned))
                .collect();

            let mut secret_writes: BTreeMap<String, String> = BTreeMap::new();
            let mut secret_clears: Vec<String> = Vec::new();
            for short in group_secret_short_fields(group) {
                let active_name = draft_secret_active_name(group, short).unwrap_or("");
                if clear_shorts.contains(*short) {
                    if active_names.contains(active_name) {
                        secret_clears.push((*short).to_owned());
                    }
                    continue;
                }
                if let Some(drow) = draft_secret_map.get(short) {
                    let pt = self.decrypt_draft_secret(group, drow)?;
                    let pt_fp = sha256_hex(pt.as_bytes());
                    if active_fp.get(active_name) != Some(&pt_fp) {
                        secret_writes.insert((*short).to_owned(), pt);
                    }
                }
            }

            let unchanged = !nonsecret_changed
                && secret_writes.is_empty()
                && secret_clears.is_empty()
                && platform_add.is_empty()
                && platform_remove.is_empty()
                && !(group == "payment" && shop.payment_source_mode != "db");

            plans.push(GroupPlan {
                group: group.clone(),
                state,
                desired_values,
                secret_writes,
                secret_clears,
                platform_add,
                platform_remove,
                unchanged,
            });
        }

        let payment_plan = plans.iter().find(|p| p.group == "payment");
        let miniprogram_app_id_after = plans
            .iter()
            .find(|p| p.group == "miniprogram")
            .map(|p| str_from_map(&p.desired_values, "miniprogram_app_id"))
            .unwrap_or_else(|| shop.miniprogram_app_id.clone());

        let mut initial_bind_info: Option<(String, String)> = None;
        if let Some(pplan) = payment_plan {
            let mch_after = str_from_map(&pplan.desired_values, "wechat_mch_id");
            let pay_appid_after = str_from_map(&pplan.desired_values, "wechat_pay_app_id");
            let effective_appid_after = if !pay_appid_after.is_empty() {
                pay_appid_after
            } else {
                miniprogram_app_id_after.clone()
            };
            let mut lock_details = Vec::new();
            if shop.payment_identity_locked {
                if mch_after != shop.locked_mch_id {
                    lock_details.push(FieldError::new("wechat_mch_id", "identity_locked"));
                }
                if effective_appid_after != shop.locked_effective_appid {
                    lock_details.push(FieldError::new("effective_appid", "identity_locked"));
                }
            } else if !pplan.unchanged && !mch_after.is_empty() {
                initial_bind_info = Some((mch_after.clone(), effective_appid_after.clone()));
            }
            if shop.payment_identity_locked && !lock_details.is_empty() {
                let dto = ConfigAuditDTO::PaymentIdentityLockBlocked {
                    current_mch_id: shop.locked_mch_id.clone(),
                    attempted_mch_id: Some(mch_after),
                    current_effective_appid: shop.locked_effective_appid.clone(),
                    attempted_effective_appid: Some(effective_appid_after),
                };
                self.write_failed_audit_best_effort(
                    Some(session),
                    &dto,
                    "shop_settings",
                    Some(1),
                    request_id,
                )
                .await;
                return Err(AppError::PaymentMerchantIdentityLocked {
                    details: lock_details,
                });
            }

            if initial_bind_info.is_some() {
                let mut req_names: Vec<&str> = Vec::new();
                req_names.push("external_checklist_confirmed");
                if !self.production {
                    req_names.push("trial_warning_confirmed");
                }
                req_names.push("merchant_identity_initial_bind_confirmed");
                let dedup = sorted_unique_strs(&req_names);
                require_attestations(&params.attestations, &dedup)?;

                let mut precond_details = Vec::new();
                if self
                    .settings_config
                    .has_succeeded_wechat_payment(tx)
                    .await?
                {
                    precond_details.push(FieldError::new("succeeded_payment", "exists"));
                }
                if self.settings_config.has_open_wechat_payments(tx).await? {
                    precond_details.push(FieldError::new("open_payment", "exists"));
                }
                if self.settings_config.has_open_wechat_refunds(tx).await? {
                    precond_details.push(FieldError::new("open_refund", "exists"));
                }
                if shop.online_pay_enabled {
                    precond_details.push(FieldError::new("online_pay_enabled", "must_be_false"));
                }
                let (mch_id_ref, appid_ref) = initial_bind_info.as_ref().unwrap();
                let mut incomplete: Vec<FieldError> = Vec::new();
                if !b2b_core::settings_config::is_valid_mch_id(mch_id_ref) {
                    incomplete.push(FieldError::new("wechat_mch_id", "missing"));
                }
                if !b2b_core::settings_config::is_valid_appid(appid_ref) {
                    incomplete.push(FieldError::new("effective_appid", "missing"));
                }
                let mch_serial = str_from_map(&pplan.desired_values, "wechat_mch_serial_no");
                if !b2b_core::settings_config::is_valid_mch_serial(&mch_serial) {
                    incomplete.push(FieldError::new("wechat_mch_serial_no", "missing"));
                }
                for (short, active_name) in [
                    ("api_v3_key", "wechatpay_api_v3_key"),
                    ("mch_private_key", "wechatpay_mch_private_key"),
                ] {
                    let has_after = pplan.secret_writes.contains_key(short)
                        || active_plain.contains_key(active_name);
                    if !has_after {
                        incomplete.push(FieldError::new(short, "missing"));
                    }
                }
                if !precond_details.is_empty() {
                    let dto = ConfigAuditDTO::PaymentIdentityLockBlocked {
                        current_mch_id: if shop.locked_mch_id.is_empty() {
                            shop.wechat_mch_id.clone()
                        } else {
                            shop.locked_mch_id.clone()
                        },
                        attempted_mch_id: Some(mch_id_ref.clone()),
                        current_effective_appid: if shop.locked_effective_appid.is_empty() {
                            shop.wechat_pay_app_id.clone()
                        } else {
                            shop.locked_effective_appid.clone()
                        },
                        attempted_effective_appid: Some(appid_ref.clone()),
                    };
                    self.write_failed_audit_best_effort(
                        Some(session),
                        &dto,
                        "shop_settings",
                        Some(1),
                        request_id,
                    )
                    .await;
                    return Err(AppError::PaymentMerchantIdentityLocked {
                        details: precond_details,
                    });
                }
                if !incomplete.is_empty() {
                    return Err(AppError::PaymentConfigIncomplete {
                        details: incomplete,
                    });
                }
            }
        }

        let changed_plans: Vec<&GroupPlan> = plans.iter().filter(|p| !p.unchanged).collect();
        if changed_plans.is_empty() {
            let groups_out: Vec<Value> = plans
                .iter()
                .map(|p| {
                    json!({
                        "group": p.group,
                        "active_revision": p.state.active_revision,
                        "draft_revision": p.state.draft_revision,
                        "unchanged": true,
                    })
                })
                .collect();
            return Ok(json!({
                "config_version": shop.version,
                "source_mode": shop.payment_source_mode,
                "unchanged": true,
                "groups": groups_out,
                "attestations_recorded": params.attestations,
                "apiv3_previous_expires_at": shop.apiv3_previous_expires_at,
            }));
        }

        let mut required: Vec<&str> = Vec::new();
        if changed_plans.iter().any(|p| p.group == "payment") {
            required.push("external_checklist_confirmed");
            if !self.production {
                required.push("trial_warning_confirmed");
            }
        }
        let emergency_on_payment = payment_plan.is_some_and(|p| {
            !p.unchanged
                && !params.emergency_retire_key_ids.is_empty()
                && p.platform_remove.iter().any(|r| r.2)
        });
        if emergency_on_payment && !required.contains(&"external_checklist_confirmed") {
            required.push("external_checklist_confirmed");
        }
        let pay_appid_changed = payment_plan.is_some_and(|p| {
            !p.unchanged
                && str_from_map(&p.desired_values, "wechat_pay_app_id") != shop.wechat_pay_app_id
        });
        let both_mini_and_payment = params.groups.iter().any(|g| g == "miniprogram")
            && params.groups.iter().any(|g| g == "payment");
        if (!miniprogram_app_id_after.is_empty()
            && miniprogram_app_id_after != shop.miniprogram_app_id)
            || pay_appid_changed
            || both_mini_and_payment
        {
            required.push("appid_namespace_warning_confirmed");
        }
        let mut corotation_names: BTreeSet<&'static str> = BTreeSet::new();
        for p in &changed_plans {
            for short in p.secret_writes.keys() {
                if let Some(active_name) = draft_secret_active_name(&p.group, short) {
                    if matches!(
                        active_name,
                        "wechatpay_api_v3_key"
                            | "wechatpay_mch_private_key"
                            | "miniprogram_app_secret"
                    ) {
                        corotation_names.insert(active_name);
                    }
                }
            }
        }
        if corotation_names.len() >= 2 {
            required.push("appsecret_corotation_confirmed");
        }
        if initial_bind_info.is_some()
            && !required.contains(&"merchant_identity_initial_bind_confirmed")
        {
            required.push("merchant_identity_initial_bind_confirmed");
        }
        let dedup_required = sorted_unique_strs(&required);
        require_attestations(&params.attestations, &dedup_required)?;

        let new_version = shop.version + 1;

        // APIv3 轮换：先把当前 active APIv3 以 previous 专属 AAD 再加密写入 previous 行。
        let payment_rotating_apiv3 = payment_plan
            .is_some_and(|p| !p.unchanged && p.secret_writes.contains_key("api_v3_key"));
        let mut apiv3_prev_exp_out = shop.apiv3_previous_expires_at;
        if payment_rotating_apiv3 {
            if let Some(old_row) = bundle
                .active_secrets
                .iter()
                .find(|r| r.name == "wechatpay_api_v3_key")
            {
                if let Some(old_pt) = self.decrypt_active_row(old_row) {
                    let enc_prev = self
                        .cipher
                        .encrypt("wechatpay_api_v3_key_previous", &old_pt)?;
                    self.settings_config
                        .upsert_active_secret(
                            tx,
                            SecretWriteInput {
                                name: "wechatpay_api_v3_key_previous".to_owned(),
                                cipher_text: enc_prev.cipher_text,
                                nonce: enc_prev.nonce,
                                key_version: enc_prev.key_version,
                                updated_by: user_id,
                                now,
                            },
                        )
                        .await?;
                }
            }
            let exp = now + Duration::hours(params.previous_window_hours);
            self.settings_config
                .set_apiv3_previous_expiry(tx, Some(exp))
                .await?;
            apiv3_prev_exp_out = Some(exp);
        } else if shop.apiv3_previous_expires_at.is_some_and(|exp| exp <= now) {
            let deleted = self
                .settings_config
                .delete_active_secret(tx, "wechatpay_api_v3_key_previous")
                .await?;
            self.settings_config
                .set_apiv3_previous_expiry(tx, None)
                .await?;
            if deleted {
                let dto = ConfigAuditDTO::SecretCleared {
                    name: SecretName::new("wechatpay_api_v3_key_previous")?,
                    reason_code: SecretClearReason::PreviousWindowExpired,
                };
                self.write_audit_tx(
                    tx,
                    Some(session),
                    request_id,
                    &dto,
                    AuditResult::Ok,
                    "app_secrets",
                    None,
                )
                .await?;
            }
            apiv3_prev_exp_out = None;
        }

        let mut revisions_map = Map::new();
        let mut group_out_map: BTreeMap<String, Value> = BTreeMap::new();

        for plan in &plans {
            if plan.unchanged {
                group_out_map.insert(
                    plan.group.clone(),
                    json!({
                        "group": plan.group,
                        "active_revision": plan.state.active_revision,
                        "draft_revision": plan.state.draft_revision,
                        "unchanged": true,
                    }),
                );
                continue;
            }

            for (short, pt) in &plan.secret_writes {
                let active_name = draft_secret_active_name(&plan.group, short).unwrap_or("");
                let enc = self.cipher.encrypt(active_name, pt)?;
                self.settings_config
                    .upsert_active_secret(
                        tx,
                        SecretWriteInput {
                            name: active_name.to_owned(),
                            cipher_text: enc.cipher_text,
                            nonce: enc.nonce,
                            key_version: enc.key_version,
                            updated_by: user_id,
                            now,
                        },
                    )
                    .await?;
                active_plain.insert(active_name.to_owned(), (pt.clone(), enc.key_version));
                active_fp.insert(active_name.to_owned(), sha256_hex(pt.as_bytes()));
                self.settings_config
                    .delete_draft_secret(tx, &plan.group, short)
                    .await?;
            }

            for short in &plan.secret_clears {
                let active_name = draft_secret_active_name(&plan.group, short).unwrap_or("");
                let deleted = self
                    .settings_config
                    .delete_active_secret(tx, active_name)
                    .await?;
                if deleted {
                    active_plain.remove(active_name);
                    active_fp.remove(active_name);
                    active_names.remove(active_name);
                    let dto = ConfigAuditDTO::SecretCleared {
                        name: SecretName::new(active_name)?,
                        reason_code: SecretClearReason::UserClear,
                    };
                    self.write_audit_tx(
                        tx,
                        Some(session),
                        request_id,
                        &dto,
                        AuditResult::Ok,
                        "app_secrets",
                        None,
                    )
                    .await?;
                }
                self.settings_config
                    .delete_draft_secret(tx, &plan.group, short)
                    .await?;
            }
            self.settings_config
                .delete_group_draft_secrets(tx, &plan.group)
                .await?;

            if plan.group == "payment" {
                for (key_id, pem, not_before) in &plan.platform_add {
                    let fingerprint = b2b_core::settings_config::platform_key_fingerprint(pem)?;
                    self.settings_config
                        .insert_platform_key(
                            tx,
                            InsertPlatformKeyInput {
                                key_id: key_id.clone(),
                                public_key_pem: pem.clone(),
                                fingerprint,
                                not_before: *not_before,
                                rotated_at: now,
                                retired_after: far_future_retired_after(),
                                created_by: Some(user_id),
                            },
                        )
                        .await?;
                }
                for (key_id, retire_after, emergency, target_status) in &plan.platform_remove {
                    self.settings_config
                        .update_platform_key_retire(
                            tx,
                            key_id,
                            target_status,
                            *retire_after,
                            *emergency,
                        )
                        .await?;
                }
            }

            let mut payload_obj = plan.desired_values.clone();
            for short in group_secret_short_fields(&plan.group) {
                let active_name = draft_secret_active_name(&plan.group, short).unwrap_or("");
                if let Some((pt, kv)) = active_plain.get(active_name) {
                    payload_obj.insert(
                        (*short).to_owned(),
                        json!({
                            "name": active_name,
                            "key_version": kv,
                            "fingerprint": sha256_hex(pt.as_bytes()),
                            "masked_tail": masked_tail_of(pt).as_str(),
                        }),
                    );
                }
            }
            let revision_no = self
                .settings_config
                .next_revision_no(tx, &plan.group)
                .await?;
            self.settings_config
                .insert_revision(
                    tx,
                    InsertRevisionInput {
                        config_version: new_version,
                        group: plan.group.clone(),
                        revision_no,
                        payload: Value::Object(payload_obj),
                        attestations: params.attestations.clone(),
                        change_summary: params.change_summary.clone(),
                        created_by: Some(user_id),
                        now,
                    },
                )
                .await?;
            self.settings_config
                .apply_published_group_state(tx, &plan.group, revision_no, new_version, now)
                .await?;
            let clean_draft = Value::Object(plan.desired_values.clone());
            self.settings_config
                .save_draft_state(
                    tx,
                    &plan.group,
                    &clean_draft,
                    plan.state.draft_revision,
                    false,
                    user_id,
                    now,
                )
                .await?;

            if plan.group == "payment" {
                self.settings_config
                    .write_payment_columns(
                        tx,
                        PaymentShopColumns {
                            wechat_mch_id: str_from_map(&plan.desired_values, "wechat_mch_id"),
                            wechat_pay_app_id: str_from_map(
                                &plan.desired_values,
                                "wechat_pay_app_id",
                            ),
                            wechat_mch_serial_no: str_from_map(
                                &plan.desired_values,
                                "wechat_mch_serial_no",
                            ),
                            notify_url: str_from_map(&plan.desired_values, "notify_url"),
                            refund_notify_url: str_from_map(
                                &plan.desired_values,
                                "refund_notify_url",
                            ),
                            online_pay_enabled: bool_from_map(
                                &plan.desired_values,
                                "online_pay_enabled",
                                false,
                            ),
                            now,
                        },
                        true,
                    )
                    .await?;
            }
            if plan.group == "miniprogram" {
                let app_id = str_from_map(&plan.desired_values, "miniprogram_app_id");
                self.settings_config
                    .write_miniprogram_app_id(tx, &app_id, now)
                    .await?;
            }

            let audit_values: Map<String, Value> = plan
                .desired_values
                .iter()
                .filter(|(k, _)| k.as_str() != "platform_keys")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            revisions_map.insert(
                plan.group.clone(),
                json!({
                    "revision_no": revision_no,
                    "values": audit_values,
                }),
            );
            group_out_map.insert(
                plan.group.clone(),
                json!({
                    "group": plan.group,
                    "active_revision": revision_no,
                    "draft_revision": plan.state.draft_revision,
                    "unchanged": false,
                }),
            );
        }

        self.settings_config
            .bump_shop_version(tx, new_version, now)
            .await?;

        if let Some((mch_id_ref, appid_ref)) = initial_bind_info {
            self.settings_config
                .apply_initial_identity_lock(tx, &mch_id_ref, &appid_ref, new_version, user_id, now)
                .await?;
            let dto = ConfigAuditDTO::PaymentIdentityBoundInitial {
                config_version: new_version,
                locked_mch_id: mch_id_ref,
                locked_effective_appid: appid_ref,
            };
            self.write_audit_tx(
                tx,
                Some(session),
                request_id,
                &dto,
                AuditResult::Ok,
                "shop_settings",
                Some(1),
            )
            .await?;
        }

        let groups_out: Vec<Value> = params
            .groups
            .iter()
            .filter_map(|g| group_out_map.get(g).cloned())
            .collect();
        let dto = ConfigAuditDTO::SettingsDraftPublished {
            config_version: new_version,
            groups: params.groups.clone(),
            revisions: revisions_map,
            attestations: params.attestations.clone(),
            retire_window_hours: if params.groups.iter().any(|g| g == "payment") {
                Some(params.retire_window_hours)
            } else {
                None
            },
            emergency_retire_key_ids: if params.emergency_retire_key_ids.is_empty() {
                None
            } else {
                Some(params.emergency_retire_key_ids.clone())
            },
        };
        self.write_audit_tx(
            tx,
            Some(session),
            request_id,
            &dto,
            AuditResult::Ok,
            "shop_settings",
            Some(1),
        )
        .await?;

        let result_source_mode = if params.groups.iter().any(|g| g == "payment") {
            "db"
        } else {
            shop.payment_source_mode.as_str()
        };
        Ok(json!({
            "config_version": new_version,
            "source_mode": result_source_mode,
            "unchanged": false,
            "groups": groups_out,
            "attestations_recorded": params.attestations,
            "apiv3_previous_expires_at": apiv3_prev_exp_out,
        }))
    }
}

fn sorted_unique_strs<'a>(input: &[&'a str]) -> Vec<&'a str> {
    let mut out: Vec<&str> = input.to_vec();
    out.sort();
    out.dedup();
    out
}

impl SettingsConfigWorkflow {
    pub async fn revert_env(
        &self,
        session: &SessionView,
        body: &Value,
        idem_header: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        const ENDPOINT: &str = "/api/v1/admin/settings/shop/revert-env";
        self.authorize(
            session,
            ENDPOINT,
            ConfigPermission::CredentialsManage,
            request_id,
        )
        .await?;
        let obj = ensure_object(body)?;
        check_allowed_keys(obj, &REVERT_ENV_BODY_KEYS)?;
        let expected_version = req_i64_field(obj, "expected_version")?;
        check_confirm_field(obj)?;
        let reason_code = match obj
            .get("reason_code")
            .and_then(Value::as_str)
            .and_then(RevertReasonCode::from_value)
        {
            Some(rc) => rc,
            None => {
                return Err(AppError::Validation(vec![FieldError::new(
                    "reason_code",
                    "invalid",
                )]));
            }
        };
        let current_password = opt_str_field(obj, "current_password")?;
        let idem_key = Self::idempotency_key_checked(idem_header)?;
        self.confirm_password(session, current_password, request_id)
            .await?;

        let actor_identity_id = session.session.identity_id.get();
        let user_id = session.session.user_id.get();
        let mut tx = self.uow.begin().await?;
        let result: Result<Value, AppError> = async {
            let req_hash = self.compute_request_hash(body)?;
            if let Some(replay) = self
                .begin_idem(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2v",
                    &idem_key,
                    &req_hash,
                )
                .await?
            {
                return Ok(replay);
            }
            let now = self.clock.now();
            let shop = self
                .settings_config
                .load_shop_config(&mut *tx, true)
                .await?;
            self.settings_config
                .lock_payment_identity_exclusive(&mut *tx)
                .await?;
            if shop.version != expected_version {
                return Err(AppError::ConfigVersionConflict {
                    current_version: shop.version,
                });
            }
            let state = self
                .settings_config
                .get_group_state(&mut *tx, "payment", true)
                .await?;
            let draft = self
                .settings_config
                .get_draft(&mut *tx, "payment", true)
                .await?;
            let bundle = self.settings_config.load_snapshot_bundle(&mut *tx).await?;
            let defaults = group_default_values("payment", &shop, &bundle.platform_keys);
            let mut desired = defaults.as_object().cloned().unwrap_or_default();
            desired.insert("online_pay_enabled".to_owned(), Value::Bool(false));

            let mut payload_obj = desired.clone();
            for short in group_secret_short_fields("payment") {
                let active_name = draft_secret_active_name("payment", short).unwrap_or("");
                if let Some(row) = bundle.active_secrets.iter().find(|r| r.name == active_name) {
                    if let Some(pt) = self.decrypt_active_row(row) {
                        payload_obj.insert(
                            (*short).to_owned(),
                            json!({
                                "name": active_name,
                                "key_version": row.key_version,
                                "fingerprint": sha256_hex(pt.as_bytes()),
                                "masked_tail": masked_tail_of(&pt).as_str(),
                            }),
                        );
                    }
                }
            }

            let revision_no = self
                .settings_config
                .next_revision_no(&mut *tx, "payment")
                .await?;
            self.settings_config
                .insert_revision(
                    &mut *tx,
                    InsertRevisionInput {
                        config_version: shop.version + 1,
                        group: "payment".to_owned(),
                        revision_no,
                        payload: Value::Object(payload_obj),
                        attestations: Vec::new(),
                        change_summary: reason_code.as_str().to_owned(),
                        created_by: Some(user_id),
                        now,
                    },
                )
                .await?;
            self.settings_config
                .apply_published_group_state(
                    &mut *tx,
                    "payment",
                    revision_no,
                    shop.version + 1,
                    now,
                )
                .await?;
            self.settings_config
                .revert_shop_to_env(&mut *tx, shop.version + 1, now)
                .await?;
            let mut draft_map = filter_value_keys("payment", &draft.payload)
                .as_object()
                .cloned()
                .unwrap_or_default();
            draft_map.insert("online_pay_enabled".to_owned(), Value::Bool(false));
            if let Some(existing_clears) = draft.payload.get("clears") {
                draft_map.insert("clears".to_owned(), existing_clears.clone());
            }
            let clean_draft = Value::Object(draft_map);
            self.settings_config
                .save_draft_state(
                    &mut *tx,
                    "payment",
                    &clean_draft,
                    state.draft_revision + 1,
                    true,
                    user_id,
                    now,
                )
                .await?;

            let dto = ConfigAuditDTO::SettingsConfigRevertedEnv {
                config_version: shop.version + 1,
                payment_source_mode: RevertSourceModeTag::Env,
                online_pay_enabled: RevertOnlineFalse,
                reason_code,
                active_revision: revision_no,
            };
            self.write_audit_tx(
                &mut *tx,
                Some(session),
                request_id,
                &dto,
                AuditResult::Ok,
                "shop_settings",
                Some(1),
            )
            .await?;
            let view = json!({
                "config_version": shop.version + 1,
                "payment_source_mode": "env",
                "online_pay_enabled": false,
                "active_revision": revision_no,
            });
            self.settings_config
                .complete_settings_idempotency(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e2v",
                    &idem_key,
                    200,
                    &view,
                )
                .await?;
            Ok(view)
        }
        .await;
        let committed = self.finish_idem_tx(tx, result).await?;
        if let Err(err) = self.sync_now().await {
            tracing::warn!(error = %err, "E2-V 提交后本地快照刷新失败");
        }
        Ok(committed)
    }

    pub async fn reload_snapshot(
        &self,
        session: &SessionView,
        body: Option<&Value>,
        idem_header: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        const ENDPOINT: &str = "/api/v1/admin/settings/reload";
        self.authorize(
            session,
            ENDPOINT,
            ConfigPermission::CredentialsManage,
            request_id,
        )
        .await?;
        let _ = body;
        let idem_key = Self::idempotency_key_checked(idem_header)?;
        let actor_identity_id = session.session.identity_id.get();
        let mut tx = self.uow.begin().await?;
        let result: Result<Value, AppError> = async {
            let empty = json!({});
            let req_hash = self.compute_request_hash(body.unwrap_or(&empty))?;
            if let Some(replay) = self
                .begin_idem(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e6",
                    &idem_key,
                    &req_hash,
                )
                .await?
            {
                return Ok(replay);
            }
            let bundle = self.settings_config.load_snapshot_bundle(&mut *tx).await?;
            let next = assemble_snapshot_from_bundle(
                &bundle,
                Some(self.cipher.as_ref()),
                &self.env_defaults,
                self.breaker_on,
                self.clock.now(),
            );
            self.holder.replace_monotonic(next);
            self.holder
                .mark_confirmed_at_db_version(bundle.shop.version);
            *self
                .last_bundle_fingerprint
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(Self::bundle_fingerprint(&bundle));
            let cfg_v = self.holder.current().config_version;
            let view = json!({"config_version": cfg_v, "reloaded": true});
            self.settings_config
                .complete_settings_idempotency(
                    &mut *tx,
                    actor_identity_id,
                    "settings:e6",
                    &idem_key,
                    200,
                    &view,
                )
                .await?;
            Ok(view)
        }
        .await;
        self.finish_idem_tx(tx, result).await
    }

    pub async fn active_secret_key_versions(&self) -> Result<Vec<(String, i16)>, AppError> {
        let mut tx = self.begin_read_tx().await?;
        let r = self
            .settings_config
            .list_active_secret_versions(&mut *tx)
            .await;
        let _ = tx.rollback().await;
        r
    }

    pub async fn capabilities_view(
        &self,
        session: &SessionView,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        self.authorize(
            session,
            "/api/v1/admin/settings/capabilities",
            ConfigPermission::AnyManageOrCredentials,
            request_id,
        )
        .await?;
        let snap = self.sync_snapshot_now_inner().await?;
        let source_mode = match snap.source_mode {
            SourceMode::Env => "env",
            SourceMode::Db => "db",
        };
        let order_url = if !snap.payment.notify_url.is_empty() {
            snap.payment.notify_url.clone()
        } else {
            canonical_callback_url(
                &format!(
                    "{}{}",
                    self.public_base_url.trim_end_matches('/'),
                    CALLBACK_PATH_ORDER
                ),
                &self.public_base_url,
                CALLBACK_PATH_ORDER,
                self.production,
                "notify_url",
            )
            .unwrap_or_else(|_| {
                format!(
                    "{}{}",
                    self.public_base_url.trim_end_matches('/'),
                    CALLBACK_PATH_ORDER
                )
            })
        };
        let refund_url = if !snap.payment.refund_notify_url.is_empty() {
            snap.payment.refund_notify_url.clone()
        } else {
            format!(
                "{}{}",
                order_url.trim_end_matches('/'),
                CALLBACK_PATH_REFUND
            )
        };
        let (env_label, required_attestations) =
            environment_and_required_attestations(self.production);
        Ok(json!({
            "config_version": snap.config_version,
            "source_mode": source_mode,
            "environment": env_label,
            "required_attestations": required_attestations,
            "capabilities": {
                "wechat_login_v4a_ready": snap.capabilities.wechat_login_v4a_ready,
                "sun_code_ready": snap.capabilities.sun_code_ready,
                "payment_ready": snap.capabilities.payment_ready,
            },
            "callback_urls": {
                "order": order_url,
                "refund": refund_url,
            },
            "sun_code_ttl_seconds": SUN_CODE_TTL_SECONDS_CONST,
        }))
    }

    pub async fn state_view(
        &self,
        session: &SessionView,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        self.authorize(
            session,
            "/api/v1/admin/settings/state",
            ConfigPermission::AnyManageOrCredentials,
            request_id,
        )
        .await?;
        let mut tx = self.begin_read_tx().await?;
        let data_res: Result<_, AppError> = async {
            let bundle = self.settings_config.load_snapshot_bundle(&mut *tx).await?;
            let states = self.settings_config.list_group_states(&mut *tx).await?;
            let active_payloads = self
                .settings_config
                .list_latest_active_payloads(&mut *tx, &states)
                .await?;
            Ok((bundle, states, active_payloads))
        }
        .await;
        let (bundle, states, active_payloads) = data_res?;
        let _ = tx.rollback().await;
        let sun_defaults = group_default_values("sun_code", &bundle.shop, &bundle.platform_keys);
        let sun_active = active_payloads
            .get("sun_code")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let sun_code_value = Value::Object(merge_nonsecret_values(
            "sun_code",
            &sun_defaults,
            &sun_active,
        ));
        let (env_label, required_attestations) =
            environment_and_required_attestations(self.production);

        let shop = &bundle.shop;
        let cred_state = |active_name: &str, field_label: &str| -> Value {
            if let Some(row) = bundle.active_secrets.iter().find(|r| r.name == active_name) {
                if let Some(pt) = self.decrypt_active_row(row) {
                    return json!({
                        "field": field_label,
                        "configured": true,
                        "masked_tail": masked_tail_of(&pt).as_str(),
                        "fingerprint_sha256": sha256_hex(pt.as_bytes()),
                        "key_version": row.key_version,
                    });
                }
                return json!({
                    "field": field_label,
                    "configured": true,
                    "masked_tail": Value::Null,
                    "key_version": row.key_version,
                    "decrypt_error": true,
                });
            }
            json!({"field": field_label, "configured": false})
        };

        let groups_json: Vec<Value> = states
            .iter()
            .map(|st| {
                json!({
                    "group": st.group,
                    "active_revision": st.active_revision,
                    "draft_revision": st.draft_revision,
                    "draft_dirty": st.draft_dirty,
                    "last_published_config_version": st.last_published_config_version,
                })
            })
            .collect();

        let effective_appid = if shop.wechat_pay_app_id.is_empty() {
            shop.miniprogram_app_id.clone()
        } else {
            shop.wechat_pay_app_id.clone()
        };
        let platform_keys_json: Vec<Value> = bundle
            .platform_keys
            .iter()
            .map(|k: &PlatformKeyRow| {
                json!({
                    "key_id": k.key_id,
                    "status": k.status,
                    "public_key_pem": k.public_key_pem,
                    "not_before": k.not_before,
                    "retired_after": k.retired_after,
                    "fingerprint": k.fingerprint,
                })
            })
            .collect();

        Ok(json!({
            "config_version": shop.version,
            "payment_source_mode": shop.payment_source_mode,
            "fence_mode": self.fence_mode.as_str(),
            "environment": env_label,
            "required_attestations": required_attestations,
            "groups": groups_json,
            "sun_code": sun_code_value,
            "shop": {
                "shop_name": shop.shop_name,
                "service_phone": shop.service_phone,
                "service_note": shop.service_note,
                "logo_key": shop.logo_key,
                "address": shop.address,
                "business_hours": shop.business_hours,
                "notice": shop.notice,
            },
            "trade": {
                "min_order_cent": shop.min_order_cent,
                "pay_timeout_minutes": shop.pay_timeout_minutes,
                "after_sale_days": shop.after_sale_days,
                "auto_confirm_days": shop.auto_confirm_days,
                "cod_reminder_days": shop.cod_reminder_days,
                "cod_enabled": shop.cod_enabled,
            },
            "miniprogram": {
                "app_id": shop.miniprogram_app_id,
                "app_secret_state": cred_state("miniprogram_app_secret", "app_secret"),
            },
            "map": {
                "amap_key_state": cred_state("amap_key", "amap_key"),
                "amap_security_code_state": cred_state("amap_security_code", "amap_security_code"),
            },
            "payment": {
                "wechat_mch_id": shop.wechat_mch_id,
                "wechat_pay_app_id": shop.wechat_pay_app_id,
                "effective_appid": effective_appid,
                "wechat_mch_serial_no": shop.wechat_mch_serial_no,
                "notify_url": shop.notify_url,
                "refund_notify_url": shop.refund_notify_url,
                "online_pay_enabled": shop.online_pay_enabled,
                "identity_locked": shop.payment_identity_locked,
                "locked_mch_id": shop.locked_mch_id,
                "locked_effective_appid": shop.locked_effective_appid,
                "key_states": [
                    cred_state("wechatpay_api_v3_key", "api_v3_key"),
                    cred_state("wechatpay_mch_private_key", "mch_private_key"),
                ],
                "platform_keys": platform_keys_json,
                "apiv3_previous_expires_at": shop.apiv3_previous_expires_at,
            },
        }))
    }

    /// 按组读取当前草稿（刷新恢复与差异计算）：非密补丁 `values`、active 非密值、合并有效值、
    /// 草稿秘密状态与待清除项；秘密永不返回明文/密文。
    pub async fn draft_read_view(
        &self,
        session: &SessionView,
        group: &str,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        self.authorize(
            session,
            "/api/v1/admin/settings/drafts/{group}",
            ConfigPermission::AnyManageOrCredentials,
            request_id,
        )
        .await?;
        if GroupKey::from_name(group).is_none() {
            return Err(AppError::RequestFieldUnknown {
                details: vec![FieldError::new("group", "unknown_group")],
            });
        }
        let mut tx = self.begin_read_tx().await?;
        let data_res: Result<_, AppError> = async {
            let shop = self
                .settings_config
                .load_shop_config(&mut *tx, false)
                .await?;
            let st = self
                .settings_config
                .get_group_state(&mut *tx, group, false)
                .await?;
            let draft = self
                .settings_config
                .get_draft(&mut *tx, group, false)
                .await?;
            let ds = self
                .settings_config
                .list_draft_secrets(&mut *tx, group)
                .await?;
            let bundle = self.settings_config.load_snapshot_bundle(&mut *tx).await?;
            let active_payloads = self
                .settings_config
                .list_latest_active_payloads(&mut *tx, std::slice::from_ref(&st))
                .await?;
            Ok((shop, st, draft, ds, bundle, active_payloads))
        }
        .await;
        let (shop, st, draft, ds, bundle, active_payloads) = data_res?;
        let _ = tx.rollback().await;

        let clears = pending_clears_from_payload(group, &draft.payload);
        let secrets_state =
            build_secrets_state(group, &self.cipher, &ds, &bundle.active_secrets, &clears);
        let defaults = group_default_values(group, &bundle.shop, &bundle.platform_keys);
        let active_payload = active_payloads
            .get(group)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let active_values =
            Value::Object(merge_nonsecret_values(group, &defaults, &active_payload));
        let values = filter_value_keys(group, &draft.payload);
        let effective_values =
            Value::Object(merge_nonsecret_values(group, &active_values, &values));

        Ok(json!({
            "group": group,
            "draft_revision": st.draft_revision,
            "active_revision": st.active_revision,
            "draft_dirty": st.draft_dirty,
            "expected_version_hint": shop.version,
            "values": values,
            "active_values": active_values,
            "effective_values": effective_values,
            "secrets_state": secrets_state,
            "clears_pending": clears,
            "updated_at": draft.updated_at,
        }))
    }

    /// 按组历史修订摘要列表（倒序），供 E2-R 选择 `target_revision_no` / `target_config_version`。
    pub async fn group_revisions_view(
        &self,
        session: &SessionView,
        group: &str,
        limit: Option<i64>,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        self.authorize(
            session,
            "/api/v1/admin/settings/drafts/{group}/revisions",
            ConfigPermission::AnyManageOrCredentials,
            request_id,
        )
        .await?;
        if GroupKey::from_name(group).is_none() {
            return Err(AppError::RequestFieldUnknown {
                details: vec![FieldError::new("group", "unknown_group")],
            });
        }
        let limit = limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(AppError::Validation(vec![FieldError::new(
                "limit",
                "out_of_range",
            )]));
        }
        let mut tx = self.begin_read_tx().await?;
        let data_res: Result<_, AppError> = async {
            let st = self
                .settings_config
                .get_group_state(&mut *tx, group, false)
                .await?;
            let rows = self
                .settings_config
                .list_group_revisions(&mut *tx, group, limit)
                .await?;
            Ok((st, rows))
        }
        .await;
        let (st, rows) = data_res?;
        let _ = tx.rollback().await;

        let items: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!({
                    "revision_no": r.revision_no,
                    "config_version": r.config_version,
                    "change_summary": r.change_summary,
                    "attestations": r.attestations,
                    "created_by": r.created_by,
                    "created_at": r.created_at,
                    "active": r.revision_no == st.active_revision,
                })
            })
            .collect();
        Ok(json!({
            "group": group,
            "active_revision": st.active_revision,
            "items": items,
        }))
    }
}

#[cfg(test)]
mod pure_helper_tests {
    use super::*;

    #[test]
    fn draft_values_filter_drops_secret_refs_and_clear_markers() {
        let payload = json!({
            "notify_url": "https://a.example.com/api/v1/callbacks/wechatpay/order",
            "api_v3_key": {"name":"wechatpay_api_v3_key","key_version":1,"fingerprint":"a".repeat(64),"masked_tail":"****abcd"},
            "clears": ["api_v3_key_clear"],
        });
        let filtered = filter_value_keys("payment", &payload);
        assert_eq!(filtered.get("notify_url"), payload.get("notify_url"));
        assert!(filtered.get("api_v3_key").is_none());
        assert!(filtered.get("clears").is_none());
        assert_eq!(
            pending_clears_from_payload("payment", &payload),
            vec!["api_v3_key_clear"]
        );
    }

    #[test]
    fn unknown_keys_and_conflict_details_are_exact() {
        let v = json!({"values": 1, "ttl_seconds": 30});
        let obj = v.as_object().unwrap();
        let err = check_allowed_keys(obj, &DRAFT_BODY_KEYS).unwrap_err();
        assert_eq!(err.code(), "REQUEST_FIELD_UNKNOWN");
        assert_eq!(err.field_errors().unwrap()[0].field, "ttl_seconds");

        let bad = json!({"clear": []});
        let obj = bad.as_object().unwrap();
        let err = check_allowed_keys(obj, &REVERT_ENV_BODY_KEYS).unwrap_err();
        assert_eq!(err.code(), "REQUEST_FIELD_UNKNOWN");
    }

    #[test]
    fn merge_nonsecret_keeps_untouched_draft_keys() {
        let base = json!({"sun_code_width": 430, "line_color": "#000000", "is_hyaline": false, "env_version": "release"});
        let patch = json!({"line_color": "#ffffff"});
        let merged = merge_nonsecret_values("sun_code", &base, &patch);
        assert_eq!(merged.get("sun_code_width"), Some(&json!(430)));
        assert_eq!(merged.get("line_color"), Some(&json!("#ffffff")));
    }
}
