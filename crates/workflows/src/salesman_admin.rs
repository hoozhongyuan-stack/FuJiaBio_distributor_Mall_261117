//! 业务员档案用例（B3/S3）：`/admin/salesmen` CRUD 与启停。
//!
//! - 授权：读写统一 `salesman.manage`（非客户身份 + 授权项；拒绝 403 由路由层写 `access.denied`）；
//! - 数据范围：`salesperson_scope = all` 可看全店；`self`/`assigned` 仅本人档案（fail-closed），
//!   列表分页并注入范围，详情/修改/启停同样校验行归属；
//! - 复用员工/身份体系：建档可按手机号经 `IdentityFacade::ensure_salesperson_identity` 复用/补建
//!   `salesperson` 身份，或显式绑定已有 `salesperson` 身份；同一 `identity_id` 重复建档返回 409；
//! - 停用同步 `identities.status = 'disabled'` 并 bump `auth_version`（旧会话失效，客户指派校验
//!   沿用既有 `ensure_active_salesperson` 拒绝），但**不清**既有客户归属、不写归属变更；
//! - 写接口均写审计（`salesman.created` / `salesman.updated` / `salesman.status_changed`）；
//! - 幂等沿用单条档案写接口惯例（不做请求级幂等键）：重复建档 409，连续设置同一状态不改库、
//!   不写审计，资料修改按 id 自然幂等。
//!
//! 锁序：启停/修改 = `salespeople`（`FOR UPDATE`）→ `identities`（状态同步）；不申请客户/订单锁。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, FieldError, IdentityId, TransactionHandle};
use b2b_modules::{
    AuditEntry, AuditResult, IdentityFacade, IdentityKind, IdentityStatus, PlatformFacade,
    SalespeopleFacade, SalespersonAdminView, SalespersonFilter, SalespersonIdentityBinding,
    SalespersonScope, SessionView,
};
use serde_json::{Value, json};
use tracing::warn;

/// 业务员档案列表请求（`GET /admin/salesmen`）。
#[derive(Debug, Clone, Default)]
pub struct SalesmanListRequest {
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 新建业务员档案请求（`POST /admin/salesmen`）。
#[derive(Debug, Clone)]
pub struct CreateSalesmanRequest {
    pub name: String,
    pub phone: String,
    pub region_text: String,
    pub remark: String,
    /// 绑定的 `salesperson` 身份；为空时按手机号复用/新建用户与身份再绑定。
    pub identity_id: Option<i64>,
    pub request_id: Option<String>,
}

/// 修改业务员档案请求（`PUT /admin/salesmen/{id}`）。
#[derive(Debug, Clone)]
pub struct UpdateSalesmanRequest {
    pub name: String,
    pub phone: String,
    pub region_text: String,
    pub remark: String,
    pub request_id: Option<String>,
}

/// 业务员档案用例。
#[derive(Clone)]
pub struct SalesmanAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    identity: Arc<IdentityFacade>,
    salespeople: Arc<SalespeopleFacade>,
}

impl SalesmanAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        identity: Arc<IdentityFacade>,
        salespeople: Arc<SalespeopleFacade>,
    ) -> Self {
        Self {
            uow,
            platform,
            identity,
            salespeople,
        }
    }

    /// 业务员档案分页列表（`GET /admin/salesmen`）。
    pub async fn list(
        &self,
        session: Option<&SessionView>,
        request: &SalesmanListRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_status_filter(request.status.as_deref())?;
        let (page, page_size) =
            b2b_core::pagination::normalize_page(request.page, request.page_size);
        let filter = SalespersonFilter {
            status: request.status.clone(),
            scope_identity_id: scope_identity_for(session),
            page,
            page_size,
        };
        let mut tx = self.uow.begin().await?;
        let result = async {
            let (items, total) = self.salespeople.list(&mut *tx, &filter).await?;
            Ok(json!({
                "items": items.iter().map(salesperson_json).collect::<Vec<_>>(),
                "meta": { "page": page, "page_size": page_size, "total": total },
            }))
        }
        .await;
        finish(tx, result).await
    }

    /// 新建业务员档案（`POST /admin/salesmen`，201）。
    pub async fn create(
        &self,
        session: Option<&SessionView>,
        request: &CreateSalesmanRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_profile(
            &request.name,
            &request.phone,
            &request.region_text,
            &request.remark,
        )?;
        // 受限业务员范围（self/assigned）不允许新建他人档案：fail-closed。
        if scope_identity_for(session).is_some() {
            return Err(AppError::Forbidden);
        }
        let name = request.name.trim();
        let phone = request.phone.trim();
        let region_text = request.region_text.trim();
        let remark = request.remark.trim();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let binding = match request.identity_id {
                Some(identity_id) => {
                    let binding = self
                        .salespeople
                        .find_identity_binding(&mut *tx, IdentityId::new(identity_id))
                        .await?
                        .ok_or_else(|| {
                            AppError::Validation(vec![FieldError::new(
                                "identity_id",
                                "业务员身份不存在",
                            )])
                        })?;
                    validate_identity_binding(&binding)?;
                    binding
                }
                None => {
                    // `users`/`identities` 的写入归 identity 模块（R2）：按手机号确保 salesperson 身份。
                    let (_user_id, identity_id, _created) = self
                        .identity
                        .ensure_salesperson_identity(&mut *tx, phone)
                        .await?;
                    let binding = self
                        .salespeople
                        .find_identity_binding(&mut *tx, identity_id)
                        .await?
                        .ok_or_else(|| {
                            AppError::Internal(
                                "ensure_salesperson_identity 后未读到身份".to_owned(),
                            )
                        })?;
                    validate_identity_binding(&binding)?;
                    binding
                }
            };

            if binding.salesperson_id.is_some() {
                let existing = self
                    .salespeople
                    .find_by_identity(&mut *tx, binding.identity_id)
                    .await?;
                return Err(duplicate_identity_conflict(
                    existing.as_ref().map(|view| view.status.as_str()),
                ));
            }

            let created = self
                .salespeople
                .create(
                    &mut *tx,
                    binding.identity_id,
                    name,
                    phone,
                    region_text,
                    remark,
                )
                .await?;
            let mut audit = AuditEntry::ok(
                "salesman.created",
                "salesperson",
                Some(created.salesperson_id),
            );
            fill_actor(&mut audit, session, request.request_id.as_deref());
            audit.after_data = Some(salesperson_json(&created));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(salesperson_json(&created))
        }
        .await;
        finish(tx, result).await
    }

    /// 业务员档案详情（`GET /admin/salesmen/{id}`）。
    pub async fn detail(
        &self,
        session: Option<&SessionView>,
        salesperson_id: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        if salesperson_id <= 0 {
            return Err(AppError::NotFound);
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let view = self
                .salespeople
                .find(&mut *tx, salesperson_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_row_in_scope(session, &view)?;
            Ok(salesperson_json(&view))
        }
        .await;
        finish(tx, result).await
    }

    /// 修改业务员档案资料（`PUT /admin/salesmen/{id}`）。
    pub async fn update(
        &self,
        session: Option<&SessionView>,
        salesperson_id: i64,
        request: &UpdateSalesmanRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_profile(
            &request.name,
            &request.phone,
            &request.region_text,
            &request.remark,
        )?;
        if salesperson_id <= 0 {
            return Err(AppError::NotFound);
        }
        let name = request.name.trim();
        let phone = request.phone.trim();
        let region_text = request.region_text.trim();
        let remark = request.remark.trim();

        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .salespeople
                .lock(&mut *tx, salesperson_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_row_in_scope(session, &before)?;
            let affected = self
                .salespeople
                .update_profile(&mut *tx, salesperson_id, name, phone, region_text, remark)
                .await?;
            if affected == 0 {
                return Err(AppError::NotFound);
            }
            let updated = self
                .salespeople
                .find(&mut *tx, salesperson_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let mut audit = AuditEntry::ok("salesman.updated", "salesperson", Some(salesperson_id));
            fill_actor(&mut audit, session, request.request_id.as_deref());
            audit.before_data = Some(salesperson_json(&before));
            audit.after_data = Some(salesperson_json(&updated));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(salesperson_json(&updated))
        }
        .await;
        finish(tx, result).await
    }

    /// 启停业务员档案（`PUT /admin/salesmen/{id}/status`）。
    pub async fn set_status(
        &self,
        session: Option<&SessionView>,
        salesperson_id: i64,
        status: &str,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_manage(session)?;
        validate_status(status)?;
        if salesperson_id <= 0 {
            return Err(AppError::NotFound);
        }

        let mut tx = self.uow.begin().await?;
        let result = async {
            let current = self
                .salespeople
                .lock(&mut *tx, salesperson_id)
                .await?
                .ok_or(AppError::NotFound)?;
            ensure_row_in_scope(session, &current)?;
            let target_identity_status = if status == "disabled" {
                IdentityStatus::Disabled
            } else {
                IdentityStatus::Active
            };
            // 同状态短路必须同时核对档案状态与绑定身份状态：若身份被独立停用/启用
            // （如 /admin/identities/{id}/disable），仍要对齐身份状态并写审计，不能假成功。
            if current.status == status
                && current.identity_status == target_identity_status.as_str()
            {
                return Ok(salesperson_json(&current));
            }
            if current.status != status
                && !self
                    .salespeople
                    .set_status(&mut *tx, salesperson_id, &current.status, status)
                    .await?
            {
                let latest = self.salespeople.find(&mut *tx, salesperson_id).await?;
                return Err(AppError::StateConflict {
                    current_status: latest.map_or(current.status, |view| view.status),
                    allowed_actions: Vec::new(),
                });
            }

            // 同步绑定身份状态：停用后既有客户指派校验（identities.status）拒绝新指派；
            // 旧会话经 bump auth_version 失效。既有客户归属保持不变。
            let identity_changed = self
                .identity
                .set_identity_status(&mut *tx, current.identity_id, target_identity_status)
                .await?;
            if identity_changed > 0 {
                self.identity
                    .bump_auth_version(&mut *tx, current.identity_id)
                    .await?;
            }

            let updated = self
                .salespeople
                .find(&mut *tx, salesperson_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let mut audit = AuditEntry::ok(
                "salesman.status_changed",
                "salesperson",
                Some(salesperson_id),
            );
            fill_actor(&mut audit, session, request_id);
            audit.before_data = Some(json!({
                "status": current.status,
                "identity_status": current.identity_status,
            }));
            audit.after_data = Some(json!({
                "status": updated.status,
                "identity_status": updated.identity_status,
            }));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(salesperson_json(&updated))
        }
        .await;
        finish(tx, result).await
    }
}

/// 后台业务员档案守卫：非客户身份且具备 `salesman.manage`（先判权限再取资源）。
pub(crate) fn ensure_manage(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission("salesman.manage")
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// 业务员数据范围收窄：`all` 不限；`self`/`assigned` 仅本人身份档案（fail-closed）。
pub(crate) fn scope_identity_for(session: &SessionView) -> Option<IdentityId> {
    match session.group.data.salesperson_scope {
        SalespersonScope::All => None,
        SalespersonScope::SelfOnly | SalespersonScope::Assigned => {
            Some(session.session.identity_id)
        }
    }
}

fn ensure_row_in_scope(session: &SessionView, view: &SalespersonAdminView) -> Result<(), AppError> {
    if let Some(owner) = scope_identity_for(session) {
        if view.identity_id != owner {
            return Err(AppError::Forbidden);
        }
    }
    Ok(())
}

fn validate_identity_binding(binding: &SalespersonIdentityBinding) -> Result<(), AppError> {
    if binding.kind != "salesperson" {
        return Err(AppError::Validation(vec![FieldError::new(
            "identity_id",
            "绑定的身份不是业务员身份",
        )]));
    }
    if binding.status != "active" {
        return Err(AppError::Validation(vec![FieldError::new(
            "identity_id",
            "绑定的业务员身份已停用",
        )]));
    }
    Ok(())
}

/// 重复建档统一映射为 409 `STATE_CONFLICT`（`current_status` 为既有档案状态，并发兜底 `exists`）。
fn duplicate_identity_conflict(existing_status: Option<&str>) -> AppError {
    AppError::StateConflict {
        current_status: existing_status.unwrap_or("exists").to_owned(),
        allowed_actions: Vec::new(),
    }
}

fn validate_status_filter(status: Option<&str>) -> Result<(), AppError> {
    if let Some(value) = status {
        if !matches!(value, "active" | "disabled") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "业务员状态只能是 active / disabled",
            )]));
        }
    }
    Ok(())
}

fn validate_status(status: &str) -> Result<(), AppError> {
    if !matches!(status, "active" | "disabled") {
        return Err(AppError::Validation(vec![FieldError::new(
            "status",
            "业务员状态只能是 active / disabled",
        )]));
    }
    Ok(())
}

fn validate_profile(
    name: &str,
    phone: &str,
    region_text: &str,
    remark: &str,
) -> Result<(), AppError> {
    let mut errors = Vec::new();
    let name = name.trim();
    if name.is_empty() {
        errors.push(FieldError::new("name", "业务员姓名不能为空"));
    } else if name.chars().count() > 50 {
        errors.push(FieldError::new("name", "业务员姓名不超过 50 字"));
    }
    let phone = phone.trim();
    if phone.is_empty() {
        errors.push(FieldError::new("phone", "业务员手机号不能为空"));
    } else if phone.chars().count() > 20 {
        errors.push(FieldError::new("phone", "业务员手机号不超过 20 位"));
    }
    if region_text.trim().chars().count() > 100 {
        errors.push(FieldError::new("region_text", "负责区域不超过 100 字"));
    }
    if remark.trim().chars().count() > 500 {
        errors.push(FieldError::new("remark", "备注不超过 500 字"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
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

/// 契约 `Salesperson`。
#[must_use]
pub fn salesperson_json(view: &SalespersonAdminView) -> Value {
    json!({
        "salesperson_id": view.salesperson_id,
        "identity_id": view.identity_id.get(),
        "name": view.name,
        "phone": view.phone,
        "region_text": view.region_text,
        "remark": view.remark,
        "status": view.status,
        "identity_status": view.identity_status,
        "created_at": view.created_at,
        "updated_at": view.updated_at,
    })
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
                warn!(error = %rollback_err, "业务员档案用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_validation_reports_field_errors() {
        let err = validate_profile("   ", "", &"区".repeat(101), &"备".repeat(501)).unwrap_err();
        match err {
            AppError::Validation(fields) => {
                let names = fields
                    .iter()
                    .map(|field| field.field.as_str())
                    .collect::<Vec<_>>();
                assert_eq!(names, vec!["name", "phone", "region_text", "remark"]);
            }
            other => panic!("应为 422 校验错误：{other:?}"),
        }
        assert!(validate_profile("张三", "13800138000", "华南", "老客户").is_ok());
        assert!(validate_profile(&"名".repeat(51), "13800138000", "", "").is_err());
    }

    #[test]
    fn status_validation_maps_to_422_field() {
        for bad in ["", "on", "ACTIVE"] {
            let err = validate_status(bad).unwrap_err();
            assert_eq!(err.http_status(), 422);
            match err {
                AppError::Validation(fields) => {
                    assert_eq!(fields[0].field, "status");
                }
                other => panic!("应为 422：{other:?}"),
            }
        }
        assert!(validate_status("active").is_ok());
        assert!(validate_status("disabled").is_ok());
        assert!(validate_status_filter(None).is_ok());
        assert!(validate_status_filter(Some("disabled")).is_ok());
        assert!(validate_status_filter(Some("unknown")).is_err());
    }

    #[test]
    fn duplicate_identity_maps_to_409_state_conflict() {
        let err = duplicate_identity_conflict(Some("disabled"));
        assert_eq!(err.http_status(), 409);
        assert_eq!(err.code(), "STATE_CONFLICT");
        assert_eq!(
            err.conflict(),
            Some(("disabled", &[][..])),
            "409 必须平铺既有档案状态且无允许动作"
        );

        let fallback = duplicate_identity_conflict(None);
        assert_eq!(fallback.http_status(), 409);
        assert_eq!(
            fallback.conflict().map(|(status, _)| status),
            Some("exists")
        );
    }
}
