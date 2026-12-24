//! 后台设置与加密凭据仓库（PostgreSQL，B3/S6、S7）。
//!
//! - `shop_settings` 全店单行（id = 1）按分组更新；
//! - `app_secrets` 只落密文 / nonce / key_version / updated_by / updated_at，不拼明文 SQL；
//! - 本层不持有主密钥、不做加解密与掩码（由用例层完成）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use sqlx::Row;

use b2b_modules::{
    PaymentSettingsUpdate, SecretRecord, SettingsRepository, ShopInfoUpdate, ShopSettingsRecord,
    TradeSettingsUpdate,
};

use crate::pg::{downcast_tx, map_sqlx_error};

const SHOP_SETTINGS_SELECT: &str = r#"
SELECT shop_name, service_phone, service_note, logo_key, address, business_hours, notice,
       min_order_cent, pay_timeout_minutes, after_sale_days, auto_confirm_days,
       cod_reminder_days, cod_enabled, online_pay_enabled, wechat_mch_id, notify_url,
       miniprogram_app_id, updated_at
  FROM shop_settings
"#;

const SHOP_SETTINGS_RETURNING: &str = r#"
RETURNING shop_name, service_phone, service_note, logo_key, address, business_hours, notice,
          min_order_cent, pay_timeout_minutes, after_sale_days, auto_confirm_days,
          cod_reminder_days, cod_enabled, online_pay_enabled, wechat_mch_id, notify_url,
          miniprogram_app_id, updated_at
"#;

fn shop_settings_record(row: &sqlx::postgres::PgRow) -> Result<ShopSettingsRecord, AppError> {
    Ok(ShopSettingsRecord {
        shop_name: row.try_get("shop_name").map_err(map_sqlx_error)?,
        service_phone: row.try_get("service_phone").map_err(map_sqlx_error)?,
        service_note: row.try_get("service_note").map_err(map_sqlx_error)?,
        logo_key: row.try_get("logo_key").map_err(map_sqlx_error)?,
        address: row.try_get("address").map_err(map_sqlx_error)?,
        business_hours: row.try_get("business_hours").map_err(map_sqlx_error)?,
        notice: row.try_get("notice").map_err(map_sqlx_error)?,
        min_order_cent: row.try_get("min_order_cent").map_err(map_sqlx_error)?,
        pay_timeout_minutes: row.try_get("pay_timeout_minutes").map_err(map_sqlx_error)?,
        after_sale_days: row.try_get("after_sale_days").map_err(map_sqlx_error)?,
        auto_confirm_days: row.try_get("auto_confirm_days").map_err(map_sqlx_error)?,
        cod_reminder_days: row.try_get("cod_reminder_days").map_err(map_sqlx_error)?,
        cod_enabled: row.try_get("cod_enabled").map_err(map_sqlx_error)?,
        online_pay_enabled: row.try_get("online_pay_enabled").map_err(map_sqlx_error)?,
        wechat_mch_id: row.try_get("wechat_mch_id").map_err(map_sqlx_error)?,
        notify_url: row.try_get("notify_url").map_err(map_sqlx_error)?,
        miniprogram_app_id: row.try_get("miniprogram_app_id").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

fn secret_record(row: &sqlx::postgres::PgRow) -> Result<SecretRecord, AppError> {
    Ok(SecretRecord {
        name: row.try_get("name").map_err(map_sqlx_error)?,
        cipher_text: row.try_get("cipher_text").map_err(map_sqlx_error)?,
        nonce: row.try_get("nonce").map_err(map_sqlx_error)?,
        key_version: row.try_get("key_version").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

/// 设置与凭据仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSettings;

impl SettingsRepository for PgSettings {
    fn load_shop_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{SHOP_SETTINGS_SELECT} WHERE id = 1"))
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            shop_settings_record(&row)
        })
    }

    fn lock_shop_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{SHOP_SETTINGS_SELECT} WHERE id = 1 FOR UPDATE"))
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            shop_settings_record(&row)
        })
    }

    fn update_shop_info<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a ShopInfoUpdate,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE shop_settings
                    SET shop_name = $1, service_phone = $2, service_note = $3,
                        logo_key = $4, address = $5, business_hours = $6, notice = $7,
                        updated_at = now()
                  WHERE id = 1
                  {SHOP_SETTINGS_RETURNING}"
            ))
            .bind(&input.shop_name)
            .bind(&input.service_phone)
            .bind(&input.service_note)
            .bind(&input.logo_key)
            .bind(&input.address)
            .bind(&input.business_hours)
            .bind(&input.notice)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            shop_settings_record(&row)
        })
    }

    fn update_trade_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a TradeSettingsUpdate,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE shop_settings
                    SET min_order_cent = $1, pay_timeout_minutes = $2,
                        after_sale_days = $3, auto_confirm_days = $4,
                        cod_reminder_days = $5, updated_at = now()
                  WHERE id = 1
                  {SHOP_SETTINGS_RETURNING}"
            ))
            .bind(input.min_order_cent)
            .bind(input.pay_timeout_minutes)
            .bind(input.after_sale_days)
            .bind(input.auto_confirm_days)
            .bind(input.cod_reminder_days)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            shop_settings_record(&row)
        })
    }

    fn update_payment_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a PaymentSettingsUpdate,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE shop_settings
                    SET cod_enabled = $1, online_pay_enabled = $2,
                        wechat_mch_id = $3, notify_url = $4, updated_at = now()
                  WHERE id = 1
                  {SHOP_SETTINGS_RETURNING}"
            ))
            .bind(input.cod_enabled)
            .bind(input.online_pay_enabled)
            .bind(&input.wechat_mch_id)
            .bind(&input.notify_url)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            shop_settings_record(&row)
        })
    }

    fn update_miniprogram_app_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        app_id: &'a str,
    ) -> BoxFuture<'a, Result<ShopSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "UPDATE shop_settings
                    SET miniprogram_app_id = $1, updated_at = now()
                  WHERE id = 1
                  {SHOP_SETTINGS_RETURNING}"
            ))
            .bind(app_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            shop_settings_record(&row)
        })
    }

    fn find_secrets<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        names: &'a [String],
    ) -> BoxFuture<'a, Result<Vec<SecretRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT name, cipher_text, nonce, key_version, updated_at
                   FROM app_secrets
                  WHERE name = ANY($1)
                  ORDER BY name",
            )
            .bind(names.to_vec())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(secret_record).collect()
        })
    }

    fn upsert_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        cipher_text: &'a [u8],
        nonce: &'a [u8],
        key_version: i16,
        updated_by: Option<i64>,
    ) -> BoxFuture<'a, Result<SecretRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "INSERT INTO app_secrets (name, cipher_text, nonce, key_version, updated_by, updated_at)
                 VALUES ($1, $2, $3, $4, $5, now())
                 ON CONFLICT (name) DO UPDATE
                    SET cipher_text = EXCLUDED.cipher_text,
                        nonce = EXCLUDED.nonce,
                        key_version = EXCLUDED.key_version,
                        updated_by = EXCLUDED.updated_by,
                        updated_at = now()
                 RETURNING name, cipher_text, nonce, key_version, updated_at",
            )
            .bind(name)
            .bind(cipher_text)
            .bind(nonce)
            .bind(key_version)
            .bind(updated_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            secret_record(&row)
        })
    }

    fn delete_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result = sqlx::query("DELETE FROM app_secrets WHERE name = $1")
                .bind(name)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(result.rows_affected() > 0)
        })
    }

    fn distinct_secret_key_versions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<i16>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let versions: Vec<i16> = sqlx::query_scalar(
                "SELECT DISTINCT key_version FROM app_secrets ORDER BY key_version",
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(versions)
        })
    }
}
