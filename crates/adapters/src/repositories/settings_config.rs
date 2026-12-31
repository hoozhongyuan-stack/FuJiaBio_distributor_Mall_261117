//! 配置中心 M1 PostgreSQL 仓储（草稿/发布/凭据密文/平台公钥/快照/幂等/审计）。

use b2b_core::settings_config::FK_PAYMENT_IDENTITY;
use b2b_core::{AppError, BoxFuture, TransactionHandle};
use b2b_modules::AuditEntry;
use b2b_modules::settings_config::{
    ActiveSecretRow, DraftRow, DraftSecretRow, GroupStateRow, InsertPlatformKeyInput,
    InsertRevisionInput, PaymentShopColumns, PlatformKeyRow, RevisionRow, SecretWriteInput,
    SettingsConfigRepository, SettingsIdempotencyClaim, ShopSettingsConfigRow, SnapshotBundle,
};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use sqlx::Row;
use sqlx::postgres::PgRow;

use crate::pg::{downcast_tx, map_sqlx_error};

const SHOP_CONFIG_SELECT_SQL: &str = r#"
SELECT version, payment_source_mode, shop_name, service_phone, service_note, logo_key,
       address, business_hours, notice, min_order_cent, pay_timeout_minutes,
       after_sale_days, auto_confirm_days, cod_reminder_days, cod_enabled,
       online_pay_enabled, wechat_mch_id, wechat_pay_app_id, wechat_mch_serial_no,
       notify_url, refund_notify_url, payment_identity_locked, locked_mch_id,
       locked_effective_appid, locked_config_version, locked_at, locked_by,
       apiv3_previous_expires_at, miniprogram_app_id
  FROM shop_settings
 WHERE id = 1
"#;

const SHOP_CONFIG_FOR_UPDATE_SQL: &str = r#"
SELECT version, payment_source_mode, shop_name, service_phone, service_note, logo_key,
       address, business_hours, notice, min_order_cent, pay_timeout_minutes,
       after_sale_days, auto_confirm_days, cod_reminder_days, cod_enabled,
       online_pay_enabled, wechat_mch_id, wechat_pay_app_id, wechat_mch_serial_no,
       notify_url, refund_notify_url, payment_identity_locked, locked_mch_id,
       locked_effective_appid, locked_config_version, locked_at, locked_by,
       apiv3_previous_expires_at, miniprogram_app_id
  FROM shop_settings
 WHERE id = 1
 FOR UPDATE
"#;

const ACTIVE_SECRETS_SELECT_SQL: &str =
    "SELECT name, cipher_text, nonce, key_version FROM app_secrets";

const GROUP_STATE_SELECT_SQL: &str = r#"
SELECT "group", active_revision, draft_revision, draft_dirty,
       last_published_config_version, updated_at
  FROM settings_group_state
 WHERE "group" = $1
"#;

const GROUP_STATE_FOR_UPDATE_SQL: &str = r#"
SELECT "group", active_revision, draft_revision, draft_dirty,
       last_published_config_version, updated_at
  FROM settings_group_state
 WHERE "group" = $1
 FOR UPDATE
"#;

const GROUP_STATE_LIST_SQL: &str = r#"
SELECT "group", active_revision, draft_revision, draft_dirty,
       last_published_config_version, updated_at
  FROM settings_group_state
 ORDER BY CASE "group"
            WHEN 'payment' THEN 1
            WHEN 'miniprogram' THEN 2
            WHEN 'sun_code' THEN 3
            ELSE 4
          END
"#;

const DRAFT_SELECT_SQL: &str = r#"
SELECT "group", payload, updated_by, updated_at
  FROM settings_drafts
 WHERE "group" = $1
"#;

const DRAFT_FOR_UPDATE_SQL: &str = r#"
SELECT "group", payload, updated_by, updated_at
  FROM settings_drafts
 WHERE "group" = $1
 FOR UPDATE
"#;

const REVISION_COLUMNS: &str = r#"
id, config_version, "group", revision_no, payload, attestations,
change_summary, created_by, created_at
"#;

const PLATFORM_KEYS_LIST_SQL: &str = r#"
SELECT key_id, public_key_pem, fingerprint, status, not_before, rotated_at,
       retired_after, emergency_retired, created_by, created_at
  FROM wechat_platform_keys
 ORDER BY created_at, key_id
"#;

fn shop_config_row(row: &PgRow) -> Result<ShopSettingsConfigRow, AppError> {
    Ok(ShopSettingsConfigRow {
        version: row.try_get("version").map_err(map_sqlx_error)?,
        payment_source_mode: row.try_get("payment_source_mode").map_err(map_sqlx_error)?,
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
        wechat_pay_app_id: row.try_get("wechat_pay_app_id").map_err(map_sqlx_error)?,
        wechat_mch_serial_no: row
            .try_get("wechat_mch_serial_no")
            .map_err(map_sqlx_error)?,
        notify_url: row.try_get("notify_url").map_err(map_sqlx_error)?,
        refund_notify_url: row.try_get("refund_notify_url").map_err(map_sqlx_error)?,
        payment_identity_locked: row
            .try_get("payment_identity_locked")
            .map_err(map_sqlx_error)?,
        locked_mch_id: row.try_get("locked_mch_id").map_err(map_sqlx_error)?,
        locked_effective_appid: row
            .try_get("locked_effective_appid")
            .map_err(map_sqlx_error)?,
        locked_config_version: row
            .try_get("locked_config_version")
            .map_err(map_sqlx_error)?,
        locked_at: row.try_get("locked_at").map_err(map_sqlx_error)?,
        locked_by: row.try_get("locked_by").map_err(map_sqlx_error)?,
        apiv3_previous_expires_at: row
            .try_get("apiv3_previous_expires_at")
            .map_err(map_sqlx_error)?,
        miniprogram_app_id: row.try_get("miniprogram_app_id").map_err(map_sqlx_error)?,
    })
}

fn active_secret_row(row: &PgRow) -> Result<ActiveSecretRow, AppError> {
    Ok(ActiveSecretRow {
        name: row.try_get("name").map_err(map_sqlx_error)?,
        cipher_text: row.try_get("cipher_text").map_err(map_sqlx_error)?,
        nonce: row.try_get("nonce").map_err(map_sqlx_error)?,
        key_version: row.try_get("key_version").map_err(map_sqlx_error)?,
    })
}

fn group_state_row(row: &PgRow) -> Result<GroupStateRow, AppError> {
    Ok(GroupStateRow {
        group: row.try_get("group").map_err(map_sqlx_error)?,
        active_revision: row.try_get("active_revision").map_err(map_sqlx_error)?,
        draft_revision: row.try_get("draft_revision").map_err(map_sqlx_error)?,
        draft_dirty: row.try_get("draft_dirty").map_err(map_sqlx_error)?,
        last_published_config_version: row
            .try_get("last_published_config_version")
            .map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

fn draft_row(row: &PgRow) -> Result<DraftRow, AppError> {
    Ok(DraftRow {
        group: row.try_get("group").map_err(map_sqlx_error)?,
        payload: row.try_get("payload").map_err(map_sqlx_error)?,
        updated_by: row.try_get("updated_by").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

fn revision_row(row: &PgRow) -> Result<RevisionRow, AppError> {
    Ok(RevisionRow {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        config_version: row.try_get("config_version").map_err(map_sqlx_error)?,
        group: row.try_get("group").map_err(map_sqlx_error)?,
        revision_no: row.try_get("revision_no").map_err(map_sqlx_error)?,
        payload: row.try_get("payload").map_err(map_sqlx_error)?,
        attestations: row.try_get("attestations").map_err(map_sqlx_error)?,
        change_summary: row.try_get("change_summary").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

fn draft_secret_row(row: &PgRow) -> Result<DraftSecretRow, AppError> {
    Ok(DraftSecretRow {
        group: row.try_get("group").map_err(map_sqlx_error)?,
        field: row.try_get("field").map_err(map_sqlx_error)?,
        cipher_text: row.try_get("cipher_text").map_err(map_sqlx_error)?,
        nonce: row.try_get("nonce").map_err(map_sqlx_error)?,
        key_version: row.try_get("key_version").map_err(map_sqlx_error)?,
        updated_by: row.try_get("updated_by").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

fn platform_key_row(row: &PgRow) -> Result<PlatformKeyRow, AppError> {
    Ok(PlatformKeyRow {
        key_id: row.try_get("key_id").map_err(map_sqlx_error)?,
        public_key_pem: row.try_get("public_key_pem").map_err(map_sqlx_error)?,
        fingerprint: row.try_get("fingerprint").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        not_before: row.try_get("not_before").map_err(map_sqlx_error)?,
        rotated_at: row.try_get("rotated_at").map_err(map_sqlx_error)?,
        retired_after: row.try_get("retired_after").map_err(map_sqlx_error)?,
        emergency_retired: row.try_get("emergency_retired").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

fn map_platform_key_insert_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db) = &err {
        if db.code().as_deref() == Some("23505") {
            return AppError::PlatformKeyConflict {
                details: vec![b2b_core::FieldError::new("key_id", "duplicate")],
            };
        }
    }
    map_sqlx_error(err)
}

/// 配置中心仓储 PostgreSQL 实现（事务生命周期由调用方管理）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSettingsConfig;

impl PgSettingsConfig {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl SettingsConfigRepository for PgSettingsConfig {
    fn load_shop_config<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        for_update: bool,
    ) -> BoxFuture<'a, Result<ShopSettingsConfigRow, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = if for_update {
                SHOP_CONFIG_FOR_UPDATE_SQL
            } else {
                SHOP_CONFIG_SELECT_SQL
            };
            let row = sqlx::query(sql)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .ok_or(AppError::NotFound)?;
            shop_config_row(&row)
        })
    }

    fn load_snapshot_bundle<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<SnapshotBundle, AppError>> {
        Box::pin(async move {
            let shop = self.load_shop_config(&mut *tx, false).await?;
            let tx = downcast_tx(tx)?;
            let secret_rows = sqlx::query(ACTIVE_SECRETS_SELECT_SQL)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let active_secrets = secret_rows
                .iter()
                .map(active_secret_row)
                .collect::<Result<Vec<_>, AppError>>()?;
            let key_rows = sqlx::query(PLATFORM_KEYS_LIST_SQL)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let platform_keys = key_rows
                .iter()
                .map(platform_key_row)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok(SnapshotBundle {
                shop,
                active_secrets,
                platform_keys,
            })
        })
    }

    fn db_shop_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let version: i64 = sqlx::query_scalar("SELECT version FROM shop_settings WHERE id = 1")
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(version)
        })
    }

    fn list_active_secret_versions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<(String, i16)>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows: Vec<(String, i16)> =
                sqlx::query_as("SELECT name, key_version FROM app_secrets")
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(rows)
        })
    }

    fn lock_payment_identity_exclusive<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("SELECT pg_advisory_xact_lock($1::bigint)")
                .bind(FK_PAYMENT_IDENTITY)
                .execute(&mut **tx)
                .await
                .map_err(|e| match map_sqlx_error(e) {
                    AppError::DbLockTimeout => AppError::PaymentIdentityLockTimeout,
                    other => other,
                })?;
            Ok(())
        })
    }

    fn lock_payment_identity_shared<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("SET LOCAL lock_timeout = '3s'")
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            sqlx::query("SELECT pg_advisory_xact_lock_shared($1::bigint)")
                .bind(FK_PAYMENT_IDENTITY)
                .execute(&mut **tx)
                .await
                .map_err(|e| match map_sqlx_error(e) {
                    AppError::DbLockTimeout => AppError::PaymentIdentityLockTimeout,
                    other => other,
                })?;
            Ok(())
        })
    }

    fn has_succeeded_wechat_payment<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM payments WHERE channel = 'wechat' AND status = 'succeeded')",
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn has_open_wechat_payments<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM payments WHERE channel = 'wechat' AND status IN ('created','pending','unknown'))",
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn has_open_wechat_refunds<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM refunds WHERE channel = 'wechat' AND status IN ('pending','processing','unknown'))",
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn list_group_states<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<GroupStateRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(GROUP_STATE_LIST_SQL)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter().map(group_state_row).collect()
        })
    }

    fn get_group_state<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        for_update: bool,
    ) -> BoxFuture<'a, Result<GroupStateRow, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = if for_update {
                GROUP_STATE_FOR_UPDATE_SQL
            } else {
                GROUP_STATE_SELECT_SQL
            };
            let row = sqlx::query(sql)
                .bind(group)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .ok_or(AppError::NotFound)?;
            group_state_row(&row)
        })
    }

    fn get_draft<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        for_update: bool,
    ) -> BoxFuture<'a, Result<DraftRow, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = if for_update {
                DRAFT_FOR_UPDATE_SQL
            } else {
                DRAFT_SELECT_SQL
            };
            let row = sqlx::query(sql)
                .bind(group)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .ok_or(AppError::NotFound)?;
            draft_row(&row)
        })
    }

    fn get_revision_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        revision_no: i64,
    ) -> BoxFuture<'a, Result<Option<RevisionRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!(
                "SELECT {REVISION_COLUMNS} FROM settings_revisions WHERE \"group\" = $1 AND revision_no = $2"
            );
            let row = sqlx::query(&sql)
                .bind(group)
                .bind(revision_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(revision_row).transpose()
        })
    }

    fn get_revision_by_config_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        config_version: i64,
    ) -> BoxFuture<'a, Result<Option<RevisionRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "SELECT {REVISION_COLUMNS} FROM settings_revisions WHERE \"group\" = $1 AND config_version = $2"
            ))
            .bind(group)
            .bind(config_version)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(revision_row).transpose()
        })
    }

    fn next_revision_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let next: i64 = sqlx::query_scalar(
                "SELECT COALESCE(max(revision_no), 0) + 1 FROM settings_revisions WHERE \"group\" = $1",
            )
            .bind(group)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(next)
        })
    }

    fn insert_revision<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: InsertRevisionInput,
    ) -> BoxFuture<'a, Result<RevisionRow, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let attestations =
                Value::Array(input.attestations.into_iter().map(Value::String).collect());
            let sql = format!(
                "INSERT INTO settings_revisions \
                 (config_version, \"group\", revision_no, payload, attestations, change_summary, created_by, created_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 RETURNING {REVISION_COLUMNS}"
            );
            let row = sqlx::query(&sql)
                .bind(input.config_version)
                .bind(&input.group)
                .bind(input.revision_no)
                .bind(&input.payload)
                .bind(attestations)
                .bind(&input.change_summary)
                .bind(input.created_by)
                .bind(input.now)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            revision_row(&row)
        })
    }

    fn list_latest_active_payloads<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        states: &'a [GroupStateRow],
    ) -> BoxFuture<'a, Result<Map<String, Value>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let mut payloads = Map::new();
            for state in states {
                if state.active_revision >= 1 {
                    let payload: Value = sqlx::query_scalar(
                        "SELECT payload FROM settings_revisions WHERE \"group\" = $1 AND revision_no = $2",
                    )
                    .bind(&state.group)
                    .bind(state.active_revision)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    payloads.insert(state.group.clone(), payload);
                }
            }
            Ok(payloads)
        })
    }

    fn list_group_revisions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        limit: i64,
    ) -> BoxFuture<'a, Result<Vec<RevisionRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "SELECT {REVISION_COLUMNS} FROM settings_revisions WHERE \"group\" = $1 ORDER BY revision_no DESC LIMIT $2"
            ))
            .bind(group)
            .bind(limit)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(revision_row).collect()
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn save_draft_state<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        payload: &'a Value,
        new_draft_revision: i64,
        draft_dirty: bool,
        updated_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE settings_drafts SET payload = $2, updated_by = $3, updated_at = $4 WHERE \"group\" = $1",
            )
            .bind(group)
            .bind(payload)
            .bind(updated_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            sqlx::query(
                "UPDATE settings_group_state SET draft_revision = $2, draft_dirty = $3, updated_at = $4 WHERE \"group\" = $1",
            )
            .bind(group)
            .bind(new_draft_revision)
            .bind(draft_dirty)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn apply_published_group_state<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        active_revision: i64,
        new_config_version: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE settings_group_state \
                 SET active_revision = $2, draft_dirty = false, last_published_config_version = $3, updated_at = $4 \
                 WHERE \"group\" = $1",
            )
            .bind(group)
            .bind(active_revision)
            .bind(new_config_version)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn write_payment_columns<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        patch: PaymentShopColumns,
        set_source_mode_db: bool,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE shop_settings \
                 SET wechat_mch_id = $1, wechat_pay_app_id = $2, wechat_mch_serial_no = $3, \
                     notify_url = $4, refund_notify_url = $5, online_pay_enabled = $6, \
                     payment_source_mode = CASE WHEN $7 THEN 'db' ELSE payment_source_mode END, \
                     updated_at = $8 \
                 WHERE id = 1",
            )
            .bind(patch.wechat_mch_id)
            .bind(patch.wechat_pay_app_id)
            .bind(patch.wechat_mch_serial_no)
            .bind(patch.notify_url)
            .bind(patch.refund_notify_url)
            .bind(patch.online_pay_enabled)
            .bind(set_source_mode_db)
            .bind(patch.now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn write_miniprogram_app_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        app_id: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE shop_settings SET miniprogram_app_id = $1, updated_at = $2 WHERE id = 1",
            )
            .bind(app_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn bump_shop_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        new_version: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result = sqlx::query(
                "UPDATE shop_settings SET version = version + 1, updated_at = $2 WHERE id = 1 AND version = $1 - 1",
            )
            .bind(new_version)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if result.rows_affected() != 1 {
                return Err(AppError::Internal("shop_settings 版本冲突".to_owned()));
            }
            Ok(())
        })
    }

    fn apply_initial_identity_lock<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        mch_id: &'a str,
        effective_appid: &'a str,
        locked_config_version: i64,
        locked_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE shop_settings \
                 SET payment_identity_locked = true, locked_mch_id = $1, locked_effective_appid = $2, \
                     locked_config_version = $3, locked_at = $5, locked_by = $4 \
                 WHERE id = 1",
            )
            .bind(mch_id)
            .bind(effective_appid)
            .bind(locked_config_version)
            .bind(locked_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if let sqlx::Error::Database(db) = &err {
                    let code = db.code();
                    let is_unique = code.as_deref() == Some("23505");
                    let is_lock_shape = code.as_deref() == Some("23514")
                        && db.constraint() == Some("ck_payment_identity_lock_shape");
                    if is_unique || is_lock_shape {
                        tracing::warn!(
                            sqlstate = ?code.as_deref(),
                            constraint = db.constraint(),
                            "支付身份首绑写库瞬间撞绑定唯一/形状约束（正常排他锁下不应出现）"
                        );
                        return AppError::PaymentIdentityBindingConflict;
                    }
                }
                map_sqlx_error(err)
            })?;
            Ok(())
        })
    }

    fn revert_shop_to_env<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        new_version: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result = sqlx::query(
                "UPDATE shop_settings \
                 SET payment_source_mode = 'env', online_pay_enabled = false, version = version + 1, updated_at = $2 \
                 WHERE id = 1 AND version = $1 - 1",
            )
            .bind(new_version)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if result.rows_affected() != 1 {
                return Err(AppError::Internal("shop_settings 版本冲突".to_owned()));
            }
            Ok(())
        })
    }

    fn set_apiv3_previous_expiry<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        expires_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE shop_settings SET apiv3_previous_expires_at = $1, updated_at = now() WHERE id = 1",
            )
            .bind(expires_at)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn list_draft_secrets<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
    ) -> BoxFuture<'a, Result<Vec<DraftSecretRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT \"group\", field, cipher_text, nonce, key_version, updated_by, updated_at \
                 FROM app_secret_drafts WHERE \"group\" = $1",
            )
            .bind(group)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(draft_secret_row).collect()
        })
    }

    fn upsert_draft_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        row: SecretWriteInput,
        group: &'a str,
        field: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "INSERT INTO app_secret_drafts \
                 (\"group\", field, cipher_text, nonce, key_version, updated_by, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7) \
                 ON CONFLICT (\"group\", field) DO UPDATE \
                 SET cipher_text = EXCLUDED.cipher_text, nonce = EXCLUDED.nonce, \
                     key_version = EXCLUDED.key_version, updated_by = EXCLUDED.updated_by, \
                     updated_at = EXCLUDED.updated_at",
            )
            .bind(group)
            .bind(field)
            .bind(row.cipher_text)
            .bind(row.nonce)
            .bind(row.key_version)
            .bind(row.updated_by)
            .bind(row.now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn delete_draft_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
        field: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("DELETE FROM app_secret_drafts WHERE \"group\" = $1 AND field = $2")
                .bind(group)
                .bind(field)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn delete_group_draft_secrets<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("DELETE FROM app_secret_drafts WHERE \"group\" = $1")
                .bind(group)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn upsert_active_secret<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        row: SecretWriteInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "INSERT INTO app_secrets \
                 (name, cipher_text, nonce, key_version, updated_by, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (name) DO UPDATE \
                 SET cipher_text = EXCLUDED.cipher_text, nonce = EXCLUDED.nonce, \
                     key_version = EXCLUDED.key_version, updated_by = EXCLUDED.updated_by, \
                     updated_at = EXCLUDED.updated_at",
            )
            .bind(row.name)
            .bind(row.cipher_text)
            .bind(row.nonce)
            .bind(row.key_version)
            .bind(row.updated_by)
            .bind(row.now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn delete_active_secret<'a>(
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

    fn list_platform_keys<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<PlatformKeyRow>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(PLATFORM_KEYS_LIST_SQL)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter().map(platform_key_row).collect()
        })
    }

    fn insert_platform_key<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: InsertPlatformKeyInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "INSERT INTO wechat_platform_keys \
                 (key_id, public_key_pem, fingerprint, status, not_before, rotated_at, retired_after, emergency_retired, created_by) \
                 VALUES ($1, $2, $3, 'active', $4, $5, $6, false, $7)",
            )
            .bind(&input.key_id)
            .bind(&input.public_key_pem)
            .bind(&input.fingerprint)
            .bind(input.not_before)
            .bind(input.rotated_at)
            .bind(input.retired_after)
            .bind(input.created_by)
            .execute(&mut **tx)
            .await
            .map_err(map_platform_key_insert_error)?;
            Ok(())
        })
    }

    fn update_platform_key_retire<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        key_id: &'a str,
        status: &'a str,
        retired_after: DateTime<Utc>,
        emergency_retired: bool,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE wechat_platform_keys \
                 SET status = $2, retired_after = $3, emergency_retired = $4 \
                 WHERE key_id = $1",
            )
            .bind(key_id)
            .bind(status)
            .bind(retired_after)
            .bind(emergency_retired)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn lock_settings_idempotency<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor_identity_id: i64,
        scope: &'a str,
        key: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended(concat('settings-idem:', $1::text, ':', $2, ':', $3), 0))",
            )
            .bind(actor_identity_id)
            .bind(scope)
            .bind(key)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn claim_settings_idempotency<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor_identity_id: i64,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
    ) -> BoxFuture<'a, Result<SettingsIdempotencyClaim, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "DELETE FROM idempotency_keys \
                 WHERE scope = $1 AND key = $2 AND actor_identity_id = $3 AND expires_at <= now()",
            )
            .bind(scope)
            .bind(key)
            .bind(actor_identity_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let existing: Option<(String, Option<i32>, Option<Value>)> = sqlx::query_as(
                "SELECT request_hash, response_code, response_body \
                 FROM idempotency_keys \
                 WHERE scope = $1 AND key = $2 AND actor_identity_id = $3 AND expires_at > now()",
            )
            .bind(scope)
            .bind(key)
            .bind(actor_identity_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            if let Some((stored_hash, response_code, response_body)) = existing {
                if stored_hash != request_hash {
                    return Err(AppError::IdempotencyKeyReused);
                }
                if let Some(code) = response_code {
                    return Ok(SettingsIdempotencyClaim::Replay {
                        status_code: code,
                        body: response_body.unwrap_or(Value::Null),
                    });
                }
            }

            sqlx::query(
                "INSERT INTO idempotency_keys \
                 (scope, key, actor_identity_id, request_hash, response_code, response_body, expires_at) \
                 VALUES ($1, $2, $3, $4, NULL, NULL, now() + interval '86400 seconds') \
                 ON CONFLICT (scope, key, actor_identity_id) DO UPDATE \
                 SET request_hash = EXCLUDED.request_hash, response_code = NULL, response_body = NULL, \
                     expires_at = now() + interval '86400 seconds'",
            )
            .bind(scope)
            .bind(key)
            .bind(actor_identity_id)
            .bind(request_hash)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(SettingsIdempotencyClaim::Proceed)
        })
    }

    fn complete_settings_idempotency<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor_identity_id: i64,
        scope: &'a str,
        key: &'a str,
        status_code: i32,
        body: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE idempotency_keys SET response_code = $4, response_body = $5 \
                 WHERE scope = $1 AND key = $2 AND actor_identity_id = $3",
            )
            .bind(scope)
            .bind(key)
            .bind(actor_identity_id)
            .bind(status_code)
            .bind(body)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn find_wechat_openid_for_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: i64,
        app_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let openid: Option<String> = sqlx::query_scalar(
                "SELECT openid FROM wechat_user_bindings \
                 WHERE identity_id = $1 AND app_id = $2 \
                 ORDER BY last_login_at DESC, created_at DESC LIMIT 1",
            )
            .bind(identity_id)
            .bind(app_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(openid)
        })
    }

    fn insert_settings_audit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        entry: &'a AuditEntry,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            if b2b_modules::settings_audit::AuditAction::from_name(&entry.action).is_none() {
                return Err(AppError::Internal(
                    "配置审计写入动作不在 R3.6.2 16 闭集内，拒绝落库".to_owned(),
                ));
            }
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                INSERT INTO audit_logs
                  (actor_user_id, actor_identity, action, object_type, object_id,
                   before_data, after_data, result, request_id)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                "#,
            )
            .bind(entry.actor_user_id.map(|id| id.get()))
            .bind(entry.actor_identity.as_deref())
            .bind(&entry.action)
            .bind(&entry.object_type)
            .bind(entry.object_id)
            .bind(entry.before_data.as_ref())
            .bind(entry.after_data.as_ref())
            .bind(entry.result.as_str())
            .bind(entry.request_id.as_deref())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }
}
