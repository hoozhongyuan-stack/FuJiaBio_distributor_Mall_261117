//! 配置中心 M1：草稿/发布/平台公钥/快照/幂等仓储端口与薄门面（事务生命周期由用例层负责）。

use std::sync::Arc;

use b2b_core::settings_config::{
    CapabilityFlags, ConfigSnapshot, MiniProgramLease, PaymentLease, PlatformKeyRuntime,
    ShopSettingsView, SourceMode, TradeSettingsView,
};
use b2b_core::{AppError, BoxFuture, SecretCipher, TransactionHandle};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use zeroize::Zeroizing;

use crate::AuditEntry;

#[derive(Clone)]
pub struct ShopSettingsConfigRow {
    pub version: i64,
    pub payment_source_mode: String,
    pub shop_name: String,
    pub service_phone: String,
    pub service_note: String,
    pub logo_key: String,
    pub address: String,
    pub business_hours: String,
    pub notice: String,
    pub min_order_cent: i64,
    pub pay_timeout_minutes: i32,
    pub after_sale_days: i32,
    pub auto_confirm_days: i32,
    pub cod_reminder_days: i32,
    pub cod_enabled: bool,
    pub online_pay_enabled: bool,
    pub wechat_mch_id: String,
    pub wechat_pay_app_id: String,
    pub wechat_mch_serial_no: String,
    pub notify_url: String,
    pub refund_notify_url: String,
    pub payment_identity_locked: bool,
    pub locked_mch_id: String,
    pub locked_effective_appid: String,
    pub locked_config_version: Option<i64>,
    pub locked_at: Option<DateTime<Utc>>,
    pub locked_by: Option<i64>,
    pub apiv3_previous_expires_at: Option<DateTime<Utc>>,
    pub miniprogram_app_id: String,
}

impl std::fmt::Debug for ShopSettingsConfigRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShopSettingsConfigRow")
            .field("version", &self.version)
            .field("payment_source_mode", &self.payment_source_mode)
            .field("online_pay_enabled", &self.online_pay_enabled)
            .field("payment_identity_locked", &self.payment_identity_locked)
            .field("apiv3_previous_expires_at", &"<redacted>")
            .finish()
    }
}

#[derive(Clone)]
pub struct ActiveSecretRow {
    pub name: String,
    pub cipher_text: Vec<u8>,
    pub nonce: Vec<u8>,
    pub key_version: i16,
}

impl std::fmt::Debug for ActiveSecretRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveSecretRow")
            .field("name", &self.name)
            .field("cipher_text", &"<redacted>")
            .field("key_version", &self.key_version)
            .finish()
    }
}

#[derive(Clone)]
pub struct DraftSecretRow {
    pub group: String,
    pub field: String,
    pub cipher_text: Vec<u8>,
    pub nonce: Vec<u8>,
    pub key_version: i16,
    pub updated_by: i64,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for DraftSecretRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftSecretRow")
            .field("group", &self.group)
            .field("field", &self.field)
            .field("cipher_text", &"<redacted>")
            .field("key_version", &self.key_version)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct GroupStateRow {
    pub group: String,
    pub active_revision: i64,
    pub draft_revision: i64,
    pub draft_dirty: bool,
    pub last_published_config_version: Option<i64>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct DraftRow {
    pub group: String,
    pub payload: Value,
    pub updated_by: Option<i64>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct RevisionRow {
    pub id: i64,
    pub config_version: i64,
    pub group: String,
    pub revision_no: i64,
    pub payload: Value,
    pub attestations: Value,
    pub change_summary: String,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct PlatformKeyRow {
    pub key_id: String,
    pub public_key_pem: String,
    pub fingerprint: String,
    pub status: String,
    pub not_before: DateTime<Utc>,
    pub rotated_at: DateTime<Utc>,
    pub retired_after: DateTime<Utc>,
    pub emergency_retired: bool,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

impl PlatformKeyRow {
    #[must_use]
    pub fn to_runtime(&self) -> PlatformKeyRuntime {
        PlatformKeyRuntime {
            key_id: self.key_id.clone(),
            public_key_pem: self.public_key_pem.clone(),
            not_before: self.not_before,
            retired_after: self.retired_after,
            status: self.status.clone(),
        }
    }
}

#[derive(Clone)]
pub struct SnapshotBundle {
    pub shop: ShopSettingsConfigRow,
    pub active_secrets: Vec<ActiveSecretRow>,
    pub platform_keys: Vec<PlatformKeyRow>,
}

impl std::fmt::Debug for SnapshotBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapshotBundle")
            .field("shop_version", &self.shop.version)
            .field("active_secrets", &"<redacted>")
            .field("platform_keys_count", &self.platform_keys.len())
            .finish()
    }
}

#[derive(Clone)]
pub struct SecretWriteInput {
    pub name: String,
    pub cipher_text: Vec<u8>,
    pub nonce: Vec<u8>,
    pub key_version: i16,
    pub updated_by: i64,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct PaymentShopColumns {
    pub wechat_mch_id: String,
    pub wechat_pay_app_id: String,
    pub wechat_mch_serial_no: String,
    pub notify_url: String,
    pub refund_notify_url: String,
    pub online_pay_enabled: bool,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct InsertRevisionInput {
    pub config_version: i64,
    pub group: String,
    pub revision_no: i64,
    pub payload: Value,
    pub attestations: Vec<String>,
    pub change_summary: String,
    pub created_by: Option<i64>,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct InsertPlatformKeyInput {
    pub key_id: String,
    pub public_key_pem: String,
    pub fingerprint: String,
    pub not_before: DateTime<Utc>,
    pub rotated_at: DateTime<Utc>,
    pub retired_after: DateTime<Utc>,
    pub created_by: Option<i64>,
}

#[derive(Debug, Clone)]
pub enum SettingsIdempotencyClaim {
    Proceed,
    Replay { status_code: i32, body: Value },
}

fn not_implemented(name: &'static str) -> AppError {
    AppError::NotImplemented(name)
}

/// 配置中心仓储端口。所有写路径在调用方开启的事务句柄上执行；默认未实现便于桩仓储平滑编译。
pub trait SettingsConfigRepository: Send + Sync + std::fmt::Debug {
    fn load_shop_config<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _for_update: bool,
    ) -> BoxFuture<'a, Result<ShopSettingsConfigRow, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.load_shop_config")) })
    }

    fn load_snapshot_bundle<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<SnapshotBundle, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.load_snapshot_bundle")) })
    }

    fn db_shop_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.db_shop_version")) })
    }

    fn list_active_secret_versions<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<(String, i16)>, AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.list_active_secret_versions",
            ))
        })
    }

    fn lock_payment_identity_exclusive<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.lock_payment_identity_exclusive",
            ))
        })
    }

    fn lock_payment_identity_shared<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.lock_payment_identity_shared",
            ))
        })
    }

    fn has_succeeded_wechat_payment<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.has_succeeded")) })
    }

    fn has_open_wechat_payments<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.has_open_pay")) })
    }

    fn has_open_wechat_refunds<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.has_open_refund")) })
    }

    fn list_group_states<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<GroupStateRow>, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.list_group_states")) })
    }

    fn get_group_state<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _for_update: bool,
    ) -> BoxFuture<'a, Result<GroupStateRow, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.get_group_state")) })
    }

    fn get_draft<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _for_update: bool,
    ) -> BoxFuture<'a, Result<DraftRow, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.get_draft")) })
    }

    fn get_revision_by_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _revision_no: i64,
    ) -> BoxFuture<'a, Result<Option<RevisionRow>, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.get_revision")) })
    }

    fn get_revision_by_config_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _config_version: i64,
    ) -> BoxFuture<'a, Result<Option<RevisionRow>, AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.get_revision_by_config_version",
            ))
        })
    }

    fn next_revision_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.next_revision_no")) })
    }

    fn insert_revision<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: InsertRevisionInput,
    ) -> BoxFuture<'a, Result<RevisionRow, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.insert_revision")) })
    }

    fn list_latest_active_payloads<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _states: &'a [GroupStateRow],
    ) -> BoxFuture<'a, Result<Map<String, Value>, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.latest_payloads")) })
    }

    /// 按组倒序列出最近 `limit` 条历史修订（只读，供 E2-R 选择回滚目标）。
    fn list_group_revisions<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _limit: i64,
    ) -> BoxFuture<'a, Result<Vec<RevisionRow>, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.list_group_revisions")) })
    }

    #[allow(clippy::too_many_arguments)]
    fn save_draft_state<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _payload: &'a Value,
        _new_draft_revision: i64,
        _draft_dirty: bool,
        _updated_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.save_draft_state")) })
    }

    fn apply_published_group_state<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _active_revision: i64,
        _new_config_version: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.apply_published_state")) })
    }

    fn write_payment_columns<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _patch: PaymentShopColumns,
        _set_source_mode_db: bool,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.write_payment")) })
    }

    fn write_miniprogram_app_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _app_id: &'a str,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.write_appid")) })
    }

    fn bump_shop_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _new_version: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.bump_version")) })
    }

    fn apply_initial_identity_lock<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _mch_id: &'a str,
        _effective_appid: &'a str,
        _locked_config_version: i64,
        _locked_by: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.initial_lock")) })
    }

    fn revert_shop_to_env<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _new_version: i64,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.revert_env")) })
    }

    fn set_apiv3_previous_expiry<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _expires_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.apiv3_expiry")) })
    }

    fn list_draft_secrets<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
    ) -> BoxFuture<'a, Result<Vec<DraftSecretRow>, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.list_draft_secrets")) })
    }

    fn upsert_draft_secret<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _row: SecretWriteInput,
        _group: &'a str,
        _field: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.upsert_draft_secret")) })
    }

    fn delete_draft_secret<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
        _field: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.delete_draft_secret")) })
    }

    fn delete_group_draft_secrets<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.delete_group_draft_secrets",
            ))
        })
    }

    fn upsert_active_secret<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _row: SecretWriteInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.upsert_active")) })
    }

    fn delete_active_secret<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _name: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.delete_active")) })
    }

    fn list_platform_keys<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<PlatformKeyRow>, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.list_platform_keys")) })
    }

    fn insert_platform_key<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _input: InsertPlatformKeyInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.insert_platform_key")) })
    }

    fn update_platform_key_retire<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _key_id: &'a str,
        _status: &'a str,
        _retired_after: DateTime<Utc>,
        _emergency_retired: bool,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.update_platform_key_retire",
            ))
        })
    }

    fn lock_settings_idempotency<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor_identity_id: i64,
        _scope: &'a str,
        _key: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.lock_idem")) })
    }

    fn claim_settings_idempotency<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor_identity_id: i64,
        _scope: &'a str,
        _key: &'a str,
        _request_hash: &'a str,
    ) -> BoxFuture<'a, Result<SettingsIdempotencyClaim, AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.claim_idem")) })
    }

    fn complete_settings_idempotency<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor_identity_id: i64,
        _scope: &'a str,
        _key: &'a str,
        _status_code: i32,
        _body: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.complete_idem")) })
    }

    fn find_wechat_openid_for_identity<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: i64,
        _app_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async {
            Err(not_implemented(
                "settings_config.find_wechat_openid_for_identity",
            ))
        })
    }

    fn insert_settings_audit<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _entry: &'a AuditEntry,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(not_implemented("settings_config.insert_audit")) })
    }
}

/// 薄门面：只透传仓储端口，绝不管理事务生命周期。
#[derive(Debug, Clone)]
pub struct SettingsConfigFacade {
    repo: Arc<dyn SettingsConfigRepository>,
}

impl SettingsConfigFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn SettingsConfigRepository>) -> Self {
        Self { repo }
    }
}

impl std::ops::Deref for SettingsConfigFacade {
    type Target = dyn SettingsConfigRepository;

    fn deref(&self) -> &Self::Target {
        self.repo.as_ref()
    }
}

/// env 模式装配基线（无秘密时以 None 表示；Debug 全脱敏）。
#[derive(Clone, Default)]
pub struct EnvLeaseDefaults {
    pub miniprogram_app_id: String,
    pub miniprogram_app_secret: Option<String>,
    pub mch_id: String,
    pub effective_appid: String,
    pub mch_serial_no: String,
    pub notify_url: String,
    pub refund_notify_url: String,
    pub mch_private_key_pem: Option<String>,
    pub apiv3_key: Option<String>,
    pub platform_keys: Vec<PlatformKeyRuntime>,
}

impl std::fmt::Debug for EnvLeaseDefaults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvLeaseDefaults")
            .field("mch_id", &self.mch_id)
            .field("effective_appid", &self.effective_appid)
            .field("all_secrets", &"<redacted>")
            .finish()
    }
}

fn decrypt_optional(
    cipher: Option<&SecretCipher>,
    rows: &[ActiveSecretRow],
    name: &str,
) -> Option<zeroize::Zeroizing<String>> {
    let cipher = cipher?;
    let row = rows.iter().find(|r| r.name == name)?;
    cipher
        .decrypt(name, &row.cipher_text, &row.nonce, row.key_version)
        .ok()
        .map(zeroize::Zeroizing::new)
}

/// 由单次只读事务取出的 `SnapshotBundle` 纯内存组装 `ConfigSnapshot`（R3.2.1 九字段）。
/// 进程启动尚未完成首次 DB 同步时的初始 env 快照（仅作占位，`AppState` 就绪后立即由同步覆盖）。
#[must_use]
pub fn initial_env_snapshot(
    env: &EnvLeaseDefaults,
    breaker_on: bool,
    now: DateTime<Utc>,
) -> ConfigSnapshot {
    let effective_appid = if env.effective_appid.is_empty() {
        env.miniprogram_app_id.clone()
    } else {
        env.effective_appid.clone()
    };
    let payment = PaymentLease {
        online_pay_enabled: false,
        mch_id: env.mch_id.clone(),
        effective_appid,
        mch_serial_no: env.mch_serial_no.clone(),
        notify_url: env.notify_url.clone(),
        refund_notify_url: env.refund_notify_url.clone(),
        mch_private_key_pem: env.mch_private_key_pem.clone().map(Zeroizing::new),
        apiv3_key: env.apiv3_key.clone().map(Zeroizing::new),
        apiv3_previous_key: None,
        apiv3_previous_expires_at: None,
        platform_keys: env.platform_keys.clone(),
        identity_locked: false,
        locked_mch_id: String::new(),
        locked_effective_appid: String::new(),
    };
    let mini_ready = !env.miniprogram_app_id.is_empty() && env.miniprogram_app_secret.is_some();
    let payment_ready = !payment.mch_id.is_empty()
        && !payment.effective_appid.is_empty()
        && !payment.mch_serial_no.is_empty()
        && !payment.notify_url.is_empty()
        && payment.mch_private_key_pem.is_some()
        && payment.apiv3_key.is_some()
        && payment.has_active_platform_key_now(now);
    ConfigSnapshot {
        config_version: 0,
        built_at: now,
        source_mode: SourceMode::Env,
        shop: ShopSettingsView {
            shop_name: String::new(),
            service_phone: String::new(),
            service_note: String::new(),
            logo_key: String::new(),
            address: String::new(),
            business_hours: String::new(),
            notice: String::new(),
        },
        trade: TradeSettingsView {
            min_order_cent: 0,
            pay_timeout_minutes: 30,
            after_sale_days: 7,
            auto_confirm_days: 7,
            cod_reminder_days: 3,
            cod_enabled: false,
        },
        miniprogram: MiniProgramLease {
            app_id: env.miniprogram_app_id.clone(),
            app_secret: env.miniprogram_app_secret.clone().map(Zeroizing::new),
        },
        payment,
        capabilities: CapabilityFlags {
            wechat_login_v4a_ready: mini_ready,
            sun_code_ready: mini_ready,
            payment_ready,
        },
        gateway_disabled: breaker_on,
    }
}

pub fn assemble_snapshot_from_bundle(
    bundle: &SnapshotBundle,
    cipher: Option<&SecretCipher>,
    env: &EnvLeaseDefaults,
    breaker_on: bool,
    now: DateTime<Utc>,
) -> b2b_core::settings_config::ConfigSnapshot {
    use b2b_core::settings_config::{
        CapabilityFlags, ConfigSnapshot, MiniProgramLease, PaymentLease, ShopSettingsView,
        SourceMode, TradeSettingsView,
    };
    use zeroize::Zeroizing;

    let s = &bundle.shop;
    let shop_view = ShopSettingsView {
        shop_name: s.shop_name.clone(),
        service_phone: s.service_phone.clone(),
        service_note: s.service_note.clone(),
        logo_key: s.logo_key.clone(),
        address: s.address.clone(),
        business_hours: s.business_hours.clone(),
        notice: s.notice.clone(),
    };
    let trade_view = TradeSettingsView {
        min_order_cent: s.min_order_cent,
        pay_timeout_minutes: s.pay_timeout_minutes,
        after_sale_days: s.after_sale_days,
        auto_confirm_days: s.auto_confirm_days,
        cod_reminder_days: s.cod_reminder_days,
        cod_enabled: s.cod_enabled,
    };
    let mini_app_id = if s.miniprogram_app_id.is_empty() {
        env.miniprogram_app_id.clone()
    } else {
        s.miniprogram_app_id.clone()
    };
    let mini_secret = decrypt_optional(cipher, &bundle.active_secrets, "miniprogram_app_secret")
        .or_else(|| env.miniprogram_app_secret.clone().map(Zeroizing::new));
    let miniprogram = MiniProgramLease {
        app_id: mini_app_id.clone(),
        app_secret: mini_secret,
    };

    let source_mode = if s.payment_source_mode == "db" {
        SourceMode::Db
    } else {
        SourceMode::Env
    };
    let platform_keys: Vec<PlatformKeyRuntime> = bundle
        .platform_keys
        .iter()
        .map(b2b_modules_row_to_runtime)
        .collect();

    let payment = match source_mode {
        SourceMode::Env => {
            let effective_appid = if env.effective_appid.is_empty() {
                mini_app_id.clone()
            } else {
                env.effective_appid.clone()
            };
            PaymentLease {
                online_pay_enabled: s.online_pay_enabled,
                mch_id: env.mch_id.clone(),
                effective_appid,
                mch_serial_no: env.mch_serial_no.clone(),
                notify_url: env.notify_url.clone(),
                refund_notify_url: env.refund_notify_url.clone(),
                mch_private_key_pem: env.mch_private_key_pem.clone().map(Zeroizing::new),
                apiv3_key: env.apiv3_key.clone().map(Zeroizing::new),
                apiv3_previous_key: None,
                apiv3_previous_expires_at: None,
                platform_keys: env.platform_keys.clone(),
                identity_locked: s.payment_identity_locked,
                locked_mch_id: s.locked_mch_id.clone(),
                locked_effective_appid: s.locked_effective_appid.clone(),
            }
        }
        SourceMode::Db => {
            let effective_appid = if s.wechat_pay_app_id.is_empty() {
                mini_app_id.clone()
            } else {
                s.wechat_pay_app_id.clone()
            };
            let apiv3_previous_key = match s.apiv3_previous_expires_at {
                Some(exp) if exp > now => decrypt_optional(
                    cipher,
                    &bundle.active_secrets,
                    "wechatpay_api_v3_key_previous",
                ),
                _ => None,
            };
            PaymentLease {
                online_pay_enabled: s.online_pay_enabled,
                mch_id: s.wechat_mch_id.clone(),
                effective_appid,
                mch_serial_no: s.wechat_mch_serial_no.clone(),
                notify_url: s.notify_url.clone(),
                refund_notify_url: s.refund_notify_url.clone(),
                mch_private_key_pem: decrypt_optional(
                    cipher,
                    &bundle.active_secrets,
                    "wechatpay_mch_private_key",
                ),
                apiv3_key: decrypt_optional(cipher, &bundle.active_secrets, "wechatpay_api_v3_key"),
                apiv3_previous_key,
                apiv3_previous_expires_at: s.apiv3_previous_expires_at,
                platform_keys,
                identity_locked: s.payment_identity_locked,
                locked_mch_id: s.locked_mch_id.clone(),
                locked_effective_appid: s.locked_effective_appid.clone(),
            }
        }
    };

    let mini_ready = !miniprogram.app_id.is_empty() && miniprogram.app_secret.is_some();
    let payment_ready = !payment.mch_id.is_empty()
        && !payment.effective_appid.is_empty()
        && !payment.mch_serial_no.is_empty()
        && !payment.notify_url.is_empty()
        && payment.mch_private_key_pem.is_some()
        && payment.apiv3_key.is_some()
        && payment.has_active_platform_key_now(now);
    let capabilities = CapabilityFlags {
        wechat_login_v4a_ready: mini_ready,
        sun_code_ready: mini_ready,
        payment_ready,
    };

    ConfigSnapshot {
        config_version: s.version,
        built_at: now,
        source_mode,
        shop: shop_view,
        trade: trade_view,
        miniprogram,
        payment,
        capabilities,
        gateway_disabled: breaker_on,
    }
}

fn b2b_modules_row_to_runtime(row: &PlatformKeyRow) -> PlatformKeyRuntime {
    row.to_runtime()
}
