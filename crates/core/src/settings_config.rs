//! 配置中心共享领域类型、AAD 闭集、canonical URL、指纹/摘要与运行时快照（规格 v4.0）。
//!
//! 本模块不含 SQL / 网络 IO；所有时间敏感判断通过调用方传入 `clock.now()` 结果求值。

use std::fmt;
use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroizing;

use crate::error::{AppError, FieldError};

// =============================================================================
// 1. 常量闭集与 AAD（R3.1.3 / R3.1.2 / R2.1）
// =============================================================================

/// `app_secrets` 允许出现的恰 6 个 active 名称（与 0031 `app_secrets_name_check` 同闭集）。
pub const ACTIVE_SECRET_NAMES: [&str; 6] = [
    "miniprogram_app_secret",
    "amap_key",
    "amap_security_code",
    "wechatpay_api_v3_key",
    "wechatpay_api_v3_key_previous",
    "wechatpay_mch_private_key",
];

pub const ACTIVE_AAD_MINIPROGRAM_APP_SECRET: &[u8] = b"miniprogram_app_secret";
pub const ACTIVE_AAD_AMAP_KEY: &[u8] = b"amap_key";
pub const ACTIVE_AAD_AMAP_SECURITY_CODE: &[u8] = b"amap_security_code";
pub const ACTIVE_AAD_WECHATPAY_API_V3_KEY: &[u8] = b"wechatpay_api_v3_key";
pub const ACTIVE_AAD_WECHATPAY_API_V3_KEY_PREVIOUS: &[u8] = b"wechatpay_api_v3_key_previous";
pub const ACTIVE_AAD_WECHATPAY_MCH_PRIVATE_KEY: &[u8] = b"wechatpay_mch_private_key";

pub const DRAFT_AAD_PAYMENT_API_V3_KEY: &[u8] = b"draft:payment:api_v3_key";
pub const DRAFT_AAD_PAYMENT_MCH_PRIVATE_KEY: &[u8] = b"draft:payment:mch_private_key";
pub const DRAFT_AAD_MINIPROGRAM_APP_SECRET: &[u8] = b"draft:miniprogram:app_secret";
pub const DRAFT_AAD_MAP_AMAP_KEY: &[u8] = b"draft:map:amap_key";
pub const DRAFT_AAD_MAP_AMAP_SECURITY_CODE: &[u8] = b"draft:map:amap_security_code";

/// 当前草稿可写的 5 个秘密短名闭集（`app_secret_drafts.field`）。
pub const DRAFT_SECRET_SHORT_FIELDS: [&str; 5] = [
    "api_v3_key",
    "mch_private_key",
    "app_secret",
    "amap_key",
    "amap_security_code",
];

/// 草稿秘密 AAD 常量闭集查询：仅 5 个 `(group, field)` 组合，禁止动态拼接。
pub fn draft_aad(group: &str, field: &str) -> Option<&'static [u8]> {
    match (group, field) {
        ("payment", "api_v3_key") => Some(DRAFT_AAD_PAYMENT_API_V3_KEY),
        ("payment", "mch_private_key") => Some(DRAFT_AAD_PAYMENT_MCH_PRIVATE_KEY),
        ("miniprogram", "app_secret") => Some(DRAFT_AAD_MINIPROGRAM_APP_SECRET),
        ("map", "amap_key") => Some(DRAFT_AAD_MAP_AMAP_KEY),
        ("map", "amap_security_code") => Some(DRAFT_AAD_MAP_AMAP_SECURITY_CODE),
        _ => None,
    }
}

/// active 秘密 AAD（等于 active name 字面量本身，闭集 6 名）。
pub fn active_aad(active_name: &str) -> Option<&'static [u8]> {
    match active_name {
        "miniprogram_app_secret" => Some(ACTIVE_AAD_MINIPROGRAM_APP_SECRET),
        "amap_key" => Some(ACTIVE_AAD_AMAP_KEY),
        "amap_security_code" => Some(ACTIVE_AAD_AMAP_SECURITY_CODE),
        "wechatpay_api_v3_key" => Some(ACTIVE_AAD_WECHATPAY_API_V3_KEY),
        "wechatpay_api_v3_key_previous" => Some(ACTIVE_AAD_WECHATPAY_API_V3_KEY_PREVIOUS),
        "wechatpay_mch_private_key" => Some(ACTIVE_AAD_WECHATPAY_MCH_PRIVATE_KEY),
        _ => None,
    }
}

/// `(draft_group, draft_short_field) -> active_name` 闭集映射（仅 5 个可写草稿秘密）。
pub fn draft_secret_active_name(group: &str, field: &str) -> Option<&'static str> {
    match (group, field) {
        ("payment", "api_v3_key") => Some("wechatpay_api_v3_key"),
        ("payment", "mch_private_key") => Some("wechatpay_mch_private_key"),
        ("miniprogram", "app_secret") => Some("miniprogram_app_secret"),
        ("map", "amap_key") => Some("amap_key"),
        ("map", "amap_security_code") => Some("amap_security_code"),
        _ => None,
    }
}

/// `active_name -> draft_short_field` 逆映射（不含服务端托管的 previous）。
pub fn active_secret_draft_short(active_name: &str) -> Option<&'static str> {
    match active_name {
        "wechatpay_api_v3_key" => Some("api_v3_key"),
        "wechatpay_mch_private_key" => Some("mch_private_key"),
        "miniprogram_app_secret" => Some("app_secret"),
        "amap_key" => Some("amap_key"),
        "amap_security_code" => Some("amap_security_code"),
        _ => None,
    }
}

/// 组对应的秘密短名闭集。
pub fn group_secret_short_fields(group: &str) -> &'static [&'static str] {
    match group {
        "payment" => &["api_v3_key", "mch_private_key"],
        "miniprogram" => &["app_secret"],
        "map" => &["amap_key", "amap_security_code"],
        _ => &[],
    }
}

/// 组对应的 `clears` 允许项闭集。
pub fn group_clear_allowlist(group: &str) -> &'static [&'static str] {
    match group {
        "payment" => &["api_v3_key_clear", "mch_private_key_clear"],
        "miniprogram" => &["app_secret_clear"],
        "map" => &["amap_key_clear", "amap_security_code_clear"],
        _ => &[],
    }
}

/// 秘密短名对应的 clear 标志闭集。
pub fn clear_flag_for_short(field: &str) -> Option<&'static str> {
    match field {
        "api_v3_key" => Some("api_v3_key_clear"),
        "mch_private_key" => Some("mch_private_key_clear"),
        "app_secret" => Some("app_secret_clear"),
        "amap_key" => Some("amap_key_clear"),
        "amap_security_code" => Some("amap_security_code_clear"),
        _ => None,
    }
}

/// 从 clear 标志反查秘密短名（闭集 5 项）。
pub fn clear_short_name(clear: &str) -> Option<&'static str> {
    match clear {
        "api_v3_key_clear" => Some("api_v3_key"),
        "mch_private_key_clear" => Some("mch_private_key"),
        "app_secret_clear" => Some("app_secret"),
        "amap_key_clear" => Some("amap_key"),
        "amap_security_code_clear" => Some("amap_security_code"),
        _ => None,
    }
}

/// 组 `values` 非密键白名单闭集。
pub fn group_value_allowlist(group: &str) -> &'static [&'static str] {
    match group {
        "payment" => &[
            "wechat_mch_id",
            "wechat_pay_app_id",
            "wechat_mch_serial_no",
            "notify_url",
            "refund_notify_url",
            "online_pay_enabled",
            "platform_keys",
        ],
        "miniprogram" => &["miniprogram_app_id"],
        "map" => &[],
        "sun_code" => &["sun_code_width", "line_color", "is_hyaline", "env_version"],
        _ => &[],
    }
}

/// 四组闭集。
pub const SETTINGS_GROUPS: [&str; 4] = ["payment", "miniprogram", "sun_code", "map"];

/// `attestations` 5 个合法键闭集（排序存储）。
pub const ATTESTATION_KEYS: [&str; 5] = [
    "appid_namespace_warning_confirmed",
    "appsecret_corotation_confirmed",
    "external_checklist_confirmed",
    "merchant_identity_initial_bind_confirmed",
    "trial_warning_confirmed",
];

pub const ORDER_CALLBACK_PATH: &str = "/api/v1/callbacks/wechatpay/order";
pub const REFUND_CALLBACK_PATH: &str = "/api/v1/callbacks/wechatpay/refund";
pub const CALLBACK_TIME_WINDOW_SECS: i64 = 300;
pub const IDEMPOTENCY_TTL_SECONDS: i64 = 86_400;
pub const RETIRED_AFTER_FAR_FUTURE_UTC: &str = "9999-12-31T23:59:59Z";
pub const SUN_CODE_TTL_SECONDS: i64 = 2_592_000;

// =============================================================================
// 2. 新类型：SourceMode / SecretName / MaskedTail
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceMode {
    Env,
    Db,
}

impl SourceMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Env => "env",
            Self::Db => "db",
        }
    }

    #[must_use]
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "env" => Some(Self::Env),
            "db" => Some(Self::Db),
            _ => None,
        }
    }
}

impl Serialize for SourceMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SourceMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_db(&s).ok_or_else(|| serde::de::Error::custom("invalid source_mode"))
    }
}

/// 仅允许 6 个 active 长名的审计 `name` 字段；短名 `api_v3_key` 等不可构造、不可反序列化。
#[derive(Clone, PartialEq, Eq)]
pub struct SecretName(String);

impl SecretName {
    pub fn new(value: &str) -> Result<Self, AppError> {
        if ACTIVE_SECRET_NAMES.contains(&value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(AppError::Internal(
                "审计 SecretName 非 active 闭集".to_owned(),
            ))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SecretName").field(&self.0).finish()
    }
}

impl Serialize for SecretName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SecretName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::new(&s).map_err(|_| serde::de::Error::custom("invalid active SecretName"))
    }
}

/// 掩码后缀 `****XXXX`（`^\*{4}[A-Za-z0-9]{4}$`）。
#[derive(Clone, PartialEq, Eq)]
pub struct MaskedTail(String);

impl MaskedTail {
    pub fn parse(value: &str) -> Result<Self, AppError> {
        if is_valid_masked_tail(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(AppError::Internal("MaskedTail 形态非法".to_owned()))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for MaskedTail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MaskedTail").field(&self.0).finish()
    }
}

impl Serialize for MaskedTail {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for MaskedTail {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(|_| serde::de::Error::custom("invalid MaskedTail"))
    }
}

#[must_use]
pub fn is_valid_masked_tail(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 8
        && bytes[0] == b'*'
        && bytes[1] == b'*'
        && bytes[2] == b'*'
        && bytes[3] == b'*'
        && bytes[4..].iter().all(u8::is_ascii_alphanumeric)
}

/// 上游渠道错误码白名单（R3.6.3 `ChannelCode`）：`^-?[0-9]{1,10}$` 或 `^[A-Z][A-Z0-9_]{0,31}$`。
#[must_use]
pub fn is_valid_channel_code(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let digits = bytes.strip_prefix(b"-").unwrap_or(bytes);
    if !digits.is_empty() && digits.len() <= 10 && digits.iter().all(u8::is_ascii_digit) {
        return true;
    }
    bytes.len() <= 32
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

/// 渠道错误码 newtype：仅允许白名单形态，杜绝把上游原始报文/拼接串写入日志或错误链。
#[derive(Clone, PartialEq, Eq)]
pub struct ChannelCode(String);

impl ChannelCode {
    pub fn parse(value: &str) -> Result<Self, AppError> {
        if is_valid_channel_code(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(AppError::Internal("ChannelCode 形态非法".to_owned()))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ChannelCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ChannelCode").field(&self.0).finish()
    }
}

impl fmt::Display for ChannelCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ChannelCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ChannelCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(|_| serde::de::Error::custom("invalid ChannelCode"))
    }
}

/// 取明文末尾 4 个 ASCII 字母数字字符（跳过尾部 `-`/`=` 等 PEM 字符）生成 `****XXXX`。
#[must_use]
pub fn masked_tail_of(plaintext: &str) -> MaskedTail {
    let mut alnum: Vec<char> = plaintext
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let tail: String = if alnum.len() >= 4 {
        alnum.drain(alnum.len() - 4..).collect()
    } else {
        let mut s: String = std::iter::repeat_n('0', 4 - alnum.len()).collect();
        s.extend(alnum.iter());
        s
    };
    MaskedTail(format!("****{tail}"))
}

// =============================================================================
// 3. 哈希 / HMAC / 随机字节 / canonical JSON / 幂等摘要
// =============================================================================

#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_lower(&digest)
}

#[must_use]
pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[must_use]
pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[must_use]
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let tag = ring::hmac::sign(&k, message);
    hex_lower(tag.as_ref())
}

pub fn random_array<const N: usize>() -> Result<[u8; N], AppError> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf)
        .map_err(|_| AppError::Internal("安全随机源不可用".to_owned()))?;
    Ok(buf)
}

/// 规范化 JSON：对象键按 UTF-8 码点（字节序）升序，紧凑无空白，数组保序，`null` 保留。
#[must_use]
pub fn canonical_json_string(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => {
            if let Ok(encoded) = serde_json::to_string(s) {
                out.push_str(&encoded);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Ok(encoded) = serde_json::to_string(*k) {
                    out.push_str(&encoded);
                }
                out.push(':');
                write_canonical(&map[*k], out);
            }
            out.push('}');
        }
    }
}

/// 幂等请求摘要（R1.6-3 唯一公式）：移除 `current_password` 后规范化 JSON，前缀 + HMAC-SHA256。
#[must_use]
pub fn settings_request_hash(hmac_key: &[u8], body: &Value) -> String {
    let mut cleaned = body.clone();
    strip_password_keys(&mut cleaned);
    let canonical = canonical_json_string(&cleaned);
    let mut msg = Vec::with_capacity(18 + canonical.len());
    msg.extend_from_slice(b"v1:settings-write:");
    msg.extend_from_slice(canonical.as_bytes());
    hmac_sha256_hex(hmac_key, &msg)
}

fn strip_password_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("current_password");
            for child in map.values_mut() {
                strip_password_keys(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                strip_password_keys(child);
            }
        }
        _ => {}
    }
}

/// 验证幂等键格式 `^[A-Za-z0-9_-]{8,128}$`。
#[must_use]
pub fn is_valid_idempotency_key(key: &str) -> bool {
    let len = key.len();
    (8..=128).contains(&len)
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// =============================================================================
// 4. canonical_origin 与回调 URL（R2.6.1 / R3.1.4）
// =============================================================================

/// 统一 `canonical_origin`：正则初筛等价校验 + `url::Url` 解析器 + 域名标签与端口归一。
///
/// `production = true` 仅允许 `https`；`production = false` 允许 `http` 但仅限 `127.0.0.1`/`localhost`。
pub fn canonical_origin(raw: &str, production: bool) -> Result<String, FieldError> {
    let field = || FieldError::new("public_base_url", "not_canonical");
    if raw.is_empty() || raw.trim() != raw {
        return Err(field());
    }
    // 1) 初筛：`^https?://[A-Za-z0-9.-]+(:[1-9][0-9]{0,4})?(/)?$`
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .ok_or_else(field)?;
    let body = rest.strip_suffix('/').unwrap_or(rest);
    if body.is_empty() || body.contains('/') {
        return Err(field());
    }
    if !body
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    {
        return Err(field());
    }
    let mut colon_parts = body.split(':');
    let host_part = colon_parts.next().unwrap_or("");
    let port_part = colon_parts.next();
    if colon_parts.next().is_some() || host_part.is_empty() {
        return Err(field());
    }
    if let Some(p) = port_part {
        if p.is_empty()
            || p.len() > 5
            || p.starts_with('0')
            || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(field());
        }
        let num: u32 = p.parse().map_err(|_| field())?;
        if !(1..=65_535).contains(&num) {
            return Err(field());
        }
    }

    // 2) URL 解析器核验
    let url = Url::parse(raw).map_err(|_| field())?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(field());
    }
    let path = url.path();
    if !path.is_empty() && path != "/" {
        return Err(field());
    }

    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(field());
    }
    let host_lower = host_part.to_ascii_lowercase();
    if url.host_str().map(|h| h.to_ascii_lowercase()) != Some(host_lower.clone()) {
        return Err(field());
    }

    let is_loopback_ip = host_lower == "127.0.0.1";
    if host_lower.parse::<std::net::IpAddr>().is_ok() {
        // IP 字面量：仅非生产 http 的 127.0.0.1 白名单允许
        if !(scheme == "http" && !production && is_loopback_ip) {
            return Err(field());
        }
    } else {
        validate_domain_labels(&host_lower).map_err(|_| field())?;
    }

    // 5) 环境协议约束
    if production && scheme != "https" {
        return Err(field());
    }
    if !production && scheme == "http" && !(is_loopback_ip || host_lower == "localhost") {
        return Err(field());
    }

    // 4) 序列化：默认端口归一，永不以 `/` 结尾
    let port = url.port_or_known_default().ok_or_else(field)?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port_suffix = if port != default_port {
        format!(":{port}")
    } else {
        String::new()
    };
    Ok(format!("{scheme}://{host_lower}{port_suffix}"))
}

fn validate_domain_labels(host: &str) -> Result<(), ()> {
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return Err(());
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || label.starts_with('-')
            || label.ends_with('-')
        {
            return Err(());
        }
    }
    Ok(())
}

/// 校验 `notify_url` / `refund_notify_url`：路径逐字节等于固定回调路径且 origin 与 `PUBLIC_BASE_URL` canonical 相等。
/// 返回规范化后的完整回调 URL（`canonical_origin + expected_path`）。
pub fn canonical_callback_url(
    raw: &str,
    public_base_url: &str,
    expected_path: &str,
    production: bool,
    field_name: &str,
) -> Result<String, AppError> {
    let err = || AppError::CallbackUrlNotCanonical {
        details: vec![FieldError::new(field_name, "not_canonical")],
    };
    if expected_path != ORDER_CALLBACK_PATH && expected_path != REFUND_CALLBACK_PATH {
        return Err(err());
    }
    if raw.trim() != raw || raw.is_empty() {
        return Err(err());
    }
    let url = Url::parse(raw).map_err(|_| err())?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != expected_path
    {
        return Err(err());
    }
    let port = url.port_or_known_default().ok_or_else(err)?;
    let host = url.host_str().ok_or_else(err)?;
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    let origin_input = if port != default_port {
        format!("{}://{}:{}", url.scheme(), host, port)
    } else {
        format!("{}://{}", url.scheme(), host)
    };
    let cb_origin = canonical_origin(&origin_input, production).map_err(|_| err())?;
    let pub_origin = canonical_origin(public_base_url, production).map_err(|_| err())?;
    if cb_origin != pub_origin {
        return Err(err());
    }
    Ok(format!("{cb_origin}{expected_path}"))
}

/// env 模式下由订单回调 origin 推导退款回调地址（R3.2.2-4 规则②）。
#[must_use]
pub fn derive_refund_url_from_order(order_notify_url: &str, production: bool) -> Option<String> {
    let origin = canonical_origin_from_callback(order_notify_url, production)?;
    Some(format!("{origin}{REFUND_CALLBACK_PATH}"))
}

fn canonical_origin_from_callback(cb_url: &str, production: bool) -> Option<String> {
    let url = Url::parse(cb_url).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != ORDER_CALLBACK_PATH
    {
        return None;
    }
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    let origin_input = if port != default_port {
        format!("{}://{}:{}", url.scheme(), host, port)
    } else {
        format!("{}://{}", url.scheme(), host)
    };
    canonical_origin(&origin_input, production).ok()
}

// =============================================================================
// 5. 运行时快照结构（R3.2.1 字段闭集；全手写 Debug 全字段 <redacted>）
// =============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopSettingsView {
    pub shop_name: String,
    pub service_phone: String,
    pub service_note: String,
    pub logo_key: String,
    pub address: String,
    pub business_hours: String,
    pub notice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeSettingsView {
    pub min_order_cent: i64,
    pub pay_timeout_minutes: i32,
    pub after_sale_days: i32,
    pub auto_confirm_days: i32,
    pub cod_reminder_days: i32,
    pub cod_enabled: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MiniProgramLease {
    pub app_id: String,
    pub app_secret: Option<Zeroizing<String>>,
}

impl fmt::Debug for MiniProgramLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MiniProgramLease")
            .field("app_id", &"<redacted>")
            .field("app_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PlatformKeyRuntime {
    pub key_id: String,
    pub public_key_pem: String,
    pub not_before: DateTime<Utc>,
    pub retired_after: DateTime<Utc>,
    pub status: String,
}

impl fmt::Debug for PlatformKeyRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformKeyRuntime")
            .field("key_id", &"<redacted>")
            .field("public_key_pem", &"<redacted>")
            .field("not_before", &"<redacted>")
            .field("retired_after", &"<redacted>")
            .field("status", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PaymentLease {
    pub online_pay_enabled: bool,
    pub mch_id: String,
    pub effective_appid: String,
    pub mch_serial_no: String,
    pub notify_url: String,
    pub refund_notify_url: String,
    pub mch_private_key_pem: Option<Zeroizing<String>>,
    pub apiv3_key: Option<Zeroizing<String>>,
    pub apiv3_previous_key: Option<Zeroizing<String>>,
    pub apiv3_previous_expires_at: Option<DateTime<Utc>>,
    pub platform_keys: Vec<PlatformKeyRuntime>,
    pub identity_locked: bool,
    pub locked_mch_id: String,
    pub locked_effective_appid: String,
}

impl fmt::Debug for PaymentLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaymentLease")
            .field("online_pay_enabled", &"<redacted>")
            .field("mch_id", &"<redacted>")
            .field("effective_appid", &"<redacted>")
            .field("mch_serial_no", &"<redacted>")
            .field("notify_url", &"<redacted>")
            .field("refund_notify_url", &"<redacted>")
            .field("mch_private_key_pem", &"<redacted>")
            .field("apiv3_key", &"<redacted>")
            .field("apiv3_previous_key", &"<redacted>")
            .field("platform_keys", &"<redacted>")
            .field("identity_locked", &"<redacted>")
            .field("locked_mch_id", &"<redacted>")
            .field("locked_effective_appid", &"<redacted>")
            .finish()
    }
}

impl PaymentLease {
    /// 回调/时间窗内有效平台公钥选择：状态 active 且 `not_before <= ts < retired_after` 且 `|now - ts| <= 300`。
    #[must_use]
    pub fn select_platform_key(
        &self,
        key_id: &str,
        callback_ts_secs: i64,
        now_ts_secs: i64,
    ) -> Option<&PlatformKeyRuntime> {
        self.platform_keys.iter().find(|k| {
            k.key_id == key_id
                && k.status == "active"
                && k.not_before.timestamp() <= callback_ts_secs
                && callback_ts_secs < k.retired_after.timestamp()
                && (now_ts_secs - callback_ts_secs).abs() <= CALLBACK_TIME_WINDOW_SECS
        })
    }

    /// 是否存在至少一把在当前时刻满足窗口条件的 active 公钥。
    #[must_use]
    pub fn has_active_platform_key_now(&self, now: DateTime<Utc>) -> bool {
        self.platform_keys
            .iter()
            .any(|k| k.status == "active" && k.not_before <= now && now < k.retired_after)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityFlags {
    pub wechat_login_v4a_ready: bool,
    pub sun_code_ready: bool,
    pub payment_ready: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ConfigSnapshot {
    pub config_version: i64,
    pub built_at: DateTime<Utc>,
    pub source_mode: SourceMode,
    pub shop: ShopSettingsView,
    pub trade: TradeSettingsView,
    pub miniprogram: MiniProgramLease,
    pub payment: PaymentLease,
    pub capabilities: CapabilityFlags,
    pub gateway_disabled: bool,
}

impl fmt::Debug for ConfigSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfigSnapshot")
            .field("config_version", &"<redacted>")
            .field("built_at", &"<redacted>")
            .field("source_mode", &"<redacted>")
            .field("shop", &"<redacted>")
            .field("trade", &"<redacted>")
            .field("miniprogram", &"<redacted>")
            .field("payment", &"<redacted>")
            .field("capabilities", &"<redacted>")
            .field("gateway_disabled", &"<redacted>")
            .finish()
    }
}

/// 进程内唯一快照持有者：只读 `Arc` 原子替换（写锁极短，绝不阻塞读端），版本单调不回退。
pub struct SettingsSnapshotHolder {
    inner: RwLock<Arc<ConfigSnapshot>>,
    last_confirmed_at: RwLock<std::time::Instant>,
}

impl SettingsSnapshotHolder {
    #[must_use]
    pub fn new(initial: ConfigSnapshot) -> Self {
        Self {
            inner: RwLock::new(Arc::new(initial)),
            last_confirmed_at: RwLock::new(std::time::Instant::now()),
        }
    }

    #[must_use]
    pub fn current(&self) -> Arc<ConfigSnapshot> {
        self.inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// 单调替换：新快照 `config_version >= 当前` 才替换并刷新同步时间；更旧版本一律拒绝返回 `false`。
    pub fn replace_monotonic(&self, next: ConfigSnapshot) -> bool {
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if next.config_version < guard.config_version {
            return false;
        }
        *guard = Arc::new(next);
        *self
            .last_confirmed_at
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = std::time::Instant::now();
        true
    }

    /// 后台轮询发现 DB 版本与本地一致时刷新「已确认同步」时间戳，使 lag 不随时间虚增。
    pub fn mark_confirmed_at_db_version(&self, db_version: i64) -> bool {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.config_version == db_version {
            *self
                .last_confirmed_at
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = std::time::Instant::now();
            true
        } else {
            false
        }
    }

    #[must_use]
    pub fn lag_seconds(&self) -> f64 {
        let ts = *self
            .last_confirmed_at
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ts.elapsed().as_secs_f64()
    }
}

/// 排序去重的字符串数组辅助函数。
#[must_use]
pub fn sorted_dedup_strings(items: &[String]) -> Vec<String> {
    let mut out = items.to_vec();
    out.sort();
    out.dedup();
    out
}

/// JSON 对象按键合并（用于草稿规范化非密 values 合并）。
pub fn merge_json_object(base: &mut Value, patch: &Map<String, Value>) {
    if let Value::Object(obj) = base {
        for (k, v) in patch {
            obj.insert(k.clone(), v.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_aad_five_rows_exact() {
        assert_eq!(
            draft_aad("payment", "api_v3_key"),
            Some(&b"draft:payment:api_v3_key"[..])
        );
        assert_eq!(
            draft_aad("payment", "mch_private_key"),
            Some(&b"draft:payment:mch_private_key"[..])
        );
        assert_eq!(
            draft_aad("miniprogram", "app_secret"),
            Some(&b"draft:miniprogram:app_secret"[..])
        );
        assert_eq!(
            draft_aad("map", "amap_key"),
            Some(&b"draft:map:amap_key"[..])
        );
        assert_eq!(
            draft_aad("map", "amap_security_code"),
            Some(&b"draft:map:amap_security_code"[..])
        );
        assert_eq!(draft_aad("sun_code", "app_secret"), None);
        assert_eq!(draft_aad("payment", "previous"), None);
    }

    #[test]
    fn hmac_vector_matches_fixed_spec_value() {
        let body: Value = serde_json::json!({
            "group": "sun_code",
            "confirm": true,
            "values": { "sun_code_width": 430 }
        });
        let canonical = canonical_json_string(&body);
        assert_eq!(
            canonical,
            "{\"confirm\":true,\"group\":\"sun_code\",\"values\":{\"sun_code_width\":430}}"
        );
        assert_eq!(
            settings_request_hash(b"test-idempotency-hmac-key-0001", &body),
            "282d01fc8a860611f556378f4796f37afa9c078a18ab15cae8547139339f6f70"
        );
        // current_password 不影响摘要；秘密值影响摘要
        let mut with_pw = body.clone();
        with_pw["current_password"] = Value::String("pw".into());
        assert_eq!(
            settings_request_hash(b"test-idempotency-hmac-key-0001", &with_pw),
            settings_request_hash(b"test-idempotency-hmac-key-0001", &body)
        );
    }

    #[test]
    fn canonical_origin_positive_and_negative_cases() {
        assert_eq!(
            canonical_origin("https://mall.example.com:443/", false).unwrap(),
            "https://mall.example.com"
        );
        assert_eq!(
            canonical_origin("https://mall.example.com:443/", true).unwrap(),
            canonical_origin("https://Mall.Example.com", true).unwrap()
        );
        assert_eq!(
            canonical_origin("http://127.0.0.1:8080/", false).unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            canonical_origin("http://localhost:8080", false).unwrap(),
            "http://localhost:8080"
        );
        for bad in [
            "https://user:pw@mall.example.com",
            "https://mall.example.com/?a=1",
            "https://mall.example.com/#x",
            "https://mall.example.com:0",
            "https://mall.example.com:65536",
            "https://-bad.example.com",
            "https://bad..example.com",
            "https://mall.example.com/path",
            "https://[::1]:8080/",
        ] {
            assert!(canonical_origin(bad, false).is_err(), "should reject {bad}");
        }
        assert!(canonical_origin("http://mall.example.com", true).is_err());
        assert!(canonical_origin("http://example.com", false).is_err());
        assert!(canonical_origin("http://127.0.0.1:8080", true).is_err());
    }

    #[test]
    fn callback_url_trailing_slash_and_cross_origin_rejected() {
        let pub_base = "https://mall.example.com";
        assert_eq!(
            canonical_callback_url(
                "https://mall.example.com:443/api/v1/callbacks/wechatpay/order",
                pub_base,
                ORDER_CALLBACK_PATH,
                true,
                "notify_url",
            )
            .unwrap(),
            "https://mall.example.com/api/v1/callbacks/wechatpay/order"
        );
        for bad in [
            "https://mall.example.com/api/v1/callbacks/wechatpay/order/",
            "https://other.example.com/api/v1/callbacks/wechatpay/order",
            "https://mall.example.com/api/v1/callbacks/wechatpay/order?a=1",
        ] {
            let e = canonical_callback_url(bad, pub_base, ORDER_CALLBACK_PATH, true, "notify_url")
                .unwrap_err();
            assert_eq!(e.code(), "CALLBACK_URL_NOT_CANONICAL");
        }
    }

    #[test]
    fn masked_tail_regex_and_secret_name_long_only() {
        assert!(is_valid_masked_tail(masked_tail_of("abcd1234").as_str()));
        assert_eq!(masked_tail_of("abcd1234").as_str(), "****1234");
        assert!(is_valid_masked_tail(
            masked_tail_of("-----END RSA PRIVATE KEY-----\n").as_str()
        ));
        assert!(is_valid_masked_tail(masked_tail_of("ab").as_str()));
        assert!(SecretName::new("wechatpay_api_v3_key").is_ok());
        assert!(SecretName::new("api_v3_key").is_err());
    }

    #[test]
    fn snapshot_debug_never_leaks_and_holder_monotonic() {
        let snap = ConfigSnapshot {
            config_version: 5,
            built_at: Utc::now(),
            source_mode: SourceMode::Db,
            shop: ShopSettingsView {
                shop_name: "店".into(),
                service_phone: "".into(),
                service_note: "".into(),
                logo_key: "".into(),
                address: "".into(),
                business_hours: "".into(),
                notice: "".into(),
            },
            trade: TradeSettingsView {
                min_order_cent: 0,
                pay_timeout_minutes: 30,
                after_sale_days: 7,
                auto_confirm_days: 7,
                cod_reminder_days: 3,
                cod_enabled: true,
            },
            miniprogram: MiniProgramLease {
                app_id: "wx0123456789abcdef".into(),
                app_secret: Some(Zeroizing::new("super-secret-value-1234567890".into())),
            },
            payment: PaymentLease {
                online_pay_enabled: true,
                mch_id: "1900000001".into(),
                effective_appid: "wx0123456789abcdef".into(),
                mch_serial_no: "SER123456789".into(),
                notify_url: "https://mall.example.com/api/v1/callbacks/wechatpay/order".into(),
                refund_notify_url: "https://mall.example.com/api/v1/callbacks/wechatpay/refund"
                    .into(),
                mch_private_key_pem: Some(Zeroizing::new("PRIVATE_PEM_BODY".into())),
                apiv3_key: Some(Zeroizing::new("apiv3-secret-32-chars-abcdefghijk".into())),
                apiv3_previous_key: Some(Zeroizing::new(
                    "prev-apiv3-secret-abcdefghijklmno".into(),
                )),
                apiv3_previous_expires_at: None,
                platform_keys: vec![],
                identity_locked: true,
                locked_mch_id: "1900000001".into(),
                locked_effective_appid: "wx0123456789abcdef".into(),
            },
            capabilities: CapabilityFlags {
                wechat_login_v4a_ready: true,
                sun_code_ready: true,
                payment_ready: true,
            },
            gateway_disabled: false,
        };
        let dbg = format!("{snap:?}");
        for forbidden in [
            "super-secret-value-1234567890",
            "PRIVATE_PEM_BODY",
            "apiv3-secret",
            "prev-apiv3-secret",
            "1900000001",
            "wx0123456789abcdef",
        ] {
            assert!(!dbg.contains(forbidden), "Debug leaked {forbidden}: {dbg}");
        }
        assert!(dbg.contains("<redacted>"));
        assert_eq!(format!("{:?}", snap.payment), "<redacted>".to_string().replace("<redacted>", "PaymentLease { online_pay_enabled: \"<redacted>\", mch_id: \"<redacted>\", effective_appid: \"<redacted>\", mch_serial_no: \"<redacted>\", notify_url: \"<redacted>\", refund_notify_url: \"<redacted>\", mch_private_key_pem: \"<redacted>\", apiv3_key: \"<redacted>\", apiv3_previous_key: \"<redacted>\", platform_keys: \"<redacted>\", identity_locked: \"<redacted>\", locked_mch_id: \"<redacted>\", locked_effective_appid: \"<redacted>\" }"));

        let holder = SettingsSnapshotHolder::new(snap.clone());
        assert!(holder.replace_monotonic(snap.clone()));
        let mut older = snap.clone();
        older.config_version = 4;
        assert!(!holder.replace_monotonic(older));
        assert_eq!(holder.current().config_version, 5);
    }

    #[test]
    fn platform_key_double_time_condition() {
        let now = Utc::now();
        let key = PlatformKeyRuntime {
            key_id: "K1".into(),
            public_key_pem: "pem".into(),
            not_before: now - chrono::Duration::hours(1),
            retired_after: now + chrono::Duration::hours(2),
            status: "active".into(),
        };
        let lease = PaymentLease {
            online_pay_enabled: false,
            mch_id: String::new(),
            effective_appid: String::new(),
            mch_serial_no: String::new(),
            notify_url: String::new(),
            refund_notify_url: String::new(),
            mch_private_key_pem: None,
            apiv3_key: None,
            apiv3_previous_key: None,
            apiv3_previous_expires_at: None,
            platform_keys: vec![key],
            identity_locked: false,
            locked_mch_id: String::new(),
            locked_effective_appid: String::new(),
        };
        let ts = now.timestamp();
        assert!(lease.select_platform_key("K1", ts, ts).is_some());
        assert!(lease.select_platform_key("K1", ts - 301, ts).is_none());
        assert!(lease.select_platform_key("K1", ts, ts - 301).is_none());
        assert!(lease.select_platform_key("MISSING", ts, ts).is_none());
    }
}

/// 支付身份锁 `hashtext('config:payment_identity')::bigint`（int4 符号扩展为 i64，SQL 硬编码交叉断言）。
pub const FK_PAYMENT_IDENTITY: i64 = 1_402_481_226;

#[must_use]
pub fn far_future_retired_after() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(RETIRED_AFTER_FAR_FUTURE_UTC)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| DateTime::UNIX_EPOCH)
}

/// 写栅栏模式（进程启动读取 env，无热加载）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteFenceMode {
    Off,
    Rolling,
    Rollback,
}

impl WriteFenceMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "off" => Ok(Self::Off),
            "rolling" => Ok(Self::Rolling),
            "rollback" => Ok(Self::Rollback),
            _ => Err("SETTINGS_WRITE_FENCE 必须是 off/rolling/rollback 之一".to_owned()),
        }
    }

    pub fn from_env_value(raw: Option<&str>) -> Result<Self, String> {
        match raw {
            None => Ok(Self::Off),
            Some(s) if s.trim().is_empty() => Ok(Self::Off),
            Some(s) => Self::parse(s),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Rolling => "rolling",
            Self::Rollback => "rollback",
        }
    }
}

/// F1/F2 写栅栏纯判定（不查库）：只作用于 `/api/v1/admin/settings`（或 `/admin/settings`）写方法；
/// F1 `rolling` 拦全部配置写；F2 `rollback` 仅放行 `POST .../shop/revert-env`。
#[must_use]
pub fn fence_blocks(mode: WriteFenceMode, method: &str, path: &str) -> bool {
    if mode == WriteFenceMode::Off {
        return false;
    }
    if matches!(method, "GET" | "HEAD" | "OPTIONS") {
        return false;
    }
    let p = path.strip_prefix("/api/v1").unwrap_or(path);
    let p = p.strip_suffix('/').unwrap_or(p);
    if !p.starts_with("/admin/settings") {
        return false;
    }
    if mode == WriteFenceMode::Rollback
        && method == "POST"
        && p == "/admin/settings/shop/revert-env"
    {
        return false;
    }
    true
}

/// `PAYMENT_OUTBOUND_BREAKER` 闭集 `on/off`（默认 `off`，其它值启动 ConfigError fail-closed）。
pub fn parse_outbound_breaker(raw: Option<&str>) -> Result<bool, String> {
    match raw {
        None => Ok(false),
        Some(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(false);
            }
            if t.eq_ignore_ascii_case("on") {
                Ok(true)
            } else if t.eq_ignore_ascii_case("off") {
                Ok(false)
            } else {
                Err("PAYMENT_OUTBOUND_BREAKER 必须是 on/off 之一".to_owned())
            }
        }
    }
}

/// 快照同步端口：由用例层实现，消费者经它触发或读取最新 `ConfigSnapshot`。
pub trait SnapshotSync: Send + Sync + std::fmt::Debug {
    /// 立即从库重建并与本地单调替换（返回最新 `Arc<ConfigSnapshot>`）。
    fn sync_now(
        &self,
    ) -> crate::BoxFuture<'_, Result<std::sync::Arc<ConfigSnapshot>, crate::AppError>>;

    /// 轻量版本检查节流（同一实例至多每 5s 查一次 `shop_settings.version`），跨副本收敛用。
    fn sync_throttled(
        &self,
    ) -> crate::BoxFuture<'_, Result<std::sync::Arc<ConfigSnapshot>, crate::AppError>>;

    /// 在调用方已开启的事务内做节流版本检查（默认回退 `sync_throttled`，避免另取连接导致池内嵌套占用）。
    fn sync_throttled_with_tx<'a>(
        &'a self,
        _tx: &'a mut dyn crate::ports::TransactionHandle,
    ) -> crate::BoxFuture<'a, Result<std::sync::Arc<ConfigSnapshot>, crate::AppError>> {
        Box::pin(async move { self.sync_throttled().await })
    }

    fn holder(&self) -> std::sync::Arc<SettingsSnapshotHolder>;
}

#[must_use]
pub fn is_valid_mch_id(s: &str) -> bool {
    (8..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

#[must_use]
pub fn is_valid_appid(s: &str) -> bool {
    s.strip_prefix("wx").is_some_and(|rest| {
        (16..=32).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[must_use]
pub fn is_valid_mch_serial(s: &str) -> bool {
    (10..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn field_err(field: &str, reason: &str) -> AppError {
    AppError::Validation(vec![FieldError::new(field, reason)])
}

/// 单个非密值字段校验与归一化（R3.1.2）。
pub fn validate_group_value_field(
    group: &str,
    key: &str,
    value: &Value,
    public_base_url: &str,
    production: bool,
) -> Result<Value, AppError> {
    if !group_value_allowlist(group).contains(&key) {
        return Err(AppError::RequestFieldUnknown {
            details: vec![FieldError::new(key, "unknown_field")],
        });
    }
    match key {
        "wechat_mch_id" => {
            let s = value
                .as_str()
                .ok_or_else(|| field_err("wechat_mch_id", "invalid_type"))?;
            if s.is_empty() || is_valid_mch_id(s) {
                Ok(Value::String(s.to_owned()))
            } else {
                Err(field_err("wechat_mch_id", "invalid_format"))
            }
        }
        "wechat_pay_app_id" | "miniprogram_app_id" => {
            let s = value
                .as_str()
                .ok_or_else(|| field_err(key, "invalid_type"))?;
            if is_valid_appid(s) {
                Ok(Value::String(s.to_owned()))
            } else {
                Err(field_err(key, "invalid_format"))
            }
        }
        "wechat_mch_serial_no" => {
            let s = value
                .as_str()
                .ok_or_else(|| field_err(key, "invalid_type"))?;
            if s.is_empty() || is_valid_mch_serial(s) {
                Ok(Value::String(s.to_owned()))
            } else {
                Err(field_err(key, "invalid_format"))
            }
        }
        "notify_url" => {
            let s = value
                .as_str()
                .ok_or_else(|| AppError::CallbackUrlNotCanonical {
                    details: vec![FieldError::new("notify_url", "not_canonical")],
                })?;
            if s.is_empty() {
                Ok(Value::String(String::new()))
            } else {
                canonical_callback_url(
                    s,
                    public_base_url,
                    ORDER_CALLBACK_PATH,
                    production,
                    "notify_url",
                )
                .map(Value::String)
            }
        }
        "refund_notify_url" => {
            let s = value
                .as_str()
                .ok_or_else(|| AppError::CallbackUrlNotCanonical {
                    details: vec![FieldError::new("refund_notify_url", "not_canonical")],
                })?;
            if s.is_empty() {
                Ok(Value::String(String::new()))
            } else {
                canonical_callback_url(
                    s,
                    public_base_url,
                    REFUND_CALLBACK_PATH,
                    production,
                    "refund_notify_url",
                )
                .map(Value::String)
            }
        }
        "online_pay_enabled" | "is_hyaline" => {
            if value.is_boolean() {
                Ok(value.clone())
            } else {
                Err(field_err(key, "invalid_type"))
            }
        }
        "sun_code_width" => {
            let n = value
                .as_i64()
                .ok_or_else(|| field_err(key, "invalid_type"))?;
            if (280..=1280).contains(&n) {
                Ok(serde_json::json!(n))
            } else {
                Err(field_err(key, "out_of_range"))
            }
        }
        "line_color" => {
            let s = value
                .as_str()
                .ok_or_else(|| field_err(key, "invalid_type"))?;
            let bytes = s.as_bytes();
            if bytes.len() == 7
                && bytes[0] == b'#'
                && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
            {
                Ok(Value::String(s.to_ascii_lowercase()))
            } else {
                Err(field_err(key, "invalid_format"))
            }
        }
        "env_version" => {
            let s = value
                .as_str()
                .ok_or_else(|| field_err(key, "invalid_type"))?;
            if matches!(s, "release" | "trial" | "develop") {
                Ok(Value::String(s.to_owned()))
            } else {
                Err(AppError::RequestFieldUnknown {
                    details: vec![FieldError::new(key, "invalid_value")],
                })
            }
        }
        "platform_keys" => {
            let arr = value
                .as_array()
                .ok_or_else(|| field_err(key, "invalid_type"))?;
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let obj = item
                    .as_object()
                    .ok_or_else(|| AppError::PlatformKeyInvalid {
                        details: vec![FieldError::at(idx, "public_key_pem", "invalid_type")],
                    })?;
                for k in obj.keys() {
                    if !matches!(k.as_str(), "key_id" | "public_key_pem" | "not_before") {
                        return Err(AppError::RequestFieldUnknown {
                            details: vec![FieldError::new(k, "unknown_field")],
                        });
                    }
                }
                let key_id = obj.get("key_id").and_then(Value::as_str).unwrap_or("");
                if key_id.is_empty()
                    || key_id.len() > 128
                    || !key_id.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(AppError::PlatformKeyInvalid {
                        details: vec![FieldError::at(idx, "public_key_pem", "invalid_key_id")],
                    });
                }
                let pem = obj
                    .get("public_key_pem")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AppError::PlatformKeyInvalid {
                        details: vec![FieldError::at(idx, "public_key_pem", "invalid_pem")],
                    })?;
                platform_key_fingerprint(pem).map_err(|_| AppError::PlatformKeyInvalid {
                    details: vec![FieldError::at(idx, "public_key_pem", "invalid_pem")],
                })?;
                let mut norm = serde_json::Map::new();
                norm.insert("key_id".to_owned(), Value::String(key_id.to_owned()));
                norm.insert("public_key_pem".to_owned(), Value::String(pem.to_owned()));
                if let Some(nb) = obj.get("not_before") {
                    if nb.is_null() {
                        // 未提供 not_before 时发布时刻生效
                    } else {
                        let nb_s = nb.as_str().ok_or_else(|| AppError::PlatformKeyInvalid {
                            details: vec![FieldError::at(
                                idx,
                                "public_key_pem",
                                "invalid_not_before",
                            )],
                        })?;
                        let dt = DateTime::parse_from_rfc3339(nb_s).map_err(|_| {
                            AppError::PlatformKeyInvalid {
                                details: vec![FieldError::at(
                                    idx,
                                    "public_key_pem",
                                    "invalid_not_before",
                                )],
                            }
                        })?;
                        norm.insert(
                            "not_before".to_owned(),
                            Value::String(dt.with_timezone(&Utc).to_rfc3339()),
                        );
                    }
                }
                out.push(Value::Object(norm));
            }
            Ok(Value::Array(out))
        }
        _ => Err(field_err(key, "unknown_field")),
    }
}

/// 整组 `values` 对象校验（多余键 422 `REQUEST_FIELD_UNKNOWN`）。
pub fn validate_group_values_patch(
    group: &str,
    values: &Value,
    public_base_url: &str,
    production: bool,
) -> Result<serde_json::Map<String, Value>, AppError> {
    let obj = values
        .as_object()
        .ok_or_else(|| field_err("values", "invalid_type"))?;
    let mut out = serde_json::Map::with_capacity(obj.len());
    for (k, v) in obj {
        if !group_value_allowlist(group).contains(&k.as_str()) {
            return Err(AppError::RequestFieldUnknown {
                details: vec![FieldError::new(k, "unknown_field")],
            });
        }
        out.insert(
            k.clone(),
            validate_group_value_field(group, k, v, public_base_url, production)?,
        );
    }
    Ok(out)
}

/// 秘密明文形态校验（R3.1.2 C6，不 trim、不回显原文）。
pub fn validate_secret_plaintext(short_field: &str, raw: &str) -> Result<(), AppError> {
    let ok = match short_field {
        "api_v3_key" | "app_secret" => {
            raw.len() == 32 && raw.bytes().all(|b| (0x21..=0x7e).contains(&b))
        }
        "mch_private_key" => validate_private_key_pem(raw),
        "amap_key" | "amap_security_code" => {
            (1..=128).contains(&raw.len())
                && !raw.trim().is_empty()
                && raw.bytes().all(|b| (0x20..=0x7e).contains(&b))
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(field_err(short_field, "invalid_format"))
    }
}

#[must_use]
pub fn validate_private_key_pem(pem: &str) -> bool {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::pkcs8::DecodePrivateKey;
    use rsa::traits::PublicKeyParts;
    if pem.contains("ENCRYPTED PRIVATE KEY") || pem.contains("EC PRIVATE KEY") {
        return false;
    }
    let parsed = if pem.contains("-----BEGIN PRIVATE KEY-----") {
        rsa::RsaPrivateKey::from_pkcs8_pem(pem).ok()
    } else if pem.contains("-----BEGIN RSA PRIVATE KEY-----") {
        rsa::RsaPrivateKey::from_pkcs1_pem(pem).ok()
    } else {
        return false;
    };
    parsed.is_some_and(|k| k.n().bits() >= 2048)
}

/// 解析 SPKI 平台公钥（仅 `BEGIN PUBLIC KEY`、RSA ≥2048），返回 SPKI DER 的 SHA-256 小写 hex。
pub fn platform_key_fingerprint(pem: &str) -> Result<String, AppError> {
    use base64::Engine as _;
    use rsa::traits::PublicKeyParts;
    if !pem.contains("-----BEGIN PUBLIC KEY-----")
        || pem.contains("BEGIN RSA PUBLIC KEY")
        || pem.contains("BEGIN CERTIFICATE")
        || pem.contains("PRIVATE KEY")
    {
        return Err(AppError::PlatformKeyInvalid {
            details: vec![FieldError::new("public_key_pem", "invalid_pem")],
        });
    }
    use rsa::pkcs8::DecodePublicKey;
    let b64: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| AppError::PlatformKeyInvalid {
            details: vec![FieldError::new("public_key_pem", "invalid_pem")],
        })?;
    let key =
        rsa::RsaPublicKey::from_public_key_der(&der).map_err(|_| AppError::PlatformKeyInvalid {
            details: vec![FieldError::new("public_key_pem", "invalid_pem")],
        })?;
    if key.n().bits() < 2048 {
        return Err(AppError::PlatformKeyInvalid {
            details: vec![FieldError::new("public_key_pem", "invalid_pem")],
        });
    }
    Ok(sha256_hex(&der))
}

/// `attestations` 类型与闭集校验：非数组 `invalid_type`；未知键 `unknown_key` 带 `index`；返回排序去重数组。
pub fn check_attestations_known(value: &Value) -> Result<Vec<String>, AppError> {
    let Some(arr) = value.as_array() else {
        return Err(field_err("attestations", "invalid_type"));
    };
    let mut items = Vec::with_capacity(arr.len());
    let mut errors = Vec::new();
    for (idx, item) in arr.iter().enumerate() {
        let Some(s) = item.as_str() else {
            errors.push(FieldError::at(idx, "attestations", "invalid_type"));
            continue;
        };
        if !ATTESTATION_KEYS.contains(&s) {
            errors.push(FieldError::at(idx, "attestations", "unknown_key"));
        } else {
            items.push(s.to_owned());
        }
    }
    if !errors.is_empty() {
        return Err(AppError::AttestationInvalid { details: errors });
    }
    Ok(sorted_dedup_strings(&items))
}

/// 必选 attestation 检查（缺项 `{field:"attestations",reason:"missing:<key>"}`，无 index）。
pub fn require_attestations(present: &[String], required: &[&str]) -> Result<(), AppError> {
    let details: Vec<FieldError> = required
        .iter()
        .filter(|req| !present.iter().any(|p| p.as_str() == **req))
        .map(|req| FieldError::new("attestations", format!("missing:{req}")))
        .collect();
    if details.is_empty() {
        Ok(())
    } else {
        Err(AppError::AttestationInvalid { details })
    }
}

/// 非空对象值字段提取小工具：白名单过滤（从任意 jsonb 对象仅保留闭集键）。
#[must_use]
pub fn filter_value_keys(group: &str, value: &Value) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(obj) = value.as_object() {
        for k in group_value_allowlist(group) {
            if let Some(v) = obj.get(*k) {
                map.insert((*k).to_owned(), v.clone());
            }
        }
    }
    Value::Object(map)
}

#[cfg(test)]
mod m1_pure_rule_tests {
    use super::*;
    use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};

    fn test_key_pair() -> (String, String) {
        let mut rng = rsa::rand_core::OsRng;
        let key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("rsa keygen");
        let priv_pem = key.to_pkcs8_pem(LineEnding::LF).expect("pkcs8").to_string();
        let pub_pem = key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .expect("spki");
        (priv_pem, pub_pem)
    }

    #[test]
    fn fence_rules_and_breaker_closed_set() {
        assert_eq!(
            WriteFenceMode::from_env_value(None).unwrap(),
            WriteFenceMode::Off
        );
        assert!(WriteFenceMode::from_env_value(Some("weird")).is_err());
        for p in [
            "/api/v1/admin/settings/miniprogram",
            "/api/v1/admin/settings/drafts/payment",
            "/api/v1/admin/settings/publish",
            "/api/v1/admin/settings/shop/revert-env",
            "/api/v1/admin/settings/reload",
            "/api/v1/admin/settings/shop",
        ] {
            assert!(
                fence_blocks(WriteFenceMode::Rolling, "PUT", p)
                    || p.ends_with("publish")
                    || p.ends_with("revert-env")
                    || p.ends_with("reload")
            );
            assert!(
                fence_blocks(WriteFenceMode::Rolling, "POST", p)
                    || p.contains("miniprogram")
                    || p.contains("drafts/")
                    || p.ends_with("shop")
            );
        }
        assert!(!fence_blocks(
            WriteFenceMode::Rolling,
            "GET",
            "/api/v1/admin/settings/state"
        ));
        assert!(!fence_blocks(
            WriteFenceMode::Rolling,
            "POST",
            "/api/v1/callbacks/wechatpay/order"
        ));
        assert!(fence_blocks(
            WriteFenceMode::Rollback,
            "POST",
            "/api/v1/admin/settings/publish"
        ));
        assert!(!fence_blocks(
            WriteFenceMode::Rollback,
            "POST",
            "/api/v1/admin/settings/shop/revert-env"
        ));
        assert!(!fence_blocks(
            WriteFenceMode::Off,
            "POST",
            "/api/v1/admin/settings/publish"
        ));

        assert!(!parse_outbound_breaker(None).unwrap());
        assert!(!parse_outbound_breaker(Some("off")).unwrap());
        assert!(parse_outbound_breaker(Some(" ON ")).unwrap());
        assert!(parse_outbound_breaker(Some("true")).is_err());
        assert!(parse_outbound_breaker(Some("disabled")).is_err());
    }

    #[test]
    fn secret_shapes_pem_and_fingerprint() {
        let (priv_pem, pub_pem) = test_key_pair();
        assert!(validate_secret_plaintext("mch_private_key", &priv_pem).is_ok());
        assert!(
            validate_secret_plaintext(
                "mch_private_key",
                "-----BEGIN ENCRYPTED PRIVATE KEY-----\nx\n-----END ENCRYPTED PRIVATE KEY-----"
            )
            .is_err()
        );
        assert!(validate_secret_plaintext("api_v3_key", "A".repeat(32).as_str()).is_ok());
        assert!(
            validate_secret_plaintext("api_v3_key", format!("{} ", "a".repeat(31)).as_str())
                .is_err()
        );
        assert!(validate_secret_plaintext("app_secret", " ").is_err());
        assert!(validate_secret_plaintext("amap_key", "abc-123_XYZ").is_ok());
        let fp = platform_key_fingerprint(&pub_pem).expect("fingerprint");
        assert!(is_sha256_hex(&fp));
        assert!(
            platform_key_fingerprint(
                "-----BEGIN RSA PUBLIC KEY-----\nAAAA\n-----END RSA PUBLIC KEY-----"
            )
            .is_err()
        );
    }

    #[test]
    fn attestations_closed_and_required() {
        let v = serde_json::json!(["external_checklist_confirmed", "bogus_key"]);
        let err = check_attestations_known(&v).unwrap_err();
        assert_eq!(err.code(), "ATTESTATION_INVALID");
        let details = err.field_errors().unwrap();
        assert_eq!(details[0].index, Some(1));
        assert_eq!(details[0].field, "attestations");
        assert_eq!(details[0].reason, "unknown_key");

        let err = check_attestations_known(&serde_json::json!({"a":true})).unwrap_err();
        assert_eq!(err.code(), "VALIDATION_FAILED");
        assert_eq!(err.field_errors().unwrap()[0].reason, "invalid_type");

        let dedup = check_attestations_known(&serde_json::json!([
            "trial_warning_confirmed",
            "external_checklist_confirmed",
            "trial_warning_confirmed"
        ]))
        .unwrap();
        assert_eq!(
            dedup,
            vec!["external_checklist_confirmed", "trial_warning_confirmed"]
        );
        let missing = require_attestations(
            &dedup,
            &[
                "external_checklist_confirmed",
                "merchant_identity_initial_bind_confirmed",
            ],
        )
        .unwrap_err();
        assert_eq!(missing.code(), "ATTESTATION_INVALID");
        assert_eq!(
            missing.field_errors().unwrap()[0].reason,
            "missing:merchant_identity_initial_bind_confirmed"
        );
        assert_eq!(missing.field_errors().unwrap()[0].index, None);
    }

    #[test]
    fn sun_code_and_url_canonical_validation() {
        let norm = validate_group_value_field(
            "sun_code",
            "line_color",
            &serde_json::json!("#AABBCC"),
            "https://mall.example.com",
            true,
        )
        .unwrap();
        assert_eq!(norm, serde_json::json!("#aabbcc"));
        assert_eq!(FK_PAYMENT_IDENTITY, 1_402_481_226);
        let err = validate_group_value_field(
            "payment",
            "notify_url",
            &serde_json::json!("https://mall.example.com/api/v1/callbacks/wechatpay/order/"),
            "https://mall.example.com",
            true,
        )
        .unwrap_err();
        assert_eq!(err.code(), "CALLBACK_URL_NOT_CANONICAL");
    }
}

impl fmt::Debug for SettingsSnapshotHolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SettingsSnapshotHolder")
            .field("config_version", &self.current().config_version)
            .finish()
    }
}

#[cfg(test)]
mod c2_channel_code_tests {
    use super::{ChannelCode, is_valid_channel_code};

    #[test]
    fn channel_code_matches_spec_regex() {
        for ok in [
            "0",
            "1",
            "-1",
            "40001",
            "1234567890",
            "-1234567890",
            "A",
            "ORDERPAID",
            "REFUND_ABNORMAL",
            "A_1",
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ012345",
        ] {
            assert!(is_valid_channel_code(ok), "应允许 ChannelCode: {ok}");
            assert_eq!(ChannelCode::parse(ok).unwrap().as_str(), ok);
        }
        for bad in [
            "",
            "-",
            "--1",
            "12345678901",
            "-12345678901",
            "+1",
            "1.5",
            " 1",
            "1 ",
            "a",
            "orderPaid",
            "_ABC",
            "1ABC",
            "A-B",
            "A:B",
            "中文",
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456",
        ] {
            assert!(!is_valid_channel_code(bad), "应拒绝 ChannelCode: {bad:?}");
            assert!(ChannelCode::parse(bad).is_err());
        }
    }
}
