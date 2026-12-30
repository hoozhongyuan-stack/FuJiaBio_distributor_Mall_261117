//! 操作日志只读用例（B2/S18）：仅 Staff 且持有 `audit.view` 可读，默认 30 天窗口。
//!
//! 操作日志只追加，不提供任何改/删入口；列表默认省略 `before_data/after_data`，
//! 仅详情返回；返回前按密钥/PII 掩码，成本类字段叠加 `cost_visible()` 双条件。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, FieldError, ShopTimeZone};
use b2b_modules::{
    AuditLogFilter, AuditLogRecord, IdentityKind, PlatformFacade, SessionView, redact_audit_payload,
};
use chrono::{Duration, NaiveDate};
use serde_json::{Value, json};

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
        let (page, page_size) =
            b2b_core::pagination::normalize_page(request.page, request.page_size);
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
                // 列表默认不返回 before_data/after_data，仅详情返回。
                "items": items.iter().map(|item| audit_log_json(item, false, false)).collect::<Vec<_>>(),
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
        let cost_visible = session.group.cost_visible();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .platform
                .find_audit_log(&mut *tx, id)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(audit_log_json(&record, true, cost_visible))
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

/// 操作日志读面收窄：必须为 Staff 身份且持有 `audit.view`（指定管理组显式授予）。
fn ensure_audit_view(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Staff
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

/// 操作日志行 JSON（契约 `AuditLog`；列表默认省略 before/after，详情按密钥/PII/成本规则脱敏）。
#[must_use]
pub fn audit_log_json(record: &AuditLogRecord, include_payload: bool, cost_visible: bool) -> Value {
    let mut body = json!({
        "id": record.id,
        "actor_user_id": record.actor_user_id,
        "actor_identity": record.actor_identity,
        "action": record.action,
        "object_type": record.object_type,
        "object_id": record.object_id,
        "result": record.result,
        "request_id": record.request_id,
        "created_at": record.created_at,
    });
    if include_payload {
        let projected_after = b2b_modules::settings_audit::project_config_audit_payload(
            &record.action,
            &record.result,
            &record.created_at,
            record.request_id.as_deref(),
            record.after_data.as_ref(),
        );
        if let Some(after_view) = projected_after {
            // 16 闭集配置动作：读侧统一投影为版本化白名单 DTO，解析失败降级 legacy_unparsed，绝不 5xx。
            body["after_data"] = after_view;
            body["before_data"] = match record.before_data.as_ref() {
                None => Value::Null,
                Some(raw_before) => b2b_modules::settings_audit::project_config_audit_payload(
                    &record.action,
                    &record.result,
                    &record.created_at,
                    record.request_id.as_deref(),
                    Some(raw_before),
                )
                .unwrap_or(Value::Null),
            };
        } else {
            body["before_data"] = record.before_data.as_ref().map_or(Value::Null, |value| {
                redact_audit_payload(value, cost_visible)
            });
            body["after_data"] = record.after_data.as_ref().map_or(Value::Null, |value| {
                redact_audit_payload(value, cost_visible)
            });
        }
    }
    body
}

/// 递归掩码敏感字段（键名归一化后匹配 privatekey/apikey/sessionkey/nonce 等；JSON 字符串递归解析）。
#[must_use]
pub fn mask_secrets(value: &Value) -> Value {
    b2b_modules::mask_audit_secrets(value)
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
    use b2b_modules::redact_audit_payload;
    use serde_json::json;

    #[test]
    fn secret_fields_are_masked_recursively() {
        let masked = mask_secrets(&json!({
            "name": "shop",
            "app_secret": "plain-secret",
            "private_key": "pk",
            "api-key": "ak",
            "session_key": "sk",
            "nonce": "n1",
            "nested": {
                "password_hash": "hash",
                "image_keys": ["a", "b"],
                "items": [{"access_token": "t"}]
            }
        }));
        assert_eq!(masked["app_secret"], "***");
        assert_eq!(masked["private_key"], "***");
        assert_eq!(masked["api-key"], "***");
        assert_eq!(masked["session_key"], "***");
        assert_eq!(masked["nonce"], "***");
        assert_eq!(masked["nested"]["password_hash"], "***");
        assert_eq!(masked["nested"]["image_keys"], json!(["a", "b"]));
        assert_eq!(masked["nested"]["items"][0]["access_token"], "***");
        assert_eq!(masked["name"], "shop");
    }

    #[test]
    fn json_string_is_parsed_recursively_and_pii_is_masked() {
        let masked = mask_secrets(&json!({
            "payload": "{\"api_key\":\"k\",\"phone\":\"13800138000\"}",
            "phone": "13912345678",
            "payment_account": "6222020200001234567"
        }));
        assert_eq!(masked["payload"]["api_key"], "***");
        assert_eq!(masked["payload"]["phone"], "138****8000");
        assert_eq!(masked["phone"], "139****5678");
        assert_eq!(masked["payment_account"], "****4567");
    }

    #[test]
    fn cost_fields_are_nulled_unless_cost_visible() {
        let payload = json!({
            "unit_cost_cent": 120,
            "gross_profit": 30,
            "amount_cent": 500,
            "price_diff_cent": 300,
            "restock_value": "78.00000000"
        });
        let hidden = redact_audit_payload(&payload, false);
        assert!(hidden["unit_cost_cent"].is_null());
        assert!(hidden["gross_profit"].is_null());
        assert_eq!(hidden["amount_cent"], 500);
        assert!(hidden["price_diff_cent"].is_null());
        assert!(hidden["restock_value"].is_null());
        let visible = redact_audit_payload(&payload, true);
        assert_eq!(visible["unit_cost_cent"], 120);
    }
}
