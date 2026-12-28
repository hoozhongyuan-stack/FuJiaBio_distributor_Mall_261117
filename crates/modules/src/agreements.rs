//! 协议与版本模块（B3/S10）：`agreements` / `agreement_versions` 的唯一写入主权。
//!
//! - 协议主档 `agreements` 由迁移预置（`register` / `privacy`），本模块只读；
//! - 版本 `agreement_versions` 不可变内容：新建草稿、发布（同事务把旧 `published` 置
//!   `archived`）、下线（`published → archived`）；仅 `status`/`published_at` 可写，
//!   正文与标题不可改（库层列级授权兜底）；
//! - 同一协议最多一版 `published`：部分唯一索引 `ux_agreement_published` 兜底，
//!   23505 由适配器翻译为 409 `STATE_CONFLICT`；
//! - 正文 `content_html` 的清洗由用例层调用既有 `sanitize_detail_html` 完成，本层只存取；
//! - 本层不开事务、不写审计、不判权限（均由用例层编排）。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, TransactionHandle};
use chrono::{DateTime, Utc};

/// 协议主档（契约 `Agreement` 基础字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgreementRecord {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

/// 协议版本（契约 `AgreementVersion`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgreementVersionRecord {
    pub id: i64,
    pub agreement_id: i64,
    pub version_no: i32,
    pub title: String,
    pub content_html: String,
    /// `draft` / `published` / `archived`。
    pub status: String,
    /// 生效时间（首次发布时间）：草稿为空，归档/下线保留。
    pub published_at: Option<DateTime<Utc>>,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
}

/// 小程序匿名读取结果（仅当前生效版本 + 协议展示名，不含草稿/历史）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicAgreementRecord {
    pub code: String,
    pub name: String,
    pub version_no: i32,
    pub title: String,
    pub content_html: String,
    pub published_at: DateTime<Utc>,
}

/// 协议仓库端口（`agreements` / `agreement_versions` 写入主权）。
pub trait AgreementRepository: Send + Sync + std::fmt::Debug {
    /// 全部协议主档（按 id 升序）。
    fn list_agreements<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<AgreementRecord>, AppError>>;

    /// 按 code 查协议主档（只读）。
    fn find_agreement_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<AgreementRecord>, AppError>>;

    /// 行锁读协议主档（新建版本 / 发布 / 下线按协议串行化）。
    fn lock_agreement_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<AgreementRecord>, AppError>>;

    /// 协议全部版本（按 `version_no` 降序，最新在前；含正文用于后台追溯）。
    fn list_versions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<Vec<AgreementVersionRecord>, AppError>>;

    /// 按协议 + 版本号读版本（只读）。
    fn find_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<Option<AgreementVersionRecord>, AppError>>;

    /// 行锁读指定版本（发布 / 下线串行化）。
    fn lock_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<Option<AgreementVersionRecord>, AppError>>;

    /// 当前生效版本（`status = 'published'`；最多一条）。
    fn find_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<Option<AgreementVersionRecord>, AppError>>;

    /// 下一个版本号（`COALESCE(max(version_no), 0) + 1`；调用方须已锁协议主档）。
    fn next_version_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<i32, AppError>>;

    /// 新建草稿版本；版本号重复（23505）返回 409 `STATE_CONFLICT`。
    #[allow(clippy::too_many_arguments)]
    fn create_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
        title: &'a str,
        content_html: &'a str,
        created_by: Option<i64>,
    ) -> BoxFuture<'a, Result<AgreementVersionRecord, AppError>>;

    /// 把当前生效版本置 `archived`（发布新版前同事务调用）；返回归档行数。
    fn archive_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>>;

    /// 条件发布草稿（`WHERE ... AND status = 'draft'`）；部分唯一索引冲突（23505）
    /// 翻译为 409 `STATE_CONFLICT`（`current_status = "published"`）。
    fn mark_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 条件下线当前生效版本（`WHERE ... AND status = 'published'` → `archived`）。
    fn mark_archived<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<bool, AppError>>;

    /// 小程序匿名读：按 code 取当前 `published` 版本（无生效版本/协议不存在返回 `None`）。
    fn find_public_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<PublicAgreementRecord>, AppError>>;
}

/// 协议门面。
#[derive(Debug, Clone)]
pub struct AgreementsFacade {
    repo: Arc<dyn AgreementRepository>,
}

impl AgreementsFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn AgreementRepository>) -> Self {
        Self { repo }
    }

    pub async fn list_agreements(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<AgreementRecord>, AppError> {
        self.repo.list_agreements(tx).await
    }

    pub async fn find_agreement_by_code(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<Option<AgreementRecord>, AppError> {
        self.repo.find_agreement_by_code(tx, code).await
    }

    pub async fn lock_agreement_by_code(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<Option<AgreementRecord>, AppError> {
        self.repo.lock_agreement_by_code(tx, code).await
    }

    pub async fn list_versions(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> Result<Vec<AgreementVersionRecord>, AppError> {
        self.repo.list_versions(tx, agreement_id).await
    }

    pub async fn find_version(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> Result<Option<AgreementVersionRecord>, AppError> {
        self.repo.find_version(tx, agreement_id, version_no).await
    }

    pub async fn lock_version(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> Result<Option<AgreementVersionRecord>, AppError> {
        self.repo.lock_version(tx, agreement_id, version_no).await
    }

    pub async fn find_published(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> Result<Option<AgreementVersionRecord>, AppError> {
        self.repo.find_published(tx, agreement_id).await
    }

    pub async fn next_version_no(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> Result<i32, AppError> {
        self.repo.next_version_no(tx, agreement_id).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_version(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
        title: &str,
        content_html: &str,
        created_by: Option<i64>,
    ) -> Result<AgreementVersionRecord, AppError> {
        self.repo
            .create_version(
                tx,
                agreement_id,
                version_no,
                title,
                content_html,
                created_by,
            )
            .await
    }

    pub async fn archive_published(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> Result<u64, AppError> {
        self.repo.archive_published(tx, agreement_id).await
    }

    pub async fn mark_published(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> Result<bool, AppError> {
        self.repo.mark_published(tx, agreement_id, version_no).await
    }

    pub async fn mark_archived(
        &self,
        tx: &mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> Result<bool, AppError> {
        self.repo.mark_archived(tx, agreement_id, version_no).await
    }

    pub async fn find_public_published(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<Option<PublicAgreementRecord>, AppError> {
        self.repo.find_public_published(tx, code).await
    }
}
