//! 协议管理用例（B3/S10）：后台列表/详情/新建版本/发布/下线 + 小程序匿名读取。
//!
//! - 授权：后台读写统一 `agreement.manage`（迁移不回填，引导账号受控授予；拒绝 403 由
//!   路由层写 `access.denied`）；小程序端点无鉴权，只返回当前 `published` 版本；
//! - 正文清洗：富文本 HTML 写侧统一经既有 `sanitize_detail_html` 白名单清洗（不另造清洗器），
//!   小程序读侧再用既有 `sanitize_detail_html_readonly` 兜底；
//! - 版本纪律：仅 `status`/`published_at` 可写，正文与标题不可改（要改只能新建版本；
//!   库层列级授权兜底）；发布新版本同事务把旧版置 `archived`；
//!   下线 = 当前生效版 `published → archived`（保留生效时间，历史可追溯，小程序随即 404）；
//! - 审计：新建/发布/下线各一条（`agreement.version_created` / `agreement.published` /
//!   `agreement.offlined`），只记协议类型、版本号、标题与正文哈希/长度，**不记正文**；
//! - 锁序：事务级 advisory lock（`pg_advisory_xact_lock(hashtext('agreement'), hashtext(code))`）
//!   → `agreement_versions`（FOR UPDATE）；同协议的新建/发布/下线在此排队，不申请订单/库存锁。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, FieldError, TransactionHandle};
use b2b_modules::{
    AgreementRecord, AgreementVersionRecord, AgreementsFacade, AuditEntry, AuditResult,
    IdentityKind, PlatformFacade, SessionView, sanitize_detail_html_bounded,
    sanitize_detail_html_readonly,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::update_permissions::AGREEMENT_MANAGE_PERMISSION;

/// 协议类型闭集（与迁移 `agreements.code` CHECK 对齐）。
pub const AGREEMENT_CODES: [&str; 2] = ["register", "privacy"];
/// 协议标题长度上限（与迁移 CHECK 对齐）。
pub const AGREEMENT_TITLE_MAX_CHARS: usize = 100;
/// 协议正文长度上限（与迁移 CHECK / `MAX_DETAIL_HTML_CHARS` 对齐）。
pub const AGREEMENT_CONTENT_MAX_CHARS: usize = 50_000;

/// 新建协议版本请求（`POST /admin/agreements/{code}/versions`）。
#[derive(Debug, Clone)]
pub struct CreateAgreementVersionRequest {
    pub title: String,
    pub content_html: String,
    pub request_id: Option<String>,
}

/// 小程序匿名读取结果（body + ETag 哈希：公开表示的版本元数据 + 清洗后正文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicAgreementResult {
    pub body: Value,
    pub etag_hash: String,
}

/// 协议类型是否属于闭集（`register` / `privacy`，精确匹配）。
#[must_use]
pub fn is_valid_agreement_code(code: &str) -> bool {
    AGREEMENT_CODES.contains(&code)
}

fn ensure_valid_code(code: &str) -> Result<(), AppError> {
    if is_valid_agreement_code(code) {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

/// 协议管理用例。
#[derive(Clone)]
pub struct AgreementAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    agreements: Arc<AgreementsFacade>,
}

impl AgreementAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        agreements: Arc<AgreementsFacade>,
    ) -> Self {
        Self {
            uow,
            platform,
            agreements,
        }
    }

    /// 后台协议列表（`GET /admin/agreements`）：含各协议当前生效版本摘要。
    pub async fn list(&self, session: Option<&SessionView>) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreements = self.agreements.list_agreements(&mut *tx).await?;
            let mut items = Vec::with_capacity(agreements.len());
            for agreement in &agreements {
                let published = self
                    .agreements
                    .find_published(&mut *tx, agreement.id)
                    .await?;
                items.push(json!({
                    "code": agreement.code,
                    "name": agreement.name,
                    "created_at": agreement.created_at,
                    "current": published
                        .as_ref()
                        .map(|version| version_summary_json(&agreement.code, version)),
                }));
            }
            Ok(json!({ "items": items }))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台协议详情（`GET /admin/agreements/{code}`）：主档 + 当前生效版本（含正文）+ 版本列表。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        code: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        ensure_valid_code(code)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreement = self.require_agreement(&mut *tx, code).await?;
            let versions = self
                .agreements
                .list_versions(&mut *tx, agreement.id)
                .await?;
            let current = versions
                .iter()
                .find(|version| version.status == "published")
                .map(|version| version_json(&agreement.code, version));
            let summaries = versions
                .iter()
                .map(|version| version_summary_with_code(&agreement.code, version))
                .collect::<Vec<_>>();
            Ok(json!({
                "code": agreement.code,
                "name": agreement.name,
                "created_at": agreement.created_at,
                "current": current,
                "versions": summaries,
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台版本历史列表（`GET /admin/agreements/{code}/versions`）。
    pub async fn list_versions(
        &self,
        session: Option<&SessionView>,
        code: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        ensure_valid_code(code)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreement = self.require_agreement(&mut *tx, code).await?;
            let versions = self
                .agreements
                .list_versions(&mut *tx, agreement.id)
                .await?;
            Ok(json!({
                "code": agreement.code,
                "name": agreement.name,
                "items": versions
                    .iter()
                    .map(|version| version_summary_with_code(&agreement.code, version))
                    .collect::<Vec<_>>(),
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 后台版本详情（`GET /admin/agreements/{code}/versions/{version_no}`）：含完整正文。
    pub async fn version_detail(
        &self,
        session: Option<&SessionView>,
        code: &str,
        version_no: i32,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        ensure_valid_code(code)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreement = self.require_agreement(&mut *tx, code).await?;
            let version = self
                .agreements
                .find_version(&mut *tx, agreement.id, version_no)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(version_json(&agreement.code, &version))
        }
        .await;
        finish(tx, result).await
    }

    /// 新建草稿版本（`POST /admin/agreements/{code}/versions`，201）。
    pub async fn create_version(
        &self,
        session: Option<&SessionView>,
        code: &str,
        request: &CreateAgreementVersionRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        ensure_valid_code(code)?;
        let (title, content_html) = validate_version_input(&request.title, &request.content_html)?;
        let content_sha256 = sha256_hex(&content_html);
        let content_chars = content_html.chars().count();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreement = self
                .agreements
                .lock_agreement_by_code(&mut *tx, code)
                .await?
                .ok_or(AppError::NotFound)?;
            let version_no = self
                .agreements
                .next_version_no(&mut *tx, agreement.id)
                .await?;
            let created = self
                .agreements
                .create_version(
                    &mut *tx,
                    agreement.id,
                    version_no,
                    &title,
                    &content_html,
                    Some(session.session.user_id.get()),
                )
                .await?;
            let mut audit = AuditEntry::ok(
                "agreement.version_created",
                "agreement_version",
                Some(created.id),
            );
            fill_actor(&mut audit, session, request.request_id.as_deref());
            audit.after_data = Some(version_audit_data(
                &agreement.code,
                &created,
                &content_sha256,
                content_chars,
            ));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(version_json(&agreement.code, &created))
        }
        .await;
        finish(tx, result).await
    }

    /// 发布草稿版本（`POST /admin/agreements/{code}/versions/{version_no}/publish`）：
    /// 同事务把旧 `published` 置 `archived`，再发布目标版本（部分唯一索引兜底）。
    pub async fn publish(
        &self,
        session: Option<&SessionView>,
        code: &str,
        version_no: i32,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        ensure_valid_code(code)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreement = self
                .agreements
                .lock_agreement_by_code(&mut *tx, code)
                .await?
                .ok_or(AppError::NotFound)?;
            let target = self
                .agreements
                .lock_version(&mut *tx, agreement.id, version_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if target.status != "draft" {
                return Err(state_conflict(
                    &target.status,
                    publish_conflict_actions(&target.status),
                ));
            }
            self.agreements
                .archive_published(&mut *tx, agreement.id)
                .await?;
            let published = self
                .agreements
                .mark_published(&mut *tx, agreement.id, version_no)
                .await?;
            if !published {
                // 锁内不可达；若发生则回读当前状态，仍只返回闭集内状态。
                let status = self
                    .agreements
                    .find_version(&mut *tx, agreement.id, version_no)
                    .await?
                    .map(|version| version.status)
                    .unwrap_or_else(|| "draft".to_owned());
                return Err(state_conflict(&status, publish_conflict_actions(&status)));
            }
            let updated = self
                .agreements
                .find_version(&mut *tx, agreement.id, version_no)
                .await?
                .ok_or_else(|| AppError::Internal("发布后未读到协议版本".to_owned()))?;
            let content_sha256 = sha256_hex(&updated.content_html);
            let content_chars = updated.content_html.chars().count();
            let mut audit =
                AuditEntry::ok("agreement.published", "agreement_version", Some(updated.id));
            fill_actor(&mut audit, session, request_id);
            audit.after_data = Some(version_audit_data(
                &agreement.code,
                &updated,
                &content_sha256,
                content_chars,
            ));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(version_json(&agreement.code, &updated))
        }
        .await;
        finish(tx, result).await
    }

    /// 下线当前生效版本（`POST /admin/agreements/{code}/versions/{version_no}/offline`）：
    /// `published → archived`（保留 `published_at`，历史可追溯；小程序随即 404）。
    pub async fn offline(
        &self,
        session: Option<&SessionView>,
        code: &str,
        version_no: i32,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        ensure_valid_code(code)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let agreement = self
                .agreements
                .lock_agreement_by_code(&mut *tx, code)
                .await?
                .ok_or(AppError::NotFound)?;
            let target = self
                .agreements
                .lock_version(&mut *tx, agreement.id, version_no)
                .await?
                .ok_or(AppError::NotFound)?;
            if target.status != "published" {
                return Err(state_conflict(
                    &target.status,
                    offline_conflict_actions(&target.status),
                ));
            }
            let archived = self
                .agreements
                .mark_archived(&mut *tx, agreement.id, version_no)
                .await?;
            if !archived {
                let status = self
                    .agreements
                    .find_version(&mut *tx, agreement.id, version_no)
                    .await?
                    .map(|version| version.status)
                    .unwrap_or_else(|| "published".to_owned());
                return Err(state_conflict(&status, offline_conflict_actions(&status)));
            }
            let updated = self
                .agreements
                .find_version(&mut *tx, agreement.id, version_no)
                .await?
                .ok_or_else(|| AppError::Internal("下线后未读到协议版本".to_owned()))?;
            let content_sha256 = sha256_hex(&updated.content_html);
            let content_chars = updated.content_html.chars().count();
            let mut audit =
                AuditEntry::ok("agreement.offlined", "agreement_version", Some(updated.id));
            fill_actor(&mut audit, session, request_id);
            audit.after_data = Some(version_audit_data(
                &agreement.code,
                &updated,
                &content_sha256,
                content_chars,
            ));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(version_json(&agreement.code, &updated))
        }
        .await;
        finish(tx, result).await
    }

    /// 小程序匿名读取（`GET /agreements/{code}`）：只返回当前 `published` 版本；
    /// 无生效版本 / 协议不存在返回 404，不泄露草稿与历史。
    /// 非闭集 code 在开事务前直接 404（不落到 SQL）。
    pub async fn public_get(&self, code: &str) -> Result<PublicAgreementResult, AppError> {
        ensure_valid_code(code)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let record = self
                .agreements
                .find_public_published(&mut *tx, code)
                .await?
                .ok_or(AppError::NotFound)?;
            // 读侧只读安全兜底：不改写安全原文，仅剥离脏行里的脚本/事件属性。
            let content_html = sanitize_detail_html_readonly(&record.content_html);
            let etag_hash =
                public_etag_hash(record.version_no, Some(&record.published_at), &content_html);
            let body = json!({
                "code": record.code,
                "name": record.name,
                "version_no": record.version_no,
                "title": record.title,
                "content_html": content_html,
                "published_at": record.published_at,
            });
            Ok(PublicAgreementResult { body, etag_hash })
        }
        .await;
        finish(tx, result).await
    }

    async fn require_agreement(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<AgreementRecord, AppError> {
        self.agreements
            .find_agreement_by_code(tx, code)
            .await?
            .ok_or(AppError::NotFound)
    }
}

/// 版本输入校验与清洗：标题去首尾空白后 1..=100 字（禁控制字符/NUL）；
/// 正文非空、禁 NUL，经既有 `sanitize_detail_html` 白名单清洗后：
/// ① 清洗后不得为空（只含脚本/样式等被剥离内容）；
/// ② 清洗**之后**再判 50000 字符上限（`&` → `&amp;` 等膨胀超限 422 字段级，不静默截断）。
fn validate_version_input(
    raw_title: &str,
    raw_content: &str,
) -> Result<(String, String), AppError> {
    let mut errors = Vec::new();
    let title = raw_title.trim().to_owned();
    let title_chars = title.chars().count();
    if title.is_empty() || title_chars > AGREEMENT_TITLE_MAX_CHARS {
        errors.push(FieldError::new(
            "title",
            format!("标题长度必须在 1 到 {AGREEMENT_TITLE_MAX_CHARS} 个字符之间"),
        ));
    } else if title.contains('\0') || title.chars().any(char::is_control) {
        errors.push(FieldError::new("title", "标题不得包含控制字符或 U+0000"));
    }

    let mut content_html = String::new();
    if raw_content.contains('\0') {
        errors.push(FieldError::new("content_html", "正文不得包含 U+0000"));
    } else if raw_content.trim().is_empty() {
        errors.push(FieldError::new("content_html", "正文不能为空"));
    } else {
        match sanitize_detail_html_bounded(raw_content, AGREEMENT_CONTENT_MAX_CHARS) {
            None => errors.push(FieldError::new(
                "content_html",
                format!("正文经白名单清洗后长度不能超过 {AGREEMENT_CONTENT_MAX_CHARS} 个字符"),
            )),
            Some(clean) if clean.trim().is_empty() => errors.push(FieldError::new(
                "content_html",
                "正文经白名单清洗后为空（不允许只包含脚本/样式等被剥离内容）",
            )),
            Some(clean) => content_html = clean,
        }
    }

    if errors.is_empty() {
        Ok((title, content_html))
    } else {
        Err(AppError::Validation(errors))
    }
}

fn sha256_hex(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 公开读 ETag 哈希：公开表示的版本元数据（`version_no` + `published_at`）+ 清洗后正文。
/// `published_at` 为空时使用固定占位 `"-"`（不会出现 `None` 字符串歧义）。
fn public_etag_hash(
    version_no: i32,
    published_at: Option<&chrono::DateTime<chrono::Utc>>,
    content_html: &str,
) -> String {
    let published = published_at
        .map(|timestamp| timestamp.to_rfc3339())
        .unwrap_or_else(|| "-".to_owned());
    let mut hasher = Sha256::new();
    hasher.update(version_no.to_string().as_bytes());
    hasher.update(b"\n");
    hasher.update(published.as_bytes());
    hasher.update(b"\n");
    hasher.update(content_html.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn version_audit_data(
    code: &str,
    version: &AgreementVersionRecord,
    content_sha256: &str,
    content_chars: usize,
) -> Value {
    // 正文不进审计：只记协议类型、版本号、标题与正文哈希/长度。
    json!({
        "code": code,
        "version_no": version.version_no,
        "title": version.title,
        "status": version.status,
        "published_at": version.published_at,
        "content_sha256": content_sha256,
        "content_chars": content_chars,
    })
}

fn version_json(code: &str, version: &AgreementVersionRecord) -> Value {
    json!({
        "version_id": version.id,
        "code": code,
        "version_no": version.version_no,
        "title": version.title,
        // 后台回显与公开读同口径：库内被 SQL 写脏时仍剥离脚本/事件属性等可执行内容。
        "content_html": sanitize_detail_html_readonly(&version.content_html),
        "status": version.status,
        "published_at": version.published_at,
        "created_by": version.created_by,
        "created_at": version.created_at,
    })
}

/// 409 状态冲突：`current_status` 只用 `draft`/`published`/`archived` 闭集。
fn state_conflict(current_status: &str, allowed_actions: Vec<String>) -> AppError {
    let status = match current_status {
        "draft" | "published" | "archived" => current_status,
        _ => "draft",
    };
    AppError::StateConflict {
        current_status: status.to_owned(),
        allowed_actions,
    }
}

/// 发布冲突时的真实可行动作：仅 `draft` 可发布；已发布/已归档无动作。
fn publish_conflict_actions(status: &str) -> Vec<String> {
    if status == "draft" {
        vec!["publish".to_owned()]
    } else {
        Vec::new()
    }
}

/// 下线冲突时的真实可行动作：草稿可先发布；已归档无动作。
fn offline_conflict_actions(status: &str) -> Vec<String> {
    if status == "draft" {
        vec!["publish".to_owned()]
    } else {
        Vec::new()
    }
}

fn version_summary_json(code: &str, version: &AgreementVersionRecord) -> Value {
    json!({
        "version_id": version.id,
        "code": code,
        "version_no": version.version_no,
        "title": version.title,
        "status": version.status,
        "published_at": version.published_at,
        "created_at": version.created_at,
    })
}

fn version_summary_with_code(code: &str, version: &AgreementVersionRecord) -> Value {
    version_summary_json(code, version)
}

fn ensure_manage(session: &SessionView) -> Result<(), AppError> {
    // 身份边界：协议后台只允许 Staff 身份（即使非 Staff 所在组意外持有 agreement.manage 也拒绝）。
    if session.session.identity_kind != IdentityKind::Staff {
        return Err(AppError::Forbidden);
    }
    if !session.group.has_permission(AGREEMENT_MANAGE_PERMISSION) {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn fill_actor(audit: &mut AuditEntry, session: &SessionView, request_id: Option<&str>) {
    audit.actor_user_id = Some(session.session.user_id);
    audit.actor_identity = Some(format!(
        "{}:{}",
        session.session.identity_kind.as_str(),
        session.session.identity_code
    ));
    audit.result = AuditResult::Ok;
    audit.request_id = request_id.map(str::to_owned);
}

async fn finish<T>(
    tx: Box<dyn TransactionHandle>,
    result: Result<T, AppError>,
) -> Result<T, AppError> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(err) => {
            if let Err(rollback_err) = tx.rollback().await {
                warn!(error = %rollback_err, "协议用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_input_is_sanitized_with_existing_whitelist() {
        let dirty = r#"<p>欢迎注册</p><script>alert(1)</script><img src="/api/v1/files/1" onerror="alert(2)"><a href="javascript:alert(3)">点我</a>"#;
        let (title, clean) = validate_version_input("  注册协议  ", dirty).expect("合法输入");
        assert_eq!(title, "注册协议");
        assert!(!clean.contains("<script"), "script 必须剥离：{clean}");
        assert!(!clean.contains("onerror"), "onerror 必须剥离：{clean}");
        assert!(
            !clean.contains("javascript:"),
            "javascript: 必须剥离：{clean}"
        );
        assert!(clean.contains("<p>欢迎注册</p>"));
    }

    #[test]
    fn version_input_rejects_blank_or_oversized_or_script_only() {
        assert!(validate_version_input("  ", "<p>x</p>").is_err());
        assert!(validate_version_input("标题", "   ").is_err());
        assert!(validate_version_input("标题", "<script>alert(1)</script>").is_err());
        assert!(validate_version_input("标题", "bad\0text").is_err());
        let long = "a".repeat(AGREEMENT_CONTENT_MAX_CHARS + 1);
        assert!(validate_version_input("标题", &long).is_err());
        assert!(validate_version_input(&"t".repeat(101), "<p>x</p>").is_err());
    }

    #[test]
    fn version_input_rejects_expansion_over_limit_after_sanitize() {
        // 原文 12000 字（未超 50000），但每个 `&` 清洗成 `&amp;` 后 60000 字 > 50000 → 422。
        let expanded = "&".repeat(12_000);
        let err = validate_version_input("标题", &expanded).unwrap_err();
        match err {
            AppError::Validation(fields) => {
                assert!(
                    fields.iter().any(|field| field.field == "content_html"),
                    "膨胀超限应指向 content_html：{fields:?}"
                );
            }
            other => panic!("应为 422 Validation：{other:?}"),
        }
        // 边界：10000 个 `&` → 50000 字恰好不超限，允许通过。
        let boundary = "&".repeat(10_000);
        let (_, clean) = validate_version_input("标题", &boundary).expect("恰好 50000 字应允许");
        assert_eq!(clean.chars().count(), AGREEMENT_CONTENT_MAX_CHARS);
    }

    #[test]
    fn public_etag_hash_covers_version_metadata_and_content_without_none_ambiguity() {
        let base = public_etag_hash(1, None, "<p>same</p>");
        assert_eq!(base, public_etag_hash(1, None, "<p>same</p>"));
        assert_ne!(base, public_etag_hash(2, None, "<p>same</p>"));
        let published = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .expect("时间")
            .with_timezone(&chrono::Utc);
        assert_ne!(
            base,
            public_etag_hash(1, Some(&published), "<p>same</p>"),
            "published_at 变化应改变 ETag"
        );
        assert_ne!(
            base,
            public_etag_hash(1, None, "<p>other</p>"),
            "正文变化应改变 ETag"
        );
        assert!(
            !base.contains("None"),
            "空 published_at 不得引入 None 字符串歧义：{base}"
        );
        assert_eq!(base.len(), 64);
    }

    #[test]
    fn content_hash_is_stable_and_audit_payload_has_no_body() {
        let hash = sha256_hex("<p>hello</p>");
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, sha256_hex("<p>hello</p>"));
        assert_ne!(hash, sha256_hex("<p>hello2</p>"));

        let version = AgreementVersionRecord {
            id: 1,
            agreement_id: 1,
            version_no: 1,
            title: "注册协议".to_owned(),
            content_html: "<p>secret-body</p>".to_owned(),
            status: "draft".to_owned(),
            published_at: None,
            created_by: Some(1),
            created_at: chrono::Utc::now(),
        };
        let audit = version_audit_data("register", &version, &hash, 20);
        assert!(
            !audit.to_string().contains("secret-body"),
            "审计不得包含正文"
        );
        assert_eq!(audit["code"], "register");
        assert_eq!(audit["version_no"], 1);
        assert_eq!(audit["content_sha256"], hash);
    }
}
