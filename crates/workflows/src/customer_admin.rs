//! 客户管理用例：注册申请、审核、归属交接、支付方式、等级、地址、邀请、公司分组统计。
//!
//! 每次都把「拒绝」留给模块门面（状态冲突返回 409 + 平铺错误字段），
//! 用例层只负责事务边界与审计（AGENTS.md R4/R6）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CustomerId, CustomerLevelId, IdentityId, TransactionHandle};
use b2b_modules::{
    AddressInput, AuditEntry, AuditResult, CustomerAddress, CustomerApplicationInput,
    CustomerFacade, CustomerFilter, CustomerLevel, CustomerLevelInput, CustomerProfile,
    CustomerProfileUpdate, CustomerStatus, InviteResolution, OwnershipChange, PaymentMethodSet,
    PlatformFacade, ReviewDecision, ReviewOutcome, SalespersonInvite,
};
use serde_json::json;

use crate::actor::AuditActor;

/// 客户管理用例。
#[derive(Clone)]
pub struct CustomerAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    customer: Arc<CustomerFacade>,
    platform: Arc<PlatformFacade>,
}

/// 注册/重新申请结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationOutcome {
    pub customer_id: CustomerId,
    pub status: CustomerStatus,
    /// D10：邀请归属是否已生效。
    /// `attributed` / `reassigned` / `kept_existing` 均表示归属已生效（reassigned 已把
    /// customers.salesperson_id 改派给新业务员；kept_existing 表示原归属本就是该业务员）；
    /// `no_token` / `invalid_token` / `inactive_salesperson` / `state_not_eligible` 为 false，
    /// 注册仍完成但未写归属。
    pub attribution_applied: bool,
}

impl CustomerAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        customer: Arc<CustomerFacade>,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            customer,
            platform,
        }
    }

    /// 客户提交资料（重复提交只更新同一份申请，不产生第二份档案）。
    pub async fn submit_application(
        &self,
        identity_id: IdentityId,
        input: &CustomerApplicationInput,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<ApplicationOutcome, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let submitted = self
                .customer
                .submit_application(&mut *tx, identity_id, input)
                .await?;
            let customer_id = submitted.customer_id;
            let status = submitted.status;
            let attribution = submitted.invite_attribution;

            let mut entry = AuditEntry::ok(
                "customer.application.submit",
                "customers",
                Some(customer_id.get()),
            );
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.after_data = Some(json!({
                "company_name": input.company_name,
                "group_name": input.group_name,
                "status": status.as_str(),
                "invite_attribution": {
                    "invite_id": attribution.invite_id,
                    "from_salesperson_id": attribution.from_salesperson_id.map(IdentityId::get),
                    "to_salesperson_id": attribution.to_salesperson_id.map(IdentityId::get),
                    "result": attribution.result,
                },
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(ApplicationOutcome {
                customer_id,
                status,
                // D10（B-SEC-1）：attributed/reassigned/kept_existing 均视为归属已生效；
                // reassigned 已改派 salesperson_id，kept_existing 原归属即该业务员，均不应提示「未生效」。
                attribution_applied: matches!(
                    attribution.result,
                    "attributed" | "reassigned" | "kept_existing"
                ),
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 审核：通过时指定等级与支付方式，可分配业务员；驳回必须填原因。
    pub async fn review(
        &self,
        customer_id: CustomerId,
        decision: &ReviewDecision,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<ReviewOutcome, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let outcome = self
                .customer
                .review(&mut *tx, customer_id, decision, actor.user_id)
                .await?;

            let action = match decision {
                ReviewDecision::Approve { .. } => "customer.approve",
                ReviewDecision::Reject { .. } => "customer.reject",
            };
            let mut entry = AuditEntry::ok(action, "customers", Some(customer_id.get()));
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(profile_snapshot(&outcome.before));
            let mut after_data = profile_snapshot(&outcome.after);
            if let Some(object) = after_data.as_object_mut() {
                object.insert(
                    "reject_reason".to_owned(),
                    json!(outcome.after.reject_reason),
                );
                object.insert(
                    "reviewed_by".to_owned(),
                    json!(outcome.reviewed_by.map(|id| id.get())),
                );
                object.insert(
                    "reviewed_at".to_owned(),
                    json!(outcome.reviewed_at.map(|at| at.to_rfc3339())),
                );
            }
            entry.after_data = Some(after_data);
            entry.result = AuditResult::Ok;
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(outcome)
        }
        .await;
        finish(tx, result).await
    }

    /// 客户交接：记录原归属与新归属，原业务员随后失去管理权（U02）。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn transfer(
        &self,
        customer_id: CustomerId,
        to_salesperson_id: IdentityId,
        reason: &str,
        actor: &AuditActor,
        request_id: Option<&str>,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .customer
                .find_by_id(&mut *tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let profile = self
                .customer
                .transfer(
                    &mut *tx,
                    customer_id,
                    to_salesperson_id,
                    reason,
                    actor.user_id,
                    scope_owner,
                )
                .await?;

            let mut entry =
                AuditEntry::ok("customer.transfer", "customers", Some(customer_id.get()));
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(json!({
                "salesperson_id": before.salesperson_id.map(IdentityId::get),
            }));
            entry.after_data = Some(json!({
                "salesperson_id": profile.salesperson_id.map(IdentityId::get),
                "reason": reason,
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(profile)
        }
        .await;
        finish(tx, result).await
    }

    /// 批量设置支付方式：以勾选结果替换所选客户的原设置（PRD §3.3）。
    /// 审计记录操作人、客户列表与前后值。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn replace_payment_methods(
        &self,
        customer_ids: &[CustomerId],
        payment: PaymentMethodSet,
        actor: &AuditActor,
        request_id: Option<&str>,
        scope_owner: Option<IdentityId>,
    ) -> Result<u64, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self.customer.find_by_ids(&mut *tx, customer_ids).await?;
            let unique_ids: std::collections::HashSet<i64> =
                customer_ids.iter().map(|id| id.get()).collect();
            if before.len() != unique_ids.len() {
                return Err(AppError::NotFound);
            }
            let affected = self
                .customer
                .replace_payment_methods(&mut *tx, customer_ids, payment, scope_owner)
                .await?;
            if affected as usize != unique_ids.len() {
                return Err(AppError::NotFound);
            }

            let mut entry = AuditEntry::ok(
                "customer.payment_methods_changed",
                "customers",
                customer_ids.first().map(|id| id.get()),
            );
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(json!({
                "customers": before
                    .iter()
                    .map(|profile| json!({
                        "customer_id": profile.customer_id.get(),
                        "payment_methods": profile.payment.methods(),
                    }))
                    .collect::<Vec<_>>(),
            }));
            entry.after_data = Some(json!({
                "customer_ids": customer_ids.iter().map(|id| id.get()).collect::<Vec<_>>(),
                "payment_methods": payment.methods(),
                "affected": affected,
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;
            Ok(affected)
        }
        .await;
        finish(tx, result).await
    }

    /// 批量读取客户档案（范围校验用）。
    pub async fn profiles_by_ids(
        &self,
        customer_ids: &[CustomerId],
    ) -> Result<Vec<CustomerProfile>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.find_by_ids(&mut *tx, customer_ids).await;
        finish(tx, result).await
    }

    pub async fn list(
        &self,
        filter: &CustomerFilter,
    ) -> Result<(Vec<CustomerProfile>, i64), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.list(&mut *tx, filter).await;
        finish(tx, result).await
    }

    /// 客户本人档案（小程序「我的」）；无档案返回 `None`，由路由层渲染 404。
    pub async fn profile_by_identity(
        &self,
        identity_id: IdentityId,
    ) -> Result<Option<CustomerProfile>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.find_by_identity(&mut *tx, identity_id).await;
        finish(tx, result).await
    }

    /// 客户本人档案（按客户 id）。
    pub async fn profile(
        &self,
        customer_id: CustomerId,
    ) -> Result<Option<CustomerProfile>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.find_by_id(&mut *tx, customer_id).await;
        finish(tx, result).await
    }

    /// 客户自购/代客下单时的有效支付方式：店铺启用 ∩ 客户获准。
    pub async fn effective_payment_methods(
        &self,
        customer_id: CustomerId,
    ) -> Result<PaymentMethodSet, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let shop = self.customer.shop_payment_methods(&mut *tx).await?;
            let profile = self
                .customer
                .find_by_id(&mut *tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if !profile.status.can_purchase() {
                return Err(AppError::CustomerDisabled);
            }
            Ok(shop.intersect(profile.payment))
        }
        .await;
        finish(tx, result).await
    }

    /// 客户详情：档案 + 地址 + 归属变更记录（同一事务只读）。
    pub async fn detail(
        &self,
        customer_id: CustomerId,
    ) -> Result<Option<(CustomerProfile, Vec<CustomerAddress>, Vec<OwnershipChange>)>, AppError>
    {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let Some(profile) = self.customer.find_by_id(&mut *tx, customer_id).await? else {
                return Ok(None);
            };
            let addresses = self.customer.addresses(&mut *tx, customer_id).await?;
            let changes = self
                .customer
                .ownership_changes(&mut *tx, customer_id)
                .await?;
            Ok(Some((profile, addresses, changes)))
        }
        .await;
        finish(tx, result).await
    }

    /// 编辑客户基础资料（公司/门店/分组/联系人/手机号）。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn update_profile(
        &self,
        customer_id: CustomerId,
        input: &CustomerProfileUpdate,
        actor: &AuditActor,
        request_id: Option<&str>,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .customer
                .find_by_id(&mut *tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let profile = self
                .customer
                .update_profile(&mut *tx, customer_id, input, scope_owner)
                .await?;

            let mut entry =
                AuditEntry::ok("customer.updated", "customers", Some(customer_id.get()));
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(json!({
                "company_name": before.company_name,
                "store_short_name": before.store_short_name,
                "group_name": before.group_name,
                "contact_name": before.contact_name,
                "phone": before.phone,
            }));
            entry.after_data = Some(json!({
                "company_name": profile.company_name,
                "store_short_name": profile.store_short_name,
                "group_name": profile.group_name,
                "contact_name": profile.contact_name,
                "phone": profile.phone,
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(profile)
        }
        .await;
        finish(tx, result).await
    }

    /// 启用/停用客户（approved ↔ disabled），写审计 `customer.status_changed`。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn set_status(
        &self,
        customer_id: CustomerId,
        target: CustomerStatus,
        actor: &AuditActor,
        request_id: Option<&str>,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .customer
                .find_by_id(&mut *tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let profile = self
                .customer
                .set_status(&mut *tx, customer_id, target, scope_owner)
                .await?;

            let mut entry = AuditEntry::ok(
                "customer.status_changed",
                "customers",
                Some(customer_id.get()),
            );
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(json!({ "status": before.status.as_str() }));
            entry.after_data = Some(json!({ "status": profile.status.as_str() }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(profile)
        }
        .await;
        finish(tx, result).await
    }

    /// 调整客户等级，写审计 `customer.level_changed`。
    ///
    /// `scope_owner` 非空时在写 SQL 内复核「归属仍属本人」，0 行即拒绝。
    pub async fn assign_level(
        &self,
        customer_id: CustomerId,
        level_id: CustomerLevelId,
        actor: &AuditActor,
        request_id: Option<&str>,
        scope_owner: Option<IdentityId>,
    ) -> Result<CustomerProfile, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .customer
                .find_by_id(&mut *tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let profile = self
                .customer
                .assign_level(&mut *tx, customer_id, level_id, scope_owner)
                .await?;

            let mut entry = AuditEntry::ok(
                "customer.level_changed",
                "customers",
                Some(customer_id.get()),
            );
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(json!({
                "level_id": before.level_id.map(CustomerLevelId::get),
            }));
            entry.after_data = Some(json!({
                "level_id": profile.level_id.map(CustomerLevelId::get),
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(profile)
        }
        .await;
        finish(tx, result).await
    }

    pub async fn levels(&self, active_only: bool) -> Result<Vec<CustomerLevel>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.levels(&mut *tx, active_only).await;
        finish(tx, result).await
    }

    pub async fn upsert_level(
        &self,
        level_id: Option<CustomerLevelId>,
        input: &CustomerLevelInput,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<CustomerLevel, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = match level_id {
                Some(id) => self
                    .customer
                    .levels(&mut *tx, false)
                    .await?
                    .into_iter()
                    .find(|level| level.level_id == id),
                None => None,
            };
            let level = self
                .customer
                .upsert_level(&mut *tx, level_id, input)
                .await?;

            let mut entry = AuditEntry::ok(
                "customer.level_upserted",
                "customer_levels",
                Some(level.level_id.get()),
            );
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = before.as_ref().map(level_snapshot);
            entry.after_data = Some(level_snapshot(&level));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(level)
        }
        .await;
        finish(tx, result).await
    }

    /// 按公司分组名统计客户账号数（U24：按账号计 2，不按分组计 1）。
    ///
    /// `owner` 是数据范围过滤：受限组只能统计自己名下客户（安全复核 M1）。
    pub async fn count_by_group(
        &self,
        group_name: &str,
        owner: Option<IdentityId>,
    ) -> Result<i64, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .count_customers_by_group(&mut *tx, group_name, owner)
            .await;
        finish(tx, result).await
    }

    pub async fn addresses(
        &self,
        customer_id: CustomerId,
    ) -> Result<Vec<CustomerAddress>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.addresses(&mut *tx, customer_id).await;
        finish(tx, result).await
    }

    pub async fn save_address(
        &self,
        customer_id: CustomerId,
        address_id: Option<i64>,
        input: &AddressInput,
    ) -> Result<CustomerAddress, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .save_address(&mut *tx, customer_id, address_id, input)
            .await;
        finish(tx, result).await
    }

    pub async fn delete_address(
        &self,
        customer_id: CustomerId,
        address_id: i64,
    ) -> Result<bool, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .delete_address(&mut *tx, customer_id, address_id)
            .await;
        finish(tx, result).await
    }

    pub async fn set_default_address(
        &self,
        customer_id: CustomerId,
        address_id: i64,
    ) -> Result<CustomerAddress, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .set_default_address(&mut *tx, customer_id, address_id)
            .await;
        finish(tx, result).await
    }

    pub async fn create_invite(
        &self,
        salesperson_id: IdentityId,
        share_target: &str,
        share_ref: Option<&str>,
    ) -> Result<SalespersonInvite, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .create_invite(&mut *tx, salesperson_id, share_target, share_ref)
            .await;
        finish(tx, result).await
    }

    /// 扫码：只记录来源；已有归属不换人（U02）。
    pub async fn resolve_invite(
        &self,
        token: &str,
        user_id: Option<b2b_core::UserId>,
        customer_id: Option<CustomerId>,
    ) -> Result<InviteResolution, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .customer
            .resolve_invite(&mut *tx, token, user_id, customer_id)
            .await;
        finish(tx, result).await
    }

    pub async fn ownership_changes(
        &self,
        customer_id: CustomerId,
    ) -> Result<Vec<OwnershipChange>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.customer.ownership_changes(&mut *tx, customer_id).await;
        finish(tx, result).await
    }
}

fn profile_snapshot(profile: &CustomerProfile) -> serde_json::Value {
    json!({
        "status": profile.status.as_str(),
        "level_id": profile.level_id.map(CustomerLevelId::get),
        "payment_methods": profile.payment.methods(),
        "salesperson_id": profile.salesperson_id.map(IdentityId::get),
    })
}

fn level_snapshot(level: &CustomerLevel) -> serde_json::Value {
    json!({
        "level_id": level.level_id.get(),
        "name": level.name,
        "discount_bps": level.discount_bps,
        "sort_no": level.sort_no,
        "active": level.active,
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
                tracing::warn!(error = %rollback_err, "客户管理用例回滚失败");
            }
            Err(err)
        }
    }
}
