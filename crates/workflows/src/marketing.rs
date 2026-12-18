//! 营销用例（M2-12/13 前端所需）：我的券、自领、后台券配置。
//!
//! 授权判定留在 HTTP 层（`marketing.view` / `marketing.edit`），本层只做业务编排：
//! 领券的幂等三层（请求键 + 每人限领 + 行锁余量）与券配置状态迁移。
//!
//! 锁序（AGENTS.md R3）：领券 = `coupons`（`FOR UPDATE`）→ `coupon_instances`（INSERT）；
//! 改券状态 = `coupons`（`FOR UPDATE`）→ 条件更新。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, Clock, CustomerId, IdentityId, TransactionHandle};
use b2b_modules::{
    CouponConfigView, CouponFacade, IdempotencyOutcome, MyCouponView, NewCouponConfig,
    PlatformFacade,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

/// 领券幂等作用域（与 `idempotency_keys.scope` 一致）。
pub const CLAIM_COUPON_SCOPE: &str = "coupon.claim";

/// 营销用例。
#[derive(Clone)]
pub struct MarketingWorkflow {
    uow: Arc<dyn UnitOfWork>,
    coupons: Arc<CouponFacade>,
    platform: Arc<PlatformFacade>,
    clock: Arc<dyn Clock>,
}

impl MarketingWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        coupons: Arc<CouponFacade>,
        platform: Arc<PlatformFacade>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            uow,
            coupons,
            platform,
            clock,
        }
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
}

async fn commit(tx: Box<dyn TransactionHandle>) -> Result<(), AppError> {
    tx.commit().await
}

async fn rollback(tx: Box<dyn TransactionHandle>) -> Result<(), AppError> {
    tx.rollback().await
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

fn as_utc(value: DateTime<Utc>) -> String {
    value.to_rfc3339()
}
