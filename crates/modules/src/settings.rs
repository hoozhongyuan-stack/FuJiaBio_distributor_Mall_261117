//! 后台设置与加密凭据模块（B3/S6、S7）：`shop_settings` 与 `app_secrets` 的唯一写入主权。
//!
//! - `shop_settings` 仍是全店单行配置（`id = 1`），按分组（店铺/交易/支付/小程序）读写；
//! - `app_secrets` 一密一行，只保存 AEAD 密文 / nonce / 主密钥版本，**不保存明文**；
//!   加解密与掩码由用例层持有主密钥环完成，本层不接触主密钥；
//! - 本层不开启事务、不写审计、不判权限（均由用例层编排）；
//! - 关单时长复用 `shop_settings.pay_timeout_minutes`，不改写既有 `orders.pay_deadline_at`。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, Utc};

/// 全店设置单行记录（契约分组响应来源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopSettingsRecord {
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
    pub notify_url: String,
    pub miniprogram_app_id: String,
    pub updated_at: DateTime<Utc>,
}

/// 店铺信息分组写入参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopInfoUpdate {
    pub shop_name: String,
    pub service_phone: String,
    pub service_note: String,
    pub logo_key: String,
    pub address: String,
    pub business_hours: String,
    pub notice: String,
}

/// 交易设置分组写入参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradeSettingsUpdate {
    pub min_order_cent: i64,
    pub pay_timeout_minutes: i32,
    pub after_sale_days: i32,
    pub auto_confirm_days: i32,
    pub cod_reminder_days: i32,
}

/// 支付设置分组写入参数（非密钥项；支付密钥走 `app_secrets`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentSettingsUpdate {
    pub cod_enabled: bool,
    pub online_pay_enabled: bool,
    pub wechat_mch_id: String,
    pub notify_url: String,
}

/// 加密凭据行（`app_secrets`；只有密文，无明文字段）。
#[derive(Clone, PartialEq, Eq)]
pub struct SecretRecord {
    pub name: String,
    pub cipher_text: Vec<u8>,
    pub nonce: Vec<u8>,
    pub key_version: i16,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for SecretRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretRecord")
            .field("name", &self.name)
            .field("cipher_text_len", &self.cipher_text.len())
            .field("nonce_len", &self.nonce.len())
            .field("key_version", &self.key_version)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

/// 设置与凭据仓库端口。
pub trait SettingsRepository: Send + Sync + std::fmt::Debug {
    /// 读取单行设置（`id = 1`）。
    fn load_shop_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>>;

    /// 行锁读取单行设置（写前快照/串行化）。
    fn lock_shop_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>>;

    fn update_shop_info<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a ShopInfoUpdate,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>>;

    fn update_trade_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a TradeSettingsUpdate,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>>;

    fn update_payment_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a PaymentSettingsUpdate,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>>;

    fn update_miniprogram_app_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        app_id: &'a str,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>>;

    /// 按名称批量读取凭据行（不存在的不返回）。
    fn find_secrets<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        names: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<SecretRecord>, AppError>>;

    /// 写入/替换凭据密文（按 name upsert），返回落库后的行。
    #[allow(clippy::too_many_arguments)]
    fn upsert_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        cipher_text: &'a [u8],
        nonce: &'a [u8],
        key_version: i16,
        updated_by: Option<i64>,
    ) -> BoxFuture<'a, Result<SecretRecord, AppError>>;

    /// 清除凭据（删除行）；返回是否确实删除了行。
    fn delete_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 读取库内 app_secrets 出现的所有 key_version（只查版本号，不解密；readiness 完备性检查）。
    fn distinct_secret_key_versions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<i16>, AppError>>;
}

/// 设置与凭据门面。
#[derive(Debug, Clone)]
pub struct SettingsFacade {
    repo: Arc<dyn SettingsRepository>,
}

impl SettingsFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn SettingsRepository>) -> Self {
        Self { repo }
    }

    pub async fn load_shop_settings(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<ShopSettingsRecord, AppError> {
        self.repo.load_shop_settings(tx).await
    }

    pub async fn lock_shop_settings(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<ShopSettingsRecord, AppError> {
        self.repo.lock_shop_settings(tx).await
    }

    pub async fn update_shop_info(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &ShopInfoUpdate,
    ) -> Result<ShopSettingsRecord, AppError> {
        self.repo.update_shop_info(tx, input).await
    }

    pub async fn update_trade_settings(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &TradeSettingsUpdate,
    ) -> Result<ShopSettingsRecord, AppError> {
        self.repo.update_trade_settings(tx, input).await
    }

    pub async fn update_payment_settings(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &PaymentSettingsUpdate,
    ) -> Result<ShopSettingsRecord, AppError> {
        self.repo.update_payment_settings(tx, input).await
    }

    pub async fn update_miniprogram_app_id(
        &self,
        tx: &mut dyn TransactionHandle,
        app_id: &str,
    ) -> Result<ShopSettingsRecord, AppError> {
        self.repo.update_miniprogram_app_id(tx, app_id).await
    }

    pub async fn find_secrets(
        &self,
        tx: &mut dyn TransactionHandle,
        names: &[String],
    ) -> Result<Vec<SecretRecord>, AppError> {
        self.repo.find_secrets(tx, names).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_secret(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
        cipher_text: &[u8],
        nonce: &[u8],
        key_version: i16,
        updated_by: Option<i64>,
    ) -> Result<SecretRecord, AppError> {
        self.repo
            .upsert_secret(tx, name, cipher_text, nonce, key_version, updated_by)
            .await
    }

    pub async fn delete_secret(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
    ) -> Result<bool, AppError> {
        self.repo.delete_secret(tx, name).await
    }

    pub async fn distinct_secret_key_versions(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<i16>, AppError> {
        self.repo.distinct_secret_key_versions(tx).await
    }
}
