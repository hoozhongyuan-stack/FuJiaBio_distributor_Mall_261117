//! 基础档案用例（M3-11）：配送员档案、回收商品档案。
//!
//! - 授权：配送员档案 `delivery.manage`；回收商品档案 `catalog.edit`（复用，全店范围）；
//! - 配送员停用前校验无在途任务（`pending_delivery` / `delivering`），有则 409；
//! - 停用配送员不可被派单/抢单（派单 422 `COURIER_UNAVAILABLE`，抢单/进厅按身份停用拒绝，
//!   复用 M3-05/M3-06 既有校验）；
//! - 回收商品名称唯一、单价 > 0；停用不影响历史 `recovery_items` 快照，停用后签收
//!   422 `RECOVERY_PRODUCT_DISABLED`（M3-07 既有校验）；
//! - 锁序（AGENTS.md R3）：停用/启用配送员 = `couriers`（`FOR UPDATE`）→ 在途计数（只读）
//!   → 条件更新；回收商品启停 = 单行条件更新，不与签收构成环。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, FieldError, TransactionHandle};
use b2b_modules::{
    AuditEntry, AuditResult, CourierAdminView, DeliveryFacade, IdentityFacade, IdentityKind,
    PlatformFacade, RecoveryProductFacade, RecoveryProductRecord, SessionView,
};
use serde_json::{Value, json};
use tracing::warn;

/// 新建配送员档案请求（`POST /admin/couriers`）。
#[derive(Debug, Clone)]
pub struct CreateCourierRequest {
    pub name: String,
    pub phone: String,
    /// 绑定的 `courier` 身份；为空时按手机号复用/新建用户与身份再绑定。
    pub identity_id: Option<i64>,
    pub request_id: Option<String>,
}

/// 新建回收商品请求（`POST /admin/recovery-products`）。
#[derive(Debug, Clone)]
pub struct CreateRecoveryProductRequest {
    pub name: String,
    pub unit_name: String,
    pub unit_price_cent: i64,
    pub request_id: Option<String>,
}

/// 基础档案用例。
#[derive(Clone)]
pub struct ArchiveWorkflow {
    uow: Arc<dyn UnitOfWork>,
    platform: Arc<PlatformFacade>,
    identity: Arc<IdentityFacade>,
    delivery: Arc<DeliveryFacade>,
    recovery: Arc<RecoveryProductFacade>,
}

impl ArchiveWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        platform: Arc<PlatformFacade>,
        identity: Arc<IdentityFacade>,
        delivery: Arc<DeliveryFacade>,
        recovery: Arc<RecoveryProductFacade>,
    ) -> Self {
        Self {
            uow,
            platform,
            identity,
            delivery,
            recovery,
        }
    }

    /// 配送员档案列表（契约 `GET /admin/couriers`，返回数组）。
    pub async fn list_couriers(
        &self,
        session: Option<&SessionView>,
        status: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "delivery.manage")?;
        validate_courier_status_filter(status)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let items = self.delivery.list_couriers(&mut *tx, status).await?;
            Ok(Value::Array(
                items.iter().map(courier_json).collect::<Vec<_>>(),
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 新建配送员档案（契约 `POST /admin/couriers`，201）。
    pub async fn create_courier(
        &self,
        session: Option<&SessionView>,
        request: &CreateCourierRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "delivery.manage")?;
        validate_create_courier(request)?;
        let name = request.name.trim();
        let phone = request.phone.trim();

        let mut tx = self.uow.begin().await?;
        let result = async {
            // `couriers.phone` 暂未加 DB 唯一约束（本片不加迁移，见交接说明「后续迁移决策」）：
            // 事务内先做唯一冲突预检，覆盖顺序创建/同事务重复；并发下：
            // - 同手机号走自动身份路径时，最终落到同一 `identity_id`，由 `couriers.identity_id`
            //   唯一约束兜底（23505 → 422 `field=identity_id`）；
            // - 显式传入不同 `identity_id` 但同手机号的并发创建目前无 DB 约束可兜底，
            //   待后续迁移为 `couriers.phone` 增加唯一约束后消除。
            if self
                .delivery
                .find_courier_by_phone(&mut *tx, phone)
                .await?
                .is_some()
            {
                return Err(AppError::Validation(vec![FieldError::new(
                    "phone",
                    "该手机号已绑定配送员档案",
                )]));
            }
            let binding = match request.identity_id {
                Some(identity_id) => {
                    let binding = self
                        .delivery
                        .find_identity_binding(&mut *tx, identity_id)
                        .await?
                        .ok_or_else(|| {
                            AppError::Validation(vec![FieldError::new(
                                "identity_id",
                                "配送员身份不存在",
                            )])
                        })?;
                    if binding.kind != "courier" {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "identity_id",
                            "绑定的身份不是配送员身份",
                        )]));
                    }
                    if binding.status != "active" {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "identity_id",
                            "绑定的配送员身份已停用",
                        )]));
                    }
                    if binding.courier_id.is_some() {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "identity_id",
                            "该身份已绑定配送员档案",
                        )]));
                    }
                    binding
                }
                None => {
                    // `users`/`identities` 的写入归 identity 模块（R2）：按手机号确保 courier 身份。
                    let (_user_id, identity_id, _created) = self
                        .identity
                        .ensure_courier_identity(&mut *tx, phone)
                        .await?;
                    let binding = self
                        .delivery
                        .find_identity_binding(&mut *tx, identity_id.get())
                        .await?
                        .ok_or_else(|| {
                            AppError::Internal("ensure_courier_identity 后未读到身份".to_owned())
                        })?;
                    if binding.courier_id.is_some() {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "phone",
                            "该手机号已绑定配送员档案",
                        )]));
                    }
                    binding
                }
            };
            let created = self
                .delivery
                .create_courier(&mut *tx, binding.identity_id, name, phone)
                .await?;
            let mut audit = AuditEntry::ok("courier.created", "courier", Some(created.courier_id));
            fill_actor(&mut audit, session, request.request_id.as_deref());
            audit.after_data = Some(courier_json(&created));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(courier_json(&created))
        }
        .await;
        finish(tx, result).await
    }

    /// 启停配送员（契约 `PUT /admin/couriers/{courier_id}/status`）。
    pub async fn set_courier_status(
        &self,
        session: Option<&SessionView>,
        courier_id: i64,
        status: &str,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "delivery.manage")?;
        validate_courier_status(status)?;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let current = self
                .delivery
                .lock_courier(&mut *tx, courier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            // 幂等重复设置同一状态：不改库、不写 `courier.status_changed` 审计
            // （无状态变化不写审计，连续停用/启用视为接受）。
            if current.status == status {
                return Ok(courier_json(&current));
            }
            if status == "disabled" {
                let active = self
                    .delivery
                    .count_active_tasks(&mut *tx, courier_id)
                    .await?;
                if active > 0 {
                    return Err(AppError::StateConflict {
                        current_status: current.status.clone(),
                        allowed_actions: Vec::new(),
                    });
                }
            }
            if !self
                .delivery
                .set_courier_status(&mut *tx, courier_id, &current.status, status)
                .await?
            {
                let latest = self.delivery.find_courier(&mut *tx, courier_id).await?;
                return Err(AppError::StateConflict {
                    current_status: latest.map_or(current.status, |view| view.status),
                    allowed_actions: Vec::new(),
                });
            }
            let updated = self
                .delivery
                .find_courier(&mut *tx, courier_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let mut audit = AuditEntry::ok("courier.status_changed", "courier", Some(courier_id));
            fill_actor(&mut audit, session, request_id);
            audit.before_data = Some(json!({ "status": current.status }));
            audit.after_data = Some(json!({ "status": updated.status }));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(courier_json(&updated))
        }
        .await;
        finish(tx, result).await
    }

    /// 回收商品档案列表（契约 `GET /admin/recovery-products`，返回数组）。
    pub async fn list_recovery_products(
        &self,
        session: Option<&SessionView>,
        status: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "catalog.edit")?;
        validate_recovery_status_filter(status)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let items = self.recovery.list_products(&mut *tx, status).await?;
            Ok(Value::Array(
                items.iter().map(recovery_product_json).collect::<Vec<_>>(),
            ))
        }
        .await;
        finish(tx, result).await
    }

    /// 新建回收商品（契约 `POST /admin/recovery-products`，201）。
    pub async fn create_recovery_product(
        &self,
        session: Option<&SessionView>,
        request: &CreateRecoveryProductRequest,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "catalog.edit")?;
        validate_create_recovery(request)?;
        let name = request.name.trim();
        let unit_name = request.unit_name.trim();

        let mut tx = self.uow.begin().await?;
        let result = async {
            if self
                .recovery
                .find_product_by_name(&mut *tx, name)
                .await?
                .is_some()
            {
                return Err(AppError::Validation(vec![FieldError::new(
                    "name",
                    "回收商品名称已存在",
                )]));
            }
            let created = self
                .recovery
                .create_product(&mut *tx, name, unit_name, request.unit_price_cent)
                .await?;
            let mut audit = AuditEntry::ok(
                "recovery_product.created",
                "recovery_product",
                Some(created.recovery_product_id),
            );
            fill_actor(&mut audit, session, request.request_id.as_deref());
            audit.after_data = Some(recovery_product_json(&created));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(recovery_product_json(&created))
        }
        .await;
        finish(tx, result).await
    }

    /// 启停回收商品（契约 `PUT /admin/recovery-products/{product_id}/status`）。
    pub async fn set_recovery_product_status(
        &self,
        session: Option<&SessionView>,
        product_id: i64,
        status: &str,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_permission(session, "catalog.edit")?;
        validate_recovery_status(status)?;

        let mut tx = self.uow.begin().await?;
        let result = async {
            let current = self
                .recovery
                .find_product(&mut *tx, product_id)
                .await?
                .ok_or(AppError::NotFound)?;
            // 幂等重复设置同一状态：不改库、不写 `recovery_product.status_changed` 审计
            // （无状态变化不写审计，连续停用/启用视为接受）。
            if current.status == status {
                return Ok(recovery_product_json(&current));
            }
            if !self
                .recovery
                .set_product_status(&mut *tx, product_id, &current.status, status)
                .await?
            {
                let latest = self.recovery.find_product(&mut *tx, product_id).await?;
                return Err(AppError::StateConflict {
                    current_status: latest.map_or(current.status, |product| product.status),
                    allowed_actions: Vec::new(),
                });
            }
            let updated = self
                .recovery
                .find_product(&mut *tx, product_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let mut audit = AuditEntry::ok(
                "recovery_product.status_changed",
                "recovery_product",
                Some(product_id),
            );
            fill_actor(&mut audit, session, request_id);
            audit.before_data = Some(json!({ "status": current.status }));
            audit.after_data = Some(json!({ "status": updated.status }));
            self.platform.append_audit(&mut *tx, &audit).await?;
            Ok(recovery_product_json(&updated))
        }
        .await;
        finish(tx, result).await
    }
}

fn ensure_permission(session: &SessionView, permission: &str) -> Result<(), AppError> {
    if session.session.identity_kind == IdentityKind::Customer
        || !session.group.has_permission(permission)
    {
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

fn validate_courier_status_filter(status: Option<&str>) -> Result<(), AppError> {
    if let Some(value) = status {
        if !matches!(value, "active" | "disabled") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "配送员状态只能是 active / disabled",
            )]));
        }
    }
    Ok(())
}

fn validate_courier_status(status: &str) -> Result<(), AppError> {
    if !matches!(status, "active" | "disabled") {
        return Err(AppError::Validation(vec![FieldError::new(
            "status",
            "配送员状态只能是 active / disabled",
        )]));
    }
    Ok(())
}

fn validate_create_courier(request: &CreateCourierRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.name.trim().is_empty() {
        errors.push(FieldError::new("name", "配送员姓名不能为空"));
    }
    if request.phone.trim().is_empty() {
        errors.push(FieldError::new("phone", "配送员手机号不能为空"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_recovery_status_filter(status: Option<&str>) -> Result<(), AppError> {
    if let Some(value) = status {
        if !matches!(value, "on" | "off") {
            return Err(AppError::Validation(vec![FieldError::new(
                "status",
                "回收商品状态只能是 on / off",
            )]));
        }
    }
    Ok(())
}

fn validate_recovery_status(status: &str) -> Result<(), AppError> {
    if !matches!(status, "on" | "off") {
        return Err(AppError::Validation(vec![FieldError::new(
            "status",
            "回收商品状态只能是 on / off",
        )]));
    }
    Ok(())
}

fn validate_create_recovery(request: &CreateRecoveryProductRequest) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if request.name.trim().is_empty() {
        errors.push(FieldError::new("name", "回收商品名称不能为空"));
    }
    if request.unit_name.trim().is_empty() {
        errors.push(FieldError::new("unit_name", "回收单位不能为空"));
    }
    if request.unit_price_cent <= 0 {
        errors.push(FieldError::new("unit_price_cent", "回收单价必须大于 0"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// 契约 `Courier`（M3-11 档案视图）。
#[must_use]
pub fn courier_json(view: &CourierAdminView) -> Value {
    json!({
        "courier_id": view.courier_id,
        "name": view.name,
        "phone": view.phone,
        "identity_id": view.identity_id.get(),
        "status": view.status,
        "identity_status": view.identity_status,
        "active_task_count": view.active_task_count,
    })
}

/// 契约 `RecoveryProduct`。
#[must_use]
pub fn recovery_product_json(product: &RecoveryProductRecord) -> Value {
    json!({
        "recovery_product_id": product.recovery_product_id,
        "name": product.name,
        "unit_name": product.unit_name,
        "unit_price_cent": product.unit_price_cent,
        "status": product.status,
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
                warn!(error = %rollback_err, "档案用例失败后回滚也失败");
            }
            Err(err)
        }
    }
}
