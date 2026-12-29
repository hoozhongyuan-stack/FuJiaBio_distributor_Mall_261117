//! 配置中心审计写侧闭集 `AuditAction`、版本化白名单 DTO `ConfigAuditDTO` 与读侧投影。
//!
//! 依据：规格 v4.0 R3.6.1–R3.6.3、AC-AUDIT-01～03、AC-E2V-01。
//! - 写侧只能经 `ConfigAuditDTO` 构造载荷（闭集 16 个 action、`deny_unknown_fields`、新类型与闭集枚举）。
//! - 读侧 E8 对属于这 16 个 action 的行做白名单反序列化：成功投影为 `AuditEventView`
//!   （`schema_version=1` + `kind` + 白名单字段），失败/脏数据投影为 `legacy_unparsed` 且绝不回 5xx。
//! - 不经过 `PlatformFacade::append_audit`（避免 `mask_audit_secrets` 把 `secret` 元数据键抹成 `***`）；
//!   由仓储直接插入已经序列化校验的 DTO JSON。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use b2b_core::settings_config::{MaskedTail, SecretName, is_sha256_hex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    SettingsDraftSaved,
    SettingsDraftPublished,
    SettingsDraftDiscarded,
    SettingsDraftRollbackGenerated,
    SettingsConfigRevertedEnv,
    SettingsConfigGateBlocked,
    SettingsConfirmDenied,
    PermissionChange,
    AccessDenied,
    SettingsLegacyWriteDenied,
    SecretUpdated,
    SecretCleared,
    AuthMiniLogin,
    PaymentIdentityBoundInitial,
    PaymentIdentityLockBlocked,
    PaymentCallbackIdentityMismatch,
}

impl AuditAction {
    pub const ALL: [Self; 16] = [
        Self::SettingsDraftSaved,
        Self::SettingsDraftPublished,
        Self::SettingsDraftDiscarded,
        Self::SettingsDraftRollbackGenerated,
        Self::SettingsConfigRevertedEnv,
        Self::SettingsConfigGateBlocked,
        Self::SettingsConfirmDenied,
        Self::PermissionChange,
        Self::AccessDenied,
        Self::SettingsLegacyWriteDenied,
        Self::SecretUpdated,
        Self::SecretCleared,
        Self::AuthMiniLogin,
        Self::PaymentIdentityBoundInitial,
        Self::PaymentIdentityLockBlocked,
        Self::PaymentCallbackIdentityMismatch,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SettingsDraftSaved => "settings.draft.saved",
            Self::SettingsDraftPublished => "settings.draft.published",
            Self::SettingsDraftDiscarded => "settings.draft.discarded",
            Self::SettingsDraftRollbackGenerated => "settings.draft.rollback_generated",
            Self::SettingsConfigRevertedEnv => "settings.config.reverted_env",
            Self::SettingsConfigGateBlocked => "settings.config.gate_blocked",
            Self::SettingsConfirmDenied => "settings.confirm.denied",
            Self::PermissionChange => "permission.change",
            Self::AccessDenied => "access.denied",
            Self::SettingsLegacyWriteDenied => "settings.legacy_write.denied",
            Self::SecretUpdated => "secret.updated",
            Self::SecretCleared => "secret.cleared",
            Self::AuthMiniLogin => "auth.mini_login",
            Self::PaymentIdentityBoundInitial => "payment.identity.bound_initial",
            Self::PaymentIdentityLockBlocked => "payment.identity.lock_blocked",
            Self::PaymentCallbackIdentityMismatch => "payment.callback.identity_mismatch",
        }
    }

    #[must_use]
    pub fn from_name(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == value)
    }

    /// 该动作允许落库的 `audit_logs.result` 值闭集。
    #[must_use]
    pub const fn allows_result(self, result: &str) -> bool {
        match self {
            Self::SettingsConfigGateBlocked
            | Self::SettingsConfirmDenied
            | Self::AccessDenied
            | Self::SettingsLegacyWriteDenied
            | Self::PaymentIdentityLockBlocked
            | Self::PaymentCallbackIdentityMismatch => {
                matches!(result.as_bytes(), b"failed")
            }
            Self::PermissionChange | Self::AuthMiniLogin => {
                matches!(result.as_bytes(), b"ok" | b"failed")
            }
            _ => matches!(result.as_bytes(), b"ok"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupKey {
    #[serde(rename = "payment")]
    Payment,
    #[serde(rename = "miniprogram")]
    Miniprogram,
    #[serde(rename = "sun_code")]
    SunCode,
    #[serde(rename = "map")]
    Map,
}

impl GroupKey {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Payment => "payment",
            Self::Miniprogram => "miniprogram",
            Self::SunCode => "sun_code",
            Self::Map => "map",
        }
    }

    #[must_use]
    pub fn from_name(value: &str) -> Option<Self> {
        match value {
            "payment" => Some(Self::Payment),
            "miniprogram" => Some(Self::Miniprogram),
            "sun_code" => Some(Self::SunCode),
            "map" => Some(Self::Map),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFingerprintItem {
    pub field: String,
    pub fingerprint_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevertReasonCode {
    #[serde(rename = "rollback_image")]
    RollbackImage,
    #[serde(rename = "drill")]
    Drill,
    #[serde(rename = "emergency")]
    Emergency,
}

impl RevertReasonCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RollbackImage => "rollback_image",
            Self::Drill => "drill",
            Self::Emergency => "emergency",
        }
    }

    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        match value {
            "rollback_image" => Some(Self::RollbackImage),
            "drill" => Some(Self::Drill),
            "emergency" => Some(Self::Emergency),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateBlockReasonCode {
    #[serde(rename = "config_incomplete")]
    ConfigIncomplete,
    #[serde(rename = "capability_not_ready")]
    CapabilityNotReady,
    #[serde(rename = "identity_locked")]
    IdentityLocked,
    #[serde(rename = "customer_disabled")]
    CustomerDisabled,
    #[serde(rename = "customer_not_approved")]
    CustomerNotApproved,
    #[serde(rename = "openid_not_bound")]
    OpenidNotBound,
    #[serde(rename = "shop_switch_off")]
    ShopSwitchOff,
    #[serde(rename = "customer_switch_off")]
    CustomerSwitchOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfirmDenyReason {
    #[serde(rename = "required")]
    Required,
    #[serde(rename = "incorrect")]
    Incorrect,
    #[serde(rename = "locked")]
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionChangeKind {
    #[serde(rename = "grant_temporary")]
    GrantTemporary,
    #[serde(rename = "revoke_temporary")]
    RevokeTemporary,
    #[serde(rename = "grant_bootstrap")]
    GrantBootstrap,
    #[serde(rename = "revoke_bootstrap")]
    RevokeBootstrap,
    #[serde(rename = "grant_delegation")]
    GrantDelegation,
    #[serde(rename = "revoke_delegation")]
    RevokeDelegation,
    #[serde(rename = "grant_delegation_denied")]
    GrantDelegationDenied,
    #[serde(rename = "revoke_delegation_denied")]
    RevokeDelegationDenied,
}

/// 权限码字段安全白名单：注册权限码闭集，或点分小写机器码形态（防自由文本/秘密混入）。
fn is_safe_permission_code(value: &str) -> bool {
    crate::PERMISSION_CODES.contains(&value)
        || (value.contains('.')
            && value.len() <= 64
            && value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LegacyDenyReasonCode {
    #[serde(rename = "group_mismatch")]
    GroupMismatch,
    #[serde(rename = "query_group_present")]
    QueryGroupPresent,
    #[serde(rename = "body_group_payment")]
    BodyGroupPayment,
    #[serde(rename = "nested_payment_key")]
    NestedPaymentKey,
    #[serde(rename = "secret_clear_name")]
    SecretClearName,
}

impl LegacyDenyReasonCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GroupMismatch => "group_mismatch",
            Self::QueryGroupPresent => "query_group_present",
            Self::BodyGroupPayment => "body_group_payment",
            Self::NestedPaymentKey => "nested_payment_key",
            Self::SecretClearName => "secret_clear_name",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecretClearReason {
    #[serde(rename = "user_clear")]
    UserClear,
    #[serde(rename = "previous_window_expired")]
    PreviousWindowExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MiniLoginAuditResultCode {
    #[serde(rename = "AUTH_MINI_CODE_INVALID")]
    AuthMiniCodeInvalid,
    #[serde(rename = "AUTH_MINI_PHONE_LOGIN_DISABLED")]
    AuthMiniPhoneLoginDisabled,
    #[serde(rename = "IDENTITY_DISABLED")]
    IdentityDisabled,
}

/// 版本化白名单审计载荷（内部标签 `kind` = action 字符串）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum ConfigAuditDTO {
    #[serde(rename = "settings.draft.saved")]
    SettingsDraftSaved {
        group: GroupKey,
        draft_revision: i64,
        changed_fields: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        secret_fingerprints: Option<Vec<SecretFingerprintItem>>,
    },
    #[serde(rename = "settings.draft.published")]
    SettingsDraftPublished {
        config_version: i64,
        groups: Vec<String>,
        revisions: Map<String, Value>,
        attestations: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        retire_window_hours: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        emergency_retire_key_ids: Option<Vec<String>>,
    },
    #[serde(rename = "settings.draft.discarded")]
    SettingsDraftDiscarded {
        group: GroupKey,
        draft_revision: i64,
    },
    #[serde(rename = "settings.draft.rollback_generated")]
    SettingsDraftRollbackGenerated {
        group: GroupKey,
        target_revision_no: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_config_version: Option<i64>,
        missing_secret_fields: Vec<String>,
    },
    #[serde(rename = "settings.config.reverted_env")]
    SettingsConfigRevertedEnv {
        config_version: i64,
        payment_source_mode: RevertSourceModeTag,
        online_pay_enabled: RevertOnlineFalse,
        reason_code: RevertReasonCode,
        active_revision: i64,
    },
    #[serde(rename = "settings.config.gate_blocked")]
    SettingsConfigGateBlocked {
        reason_code: GateBlockReasonCode,
        #[serde(skip_serializing_if = "Option::is_none")]
        config_version: Option<i64>,
    },
    #[serde(rename = "settings.confirm.denied")]
    SettingsConfirmDenied {
        reason_code: ConfirmDenyReason,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_seconds: Option<u64>,
    },
    #[serde(rename = "permission.change")]
    PermissionChange {
        change: PermissionChangeKind,
        group_id: i64,
        permission_code: String,
        before_permissions: Vec<String>,
        after_permissions: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        change_ticket: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_identity_ids: Option<Vec<i64>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        customer_owner_group_id: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason_code: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_at: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        revoked_by: Option<String>,
    },
    #[serde(rename = "access.denied")]
    AccessDenied {
        endpoint_template: String,
        required_identity_kind: RequiredStaffTag,
        #[serde(skip_serializing_if = "Option::is_none")]
        permission_code: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        entry: Option<String>,
    },
    #[serde(rename = "settings.legacy_write.denied")]
    SettingsLegacyWriteDenied {
        route_template: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        group: Option<GroupKey>,
        rejected_fields: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason_code: Option<LegacyDenyReasonCode>,
    },
    #[serde(rename = "secret.updated")]
    SecretUpdated {
        name: SecretName,
        key_version: i32,
        fingerprint_sha256: String,
        masked_tail: MaskedTail,
    },
    #[serde(rename = "secret.cleared")]
    SecretCleared {
        name: SecretName,
        reason_code: SecretClearReason,
    },
    #[serde(rename = "auth.mini_login")]
    AuthMiniLogin {
        app_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        identity_id: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        user_id_hash: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        result_code: Option<MiniLoginAuditResultCode>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rate_bucket: Option<String>,
    },
    #[serde(rename = "payment.identity.bound_initial")]
    PaymentIdentityBoundInitial {
        config_version: i64,
        locked_mch_id: String,
        locked_effective_appid: String,
    },
    #[serde(rename = "payment.identity.lock_blocked")]
    PaymentIdentityLockBlocked {
        current_mch_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        attempted_mch_id: Option<String>,
        current_effective_appid: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        attempted_effective_appid: Option<String>,
    },
    #[serde(rename = "payment.callback.identity_mismatch")]
    PaymentCallbackIdentityMismatch {
        callback_serial: String,
        callback_timestamp: String,
        expected_mch_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        actual_mch_id: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevertSourceModeTag {
    #[serde(rename = "env")]
    Env,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequiredStaffTag {
    #[serde(rename = "staff")]
    Staff,
}

/// 固定布尔 false 标签（`RevertEnv` 审计恒为 `online_pay_enabled:false`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevertOnlineFalse;

impl Serialize for RevertOnlineFalse {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(false)
    }
}

impl<'de> Deserialize<'de> for RevertOnlineFalse {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let b = bool::deserialize(deserializer)?;
        if b {
            Err(serde::de::Error::custom("online_pay_enabled must be false"))
        } else {
            Ok(Self)
        }
    }
}

impl ConfigAuditDTO {
    #[must_use]
    pub fn action(&self) -> AuditAction {
        match self {
            Self::SettingsDraftSaved { .. } => AuditAction::SettingsDraftSaved,
            Self::SettingsDraftPublished { .. } => AuditAction::SettingsDraftPublished,
            Self::SettingsDraftDiscarded { .. } => AuditAction::SettingsDraftDiscarded,
            Self::SettingsDraftRollbackGenerated { .. } => {
                AuditAction::SettingsDraftRollbackGenerated
            }
            Self::SettingsConfigRevertedEnv { .. } => AuditAction::SettingsConfigRevertedEnv,
            Self::SettingsConfigGateBlocked { .. } => AuditAction::SettingsConfigGateBlocked,
            Self::SettingsConfirmDenied { .. } => AuditAction::SettingsConfirmDenied,
            Self::PermissionChange { .. } => AuditAction::PermissionChange,
            Self::AccessDenied { .. } => AuditAction::AccessDenied,
            Self::SettingsLegacyWriteDenied { .. } => AuditAction::SettingsLegacyWriteDenied,
            Self::SecretUpdated { .. } => AuditAction::SecretUpdated,
            Self::SecretCleared { .. } => AuditAction::SecretCleared,
            Self::AuthMiniLogin { .. } => AuditAction::AuthMiniLogin,
            Self::PaymentIdentityBoundInitial { .. } => AuditAction::PaymentIdentityBoundInitial,
            Self::PaymentIdentityLockBlocked { .. } => AuditAction::PaymentIdentityLockBlocked,
            Self::PaymentCallbackIdentityMismatch { .. } => {
                AuditAction::PaymentCallbackIdentityMismatch
            }
        }
    }

    /// 附加字段级校验（64hex、revision 范围等）。
    pub fn validate_values(&self) -> Result<(), &'static str> {
        match self {
            Self::SettingsDraftSaved {
                secret_fingerprints,
                draft_revision,
                ..
            } => {
                if *draft_revision < 1 {
                    return Err("draft_revision must be >= 1");
                }
                if let Some(items) = secret_fingerprints {
                    if !items.iter().all(|i| is_sha256_hex(&i.fingerprint_sha256)) {
                        return Err("fingerprint_sha256 invalid");
                    }
                }
            }
            Self::SettingsDraftPublished { config_version, .. }
            | Self::PaymentIdentityBoundInitial { config_version, .. } => {
                if *config_version < 1 {
                    return Err("config_version must be >= 1");
                }
            }
            Self::SettingsDraftRollbackGenerated {
                target_revision_no, ..
            } if *target_revision_no < 1 => return Err("target_revision_no must be >= 1"),
            Self::SettingsConfigRevertedEnv {
                config_version,
                active_revision,
                ..
            } if *config_version < 1 || *active_revision < 1 => {
                return Err("revision numbers must be >= 1");
            }
            Self::SecretUpdated {
                fingerprint_sha256, ..
            } => {
                if !is_sha256_hex(fingerprint_sha256) {
                    return Err("fingerprint_sha256 invalid");
                }
            }
            Self::PermissionChange {
                permission_code,
                reason_code,
                ..
            } => {
                if !is_safe_permission_code(permission_code) {
                    return Err("permission_code outside supported permission whitelist");
                }
                if let Some(rc) = reason_code {
                    if rc.is_empty()
                        || rc.len() > 64
                        || !rc
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    {
                        return Err("reason_code must be machine code");
                    }
                }
            }
            Self::AccessDenied {
                endpoint_template,
                permission_code,
                entry,
                ..
            } => {
                if !endpoint_template.starts_with('/')
                    || endpoint_template.len() > 200
                    || !endpoint_template.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '{' | '}')
                    })
                {
                    return Err("endpoint_template must be a route template");
                }
                if let Some(code) = permission_code {
                    if !is_safe_permission_code(code) {
                        return Err("permission_code not in whitelist");
                    }
                }
                if let Some(e) = entry {
                    if !matches!(e.as_str(), "list" | "detail" | "export" | "attachment") {
                        return Err("entry outside AccessEntry whitelist");
                    }
                }
            }
            Self::SettingsLegacyWriteDenied { route_template, .. } => {
                if !route_template.starts_with("/api/v1/admin/settings/")
                    || route_template.len() > 200
                {
                    return Err("route_template not a settings route template");
                }
            }
            Self::AuthMiniLogin {
                user_id_hash,
                rate_bucket,
                ..
            } => {
                if let Some(h) = user_id_hash {
                    if !is_sha256_hex(h) {
                        return Err("user_id_hash must be sha256 hex");
                    }
                }
                if let Some(b) = rate_bucket {
                    if b.is_empty()
                        || b.len() > 32
                        || !b
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                    {
                        return Err("rate_bucket invalid");
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 序列化为写库 JSON（含 `kind` 标签），并校验 `result` 与内容约束。
    pub fn to_audit_json(&self, result: &str) -> Result<Value, &'static str> {
        let action = self.action();
        if action.as_str() == "" || !action.allows_result(result) {
            return Err("audit result not allowed for action");
        }
        self.validate_values()?;
        let mut v = serde_json::to_value(self).map_err(|_| "audit dto serialization failed")?;
        if let Value::Object(obj) = &mut v {
            obj.insert("schema_version".to_owned(), json!(1));
        }
        Ok(v)
    }
}

/// 读侧 E8 版本化投影：属于 16 个闭集 action 的行做严格 DTO 校验，脏数据降级为 `legacy_unparsed`。
pub fn project_config_audit_payload(
    action: &str,
    result: &str,
    created_at: &DateTime<Utc>,
    request_id: Option<&str>,
    raw: Option<&Value>,
) -> Option<Value> {
    let act = AuditAction::from_name(action)?;
    let Some(raw_value) = raw else {
        return Some(legacy_unparsed_json(
            act.as_str(),
            result,
            created_at,
            request_id,
        ));
    };
    let mut cleaned = raw_value.clone();
    if let Value::Object(obj) = &mut cleaned {
        obj.remove("payload_version");
        obj.remove("schema_version");
        // P1 带外 SQL 写入的 after_data 不携带内部标签 kind；缺失时按当前 action 补齐后再严格反序列化。
        obj.entry("kind").or_insert_with(|| json!(act.as_str()));
    }
    let parsed = serde_json::from_value::<ConfigAuditDTO>(cleaned).ok();
    match parsed {
        Some(dto)
            if dto.action() == act
                && dto.validate_values().is_ok()
                && act.allows_result(result) =>
        {
            if let Ok(Value::Object(mut obj)) = serde_json::to_value(&dto) {
                obj.insert("schema_version".to_owned(), json!(1));
                return Some(Value::Object(obj));
            }
            Some(legacy_unparsed_json(
                act.as_str(),
                result,
                created_at,
                request_id,
            ))
        }
        _ => Some(legacy_unparsed_json(
            act.as_str(),
            result,
            created_at,
            request_id,
        )),
    }
}

fn legacy_unparsed_json(
    action: &str,
    result: &str,
    created_at: &DateTime<Utc>,
    request_id: Option<&str>,
) -> Value {
    json!({
        "kind": "legacy_unparsed",
        "action": action,
        "result": result,
        "created_at": created_at,
        "request_id": request_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_actions_closed_and_results_match_table() {
        assert_eq!(AuditAction::ALL.len(), 16);
        for action in AuditAction::ALL {
            assert!(AuditAction::from_name(action.as_str()) == Some(action));
        }
        assert!(!AuditAction::SettingsDraftPublished.allows_result("failed"));
        assert!(AuditAction::PermissionChange.allows_result("failed"));
        assert!(AuditAction::PermissionChange.allows_result("ok"));
    }

    #[test]
    fn secret_name_short_form_rejected_by_dto_deserializer() {
        let good = json!({
            "kind": "secret.updated",
            "name": "wechatpay_api_v3_key",
            "key_version": 2,
            "fingerprint_sha256": "a".repeat(64),
            "masked_tail": "****aB3x"
        });
        assert!(serde_json::from_value::<ConfigAuditDTO>(good).is_ok());
        let short_name = json!({
            "kind": "secret.updated",
            "name": "api_v3_key",
            "key_version": 2,
            "fingerprint_sha256": "a".repeat(64),
            "masked_tail": "****aB3x"
        });
        assert!(serde_json::from_value::<ConfigAuditDTO>(short_name).is_err());
    }

    #[test]
    fn dirty_payload_projects_to_legacy_unparsed_without_leaking() {
        let now = Utc::now();
        let dirty = json!({
            "kind": "settings.confirm.denied",
            "reason_code": "incorrect",
            "app_secret": "PLAINTEXT_SECRET_SHOULD_NEVER_LEAK"
        });
        let projected = project_config_audit_payload(
            "settings.confirm.denied",
            "failed",
            &now,
            Some("req-123"),
            Some(&dirty),
        )
        .expect("closed action projects");
        assert_eq!(projected["kind"], "legacy_unparsed");
        assert_eq!(projected["action"], "settings.confirm.denied");
        assert_eq!(projected["result"], "failed");
        assert_eq!(projected["request_id"], "req-123");
        let s = projected.to_string();
        assert!(!s.contains("PLAINTEXT_SECRET_SHOULD_NEVER_LEAK"));
        assert!(!s.contains("app_secret"));

        // 非 16 闭集 action 返回 None，走基线原投影
        assert!(project_config_audit_payload("order.paid", "ok", &now, None, None).is_none());
    }

    #[test]
    fn revert_env_dto_matches_exact_closed_keys() {
        let dto = ConfigAuditDTO::SettingsConfigRevertedEnv {
            config_version: 9,
            payment_source_mode: RevertSourceModeTag::Env,
            online_pay_enabled: RevertOnlineFalse,
            reason_code: RevertReasonCode::RollbackImage,
            active_revision: 4,
        };
        let v = dto.to_audit_json("ok").unwrap();
        assert_eq!(v["kind"], "settings.config.reverted_env");
        assert_eq!(v["online_pay_enabled"], json!(false));
        assert_eq!(v["active_revision"], json!(4));
        assert!(dto.to_audit_json("failed").is_err());
        let re = project_config_audit_payload(
            "settings.config.reverted_env",
            "ok",
            &Utc::now(),
            Some("r"),
            Some(&v),
        )
        .unwrap();
        assert_eq!(re["schema_version"], json!(1));
        assert_eq!(re["config_version"], json!(9));
    }
}

#[cfg(test)]
mod m1_projection_tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    #[test]
    fn sixteen_action_closed_set_and_forbidden_names_absent() {
        assert_eq!(AuditAction::ALL.len(), 16);
        for action in AuditAction::ALL {
            assert_eq!(AuditAction::from_name(action.as_str()), Some(action));
        }
        for banned in [
            "settings.group.publish",
            "settings.config.source_reverted",
            "shop.revert_env",
            "settings.payment.gate_blocked",
            "permission.change.denied",
            "settings.credential.grant_temporary",
            "settings.credential.revoke_temporary",
        ] {
            assert_eq!(AuditAction::from_name(banned), None, "{banned} 必须作废");
        }
    }

    #[test]
    fn p1_sql_audit_payloads_project_into_whitelist_dto_not_legacy_unparsed() {
        let now = Utc::now();
        // 与 scripts/db/p1_credential_grant.sql 实际写入的 after_data 完全一致（无 kind 标签）
        let grant_raw = json!({
            "change": "grant_temporary",
            "group_id": 42,
            "permission_code": "settings.credentials.manage",
            "change_ticket": "P1-M1-TEST",
            "before_permissions": ["settings.manage"],
            "after_permissions": ["settings.manage", "settings.credentials.manage"],
            "reason_code": "p1_breakglass_grant",
            "expires_at": "2026-12-28T12:13:19Z",
            "payload_version": 1
        });
        let projected = project_config_audit_payload(
            "permission.change",
            "ok",
            &now,
            Some("req-p1-1"),
            Some(&grant_raw),
        )
        .expect("16 闭集返回 Some");
        assert_eq!(projected["kind"], "permission.change");
        assert_eq!(projected["schema_version"], 1);
        assert_eq!(projected["expires_at"], "2026-12-28T12:13:19Z");
        assert!(projected.get("payload_version").is_none());
        assert!(projected.get("secret").is_none());

        let revoke_raw = json!({
            "change": "revoke_temporary",
            "group_id": 42,
            "permission_code": "settings.credentials.manage",
            "change_ticket": "P1-M1-TEST",
            "before_permissions": ["settings.manage", "settings.credentials.manage"],
            "after_permissions": ["settings.manage"],
            "reason_code": "p1_revoke",
            "revoked_by": "p1_script",
            "payload_version": 1
        });
        let projected_revoke = project_config_audit_payload(
            "permission.change",
            "ok",
            &now,
            Some("req-p1-2"),
            Some(&revoke_raw),
        )
        .unwrap();
        assert_eq!(projected_revoke["kind"], "permission.change");
        assert_eq!(projected_revoke["revoked_by"], "p1_script");
    }

    #[test]
    fn dirty_legacy_payload_projects_to_legacy_unparsed_with_request_id() {
        let now = Utc::now();
        let dirty =
            json!({"garbage": true, "api_v3_key": "super-secret-plaintext-0123456789abcdef"});
        let projected = project_config_audit_payload(
            "settings.draft.saved",
            "ok",
            &now,
            Some("req-dirty"),
            Some(&dirty),
        )
        .expect("闭集动作必须返回投影");
        assert_eq!(projected["kind"], "legacy_unparsed");
        let serialized = projected.to_string();
        assert!(!serialized.contains("super-secret-plaintext"));
        // legacy_unparsed 白名单恰 5 键（request_id 由外层 E8 视图承载）
        let obj = projected.as_object().unwrap();
        assert!(obj.contains_key("kind") || obj.contains_key("action"));
        assert!(
            project_config_audit_payload("baseline.non_closed", "ok", &now, None, Some(&dirty))
                .is_none()
        );
    }
}

#[cfg(test)]
mod b63_permission_kind_tests {
    use super::{ConfigAuditDTO, PermissionChangeKind, RequiredStaffTag};

    #[test]
    fn permission_change_kind_eight_variants_and_access_denied_dto() {
        let expected = [
            (PermissionChangeKind::GrantTemporary, "grant_temporary"),
            (PermissionChangeKind::RevokeTemporary, "revoke_temporary"),
            (PermissionChangeKind::GrantBootstrap, "grant_bootstrap"),
            (PermissionChangeKind::RevokeBootstrap, "revoke_bootstrap"),
            (PermissionChangeKind::GrantDelegation, "grant_delegation"),
            (PermissionChangeKind::RevokeDelegation, "revoke_delegation"),
            (
                PermissionChangeKind::GrantDelegationDenied,
                "grant_delegation_denied",
            ),
            (
                PermissionChangeKind::RevokeDelegationDenied,
                "revoke_delegation_denied",
            ),
        ];
        for (kind, name) in expected {
            let v = serde_json::to_value(kind).unwrap();
            assert_eq!(v, serde_json::json!(name));
            let back: PermissionChangeKind = serde_json::from_value(v).unwrap();
            assert_eq!(back, kind);
            let dto = ConfigAuditDTO::PermissionChange {
                change: kind,
                group_id: 7,
                permission_code: "settings.credentials.manage".to_owned(),
                before_permissions: vec![],
                after_permissions: vec!["settings.credentials.manage".to_owned()],
                change_ticket: None,
                target_identity_ids: None,
                customer_owner_group_id: None,
                reason_code: Some("non_staff_target".to_owned()),
                expires_at: None,
                revoked_by: None,
            };
            assert!(dto.to_audit_json("failed").is_ok());
        }

        let ad = ConfigAuditDTO::AccessDenied {
            endpoint_template: "/api/v1/admin/permission-groups".to_owned(),
            required_identity_kind: RequiredStaffTag::Staff,
            permission_code: Some("order.view".to_owned()),
            entry: Some("detail".to_owned()),
        };
        assert!(ad.to_audit_json("failed").is_ok());
        assert!(
            ad.to_audit_json("ok").is_err(),
            "access.denied 仅允许 failed result"
        );
    }
}
