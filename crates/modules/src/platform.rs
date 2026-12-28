//! platform 模块：单号、幂等键、outbox、审计、限频计数、系统配置。
//!
//! M0 的「能取号、能审计、能幂等」由本模块承担写入主权；其他模块不得自行拼接单号
//! 或直接写 `audit_logs` / `idempotency_keys` / `outbox_events`
//! （见 `AGENTS.md` 流水只追加与幂等三原则）。
//!
//! 取号端口 [`DocumentSequenceRepository`] 由 `b2b-adapters` 用
//! `next_document_no()` 数据库函数实现；门面只负责把事务句柄透传下去。
//!
//! 限频计数是唯一**不走调用方事务**的端口（ADR-002 P1/D3：限流判定必须单独提交，
//! 与业务事务共用会把吞吐打到 373 TPS）。适配器自己开连接、自己提交。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, DocumentNo, IdentityId, OutboxEventId, TransactionHandle, UserId,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;

/// 取号仓库端口（写入主权在 platform）。
///
/// 必须与单据创建同事务：`tx` 由用例层传入，本端口不得自行开启事务。
pub trait DocumentSequenceRepository: Send + Sync + std::fmt::Debug {
    /// 取号：`<prefix><YYYYMMDD><serial>`，流水超过 9999 自然扩位（C23）。
    fn next_document_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        prefix: &'a str,
        business_date: NaiveDate,
    ) -> BoxFuture<'a, Result<DocumentNo, AppError>>;
}

/// 审计结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditResult {
    Ok,
    Failed,
}

impl AuditResult {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
        }
    }
}

/// 一条审计记录（只追加，不更新、不删除）。
///
/// `object_id` 是跨表多态引用（订单/退款单/券批次/权限组…），因此用裸 `i64`。
#[derive(Debug, Clone)]
pub struct AuditEntry {
    pub actor_user_id: Option<UserId>,
    /// 操作者身份描述，如 `staff:SP000001`；不记录凭据。
    pub actor_identity: Option<String>,
    pub action: String,
    pub object_type: String,
    pub object_id: Option<i64>,
    pub before_data: Option<Value>,
    pub after_data: Option<Value>,
    pub result: AuditResult,
    pub request_id: Option<String>,
}

impl AuditEntry {
    /// 成功审计的最小构造：动作 + 对象 + 操作者。
    #[must_use]
    pub fn ok(
        action: impl Into<String>,
        object_type: impl Into<String>,
        object_id: Option<i64>,
    ) -> Self {
        Self {
            actor_user_id: None,
            actor_identity: None,
            action: action.into(),
            object_type: object_type.into(),
            object_id,
            before_data: None,
            after_data: None,
            result: AuditResult::Ok,
            request_id: None,
        }
    }
}

/// 掩码键名归一化：小写并去掉 `_` 与 `-`，兼容 `private_key` / `private-key` 等写法。
#[must_use]
pub fn normalize_mask_key(key: &str) -> String {
    key.chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// 是否为密钥类键名（归一化后匹配 `privatekey` / `apikey` / `sessionkey` / `nonce` 等）。
///
/// 同时排除 ID、计数与布尔开关等非敏感元数据：`api_key_id`、`token_count`、
/// `password_reset_required` 都只是标识/统计/开关，不能整值遮成 `***`。
#[must_use]
pub fn is_sensitive_key(key: &str) -> bool {
    let normalized = normalize_mask_key(key);
    if normalized.is_empty() {
        return false;
    }
    let has_secret_marker = [
        "privatekey",
        "apikey",
        "sessionkey",
        "accesskey",
        "secretkey",
        "nonce",
        "token",
        "password",
        "passwd",
        "secret",
        "cipher",
        "credential",
        "authorization",
    ]
    .iter()
    .any(|marker| normalized.contains(marker));
    if !has_secret_marker {
        return false;
    }
    // 命中密钥词根后，再排除 ID、计数与布尔开关等非敏感元数据：
    // api_key_id / token_count / password_reset_required 均不应整值遮罩。
    !(normalized.ends_with("id")
        || normalized.ends_with("count")
        || normalized.ends_with("total")
        || normalized.ends_with("length")
        || normalized.ends_with("size")
        || normalized.ends_with("required")
        || normalized.ends_with("enabled")
        || normalized.ends_with("disabled")
        || normalized.ends_with("expired"))
}

/// 是否为手机号类键名。
fn is_phone_key(key: &str) -> bool {
    let normalized = normalize_mask_key(key);
    if normalized.ends_with("model") || normalized.ends_with("count") {
        return false;
    }
    matches!(
        normalized.as_str(),
        "phone" | "mobile" | "mobileno" | "mobilephone" | "tel" | "telno" | "telephone"
    ) || normalized.ends_with("phone")
        || normalized.ends_with("phoneno")
        || normalized.ends_with("phonenumber")
        || normalized.ends_with("mobile")
        || normalized.ends_with("mobileno")
}

/// 是否为付款账户类键名（含业务真实键 `account` / `pay_account` / `bank_card`）。
fn is_account_key(key: &str) -> bool {
    let normalized = normalize_mask_key(key);
    if normalized == "account" {
        return true;
    }
    if normalized.ends_with("id") {
        return false;
    }
    // 注意：`account` / `paymentaccount` 等本身以 `count` 结尾，不能按 `count` 误排除。
    if normalized.ends_with("count") && !normalized.ends_with("account") {
        return false;
    }
    matches!(
        normalized.as_str(),
        "account" | "card" | "payaccount" | "bankcard" | "bankcardno" | "iban"
    ) || normalized.ends_with("account")
        || [
            "accountno",
            "accountnumber",
            "bankaccount",
            "paymentaccount",
            "payeeaccount",
            "payeraccount",
            "payaccount",
            "bankcard",
            "cardno",
            "cardnumber",
            "iban",
        ]
        .iter()
        .any(|marker| normalized.contains(marker))
}

/// 手机号脱敏：保留前 3 后 4，其余替换为 `****`；过短直接 `***`。
fn mask_phone_value(value: &Value) -> Value {
    match value {
        Value::String(raw) => {
            let chars: Vec<char> = raw.chars().collect();
            if chars.len() >= 7 {
                let head: String = chars.iter().take(3).collect();
                let tail: String = chars.iter().skip(chars.len() - 4).collect();
                Value::String(format!("{head}****{tail}"))
            } else {
                Value::String("***".to_owned())
            }
        }
        Value::Null => Value::Null,
        _ => Value::String("***".to_owned()),
    }
}

/// 付款账户脱敏：保留后 4 位，其余用 `****` 遮盖；非字符串整值 `***`。
fn mask_account_value(value: &Value) -> Value {
    match value {
        Value::String(raw) => {
            let chars: Vec<char> = raw.chars().collect();
            if chars.len() >= 4 {
                let tail: String = chars.iter().skip(chars.len() - 4).collect();
                Value::String(format!("****{tail}"))
            } else {
                Value::String("***".to_owned())
            }
        }
        Value::Null => Value::Null,
        _ => Value::String("***".to_owned()),
    }
}

/// 递归脱敏密钥与 PII（手机号、付款账户）；字符串若为 JSON 对象/数组则递归解析后再脱敏。
#[must_use]
pub fn mask_audit_secrets(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut masked = serde_json::Map::with_capacity(map.len());
            for (key, item) in map {
                if is_sensitive_key(key) {
                    masked.insert(key.clone(), Value::String("***".to_owned()));
                } else if is_phone_key(key) {
                    masked.insert(key.clone(), mask_phone_value(item));
                } else if is_account_key(key) {
                    masked.insert(key.clone(), mask_account_value(item));
                } else {
                    masked.insert(key.clone(), mask_audit_secrets(item));
                }
            }
            Value::Object(masked)
        }
        Value::Array(items) => Value::Array(items.iter().map(mask_audit_secrets).collect()),
        Value::String(raw) => {
            let trimmed = raw.trim();
            let looks_like_json = (trimmed.starts_with('{') && trimmed.ends_with('}'))
                || (trimmed.starts_with('[') && trimmed.ends_with(']'));
            if looks_like_json {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    return mask_audit_secrets(&parsed);
                }
            }
            value.clone()
        }
        other => other.clone(),
    }
}

/// 成本类键名（与各模块 R12 `cost_visible` 保护集对齐）。
///
/// - 通用：含 `cost` / `profit`；
/// - 采购：`price_diff_cent`、`price_diff`；
/// - 售后退货：`restock_value`、`restock_unit_cost`；
/// - 库存作业（stock_ops）：`amount`（调拨/差异金额）、`received_amount`、`loss_value`、`unit_cost`、`total_cost`；
/// - 报表/批次：`cost_*`、`cost_total`、`cost_value_cent*`。
///
/// 排除 `cost_visible` 一类开关字段；`amount_cent` 等通用销售金额不在此列，避免误伤。
#[must_use]
pub fn is_cost_key(key: &str) -> bool {
    let normalized = normalize_mask_key(key);
    if normalized.contains("visible") || normalized == "canviewcost" {
        return false;
    }
    normalized.contains("cost")
        || normalized.contains("profit")
        || normalized.starts_with("pricediff")
        || normalized.starts_with("restockvalue")
        || normalized == "lossvalue"
        || normalized == "amount"
        || normalized == "receivedamount"
}

fn redact_cost_fields(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut redacted = serde_json::Map::with_capacity(map.len());
            for (key, item) in map {
                if is_cost_key(key) {
                    redacted.insert(key.clone(), Value::Null);
                } else {
                    redacted.insert(key.clone(), redact_cost_fields(item));
                }
            }
            Value::Object(redacted)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_cost_fields).collect()),
        other => other.clone(),
    }
}

/// 读面脱敏：先脱敏密钥/PII；未满足成本可见双条件时把成本类字段置为 null。
#[must_use]
pub fn redact_audit_payload(value: &Value, cost_visible: bool) -> Value {
    let masked = mask_audit_secrets(value);
    if cost_visible {
        masked
    } else {
        redact_cost_fields(&masked)
    }
}

/// 审计日志查询筛选（S18；默认 30 天窗口由用例层注入）。
#[derive(Debug, Clone, Default)]
pub struct AuditLogFilter {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub actor_user_id: Option<i64>,
    pub action: Option<String>,
    pub object_type: Option<String>,
    pub object_id: Option<i64>,
    pub result: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 审计日志一条（S18；`before_data/after_data` 由用例层按密钥字段掩码后再输出）。
#[derive(Debug, Clone, PartialEq)]
pub struct AuditLogRecord {
    pub id: i64,
    pub actor_user_id: Option<i64>,
    pub actor_identity: Option<String>,
    pub action: String,
    pub object_type: String,
    pub object_id: Option<i64>,
    pub before_data: Option<Value>,
    pub after_data: Option<Value>,
    pub result: String,
    pub request_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// 审计仓库端口。
pub trait AuditRepository: Send + Sync + std::fmt::Debug {
    /// 追加一条审计（库层已对运行账号收回 UPDATE/DELETE）。
    fn append<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        entry: &'a AuditEntry,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 操作日志列表（S18，只读，默认 30 天窗口由调用方注入筛选）。
    fn list_audit_logs<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _filter: &'a AuditLogFilter,
    ) -> BoxFuture<'a, Result<(Vec<AuditLogRecord>, i64), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::list_audit_logs")) })
    }

    /// 操作日志详情（S18，只读）。
    fn find_audit_log<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _id: i64,
    ) -> BoxFuture<'a, Result<Option<AuditLogRecord>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::find_audit_log")) })
    }
}

/// 幂等键占位结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyOutcome {
    /// 首次使用：已占位，调用方继续执行，成功后必须回填响应。
    Proceed,
    /// 同键同参：直接返回首次结果（不再执行业务）。
    Replay {
        response_code: i32,
        response_body: Value,
    },
    /// 同键不同参：409 `IDEMPOTENCY_KEY_REUSED`。
    Conflict,
}

/// 两阶段幂等占位结果（M4-04 在线发起/重试：先提交占位与业务单，再外部 IO 后回填）。
///
/// 与 [`IdempotencyOutcome`] 的唯一差别：读到同摘要但 `response_body` 为空的占位时
/// 返回 `InFlight` 而不是 500，由调用方返回已有业务单（P2-1）。
/// 批量短事务租约：必须覆盖单条事务上限（`statement_timeout=30s`）并留足余量，
/// 续租按 [`BATCH_RENEW_INTERVAL_SECONDS`] 节流（每 20 秒最多续一次）。
pub const BATCH_LEASE_SECONDS: i64 = 60;
/// 批量处理续租节流阈值（秒）。
pub const BATCH_RENEW_INTERVAL_SECONDS: i64 = 20;
/// 退款/外部渠道 IO 类长租约（秒）：渠道确认 10–30s 常见，留足重试与对账窗口。
pub const REFUND_LEASE_SECONDS: i64 = 300;
/// 单阶段（同事务占位+回填）与默认两阶段租约。
pub const DEFAULT_LEASE_SECONDS: i64 = 60;

#[derive(Debug, Clone, PartialEq)]
pub enum TwoPhaseClaimOutcome {
    /// 占位成功；`claim_id` 是本次占位行主键（fencing token），后续回填/续租/释放必须携带。
    Proceed {
        claim_id: i64,
    },
    Replay {
        response_code: i32,
        response_body: Value,
    },
    Conflict,
    InFlight,
}

/// 幂等仓库端口（`idempotency_keys` 的唯一写入口）。
///
/// 幂等键按操作者隔离：唯一键是 `(scope, key, actor_identity_id)`，
/// 不同身份用同一个 key 互不影响，也不会读到对方的响应（评审 N2）。
pub trait IdempotencyRepository: Send + Sync + std::fmt::Debug {
    /// 占位：同键同摘要且未过期 → `Replay`；同键不同摘要 → `Conflict`；否则 `Proceed`。
    /// 过期行在占位前按 `(scope, key, actor)` 就地清理。
    fn claim<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
    ) -> BoxFuture<'a, Result<IdempotencyOutcome, AppError>>;

    /// 两阶段占位（M4-04 P2-1）：同摘要且响应未回填时返回 `InFlight`。
    fn claim_two_phase<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        request_hash: &'a str,
        lease_seconds: i64,
    ) -> BoxFuture<'a, Result<TwoPhaseClaimOutcome, AppError>> {
        let _ = lease_seconds;
        Box::pin(async move {
            Ok(
                match self.claim(tx, actor, scope, key, request_hash).await? {
                    IdempotencyOutcome::Proceed => TwoPhaseClaimOutcome::Proceed { claim_id: 0 },
                    IdempotencyOutcome::Replay {
                        response_code,
                        response_body,
                    } => TwoPhaseClaimOutcome::Replay {
                        response_code,
                        response_body,
                    },
                    IdempotencyOutcome::Conflict => TwoPhaseClaimOutcome::Conflict,
                },
            )
        })
    }

    /// 回填首次结果。只有占位成功的那次请求可以回填。
    fn save_response<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
        response_code: i32,
        response_body: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 释放「已占位但未回填响应」的行：占位后确定失败（如渠道明确拒绝）时调用，
    /// 让同一 `Idempotency-Key` 重试可以重新执行，而不是撞上「占位缺少首次响应」。
    /// 返回受影响行数；已回填的首次结果不会被删除。
    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &'a str,
        key: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 续租尚未回填响应的占位（旧接口，仅用于无所有权信息的兼容调用）。
    fn renew<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Ok(0) })
    }

    /// 按占位行 `id + request_hash` fencing 回填首次结果；返回受影响行数，
    /// `0` 表示占位已被接管/删除/已回填（调用方必须视为租约丢失并受控退出）。
    #[allow(clippy::too_many_arguments)]
    fn save_response_owned<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
        _request_hash: &'a str,
        _claim_id: i64,
        _response_code: i32,
        _response_body: &'a Value,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("save_response_owned")) })
    }

    /// 按 `id + request_hash` fencing 释放自己那一次占位；不得删除后来者新占位。
    #[allow(clippy::too_many_arguments)]
    fn release_owned<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
        _request_hash: &'a str,
        _claim_id: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("release_owned")) })
    }

    /// 按 `id + request_hash` fencing 续租：只要行仍归自己（即使刚好过期但未被接管）
    /// 就顺延；返回 `0` 表示已失去所有权。
    #[allow(clippy::too_many_arguments)]
    fn renew_owned<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
        _request_hash: &'a str,
        _claim_id: i64,
        _lease_seconds: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("renew_owned")) })
    }
}

/// 待投递事件（写入侧）。
#[derive(Debug, Clone)]
pub struct NewOutboxEvent<'a> {
    pub event_type: &'a str,
    pub aggregate_type: &'a str,
    pub aggregate_id: i64,
    pub payload: Value,
    /// 异步级幂等键：同一事件重复入队只会落一条。
    pub dedupe_key: Option<&'a str>,
}

/// 已认领的事件（消费侧）。
#[derive(Debug, Clone)]
pub struct OutboxEvent {
    pub id: OutboxEventId,
    pub event_type: String,
    pub aggregate_type: String,
    pub aggregate_id: i64,
    pub payload: Value,
    pub attempts: i32,
}

/// outbox 仓库端口。
pub trait OutboxRepository: Send + Sync + std::fmt::Debug {
    /// 入队。`dedupe_key` 冲突时返回 `None`（事件已存在，不重复写）。
    fn enqueue<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        event: NewOutboxEvent<'a>,
    ) -> BoxFuture<'a, Result<Option<OutboxEventId>, AppError>>;

    /// 租约认领：只取到期的 `pending` 与租约超时的 `processing`，并置为 `processing`。
    ///
    /// 认领必须单独提交，之后的处理在事务外进行（事务内不发任何外部 IO）。
    /// 认领时 `attempts` 自增，返回值里的 `attempts` 即本次租约的**令牌**。
    fn claim_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner: &'a str,
        limit: i64,
        lease_seconds: i64,
    ) -> BoxFuture<'a, Result<Vec<OutboxEvent>, AppError>>;

    /// 标记完成。
    ///
    /// 回写必须同时满足 `lease_owner = owner`、`status = 'processing'`、
    /// `attempts = lease_attempts`：`attempts` 是认领时拿到的令牌，租约过期被他人
    /// 重认领后令牌已变，原持有者即使 owner 相同也写不进去（防越期回写）。
    fn mark_done<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner: &'a str,
        id: OutboxEventId,
        lease_attempts: i32,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 标记失败：退避后再试，超过上限置 `failed`。同样校验 owner + 令牌。
    fn mark_failed<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner: &'a str,
        id: OutboxEventId,
        lease_attempts: i32,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// 限频判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitOutcome {
    pub allowed: bool,
    /// 当前窗口内已记录的次数（含本次）。
    pub hits: i32,
    /// 距窗口结束的秒数，用于 429 的 `Retry-After`。
    pub retry_after_seconds: u64,
}

/// 限频计数端口。**自己提交事务**（ADR-002 D3），只做计数，不认识业务。
pub trait RateLimitRepository: Send + Sync + std::fmt::Debug {
    /// 固定窗口计数：窗口按 `window_seconds` 对齐到 Unix 时间轴。
    /// 超过 `limit` 时返回 `allowed = false`，但仍计数（用于监控）。
    fn hit_fixed_window<'a>(
        &'a self,
        subject: &'a str,
        action: &'a str,
        window_seconds: u64,
        limit: i32,
    ) -> BoxFuture<'a, Result<RateLimitOutcome, AppError>>;

    /// 只读当前窗口计数（不增加）。无记录返回 `None`。
    ///
    /// 登录用它实现「先判锁、再验口令」：锁定期内即使口令正确也直接 429，
    /// 且不会因为成功登录也计数。
    fn peek_fixed_window<'a>(
        &'a self,
        subject: &'a str,
        action: &'a str,
        window_seconds: u64,
    ) -> BoxFuture<'a, Result<Option<RateLimitOutcome>, AppError>>;

    /// 清零某主体/动作的计数（登录成功后调用）。
    fn clear_window<'a>(
        &'a self,
        subject: &'a str,
        action: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// platform 门面。
#[derive(Debug, Clone)]
pub struct PlatformFacade {
    sequence: Arc<dyn DocumentSequenceRepository>,
    audit: Arc<dyn AuditRepository>,
    idempotency: Arc<dyn IdempotencyRepository>,
    outbox: Arc<dyn OutboxRepository>,
    rate_limit: Arc<dyn RateLimitRepository>,
}

impl PlatformFacade {
    #[must_use]
    pub fn new(
        sequence: Arc<dyn DocumentSequenceRepository>,
        audit: Arc<dyn AuditRepository>,
        idempotency: Arc<dyn IdempotencyRepository>,
        outbox: Arc<dyn OutboxRepository>,
        rate_limit: Arc<dyn RateLimitRepository>,
    ) -> Self {
        Self {
            sequence,
            audit,
            idempotency,
            outbox,
            rate_limit,
        }
    }

    /// 取号。必须与单据创建同事务，取号失败不回收复用（C23）。
    pub async fn next_document_no(
        &self,
        tx: &mut dyn TransactionHandle,
        prefix: &str,
        business_date: NaiveDate,
    ) -> Result<DocumentNo, AppError> {
        self.sequence
            .next_document_no(tx, prefix, business_date)
            .await
    }

    /// 请求级幂等占位：同键同参重放首次结果，同键不同参 409。
    pub async fn claim_idempotency(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<IdempotencyOutcome, AppError> {
        self.idempotency
            .claim(tx, actor, scope, key, request_hash)
            .await
    }

    /// 两阶段幂等占位（M4-04 P2-1）：窗口内同键同参返回 `InFlight`。
    pub async fn claim_idempotency_two_phase(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
        lease_seconds: i64,
    ) -> Result<TwoPhaseClaimOutcome, AppError> {
        self.idempotency
            .claim_two_phase(tx, actor, scope, key, request_hash, lease_seconds)
            .await
    }

    /// 回填首次结果（与业务写入同事务）。
    pub async fn save_idempotent_response(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
        response_code: i32,
        response_body: &Value,
    ) -> Result<(), AppError> {
        self.idempotency
            .save_response(tx, actor, scope, key, response_code, response_body)
            .await
    }

    /// 释放尚未回填响应的幂等占位（确定失败时调用，同键重试可重新执行）。
    pub async fn release_idempotency(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
    ) -> Result<u64, AppError> {
        self.idempotency.release(tx, actor, scope, key).await
    }

    /// 续租尚未回填响应的幂等占位（短租约顺延）。
    pub async fn renew_idempotency(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
    ) -> Result<u64, AppError> {
        self.idempotency.renew(tx, actor, scope, key).await
    }

    /// 按 `claim_id + request_hash` fencing 回填首次结果；返回 0 表示租约已丢失。
    #[allow(clippy::too_many_arguments)]
    pub async fn save_idempotent_response_owned(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
        claim_id: i64,
        response_code: i32,
        response_body: &Value,
    ) -> Result<u64, AppError> {
        self.idempotency
            .save_response_owned(
                tx,
                actor,
                scope,
                key,
                request_hash,
                claim_id,
                response_code,
                response_body,
            )
            .await
    }

    /// 按 `claim_id + request_hash` fencing 释放自己那一次占位。
    #[allow(clippy::too_many_arguments)]
    pub async fn release_idempotency_owned(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
        claim_id: i64,
    ) -> Result<u64, AppError> {
        self.idempotency
            .release_owned(tx, actor, scope, key, request_hash, claim_id)
            .await
    }

    /// 按 `claim_id + request_hash` fencing 续租；返回 0 表示租约已丢失。
    #[allow(clippy::too_many_arguments)]
    pub async fn renew_idempotency_owned(
        &self,
        tx: &mut dyn TransactionHandle,
        actor: IdentityId,
        scope: &str,
        key: &str,
        request_hash: &str,
        claim_id: i64,
        lease_seconds: i64,
    ) -> Result<u64, AppError> {
        self.idempotency
            .renew_owned(tx, actor, scope, key, request_hash, claim_id, lease_seconds)
            .await
    }

    /// 审计只追加（`audit_logs` 对运行账号只授予 INSERT/SELECT）。
    pub async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        entry: &AuditEntry,
    ) -> Result<(), AppError> {
        // 写入侧同步脱敏：密钥与 PII 不落在明文日志里。
        let mut sanitized = entry.clone();
        sanitized.before_data = entry.before_data.as_ref().map(mask_audit_secrets);
        sanitized.after_data = entry.after_data.as_ref().map(mask_audit_secrets);
        self.audit.append(tx, &sanitized).await
    }

    /// 操作日志列表（S18，只读）。
    pub async fn list_audit_logs(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &AuditLogFilter,
    ) -> Result<(Vec<AuditLogRecord>, i64), AppError> {
        self.audit.list_audit_logs(tx, filter).await
    }

    /// 操作日志详情（S18，只读）。
    pub async fn find_audit_log(
        &self,
        tx: &mut dyn TransactionHandle,
        id: i64,
    ) -> Result<Option<AuditLogRecord>, AppError> {
        self.audit.find_audit_log(tx, id).await
    }

    /// 写入 outbox 事件（与业务写入同事务；事务内不发外部 IO）。
    pub async fn enqueue_event(
        &self,
        tx: &mut dyn TransactionHandle,
        event: NewOutboxEvent<'_>,
    ) -> Result<Option<OutboxEventId>, AppError> {
        self.outbox.enqueue(tx, event).await
    }

    /// 认领一批待投递事件（单独提交，之后在事务外处理）。
    pub async fn claim_events(
        &self,
        tx: &mut dyn TransactionHandle,
        owner: &str,
        limit: i64,
        lease_seconds: i64,
    ) -> Result<Vec<OutboxEvent>, AppError> {
        self.outbox
            .claim_batch(tx, owner, limit, lease_seconds)
            .await
    }

    /// 标记事件完成（校验租约归属 + 认领令牌）。
    pub async fn mark_event_done(
        &self,
        tx: &mut dyn TransactionHandle,
        owner: &str,
        id: OutboxEventId,
        lease_attempts: i32,
    ) -> Result<(), AppError> {
        self.outbox.mark_done(tx, owner, id, lease_attempts).await
    }

    /// 标记事件失败（含退避与上限，校验租约归属 + 认领令牌）。
    pub async fn mark_event_failed(
        &self,
        tx: &mut dyn TransactionHandle,
        owner: &str,
        id: OutboxEventId,
        lease_attempts: i32,
    ) -> Result<(), AppError> {
        self.outbox.mark_failed(tx, owner, id, lease_attempts).await
    }

    /// 限频计数（ADR-002 D2：低频写动作固定窗口 60s）。
    pub async fn hit_rate_limit(
        &self,
        subject: &str,
        action: &str,
        window_seconds: u64,
        limit: i32,
    ) -> Result<RateLimitOutcome, AppError> {
        self.rate_limit
            .hit_fixed_window(subject, action, window_seconds, limit)
            .await
    }

    /// 只读窗口计数：用于「先判锁、再验口令」，成功登录不计数。
    pub async fn peek_rate_limit(
        &self,
        subject: &str,
        action: &str,
        window_seconds: u64,
    ) -> Result<Option<RateLimitOutcome>, AppError> {
        self.rate_limit
            .peek_fixed_window(subject, action, window_seconds)
            .await
    }

    /// 登录成功后清零失败计数。
    pub async fn clear_rate_limit(&self, subject: &str, action: &str) -> Result<(), AppError> {
        self.rate_limit.clear_window(subject, action).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn audit_entry_defaults_to_success_and_has_no_credentials() {
        let entry = AuditEntry::ok("price.change", "customer_price", Some(9));

        assert_eq!(entry.result.as_str(), "ok");
        assert_eq!(entry.action, "price.change");
        assert!(entry.before_data.is_none());
        assert!(entry.request_id.is_none());
    }

    #[test]
    fn idempotency_outcome_is_comparable() {
        assert_eq!(IdempotencyOutcome::Proceed, IdempotencyOutcome::Proceed);
        assert_ne!(IdempotencyOutcome::Conflict, IdempotencyOutcome::Proceed);
    }

    #[test]
    fn audit_mask_covers_real_business_keys_without_metadata_false_positives() {
        let payload = json!({
            "account": "6222020200001234567",
            "mobile_no": "13800138000",
            "pay_account": "6222000011112222",
            "bank_card": "6222333344445555",
            "payment_account": "1234567890123456",
            "api_key_id": "key_123",
            "token_count": 42,
            "password_reset_required": true,
            "phone_model": "iPhone 15",
            "password": "secret",
            "access_token": "tok"
        });
        let masked = mask_audit_secrets(&payload);
        assert_eq!(masked["account"], "****4567");
        assert_eq!(masked["mobile_no"], "138****8000");
        assert_eq!(masked["pay_account"], "****2222");
        assert_eq!(masked["bank_card"], "****5555");
        assert_eq!(masked["payment_account"], "****3456");
        // 非敏感标识/计数/开关/型号不得误伤
        assert_eq!(masked["api_key_id"], "key_123");
        assert_eq!(masked["token_count"], 42);
        assert_eq!(masked["password_reset_required"], true);
        assert_eq!(masked["phone_model"], "iPhone 15");
        // 真正密钥仍整值遮罩
        assert_eq!(masked["password"], "***");
        assert_eq!(masked["access_token"], "***");
    }

    #[test]
    fn audit_cost_mask_aligns_with_cost_visible_protected_fields() {
        let payload = json!({
            "price_diff_cent": 300,
            "restock_value": "78.00000000",
            "unit_cost": 100,
            "total_cost": 200,
            "amount": 999,
            "received_amount": 100,
            "loss_value": 5,
            "amount_cent": 123,
            "cost_visible": true,
            "can_view_cost": true
        });
        let hidden = redact_audit_payload(&payload, false);
        for field in [
            "price_diff_cent",
            "restock_value",
            "unit_cost",
            "total_cost",
            "amount",
            "received_amount",
            "loss_value",
        ] {
            assert!(
                hidden[field].is_null(),
                "{field} 必须按成本字段遮蔽：{hidden}"
            );
        }
        // 通用销售金额与开关不属于成本保护集，不得误伤
        assert_eq!(hidden["amount_cent"], 123);
        assert_eq!(hidden["cost_visible"], true);
        assert_eq!(
            hidden["can_view_cost"], true,
            "权限开关原值必须留在审计里：{hidden}"
        );

        let visible = redact_audit_payload(&payload, true);
        assert_eq!(visible["price_diff_cent"], 300);
        assert_eq!(visible["restock_value"], "78.00000000");
    }

    #[test]
    fn audit_cost_mask_covers_manual_stock_in_cost_keys() {
        let payload = json!({
            "doc_no": "SG202612250001",
            "total_cost_cent": 3600,
            "items": [{
                "sku_unit_id": 1,
                "unit_cost_cent": 300,
                "line_cost_cent": 3600
            }]
        });
        let hidden = redact_audit_payload(&payload, false);
        assert!(hidden["total_cost_cent"].is_null());
        assert!(hidden["items"][0]["unit_cost_cent"].is_null());
        assert!(hidden["items"][0]["line_cost_cent"].is_null());
        assert_eq!(hidden["doc_no"], "SG202612250001");
        let visible = redact_audit_payload(&payload, true);
        assert_eq!(visible["total_cost_cent"], 3600);
        assert_eq!(visible["items"][0]["unit_cost_cent"], 300);
        assert_eq!(visible["items"][0]["line_cost_cent"], 3600);
    }
}

/// 期初导入类型（C29 / §13.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    Customer,
    Product,
    OpeningStock,
    Receivable,
}

impl ImportKind {
    pub const ALL: [Self; 4] = [
        Self::Customer,
        Self::Product,
        Self::OpeningStock,
        Self::Receivable,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Product => "product",
            Self::OpeningStock => "opening_stock",
            Self::Receivable => "receivable",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == raw)
    }
}

impl std::fmt::Display for ImportKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 导入批次视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBatchView {
    pub batch_id: i64,
    pub batch_no: String,
    pub kind: String,
    pub status: String,
    pub total_rows: i32,
    pub success_rows: i32,
    pub failed_rows: i32,
}

impl ImportBatchView {
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.status == "succeeded"
    }
}

/// 导入行视图（失败行下载用）。
#[derive(Debug, Clone, PartialEq)]
pub struct ImportRowView {
    pub row_no: i32,
    pub payload: Value,
    pub status: String,
    pub error_reason: Option<String>,
}

/// 导入台账端口（`import_batches` / `import_rows` 的唯一写入口）。
pub trait ImportRepository: Send + Sync + std::fmt::Debug {
    /// 先落台账再执行业务：返回批次 id 与逐行 id（顺序与入参一致），便于按行过账与回填。
    fn create_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
        kind: ImportKind,
        rows: &'a [Value],
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<(i64, Vec<i64>), AppError>>;

    fn mark_row<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        row_id: i64,
        ok: bool,
        reason: Option<&'a str>,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    fn complete_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        succeeded: bool,
        success_rows: i32,
        failed_rows: i32,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    fn find_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<ImportBatchView>, AppError>>;

    fn rows<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_id: i64,
        only_failed: bool,
    ) -> BoxFuture<'a, Result<Vec<ImportRowView>, AppError>>;
}

/// 导入台账门面。
#[derive(Debug, Clone)]
pub struct ImportFacade {
    repo: Arc<dyn ImportRepository>,
}

impl ImportFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn ImportRepository>) -> Self {
        Self { repo }
    }

    pub async fn create_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_no: &str,
        kind: ImportKind,
        rows: &[Value],
        actor_user_id: Option<UserId>,
    ) -> Result<(i64, Vec<i64>), AppError> {
        if rows.is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "rows",
                "导入文件没有数据行",
            )]));
        }
        self.repo
            .create_batch(tx, batch_no, kind, rows, actor_user_id)
            .await
    }

    pub async fn mark_row(
        &self,
        tx: &mut dyn TransactionHandle,
        row_id: i64,
        ok: bool,
        reason: Option<&str>,
    ) -> Result<(), AppError> {
        self.repo.mark_row(tx, row_id, ok, reason).await
    }

    pub async fn complete_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        succeeded: bool,
        success_rows: i32,
        failed_rows: i32,
    ) -> Result<(), AppError> {
        self.repo
            .complete_batch(tx, batch_id, succeeded, success_rows, failed_rows)
            .await
    }

    pub async fn find_batch(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_no: &str,
    ) -> Result<Option<ImportBatchView>, AppError> {
        self.repo.find_batch(tx, batch_no).await
    }

    pub async fn rows(
        &self,
        tx: &mut dyn TransactionHandle,
        batch_id: i64,
        only_failed: bool,
    ) -> Result<Vec<ImportRowView>, AppError> {
        self.repo.rows(tx, batch_id, only_failed).await
    }
}
