//! 客户定价用例：一客一价维护与批量改价（预览 → 应用）。
//!
//! 批量改价：折扣基数固定为当前生效等级价；已有专属价默认跳过；
//! 覆盖式写入，重复批量不叠加；每次应用都写审计（操作人、前后金额、时间）。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{
    AppError, BulkPriceMode, CustomerId, SkuUnitId, TransactionHandle,
};
use b2b_modules::{
    AuditEntry, BulkChangePreview, BulkChangeResult, CustomerPrice, EffectivePrice, PlatformFacade,
    PricingFacade,
};
use serde_json::json;

use crate::actor::AuditActor;

/// 客户定价用例。
#[derive(Clone)]
pub struct CustomerPricingWorkflow {
    uow: Arc<dyn UnitOfWork>,
    pricing: Arc<PricingFacade>,
    platform: Arc<PlatformFacade>,
}

/// 一客一价总览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceOverview {
    pub effective: Vec<EffectivePrice>,
    pub customer_prices: Vec<CustomerPrice>,
}

impl CustomerPricingWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        pricing: Arc<PricingFacade>,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            pricing,
            platform,
        }
    }

    pub async fn overview(&self, customer_id: CustomerId) -> Result<PriceOverview, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let effective = self
                .pricing
                .effective_prices(&mut *tx, customer_id)
                .await?;
            let customer_prices = self
                .pricing
                .customer_prices(&mut *tx, customer_id)
                .await?;
            Ok(PriceOverview {
                effective,
                customer_prices,
            })
        }
        .await;
        finish(tx, result).await
    }

    /// 单条设置专属价。
    pub async fn set_price(
        &self,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
        amount_cent: i64,
        coupon_allowed: bool,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self.current_price(&mut *tx, customer_id, sku_unit_id).await?;
            self.pricing
                .set_customer_price(
                    &mut *tx,
                    customer_id,
                    sku_unit_id,
                    amount_cent,
                    coupon_allowed,
                    actor.user_id,
                )
                .await?;

            let mut entry = AuditEntry::ok("price.change", "customer_prices", Some(customer_id.get()));
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(json!({
                "sku_unit_id": sku_unit_id.get(),
                "amount_cent": before.map(|(cent, _)| cent),
            }));
            entry.after_data = Some(json!({
                "sku_unit_id": sku_unit_id.get(),
                "amount_cent": amount_cent,
                "coupon_allowed": coupon_allowed,
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;
            Ok(())
        }
        .await;
        finish(tx, result).await
    }

    /// 清空专属价：回落到等级价（指定金额 → 自动折扣 → 基础价）。
    pub async fn clear_price(
        &self,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<bool, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self.current_price(&mut *tx, customer_id, sku_unit_id).await?;
            let removed = self
                .pricing
                .clear_customer_price(&mut *tx, customer_id, sku_unit_id)
                .await?;

            if removed {
                let mut entry =
                    AuditEntry::ok("price.clear", "customer_prices", Some(customer_id.get()));
                entry.actor_user_id = actor.user_id;
                entry.actor_identity = actor.identity.clone();
                entry.before_data = Some(json!({
                    "sku_unit_id": sku_unit_id.get(),
                    "amount_cent": before.map(|(cent, _)| cent),
                }));
                entry.after_data = Some(json!({
                    "sku_unit_id": sku_unit_id.get(),
                    "amount_cent": null,
                }));
                entry.request_id = request_id.map(str::to_owned);
                self.platform.append_audit(&mut *tx, &entry).await?;
            }
            Ok(removed)
        }
        .await;
        finish(tx, result).await
    }

    /// 批量改价预览：不写库。
    pub async fn preview(
        &self,
        customer_id: CustomerId,
        mode: BulkPriceMode,
        include_existing: bool,
    ) -> Result<BulkChangePreview, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .pricing
            .bulk_preview(&mut *tx, customer_id, mode, include_existing)
            .await;
        finish(tx, result).await
    }

    /// 批量改价应用：同一事务内写全部行 + 一条审计。
    pub async fn apply(
        &self,
        customer_id: CustomerId,
        mode: BulkPriceMode,
        include_existing: bool,
        actor: &AuditActor,
        request_id: Option<&str>,
    ) -> Result<BulkChangeResult, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let applied = self
                .pricing
                .apply_bulk(
                    &mut *tx,
                    customer_id,
                    mode,
                    include_existing,
                    actor.user_id,
                )
                .await?;

            let mut entry =
                AuditEntry::ok("price.bulk_change", "customer_prices", Some(customer_id.get()));
            entry.actor_user_id = actor.user_id;
            entry.actor_identity = actor.identity.clone();
            entry.before_data = Some(applied.audit_before());
            entry.after_data = Some(json!({
                "rows": applied.audit_after(),
                "mode": applied.preview.mode,
                "include_existing": applied.preview.include_existing,
                "changed_count": applied.preview.changed_count,
                "skipped_count": applied.preview.skipped_count,
            }));
            entry.request_id = request_id.map(str::to_owned);
            self.platform.append_audit(&mut *tx, &entry).await?;

            Ok(applied)
        }
        .await;
        finish(tx, result).await
    }

    async fn current_price(
        &self,
        tx: &mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
    ) -> Result<Option<(i64, bool)>, AppError> {
        let rows = self.pricing.customer_prices(tx, customer_id).await?;
        Ok(rows
            .into_iter()
            .find(|row| row.sku_unit_id == sku_unit_id)
            .map(|row| (row.amount.cent(), row.coupon_allowed)))
    }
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
                tracing::warn!(error = %rollback_err, "定价用例回滚失败");
            }
            Err(err)
        }
    }
}
