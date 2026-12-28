//! 营销用例（M2-12/13 前端所需）：我的券、自领、后台券配置。
//!
//! 授权判定留在 HTTP 层（`marketing.view` / `marketing.edit`），本层只做业务编排：
//! 领券的幂等三层（请求键 + 每人限领 + 行锁余量）与券配置状态迁移。
//!
//! 锁序（AGENTS.md R3）：领券 = `coupons`（`FOR UPDATE`）→ `coupon_instances`（INSERT）；
//! 改券状态 = `coupons`（`FOR UPDATE`）→ 条件更新。

use std::sync::Arc;

use b2b_core::auth::sha256_hex;
use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, Clock, CustomerId, FieldError, IdentityId, ShopTimeZone, TransactionHandle,
};
use b2b_modules::marketing::sanitize_plain_text;
use b2b_modules::{
    AuditEntry, AuditResult, CouponBatchPreview, CouponBatchView, CouponConfigView, CouponFacade,
    DecorationComponentInput, DecorationPageInput, DecorationSlotInput, DecorationSlotKind,
    DecorationSlotView, IdempotencyOutcome, IdentityKind, InvoiceFacade, MaterialGroupChange,
    MaterialGroupView, MaterialView, MyCouponView, NewCouponBatch, NewCouponConfig, NewOutboxEvent,
    PageComponentView, PageVersionView, PageView, PlatformFacade, PublishedPageView, SessionView,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

/// 领券幂等作用域（与 `idempotency_keys.scope` 一致）。
pub const CLAIM_COUPON_SCOPE: &str = "coupon.claim";
/// 定向发放批次幂等作用域。
pub const ISSUE_COUPON_BATCH_SCOPE: &str = "coupon_batch.issue";
/// 撤回定向发放批次幂等作用域。
pub const WITHDRAW_COUPON_BATCH_SCOPE: &str = "coupon_batch.withdraw";
/// 定向发放批次号前缀（契约示例 `FF202612150001`）。
pub const COUPON_BATCH_PREFIX: &str = "FF";
/// 微页面发布幂等作用域。
pub const PAGE_PUBLISH_SCOPE: &str = "page.publish";
/// 微页面回滚幂等作用域。
pub const PAGE_ROLLBACK_SCOPE: &str = "page.rollback";
/// 素材登记幂等作用域（M5-02）。
pub const MATERIAL_CREATE_SCOPE: &str = "material.create";

/// 创建定向发放批次请求（路由层转换）。
#[derive(Debug, Clone)]
pub struct IssueCouponBatchRequest {
    pub coupon_id: i64,
    pub target_type: String,
    pub target_ref: Option<String>,
    pub customer_ids: Option<Vec<i64>>,
}

/// 撤回定向发放批次请求。
#[derive(Debug, Clone)]
pub struct WithdrawCouponBatchRequest {
    pub batch_no: String,
    pub reason: String,
}

/// 营销用例。
#[derive(Clone)]
pub struct MarketingWorkflow {
    uow: Arc<dyn UnitOfWork>,
    coupons: Arc<CouponFacade>,
    platform: Arc<PlatformFacade>,
    invoices: Arc<InvoiceFacade>,
    clock: Arc<dyn Clock>,
    shop_tz: ShopTimeZone,
}

impl MarketingWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        coupons: Arc<CouponFacade>,
        platform: Arc<PlatformFacade>,
        invoices: Arc<InvoiceFacade>,
        clock: Arc<dyn Clock>,
        shop_tz: ShopTimeZone,
    ) -> Self {
        Self {
            uow,
            coupons,
            platform,
            invoices,
            clock,
            shop_tz,
        }
    }

    /// 定向发放批次列表（`coupon_id`/`status` 可空）。
    pub async fn list_batches(
        &self,
        coupon_id: Option<i64>,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total) = self
            .coupons
            .list_batches(&mut *tx, coupon_id, status, page, page_size)
            .await?;
        commit(tx).await?;
        Ok(json!({
            "items": items.iter().map(coupon_batch_json).collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
        }))
    }

    /// 定向发放批次详情。
    pub async fn batch_detail(&self, batch_no: &str) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let batch = self.coupons.find_batch(&mut *tx, batch_no).await?;
        commit(tx).await?;
        batch
            .as_ref()
            .map(coupon_batch_json)
            .ok_or(AppError::NotFound)
    }

    /// 定向发放只读预览（不取号、不写库、不占名额；403/409/422 与发放同口径）。
    pub async fn preview_batch(
        &self,
        request: &IssueCouponBatchRequest,
    ) -> Result<Value, AppError> {
        let now = self.clock.now();
        let mut customer_ids = request.customer_ids.clone().unwrap_or_default();
        customer_ids.sort_unstable();
        customer_ids.dedup();
        let target_ref = request
            .target_ref
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let input = NewCouponBatch {
            batch_no: String::new(),
            coupon_id: request.coupon_id,
            target_type: request.target_type.clone(),
            target_ref,
            customer_ids,
            issued_by: 0,
        };
        let mut tx = self.uow.begin().await?;
        let preview = self.coupons.preview_batch(&mut *tx, &input, now).await?;
        commit(tx).await?;
        Ok(coupon_batch_preview_json(&preview))
    }

    /// 创建定向发放批次并立即发放（幂等 + 取号 + 审计；锁序见 AGENTS.md R3）。
    pub async fn issue_batch(
        &self,
        session: Option<&SessionView>,
        request: &IssueCouponBatchRequest,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let business_date = self.shop_tz.business_date(now);
        let mut customer_ids = request.customer_ids.clone().unwrap_or_default();
        customer_ids.sort_unstable();
        customer_ids.dedup();
        let target_ref = request
            .target_ref
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let request_hash = quote_version_hash(&json!({
            "coupon_id": request.coupon_id,
            "target_type": request.target_type,
            "target_ref": target_ref,
            "customer_ids": customer_ids,
        }));

        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    ISSUE_COUPON_BATCH_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let batch_no = self
                .platform
                .next_document_no(&mut *tx, COUPON_BATCH_PREFIX, business_date)
                .await?
                .as_str()
                .to_owned();
            let input = NewCouponBatch {
                batch_no,
                coupon_id: request.coupon_id,
                target_type: request.target_type.clone(),
                target_ref: target_ref.clone(),
                customer_ids,
                issued_by: session.session.user_id.get(),
            };
            let batch = self.coupons.issue_batch(&mut *tx, &input, now).await?;
            let body = coupon_batch_json(&batch);
            self.append_audit(
                &mut *tx,
                session,
                "coupon_batch.issued",
                "coupon_batch",
                batch.batch_id,
                json!({
                    "batch_no": batch.batch_no,
                    "coupon_id": batch.coupon_id,
                    "target_type": batch.target_type,
                    "target_ref": batch.target_ref,
                    "target_count": batch.target_count,
                    "deducted_qty": batch.deducted_qty,
                    "success_count": batch.success_count,
                    "fail_count": batch.fail_count,
                }),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    ISSUE_COUPON_BATCH_SCOPE,
                    idempotency_key,
                    201,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                commit(tx).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 撤回定向发放批次（Q08；幂等 + 审计）。
    pub async fn withdraw_batch(
        &self,
        session: Option<&SessionView>,
        request: &WithdrawCouponBatchRequest,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let reason = request.reason.trim();
        if reason.is_empty() {
            return Err(AppError::Validation(vec![FieldError::new(
                "reason",
                "撤回原因不能为空",
            )]));
        }
        if reason.chars().count() > 200 {
            return Err(AppError::Validation(vec![FieldError::new(
                "reason",
                "撤回原因不超过 200 字",
            )]));
        }
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "batch_no": request.batch_no,
            "reason": reason,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    WITHDRAW_COUPON_BATCH_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let batch = self
                .coupons
                .withdraw_batch(&mut *tx, &request.batch_no, reason, now)
                .await?;
            let body = coupon_batch_json(&batch);
            self.append_audit(
                &mut *tx,
                session,
                "coupon_batch.withdrawn",
                "coupon_batch",
                batch.batch_id,
                json!({
                    "batch_no": batch.batch_no,
                    "coupon_id": batch.coupon_id,
                    "reason": reason,
                    "fail_count": batch.fail_count,
                    "restored_qty": batch.restored_qty,
                    "voided_instances": batch.voided_instances,
                    "occupied_skipped": batch.occupied_skipped,
                    "used_untouched": batch.used_untouched,
                }),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    WITHDRAW_COUPON_BATCH_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                commit(tx).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        action: &str,
        object_type: &str,
        object_id: i64,
        after_data: Value,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok(action, object_type, Some(object_id));
        entry.actor_user_id = Some(session.session.user_id);
        entry.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        entry.after_data = Some(after_data);
        entry.result = AuditResult::Ok;
        self.platform.append_audit(tx, &entry).await
    }

    /// 我的券；`status` 按契约取 `available` / `used` / `expired`，缺省返回全部。
    pub async fn my_coupons(
        &self,
        customer_id: CustomerId,
        status: Option<&str>,
    ) -> Result<Value, AppError> {
        if let Some(value) = status {
            if !matches!(value, "available" | "used" | "expired") {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "status",
                    "只支持 available / used / expired",
                )]));
            }
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let rows = self.coupons.my_coupons(&mut *tx, customer_id, now).await?;
        commit(tx).await?;
        let items = rows
            .iter()
            .filter(|row| match status {
                None => true,
                // 「可用」要求实例状态可用且未过期；过期但未被打标的实例也算已过期。
                Some("available") => row.status == "available" && row.expires_at > now,
                Some("used") => row.status == "used",
                Some("expired") => row.status == "expired" || row.expires_at <= now,
                Some(_) => false,
            })
            .map(coupon_instance_json)
            .collect::<Vec<_>>();
        Ok(json!({ "items": items }))
    }

    /// 可领券列表（领券中心）。
    ///
    /// 只返回进行中（`active`）且未过期、已进入领取窗口的活动券；
    /// `can_claim` 由余量与每人限领实时判定，不可领时给 `unavailable_reason`。
    pub async fn claimable_coupons(&self, customer_id: CustomerId) -> Result<Value, AppError> {
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let rows = self
            .coupons
            .claimable_coupons(&mut *tx, customer_id, now)
            .await?;
        commit(tx).await?;
        let items = rows
            .iter()
            .map(|row| {
                let (can_claim, unavailable_reason) = if row.remaining_qty <= 0 {
                    (false, Some("已领完".to_owned()))
                } else if row.claimed_count >= i64::from(row.per_user_limit) {
                    (false, Some("已达每人限领".to_owned()))
                } else {
                    (true, None)
                };
                json!({
                    "coupon_id": row.coupon_id,
                    "name": row.name,
                    "kind": row.kind,
                    "face_cent": row.face_cent,
                    "threshold_cent": row.threshold_cent,
                    "total_qty": row.total_qty,
                    "issued_qty": row.issued_qty,
                    "remaining_qty": row.remaining_qty,
                    "per_user_limit": row.per_user_limit,
                    "claim_start_at": row.claim_start_at,
                    "claim_end_at": row.claim_end_at,
                    "valid_from": row.valid_from,
                    "valid_to": row.valid_to,
                    "claimed_count": row.claimed_count,
                    "can_claim": can_claim,
                    "unavailable_reason": unavailable_reason,
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "items": items }))
    }

    /// 自领一张券；同键同参重放首次券实例，不重复生成。
    pub async fn claim(
        &self,
        customer_id: CustomerId,
        identity_id: IdentityId,
        coupon_id: i64,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let now = self.clock.now();
        let request_hash = format!("{}:{}", coupon_id, customer_id.get());

        let mut tx = self.uow.begin().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    identity_id,
                    CLAIM_COUPON_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }

            let claimed = self
                .coupons
                .claim(&mut *tx, customer_id, coupon_id, now)
                .await?;

            // 领券成功后按实例回读，响应形状与「我的券」一致（契约 CouponInstance）。
            let body = self
                .coupons
                .my_coupons(&mut *tx, customer_id, now)
                .await?
                .into_iter()
                .find(|row| row.coupon_instance_id == claimed.coupon_instance_id)
                .map(|row| coupon_instance_json(&row))
                .ok_or_else(|| AppError::Internal("领券后未读到券实例".to_owned()))?;

            // M5-03：领券成功同事务入队 `coupon.arrived`（通知节点 `coupon_arrived`）。
            let coupon_name = body["name"].as_str().unwrap_or("优惠券").to_owned();
            let arrived_key = format!("coupon.arrived:{}", claimed.coupon_instance_id);
            self.platform
                .enqueue_event(
                    &mut *tx,
                    NewOutboxEvent {
                        event_type: "coupon.arrived",
                        aggregate_type: "coupon_instance",
                        aggregate_id: claimed.coupon_instance_id,
                        payload: json!({
                            "customer_id": customer_id.get(),
                            "coupon_id": claimed.coupon_id,
                            "coupon_instance_id": claimed.coupon_instance_id,
                            "name": coupon_name,
                            "expires_at": claimed.expires_at,
                        }),
                        dedupe_key: Some(&arrived_key),
                    },
                )
                .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    identity_id,
                    CLAIM_COUPON_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;

        match result {
            Ok((body, replayed)) => {
                commit(tx).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 后台券配置列表。
    pub async fn admin_list(
        &self,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        if let Some(value) = status {
            if !matches!(value, "draft" | "active" | "paused" | "ended") {
                return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                    "status",
                    "只支持 draft / active / paused / ended",
                )]));
            }
        }
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total) = self
            .coupons
            .list_configs(&mut *tx, status, page, page_size)
            .await?;
        commit(tx).await?;
        Ok(json!({
            "items": items.iter().map(config_json).collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
        }))
    }

    /// 新建券配置（落库为 `draft`）。
    pub async fn create(&self, config: &NewCouponConfig) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.coupons.create_config(&mut *tx, config).await;
        match result {
            Ok(view) => {
                commit(tx).await?;
                Ok(config_json(&view))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 启用 / 暂停 / 结束券配置（非法迁移 409，带 `allowed_actions`）。
    pub async fn change_status(&self, coupon_id: i64, next: &str) -> Result<Value, AppError> {
        if !matches!(next, "draft" | "active" | "paused" | "ended") {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "status",
                "只支持 draft / active / paused / ended",
            )]));
        }
        let mut tx = self.uow.begin().await?;
        let result = self
            .coupons
            .change_config_status(&mut *tx, coupon_id, next)
            .await;
        match result {
            Ok(view) => {
                commit(tx).await?;
                Ok(config_json(&view))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 微页面列表（`marketing.decorate`）。
    pub async fn list_pages(&self, page: i64, page_size: i64) -> Result<Value, AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total) = self.coupons.list_pages(&mut *tx, page, page_size).await?;
        commit(tx).await?;
        Ok(json!({
            "items": items.iter().map(page_json).collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
        }))
    }

    /// 微页面详情。
    pub async fn page_detail(&self, page_id: i64) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let page = self.coupons.find_page(&mut *tx, page_id).await?;
        commit(tx).await?;
        page.as_ref().map(page_json).ok_or(AppError::NotFound)
    }

    /// 新建微页面（草稿 v1，含组件）。
    pub async fn create_page(
        &self,
        session: Option<&SessionView>,
        input: &DecorationPageInput,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let page = self.coupons.create_page(&mut *tx, input, now).await?;
            self.append_audit(
                &mut *tx,
                session,
                "page.created",
                "page",
                page.page_id,
                json!({ "slug": page.slug, "title": page.title, "draft_version_no": 1 }),
            )
            .await?;
            Ok(page_json(&page))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 保存微页面草稿（无草稿则新增版本 N+1；已发布版本内容不可改）。
    pub async fn save_page_draft(
        &self,
        session: Option<&SessionView>,
        page_id: i64,
        title: &str,
        remark: &str,
        components: &[DecorationComponentInput],
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let page = self
                .coupons
                .save_page_draft(&mut *tx, page_id, title, remark, components, now)
                .await?;
            let draft_version_no = page
                .versions
                .iter()
                .find(|version| version.status == "draft")
                .map(|version| version.version_no);
            self.append_audit(
                &mut *tx,
                session,
                "page.draft_saved",
                "page",
                page.page_id,
                json!({
                    "title": page.title,
                    "draft_version_no": draft_version_no,
                    "component_count": components.len(),
                }),
            )
            .await?;
            Ok(page_json(&page))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 发布当前草稿（幂等 `page.publish`；旧 published 置 archived）。
    pub async fn publish_page(
        &self,
        session: Option<&SessionView>,
        page_id: i64,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({ "page_id": page_id }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    PAGE_PUBLISH_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let page = self.coupons.publish_page(&mut *tx, page_id, now).await?;
            let body = page_json(&page);
            self.append_audit(
                &mut *tx,
                session,
                "page.published",
                "page",
                page.page_id,
                json!({
                    "slug": page.slug,
                    "published_version_id": page.published_version_id,
                    "latest_version_no": page.latest_version_no,
                }),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    PAGE_PUBLISH_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                commit(tx).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 回滚至历史版本（复制为目标新版本并发布；幂等 `page.rollback`）。
    pub async fn rollback_page(
        &self,
        session: Option<&SessionView>,
        page_id: i64,
        version_id: i64,
        idempotency_key: &str,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let request_hash = quote_version_hash(&json!({
            "page_id": page_id,
            "version_id": version_id,
        }));
        let mut tx = self.uow.begin().await?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    PAGE_ROLLBACK_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let (page, superseded_drafts) = self
                .coupons
                .rollback_page(&mut *tx, page_id, version_id, now)
                .await?;
            let mut body = page_json(&page);
            if let Some(object) = body.as_object_mut() {
                object.insert(
                    "superseded_draft_version_ids".to_owned(),
                    json!(superseded_drafts),
                );
            }
            self.append_audit(
                &mut *tx,
                session,
                "page.rolled_back",
                "page",
                page.page_id,
                json!({
                    "slug": page.slug,
                    "source_version_id": version_id,
                    "published_version_id": page.published_version_id,
                    "latest_version_no": page.latest_version_no,
                    "superseded_draft_version_ids": superseded_drafts,
                }),
            )
            .await?;
            if !superseded_drafts.is_empty() {
                self.append_audit(
                    &mut *tx,
                    session,
                    "decoration.draft_superseded",
                    "page",
                    page.page_id,
                    json!({
                        "slug": page.slug,
                        "source_version_id": version_id,
                        "published_version_id": page.published_version_id,
                        "superseded_draft_version_ids": superseded_drafts,
                    }),
                )
                .await?;
            }
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    PAGE_ROLLBACK_SCOPE,
                    idempotency_key,
                    200,
                    &body,
                )
                .await?;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                commit(tx).await?;
                Ok((body, replayed))
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 下线微页面（published → offline）。
    pub async fn offline_page(
        &self,
        session: Option<&SessionView>,
        page_id: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let page = self.coupons.offline_page(&mut *tx, page_id, now).await?;
            self.append_audit(
                &mut *tx,
                session,
                "page.offlined",
                "page",
                page.page_id,
                json!({ "slug": page.slug, "status": page.status }),
            )
            .await?;
            Ok(page_json(&page))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// Banner / 导航 / 弹窗列表。
    pub async fn list_slots(
        &self,
        kind: DecorationSlotKind,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total) = self
            .coupons
            .list_slots(&mut *tx, kind, status, page, page_size)
            .await?;
        commit(tx).await?;
        Ok(json!({
            "items": items.iter().map(|slot| slot_json(kind, slot)).collect::<Vec<_>>(),
            "page": { "page": page, "page_size": page_size, "total": total },
        }))
    }

    /// Banner / 导航 / 弹窗详情。
    pub async fn slot_detail(
        &self,
        kind: DecorationSlotKind,
        slot_id: i64,
    ) -> Result<Value, AppError> {
        let mut tx = self.uow.begin().await?;
        let slot = self.coupons.find_slot(&mut *tx, kind, slot_id).await?;
        commit(tx).await?;
        slot.as_ref()
            .map(|slot| slot_json(kind, slot))
            .ok_or(AppError::NotFound)
    }

    /// 新建 Banner / 导航 / 弹窗。
    pub async fn create_slot(
        &self,
        session: Option<&SessionView>,
        kind: DecorationSlotKind,
        input: &DecorationSlotInput,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let slot = self
                .coupons
                .create_slot(
                    &mut *tx,
                    kind,
                    input,
                    Some(session.session.user_id.get()),
                    now,
                )
                .await?;
            let action = format!("{}.created", kind.audit_prefix());
            self.append_audit(
                &mut *tx,
                session,
                &action,
                kind.audit_prefix(),
                slot.slot_id,
                slot_audit_data(&slot),
            )
            .await?;
            Ok(slot_json(kind, &slot))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 编辑 Banner / 导航 / 弹窗内容（上下线只走状态端点）。
    pub async fn update_slot(
        &self,
        session: Option<&SessionView>,
        kind: DecorationSlotKind,
        slot_id: i64,
        input: &DecorationSlotInput,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let slot = self
                .coupons
                .update_slot(&mut *tx, kind, slot_id, input, now)
                .await?;
            let action = format!("{}.updated", kind.audit_prefix());
            self.append_audit(
                &mut *tx,
                session,
                &action,
                kind.audit_prefix(),
                slot.slot_id,
                slot_audit_data(&slot),
            )
            .await?;
            Ok(slot_json(kind, &slot))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 上下线 Banner / 导航 / 弹窗（状态机 + 生效时间窗）。
    pub async fn change_slot_status(
        &self,
        session: Option<&SessionView>,
        kind: DecorationSlotKind,
        slot_id: i64,
        status: &str,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let slot = self
                .coupons
                .set_slot_status(&mut *tx, kind, slot_id, status, now)
                .await?;
            let action = format!("{}.status_changed", kind.audit_prefix());
            self.append_audit(
                &mut *tx,
                session,
                &action,
                kind.audit_prefix(),
                slot.slot_id,
                slot_audit_data(&slot),
            )
            .await?;
            Ok(slot_json(kind, &slot))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 公共素材上传并登记（M5-02/S9）：类型/魔数/大小/配额校验 + `visibility='public'` + 审计 + 幂等。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_material(
        &self,
        session: Option<&SessionView>,
        name: &str,
        kind: &str,
        group_id: Option<i64>,
        content_type: Option<&str>,
        bytes: &[u8],
        idempotency_key: &str,
        request_id: Option<&str>,
    ) -> Result<(Value, bool), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_write(session)?;
        let name = name.trim();
        let mut errors = Vec::new();
        if let Some(error) = validate_material_name(name) {
            errors.push(error);
        }
        if !matches!(kind, "image" | "video" | "file") {
            errors.push(FieldError::new(
                "kind",
                "素材类型只支持 image / video / file",
            ));
        }
        if let Some(group_id) = group_id {
            if group_id <= 0 {
                errors.push(FieldError::new("group_id", "素材分组不存在"));
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let mime = content_type
            .and_then(|raw| raw.split(';').next())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| {
                AppError::Validation(vec![FieldError::new("Content-Type", "必须声明文件类型")])
            })?;
        let Some((_, ext)) = crate::invoice::ALLOWED_UPLOAD_MIMES
            .iter()
            .find(|(allowed, _)| *allowed == mime.as_str())
        else {
            return Err(AppError::Validation(vec![FieldError::new(
                "Content-Type",
                "只允许 image/png、image/jpeg、application/pdf 与 video/*（mp4/webm/quicktime/ogg/x-msvideo/mpeg/x-matroska/3gpp）",
            )]));
        };
        if let Some(error) = validate_kind_mime(kind, &mime) {
            return Err(AppError::Validation(vec![error]));
        }
        let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
        if size == 0 {
            return Err(AppError::Validation(vec![FieldError::new(
                "file",
                "文件内容不能为空",
            )]));
        }
        if size > crate::invoice::UPLOAD_MAX_BYTES {
            return Err(AppError::Validation(vec![FieldError::new(
                "file",
                format!("文件大小超过上限 {} 字节", crate::invoice::UPLOAD_MAX_BYTES),
            )]));
        }
        if !crate::invoice::magic_matches(&mime, bytes) {
            return Err(AppError::Validation(vec![FieldError::new(
                "file",
                "文件内容与声明类型不符",
            )]));
        }
        let now = self.clock.now();
        let subject = format!("upload:{}", session.session.identity_id.get());
        let outcome = self
            .platform
            .hit_rate_limit(
                &subject,
                crate::invoice::UPLOAD_RATE_ACTION,
                crate::invoice::UPLOAD_WINDOW_SECONDS,
                crate::invoice::UPLOAD_RATE_LIMIT,
            )
            .await?;
        if !outcome.allowed {
            return Err(AppError::RateLimited {
                retry_after_seconds: outcome.retry_after_seconds,
            });
        }
        let sha256 = sha256_hex(bytes);
        let unique = sha256_hex(
            format!(
                "{sha256}:{}:{}",
                session.session.user_id.get(),
                now.timestamp_nanos_opt().unwrap_or_default()
            )
            .as_bytes(),
        );
        let storage_key = format!(
            "upload/public/{}/{}.{ext}",
            now.format("%Y%m%d"),
            &unique[..32]
        );
        let temp_key = format!("upload/tmp/{}.tmp", &unique[..32]);
        let request_hash = quote_version_hash(&json!({
            "name": name,
            "kind": kind,
            "group_id": group_id,
            "mime": mime,
            "size_bytes": size,
            "sha256": sha256,
        }));
        let root = crate::invoice::storage_root();

        let mut tx = self.uow.begin().await?;
        // P3：begin 成功后再落临时文件，begin 失败不会遗留 upload/tmp/*.tmp。
        crate::invoice::write_stored_file(&temp_key, bytes)?;
        let result = async {
            let actor = session.session.identity_id;
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    actor,
                    MATERIAL_CREATE_SCOPE,
                    idempotency_key,
                    &request_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => {
                    crate::invoice::remove_stored_file(&temp_key);
                    return Ok((response_body, true));
                }
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let user_id = session.session.user_id.get();
            self.invoices.lock_upload_quota(&mut *tx, user_id).await?;
            let (count, used_bytes) = self
                .invoices
                .upload_usage(&mut *tx, user_id, now - chrono::Duration::hours(24))
                .await?;
            if count + 1 > crate::invoice::UPLOAD_DAILY_MAX_FILES
                || used_bytes + size > crate::invoice::UPLOAD_DAILY_MAX_BYTES
            {
                return Err(AppError::Validation(vec![FieldError::new(
                    "file",
                    "上传配额已用尽，请稍后再试",
                )]));
            }
            // 锁序：上传配额咨询锁 → 分组（FOR SHARE）→ files/materials INSERT。
            if let Some(group_id) = group_id {
                if !self
                    .coupons
                    .lock_material_group_share(&mut *tx, group_id)
                    .await?
                {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "group_id",
                        "素材分组不存在",
                    )]));
                }
            }
            let file_id = self
                .invoices
                .insert_public_file(&mut *tx, &storage_key, &mime, size, &sha256, user_id)
                .await?;
            let view = self
                .coupons
                .create_material(&mut *tx, file_id, name, kind, group_id, Some(user_id), now)
                .await?;
            let body = material_json(&view);
            self.append_audit(
                &mut *tx,
                session,
                "material.created",
                "material",
                view.material_id,
                json!({
                    "file_id": file_id,
                    "name": name,
                    "kind": kind,
                    "group_id": view.group_id,
                    "mime": mime,
                    "size_bytes": size,
                    "sha256": sha256,
                    "visibility": "public",
                    "storage_key": storage_key,
                }),
            )
            .await?;
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    actor,
                    MATERIAL_CREATE_SCOPE,
                    idempotency_key,
                    201,
                    &body,
                )
                .await?;
            crate::invoice::promote_stored_file(&temp_key, &storage_key)?;
            let _ = request_id;
            Ok((body, false))
        }
        .await;
        match result {
            Ok((body, replayed)) => {
                let body = crate::invoice::finalize_upload(
                    tx,
                    root.as_deref(),
                    &storage_key,
                    &temp_key,
                    Ok(body),
                )
                .await?;
                Ok((body, replayed))
            }
            Err(error) => crate::invoice::finalize_upload(
                tx,
                root.as_deref(),
                &storage_key,
                &temp_key,
                Err(error),
            )
            .await
            .map(|body| (body, false)),
        }
    }

    /// 素材列表（S9：`kind` 支持 image/video/file，`group_id` / `ungrouped` 筛选）。
    #[allow(clippy::too_many_arguments)]
    pub async fn list_materials(
        &self,
        session: Option<&SessionView>,
        kind: Option<&str>,
        group_id: Option<i64>,
        ungrouped: bool,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_read(session)?;
        if let Some(kind) = kind {
            if !matches!(kind, "image" | "video" | "file") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "kind",
                    "素材类型只支持 image / video / file",
                )]));
            }
        }
        if let Some(group_id) = group_id {
            if group_id < 0 {
                return Err(AppError::Validation(vec![FieldError::new(
                    "group_id",
                    "素材分组不存在",
                )]));
            }
        }
        let (group_id, ungrouped) = if ungrouped || group_id == Some(0) {
            (None, true)
        } else {
            (group_id, false)
        };
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total) = self
            .coupons
            .list_materials(&mut *tx, kind, group_id, ungrouped, page, page_size)
            .await?;
        commit(tx).await?;
        let page_meta = json!({ "page": page, "page_size": page_size, "total": total });
        Ok(json!({
            "items": items.iter().map(material_json).collect::<Vec<_>>(),
            "page": page_meta,
            "meta": page_meta,
        }))
    }

    /// 素材详情。
    pub async fn material_detail(
        &self,
        session: Option<&SessionView>,
        material_id: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_read(session)?;
        let mut tx = self.uow.begin().await?;
        let material = self.coupons.find_material(&mut *tx, material_id).await?;
        commit(tx).await?;
        material
            .as_ref()
            .map(material_json)
            .ok_or(AppError::NotFound)
    }

    /// 素材改名/改类型/移动分组（S9：`group_change` 区分保持/移入/移出分组）。
    pub async fn update_material(
        &self,
        session: Option<&SessionView>,
        material_id: i64,
        name: &str,
        kind: &str,
        group_change: MaterialGroupChange,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_write(session)?;
        let name = name.trim();
        let mut errors = Vec::new();
        if let Some(error) = validate_material_name(name) {
            errors.push(error);
        }
        if !matches!(kind, "image" | "video" | "file") {
            errors.push(FieldError::new(
                "kind",
                "素材类型只支持 image / video / file",
            ));
        }
        if let MaterialGroupChange::Set(Some(group_id)) = group_change {
            if group_id <= 0 {
                errors.push(FieldError::new("group_id", "素材分组不存在"));
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            // 锁序：目标分组（FOR SHARE）→ 素材行（FOR UPDATE），与删组（分组 → 素材）同向。
            if let MaterialGroupChange::Set(Some(group_id)) = group_change {
                if !self
                    .coupons
                    .lock_material_group_share(&mut *tx, group_id)
                    .await?
                {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "group_id",
                        "素材分组不存在",
                    )]));
                }
            }
            let current = self
                .coupons
                .find_material(&mut *tx, material_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if let Some(error) = validate_existing_kind_mime(kind, &current.mime) {
                return Err(AppError::Validation(vec![error]));
            }
            let updated = self
                .coupons
                .update_material(&mut *tx, material_id, name, kind, group_change)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_audit(
                &mut *tx,
                session,
                "material.updated",
                "material",
                material_id,
                json!({
                    "name": name,
                    "kind": kind,
                    "file_id": updated.file_id,
                    "group_id": updated.group_id,
                    "before_group_id": current.group_id,
                }),
            )
            .await?;
            Ok(material_json(&updated))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 删除素材（被引用 422；同步删除公开文件记录与磁盘文件）。
    pub async fn delete_material(
        &self,
        session: Option<&SessionView>,
        material_id: i64,
    ) -> Result<(), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_write(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let Some((view, storage_key)) =
                self.coupons.delete_material(&mut *tx, material_id).await?
            else {
                return Err(AppError::NotFound);
            };
            let deleted = self
                .invoices
                .delete_public_file(&mut *tx, view.file_id)
                .await?;
            if !deleted {
                return Err(AppError::Internal(
                    "素材公开文件删除未命中目标行".to_owned(),
                ));
            }
            self.append_audit(
                &mut *tx,
                session,
                "material.deleted",
                "material",
                material_id,
                json!({
                    "file_id": view.file_id,
                    "name": view.name,
                    "kind": view.kind,
                    "group_id": view.group_id,
                }),
            )
            .await?;
            Ok(Some(storage_key))
        }
        .await;
        match result {
            Ok(storage_key) => {
                commit(tx).await?;
                if let Some(key) = storage_key {
                    crate::invoice::remove_stored_file(&key);
                }
                Ok(())
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 素材分组分页列表（S9；含组内素材数，与素材列表 group_id 筛选口径一致）。
    pub async fn list_material_groups(
        &self,
        session: Option<&SessionView>,
        page: i64,
        page_size: i64,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_read(session)?;
        let page = page.max(1);
        let page_size = page_size.clamp(1, 50);
        let mut tx = self.uow.begin().await?;
        let (items, total) = self
            .coupons
            .list_material_groups(&mut *tx, page, page_size)
            .await?;
        commit(tx).await?;
        let page_meta = json!({ "page": page, "page_size": page_size, "total": total });
        Ok(json!({
            "items": items.iter().map(material_group_json).collect::<Vec<_>>(),
            "page": page_meta,
            "meta": page_meta,
        }))
    }

    /// 新建素材分组（S9；写审计 `material_group.created`）。
    pub async fn create_material_group(
        &self,
        session: Option<&SessionView>,
        name: &str,
        sort_no: Option<i32>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_write(session)?;
        let name = name.trim();
        let sort_no = sort_no.unwrap_or(0);
        let mut errors = Vec::new();
        if let Some(error) = validate_group_name(name) {
            errors.push(error);
        }
        if sort_no < 0 {
            errors.push(FieldError::new("sort_no", "排序号不得为负数"));
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let result = async {
            let view = self
                .coupons
                .create_material_group(
                    &mut *tx,
                    name,
                    sort_no,
                    Some(session.session.user_id.get()),
                    now,
                )
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                "material_group.created",
                "material_group",
                view.group_id,
                json!({
                    "group_id": view.group_id,
                    "name": view.name,
                    "sort_no": view.sort_no,
                }),
            )
            .await?;
            Ok(material_group_json(&view))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 修改素材分组名称/排序（S9；写审计 `material_group.updated`）。
    pub async fn update_material_group(
        &self,
        session: Option<&SessionView>,
        group_id: i64,
        name: Option<&str>,
        sort_no: Option<i32>,
    ) -> Result<Value, AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_write(session)?;
        let trimmed_name = name.map(str::trim);
        let mut errors = Vec::new();
        if trimmed_name.is_none() && sort_no.is_none() {
            errors.push(FieldError::new("name", "至少提供 name 或 sort_no"));
        }
        if let Some(value) = trimmed_name {
            if let Some(error) = validate_group_name(value) {
                errors.push(error);
            }
        }
        if let Some(value) = sort_no {
            if value < 0 {
                errors.push(FieldError::new("sort_no", "排序号不得为负数"));
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Validation(errors));
        }
        let mut tx = self.uow.begin().await?;
        let result = async {
            let current = self
                .coupons
                .find_material_group(&mut *tx, group_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let updated = self
                .coupons
                .update_material_group(&mut *tx, group_id, trimmed_name, sort_no)
                .await?
                .ok_or(AppError::NotFound)?;
            self.append_audit(
                &mut *tx,
                session,
                "material_group.updated",
                "material_group",
                group_id,
                json!({
                    "group_id": updated.group_id,
                    "name": updated.name,
                    "sort_no": updated.sort_no,
                    "before_name": current.name,
                    "before_sort_no": current.sort_no,
                }),
            )
            .await?;
            Ok(material_group_json(&updated))
        }
        .await;
        match result {
            Ok(body) => {
                commit(tx).await?;
                Ok(body)
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 删除素材分组（S9：仅删分组行，素材由 FK 解绑保留；写审计 `material_group.deleted`）。
    pub async fn delete_material_group(
        &self,
        session: Option<&SessionView>,
        group_id: i64,
    ) -> Result<(), AppError> {
        let session = session.ok_or(AppError::AuthRequired)?;
        ensure_material_write(session)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let Some((view, unbound_count)) = self
                .coupons
                .delete_material_group(&mut *tx, group_id)
                .await?
            else {
                return Err(AppError::NotFound);
            };
            self.append_audit(
                &mut *tx,
                session,
                "material_group.deleted",
                "material_group",
                group_id,
                json!({
                    "group_id": view.group_id,
                    "name": view.name,
                    "sort_no": view.sort_no,
                    "unbound_material_count": unbound_count,
                }),
            )
            .await?;
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                commit(tx).await?;
                Ok(())
            }
            Err(error) => {
                rollback(tx).await?;
                Err(error)
            }
        }
    }

    /// 小程序首页：Banner/导航/弹窗/公告条（启用且在时间窗内、公开图片）+ 已发布微页面摘要（M5-02）。
    pub async fn public_home_layout(&self) -> Result<Value, AppError> {
        let now = self.clock.now();
        let mut tx = self.uow.begin().await?;
        let banners = self
            .coupons
            .list_public_slots(&mut *tx, DecorationSlotKind::Banner, now)
            .await?;
        let nav_items = self
            .coupons
            .list_public_slots(&mut *tx, DecorationSlotKind::NavItem, now)
            .await?;
        let popup_ads = self
            .coupons
            .list_public_slots(&mut *tx, DecorationSlotKind::PopupAd, now)
            .await?;
        let notices = self
            .coupons
            .list_public_slots(&mut *tx, DecorationSlotKind::Notice, now)
            .await?;
        let pages = self.coupons.list_published_pages(&mut *tx).await?;
        commit(tx).await?;
        Ok(json!({
            "banners": banners.iter().map(|slot| slot_json(DecorationSlotKind::Banner, slot)).collect::<Vec<_>>(),
            "nav_items": nav_items.iter().map(|slot| slot_json(DecorationSlotKind::NavItem, slot)).collect::<Vec<_>>(),
            "popup_ads": popup_ads.iter().map(|slot| slot_json(DecorationSlotKind::PopupAd, slot)).collect::<Vec<_>>(),
            "notices": notices.iter().map(|slot| slot_json(DecorationSlotKind::Notice, slot)).collect::<Vec<_>>(),
            "pages": pages.iter().map(|page| json!({
                "slug": page.slug,
                "title": page.title,
            })).collect::<Vec<_>>(),
        }))
    }

    /// 小程序微页面：仅返回已发布版本与清洗后的组件（草稿/下线/归档 404）。
    pub async fn public_page(&self, slug: &str) -> Result<Value, AppError> {
        let slug = slug.trim();
        if slug.is_empty() {
            return Err(AppError::NotFound);
        }
        let mut tx = self.uow.begin().await?;
        let page = self.coupons.find_published_page(&mut *tx, slug).await?;
        commit(tx).await?;
        page.as_ref()
            .map(public_page_json)
            .ok_or(AppError::NotFound)
    }
}

async fn commit(tx: Box<dyn TransactionHandle>) -> Result<(), AppError> {
    tx.commit().await
}

async fn rollback(tx: Box<dyn TransactionHandle>) -> Result<(), AppError> {
    tx.rollback().await
}

/// 定向发放只读预览响应（契约 `CouponBatchPreview`）。
fn coupon_batch_preview_json(preview: &CouponBatchPreview) -> Value {
    json!({
        "coupon_id": preview.coupon_id,
        "target_type": preview.target_type,
        "target_count": preview.target_count,
        "expected_issue_count": preview.expected_issue_count,
        "skip_status_count": preview.skip_status_count,
        "skip_level_count": preview.skip_level_count,
        "skip_limit_count": preview.skip_limit_count,
        "skip_total_count": preview.skip_total_count,
        "remaining_qty": preview.remaining_qty,
        "required_qty": preview.required_qty,
        "sufficient": preview.sufficient,
        "shortage_qty": preview.shortage_qty,
    })
}

/// 定向发放批次响应（契约 `CouponBatch`）。
fn coupon_batch_json(view: &CouponBatchView) -> Value {
    json!({
        "batch_no": view.batch_no,
        "coupon_id": view.coupon_id,
        "target_type": view.target_type,
        "target_ref": view.target_ref,
        "target_count": view.target_count,
        "deducted_qty": view.deducted_qty,
        "success_count": view.success_count,
        "fail_count": view.fail_count,
        "restored_qty": view.restored_qty,
        "voided_instances": view.voided_instances,
        "occupied_skipped": view.occupied_skipped,
        "used_untouched": view.used_untouched,
        "status": view.status,
        "issued_by": view.issued_by,
        "created_at": as_utc(view.created_at),
        "withdrawn_at": view.withdrawn_at.map(as_utc),
    })
}

/// 券实例响应（契约 `CouponInstance`）。
fn coupon_instance_json(row: &MyCouponView) -> Value {
    json!({
        "coupon_instance_id": row.coupon_instance_id,
        "coupon_id": row.coupon_id,
        "name": row.name,
        "kind": row.kind,
        "face_cent": row.face_cent,
        "threshold_cent": row.threshold_cent,
        "status": row.status,
        "source": row.source,
        "claimed_at": as_utc(row.claimed_at),
        "expires_at": as_utc(row.expires_at),
        "unavailable_reason": row.unavailable_reason,
    })
}

/// 券配置响应（契约 `Coupon`）。
fn config_json(view: &CouponConfigView) -> Value {
    json!({
        "coupon_id": view.coupon_id,
        "name": view.name,
        "kind": view.kind,
        "face_cent": view.face_cent,
        "threshold_cent": view.threshold_cent,
        "total_qty": view.total_qty,
        "issued_qty": view.issued_qty,
        "remaining_qty": view.remaining_qty,
        "per_user_limit": view.per_user_limit,
        "claim_start_at": view.claim_start_at.map(as_utc),
        "claim_end_at": view.claim_end_at.map(as_utc),
        "valid_from": as_utc(view.valid_from),
        "valid_to": as_utc(view.valid_to),
        "status": view.status,
        "level_ids": view.level_ids,
        "category_ids": view.category_ids,
        "sku_ids": view.sku_ids,
    })
}

/// 素材响应（契约 `Material`）。
fn material_json(view: &MaterialView) -> Value {
    json!({
        "material_id": view.material_id,
        "file_id": view.file_id,
        "name": view.name,
        "kind": view.kind,
        "group_id": view.group_id,
        "group_name": view.group_name,
        "visibility": view.visibility,
        "mime": view.mime,
        "size_bytes": view.size_bytes,
        "sha256": view.sha256,
        "created_by": view.created_by,
        "created_at": as_utc(view.created_at),
    })
}

/// 素材分组响应（契约 `MaterialGroup`；`id` 为 `group_id` 别名兼容）。
fn material_group_json(view: &MaterialGroupView) -> Value {
    json!({
        "group_id": view.group_id,
        "id": view.group_id,
        "name": view.name,
        "sort_no": view.sort_no,
        "material_count": view.material_count,
        "created_by": view.created_by,
        "created_at": as_utc(view.created_at),
    })
}

/// 素材读权限守卫：仅 Staff 身份 +（`material.manage` 或装修引用侧 `marketing.decorate`）。
fn ensure_material_read(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Staff {
        return Err(AppError::Forbidden);
    }
    if session.group.has_permission("material.manage")
        || session.group.has_permission("marketing.decorate")
    {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// 素材/分组写权限守卫：仅 Staff 身份 + `material.manage`。
fn ensure_material_write(session: &SessionView) -> Result<(), AppError> {
    if session.session.identity_kind != IdentityKind::Staff {
        return Err(AppError::Forbidden);
    }
    if session.group.has_permission("material.manage") {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// 素材/分组名称：去首尾空白后 1..=100 字，拒绝控制字符与路径穿越。
fn validate_material_name(name: &str) -> Option<FieldError> {
    if name.is_empty() || name.chars().count() > 100 {
        return Some(FieldError::new("name", "素材名称必填且不超过 100 字"));
    }
    if name.chars().any(char::is_control) {
        return Some(FieldError::new("name", "素材名称不得包含控制字符"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Some(FieldError::new("name", "素材名称不得包含路径穿越字符"));
    }
    None
}

/// 分组名称：去首尾空白后 1..=100 字，拒绝控制字符与路径穿越。
fn validate_group_name(name: &str) -> Option<FieldError> {
    if name.is_empty() || name.chars().count() > 100 {
        return Some(FieldError::new("name", "分组名称必填且不超过 100 字"));
    }
    if name.chars().any(char::is_control) {
        return Some(FieldError::new("name", "分组名称不得包含控制字符"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Some(FieldError::new("name", "分组名称不得包含路径穿越字符"));
    }
    None
}

/// 上传素材时 kind 与声明 MIME 的兼容性（视频只收 `video/*`；file 不收视频）。
fn validate_kind_mime(kind: &str, mime: &str) -> Option<FieldError> {
    match kind {
        "image" if !mime.starts_with("image/") => Some(FieldError::new(
            "Content-Type",
            "image 素材只允许 image/png、image/jpeg",
        )),
        "video" if !mime.starts_with("video/") => {
            Some(FieldError::new("kind", "video 素材只允许 video/*"))
        }
        "file" if mime.starts_with("video/") => {
            Some(FieldError::new("kind", "视频素材请使用 kind=video"))
        }
        _ => None,
    }
}

/// 更新素材时 kind 与已有文件 MIME 的兼容性（字段统一 `kind`）。
fn validate_existing_kind_mime(kind: &str, mime: &str) -> Option<FieldError> {
    match kind {
        "image" if !mime.starts_with("image/") => {
            Some(FieldError::new("kind", "image 类型素材只能是图片文件"))
        }
        "video" if !mime.starts_with("video/") => {
            Some(FieldError::new("kind", "video 类型素材只能是视频文件"))
        }
        "file" if mime.starts_with("video/") => {
            Some(FieldError::new("kind", "视频素材请保持 kind=video"))
        }
        _ => None,
    }
}

/// 小程序微页面响应（契约 `PublishedPage`；仅 published 版本 + 清洗后的组件）。
fn public_page_json(page: &PublishedPageView) -> Value {
    json!({
        "page_id": page.page_id,
        "slug": page.slug,
        "title": page.title,
        "version_id": page.version_id,
        "version_no": page.version_no,
        "published_at": page.published_at.map(as_utc),
        "components": page.components.iter().map(|component| json!({
            "component_type": component.component_type,
            "sort_no": component.sort_no,
            "title": component.title,
            "config": component.config,
            "ref_ids": component.ref_ids,
        })).collect::<Vec<_>>(),
    })
}

fn as_utc(value: DateTime<Utc>) -> String {
    value.to_rfc3339()
}

/// 微页面组件响应（契约 `PageComponent`）。
fn page_component_json(component: &PageComponentView) -> Value {
    json!({
        "component_id": component.component_id,
        "component_type": component.component_type,
        "sort_no": component.sort_no,
        "title": component.title,
        "config": component.config,
        "ref_ids": component.ref_ids,
    })
}

/// 微页面版本响应（契约 `PageVersion`）。
fn page_version_json(version: &PageVersionView) -> Value {
    json!({
        "version_id": version.version_id,
        "page_id": version.page_id,
        "version_no": version.version_no,
        "status": version.status,
        "title": version.title,
        "remark": version.remark,
        "published_at": version.published_at.map(as_utc),
        "created_at": as_utc(version.created_at),
        "components": version.components.iter().map(page_component_json).collect::<Vec<_>>(),
    })
}

/// 微页面响应（契约 `Page`）。
fn page_json(page: &PageView) -> Value {
    json!({
        "page_id": page.page_id,
        "slug": page.slug,
        "title": page.title,
        "status": page.status,
        "latest_version_no": page.latest_version_no,
        "published_version_id": page.published_version_id,
        "created_at": as_utc(page.created_at),
        "updated_at": as_utc(page.updated_at),
        "versions": page.versions.iter().map(page_version_json).collect::<Vec<_>>(),
    })
}

/// Banner / 导航 / 弹窗 / 公告响应（契约 `DecorationSlot`）。
///
/// 公告槽位在输出侧再做一次纯文本清洗（防御历史/直写脏数据）。
fn slot_json(kind: DecorationSlotKind, slot: &DecorationSlotView) -> Value {
    let (title, link_ref) = if kind == DecorationSlotKind::Notice {
        (
            sanitize_plain_text(&slot.title, 100),
            sanitize_plain_text(&slot.link_ref, 500),
        )
    } else {
        (slot.title.clone(), slot.link_ref.clone())
    };
    json!({
        "id": slot.slot_id,
        "title": title,
        "image_file_id": slot.image_file_id,
        "link_type": slot.link_type,
        "link_ref": link_ref,
        "sort_no": slot.sort_no,
        "status": slot.status,
        "start_at": slot.start_at.map(as_utc),
        "end_at": slot.end_at.map(as_utc),
        "created_at": as_utc(slot.created_at),
        "updated_at": as_utc(slot.updated_at),
    })
}

fn slot_audit_data(slot: &DecorationSlotView) -> Value {
    json!({
        "title": slot.title,
        "link_type": slot.link_type,
        "link_ref": slot.link_ref,
        "sort_no": slot.sort_no,
        "status": slot.status,
        "start_at": slot.start_at.map(as_utc),
        "end_at": slot.end_at.map(as_utc),
    })
}
