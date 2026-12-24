//! 操作日志只读用例（B2/S18）：仅 `audit.view` 可读，默认 30 天窗口，密钥字段掩码。
//!
//! 操作日志只追加，不提供任何改/删入口；`before_data/after_data` 中的密钥类字段
//! 统一替换为 `***` 后输出，避免日志页成为泄密面。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::{AuditLogFilter, AuditLogRecord, IdentityKind, PlatformFacade, SessionView};
use chrono::{Duration, NaiveDate};
use serde_json::{Map, Value, json};

/// 操作日志默认窗口（天）。
pub const AUDIT_DEFAULT_WINDOW_DAYS: i64 = 30;

/// 操作日志列表请求（`GET /admin/audit-logs`）。
#[derive(Debug, Clone, Default)]
pub struct AuditLogListRequest {
    pub from: Option<String>,
    pub to: Option<String>,
    pub actor_user_id: Option<i64>,
    pub action: Option<String>,
    pub object_type: Option<String>,
    pub object_id: Option<i64>,
    pub result: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 操作日志用例。
#[derive(Clone)]
pub struct AuditLogWorkflow {
    uow: Arc<dyn UnitOfWork>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
    platform: Arc<PlatformFacade>,
}

impl AuditLogWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            clock,
            shop_tz,
            platform,
        }
    }

    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &AuditLogListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_audit_view(session)?;
        validate_result(request.result.as_deref())?;
        let page = request.page.max(1);
        let page_size = if request.page_size <= 0 {
            20
        } else {
            request.page_size.min(100)
        };
        let now = self.clock.now();
        let from = match parse_date(request.from.as_deref(), "from")? {
            Some(date) => Some(self.business_day_start(date, "from")?),
            None => Some(now - Duration::days(AUDIT_DEFAULT_WINDOW_DAYS)),
        };
        let to = match parse_date(request.to.as_deref(), "to")? {
            Some(date) => {
                let next = date
                    .succ_opt()
                    .ok_or_else(|| AppError::Validation(vec![FieldError::new("to", "日期非法")]))?;
                Some(self.business_day_start(next, "to")?)
            }
            None => None,
        };
        if let (Some(from), Some(to)) = (from, to) {
            if from >= to {
                return Err(AppError::Validation(vec![FieldError::new(
                    "to",
                    "结束日期不能早于开始日期",
                )]));
            }
        }
        let filter = AuditLogFilter {
            from,
            to,
            actor_user_id: request.actor_user_id,
            action: request
                .action
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            object_type: request
                .object_type
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
            object_id: request.object_id,
            result: request.result.clone(),
            page,
            page_size,
        };

        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.platform.list_audit_logs(&mut *tx, &filter).await?;
            Ok(json!({
                "items": items.iter().map(audit_log_json).collect::<Vec<_>>(),
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    pub async fn detail(&self, session: Option<&SessionView>, id: i64) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_audit_view(session)?;
        if id <= 0 {
            return Err(AppError::NotFound);
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .platform
                .find_audit_log(&mut *tx, id)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(audit_log_json(&record))
        }
        .await;
        finish(tx, result).await
    }

    fn business_day_start(
        &self,
        date: NaiveDate,
        field: &str,
    ) -> Result<chrono::DateTime<chrono::Utc>, AppError> {
        self.shop_tz.business_day_start_utc(date).ok_or_else(|| {
            AppError::Validation(vec![FieldError::new(field, "日期无法换算为业务日")])
        })
    }
}

fn ensure_audit_view(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("audit.view")
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn validate_result(raw: Option<&str>) -> Result<(), AppError> {
    if let Some(value) = raw {
        if !matches!(value, "ok" | "failed") {
            return Err(AppError::Validation(vec![FieldError::new(
                "result",
                "result 只能是 ok / failed",
            )]));
        }
    }
    Ok(())
}

fn parse_date(value: Option<&str>, field: &str) -> Result<Option<NaiveDate>, AppError> {
    let Some(text) = value.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| {
            AppError::Validation(vec![FieldError::new(field, "日期格式必须为 YYYY-MM-DD")])
        })
}

/// 操作日志行 JSON（契约 `AuditLog`；before/after 按密钥字段掩码）。
#[must_use]
pub fn audit_log_json(record: &AuditLogRecord) -> Value {
    json!({
        "id": record.id,
        "actor_user_id": record.actor_user_id,
        "actor_identity": record.actor_identity,
        "action": record.action,
        "object_type": record.object_type,
        "object_id": record.object_id,
        "before_data": record.before_data.as_ref().map(mask_secrets),
        "after_data": record.after_data.as_ref().map(mask_secrets),
        "result": record.result,
        "request_id": record.request_id,
        "created_at": record.created_at,
    })
}

/// 递归掩码敏感字段（键名包含 token/password/secret/cipher/credential/private_key/api_key）。
#[must_use]
pub fn mask_secrets(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut masked = Map::with_capacity(map.len());
            for (key, item) in map {
                if is_sensitive_key(key) {
                    masked.insert(key.clone(), json!("***"));
                } else {
                    masked.insert(key.clone(), mask_secrets(item));
                }
            }
            Value::Object(masked)
        }
        Value::Array(items) => Value::Array(items.iter().map(mask_secrets).collect()),
        other => other.clone(),
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lowered = key.to_lowercase();
    [
        "token",
        "password",
        "secret",
        "cipher",
        "credential",
        "private_key",
        "api_key",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
}

async fn finish<T>(
    tx: Box<dyn b2b_core::TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "操作日志用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mask_secrets;
    use serde_json::json;

    #[test]
    fn secret_fields_are_masked_recursively() {
        let masked = mask_secrets(&json!({
            "name": "shop",
            "app_secret": "plain-secret",
            "nested": {
                "password_hash": "hash",
                "image_keys": ["a", "b"],
                "items": [{"access_token": "t"}]
            }
        }));
        assert_eq!(masked["app_secret"], "***");
        assert_eq!(masked["nested"]["password_hash"], "***");
        assert_eq!(masked["nested"]["image_keys"], json!(["a", "b"]));
        assert_eq!(masked["nested"]["items"][0]["access_token"], "***");
        assert_eq!(masked["name"], "shop");
    }
}
