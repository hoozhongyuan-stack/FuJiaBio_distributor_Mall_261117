//! platform 模块：单号、幂等键、outbox、审计、系统配置。
//!
//! M0 的「能取号、能审计」由本模块承担写入主权；其他模块不得自行拼接单号
//! 或直接写 `audit_logs`（见 `AGENTS.md` 流水只追加约定）。
//!
//! 取号端口 [`DocumentSequenceRepository`] 由 `b2b-adapters` 用
//! `next_document_no()` 数据库函数实现；门面只负责把事务句柄透传下去。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, DocumentNo, TransactionHandle};
use chrono::NaiveDate;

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

/// platform 门面。
#[derive(Debug, Clone)]
pub struct PlatformFacade {
    sequence: Arc<dyn DocumentSequenceRepository>,
}

impl PlatformFacade {
    #[must_use]
    pub fn new(sequence: Arc<dyn DocumentSequenceRepository>) -> Self {
        Self { sequence }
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

    /// 幂等键占位：同键同摘要返回首次结果，同键不同摘要 → 409 `IDEMPOTENCY_KEY_REUSED`。
    /// 返回值为该幂等记录的 id（`idempotency_keys.id`，bigint）。
    pub async fn remember_idempotency(
        &self,
        _key: &str,
        _request_digest: &str,
    ) -> Result<i64, AppError> {
        Err(AppError::NotImplemented("platform::remember_idempotency"))
    }

    /// 审计只追加（`audit_logs` 对运行账号只授予 INSERT/SELECT）。
    ///
    /// `object_id` 是跨表多态引用（订单/退款单/券批次…），因此用裸 `i64` 而非具体 newtype。
    pub async fn append_audit(
        &self,
        _action: &str,
        _object_type: &str,
        _object_id: Option<i64>,
    ) -> Result<(), AppError> {
        Err(AppError::NotImplemented("platform::append_audit"))
    }
}
