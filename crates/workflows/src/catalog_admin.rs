//! 商品资料维护用例：分类、商品、上下架、等级价（B2/S2）。
//!
//! 等级价由 catalog 模块维护（资料主权），一客一价由 pricing 模块维护（价格主权），
//! 两者不混用：清空等级价只删 `sku_level_prices` 行，不动任何客户专属价。
//!
//! 所有写操作在业务同一事务内写 `audit_logs`（敏感操作带 before/after）；
//! 批量上下架按「逐条独立事务、部分成功」处理，整体 200，失败明细给出 code/reason；
//! 批量端点要求 `Idempotency-Key`，同键同参重放首次响应、同键不同参 409。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, CategoryId, CustomerLevelId, FieldError, ProductId, SkuUnitId, TransactionHandle,
};
use b2b_modules::{
    AuditEntry, CatalogFacade, CategoryNode, IdempotencyOutcome, PlatformFacade, ProductFilter,
    ProductInput, ProductStatus, ProductUpdateInput, ProductView, SessionView,
};
use serde_json::{Value, json};

/// 批量上下架幂等作用域（与契约一致）。
pub const BATCH_PRODUCT_STATUS_SCOPE: &str = "catalog.product.batch_status";
/// 批量上下架单次上限。
pub const MAX_BATCH_STATUS_ITEMS: usize = 200;

/// 商品资料维护用例。
#[derive(Clone)]
pub struct CatalogAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    catalog: Arc<CatalogFacade>,
    platform: Arc<PlatformFacade>,
}

impl CatalogAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        catalog: Arc<CatalogFacade>,
        platform: Arc<PlatformFacade>,
    ) -> Self {
        Self {
            uow,
            catalog,
            platform,
        }
    }

    /// 分类列表（后台包含隐藏分类与启停/排序信息）。
    pub async fn categories(&self) -> Result<Vec<CategoryNode>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.catalog.categories(&mut *tx, true).await;
        finish(tx, result).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_category(
        &self,
        session: &SessionView,
        name: &str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&str>,
        sort_no: i32,
        hidden: bool,
        request_id: Option<&str>,
    ) -> Result<CategoryNode, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let category = self
                .catalog
                .create_category(&mut *tx, name, parent_id, icon_key, sort_no)
                .await?;
            if hidden {
                let category = self
                    .catalog
                    .update_category(
                        &mut *tx,
                        category.category_id,
                        &category.name,
                        category.parent_id,
                        category.icon_key.as_deref(),
                        category.sort_no,
                        true,
                    )
                    .await?;
                self.append_audit(
                    &mut *tx,
                    session,
                    request_id,
                    "catalog.category.created",
                    "category",
                    Some(category.category_id.get()),
                    None,
                    Some(category_snapshot(&category)),
                )
                .await?;
                return Ok(category);
            }
            self.append_audit(
                &mut *tx,
                session,
                request_id,
                "catalog.category.created",
                "category",
                Some(category.category_id.get()),
                None,
                Some(category_snapshot(&category)),
            )
            .await?;
            Ok(category)
        }
        .await;
        finish(tx, result).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_category(
        &self,
        session: &SessionView,
        category_id: CategoryId,
        name: &str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&str>,
        sort_no: i32,
        hidden: bool,
        request_id: Option<&str>,
    ) -> Result<CategoryNode, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .catalog
                .categories(&mut *tx, true)
                .await?
                .into_iter()
                .find(|item| item.category_id == category_id)
                .ok_or(AppError::NotFound)?;
            let updated = self
                .catalog
                .update_category(
                    &mut *tx,
                    category_id,
                    name,
                    parent_id,
                    icon_key,
                    sort_no,
                    hidden,
                )
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                request_id,
                "catalog.category.updated",
                "category",
                Some(category_id.get()),
                Some(category_snapshot(&before)),
                Some(category_snapshot(&updated)),
            )
            .await?;
            Ok(updated)
        }
        .await;
        finish(tx, result).await
    }

    pub async fn delete_category(
        &self,
        session: &SessionView,
        category_id: CategoryId,
        request_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .catalog
                .categories(&mut *tx, true)
                .await?
                .into_iter()
                .find(|item| item.category_id == category_id)
                .ok_or(AppError::NotFound)?;
            self.catalog.delete_category(&mut *tx, category_id).await?;
            self.append_audit(
                &mut *tx,
                session,
                request_id,
                "catalog.category.deleted",
                "category",
                Some(category_id.get()),
                Some(category_snapshot(&before)),
                None,
            )
            .await?;
            Ok(())
        }
        .await;
        finish(tx, result).await
    }

    /// 后台商品列表（筛选 + 分页）。
    pub async fn products(
        &self,
        filter: &ProductFilter,
    ) -> Result<(Vec<ProductView>, i64), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.catalog.products(&mut *tx, filter).await;
        finish(tx, result).await
    }

    /// 后台商品详情。
    pub async fn product(&self, product_id: ProductId) -> Result<Option<ProductView>, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.catalog.product(&mut *tx, product_id).await;
        finish(tx, result).await
    }

    pub async fn create_product(
        &self,
        session: &SessionView,
        input: &ProductInput,
        request_id: Option<&str>,
    ) -> Result<ProductView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let product = self.catalog.create_product(&mut *tx, input).await?;
            self.append_audit(
                &mut *tx,
                session,
                request_id,
                "catalog.product.created",
                "product",
                Some(product.product_id.get()),
                None,
                Some(product_snapshot(&product)),
            )
            .await?;
            Ok(product)
        }
        .await;
        finish(tx, result).await
    }

    pub async fn update_product(
        &self,
        session: &SessionView,
        product_id: ProductId,
        input: &ProductUpdateInput,
        request_id: Option<&str>,
    ) -> Result<ProductView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .catalog
                .product(&mut *tx, product_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let updated = self
                .catalog
                .update_product(&mut *tx, product_id, input)
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                request_id,
                "catalog.product.updated",
                "product",
                Some(product_id.get()),
                Some(product_snapshot(&before)),
                Some(product_snapshot(&updated)),
            )
            .await?;
            Ok(updated)
        }
        .await;
        finish(tx, result).await
    }

    pub async fn set_product_status(
        &self,
        session: &SessionView,
        product_id: ProductId,
        status_label: &str,
        request_id: Option<&str>,
    ) -> Result<ProductView, AppError> {
        let status = parse_product_status(status_label)?;
        let mut tx = self.uow.begin().await?;
        let result = async {
            let before = self
                .catalog
                .product(&mut *tx, product_id)
                .await?
                .ok_or(AppError::NotFound)?;
            let product = self
                .catalog
                .set_product_status(&mut *tx, product_id, status)
                .await?;
            self.append_audit(
                &mut *tx,
                session,
                request_id,
                "catalog.product.status_changed",
                "product",
                Some(product_id.get()),
                Some(json!({"status": before.status.as_str()})),
                Some(json!({"status": product.status.as_str()})),
            )
            .await?;
            Ok(product)
        }
        .await;
        finish(tx, result).await
    }

    /// 批量上下架：逐条独立事务、部分成功，整体 200；同键同参重放首次响应。
    pub async fn batch_status(
        &self,
        session: &SessionView,
        items: &[(i64, String)],
        idempotency_key: &str,
        request_id: Option<&str>,
    ) -> Result<(bool, Value), AppError> {
        validate_batch_status(items, idempotency_key)?;
        let hash = quote_version_hash(&json!({ "items": items }));
        let scope = BATCH_PRODUCT_STATUS_SCOPE;
        let mut tx = self.uow.begin().await?;
        match self
            .platform
            .claim_idempotency(
                &mut *tx,
                session.session.identity_id,
                scope,
                idempotency_key,
                &hash,
            )
            .await?
        {
            IdempotencyOutcome::Replay { response_body, .. } => {
                tx.commit().await?;
                return Ok((true, response_body));
            }
            IdempotencyOutcome::Conflict => {
                tx.rollback().await?;
                return Err(AppError::IdempotencyKeyReused);
            }
            IdempotencyOutcome::Proceed => {}
        }

        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        for (product_id, status_label) in items {
            match self
                .set_product_status_one(session, *product_id, status_label, request_id)
                .await
            {
                Ok(product) => succeeded.push(json!({
                    "product_id": product.product_id.get(),
                    "status": product.status.as_str(),
                })),
                Err(err) => failed.push(json!({
                    "product_id": product_id,
                    "code": err.code(),
                    "reason": err.to_string(),
                })),
            }
        }
        let response = json!({
            "total": items.len(),
            "succeeded": succeeded,
            "failed": failed,
        });
        let saved = self
            .platform
            .save_idempotent_response(
                &mut *tx,
                session.session.identity_id,
                scope,
                idempotency_key,
                200,
                &response,
            )
            .await;
        if let Err(err) = saved {
            if let Err(rollback_err) = tx.rollback().await {
                tracing::warn!(error = %rollback_err, "批量上下架回填幂等响应失败后回滚也失败");
            }
            return Err(err);
        }
        tx.commit().await?;
        Ok((false, response))
    }

    async fn set_product_status_one(
        &self,
        session: &SessionView,
        product_id: i64,
        status_label: &str,
        request_id: Option<&str>,
    ) -> Result<ProductView, AppError> {
        self.set_product_status(
            session,
            ProductId::new(product_id),
            status_label,
            request_id,
        )
        .await
    }

    /// `amount_cent = None` → 清空指定金额，恢复按等级折扣自动计算。
    pub async fn set_level_price(
        &self,
        sku_unit_id: SkuUnitId,
        level_id: CustomerLevelId,
        amount_cent: Option<i64>,
        coupon_allowed: bool,
    ) -> Result<(), AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .catalog
            .set_level_price(&mut *tx, sku_unit_id, level_id, amount_cent, coupon_allowed)
            .await;
        finish(tx, result).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_audit(
        &self,
        tx: &mut dyn TransactionHandle,
        session: &SessionView,
        request_id: Option<&str>,
        action: &str,
        object_type: &str,
        object_id: Option<i64>,
        before: Option<Value>,
        after: Option<Value>,
    ) -> Result<(), AppError> {
        let mut entry = AuditEntry::ok(action, object_type, object_id);
        entry.actor_user_id = Some(session.session.user_id);
        entry.actor_identity = Some(format!(
            "{}:{}",
            session.session.identity_kind.as_str(),
            session.session.identity_code
        ));
        entry.before_data = before;
        entry.after_data = after;
        entry.request_id = request_id.map(str::to_owned);
        self.platform.append_audit(tx, &entry).await
    }
}

/// 分类行 JSON（契约 `AdminCategory`）。
#[must_use]
pub fn category_json(node: &CategoryNode) -> Value {
    json!({
        "id": node.category_id.get(),
        "category_id": node.category_id.get(),
        "name": node.name,
        "parent_id": node.parent_id.map(CategoryId::get),
        "icon_key": node.icon_key,
        "icon_url": node.icon_key,
        "sort_no": node.sort_no,
        "hidden": node.hidden,
        "product_count": node.product_count,
    })
}

/// 商品详情/列表行 JSON（契约 `AdminProduct`）。
#[must_use]
pub fn product_json(product: &ProductView) -> Value {
    json!({
        "product_id": product.product_id.get(),
        "code": product.code,
        "name": product.name,
        "category_id": product.category_id.get(),
        "category_name": product.category_name,
        "status": product.status.as_str(),
        "detail_html": product.detail_html,
        "image_keys": product.image_keys,
        "skus": product.skus.iter().map(|sku| json!({
            "sku_id": sku.sku_id.get(),
            "code": sku.code,
            "spec_text": sku.spec_text,
            "base_unit": sku.base_unit,
            "weight_kg_milli": sku.weight_kg_milli,
            "on_sale": sku.on_sale,
            "units": sku.units.iter().map(|unit| json!({
                "sku_unit_id": unit.sku_unit_id.get(),
                "unit_name": unit.unit_name,
                "factor_to_base": unit.factor_to_base,
                "base_price_cent": unit.base_price_cent,
                "min_order_qty": unit.min_order_qty,
                "sellable": unit.sellable,
                "on_sale": unit.on_sale,
                "level_prices": unit.level_prices.iter().map(|price| json!({
                    "level_id": price.level_id.get(),
                    "amount_cent": price.amount_cent,
                    "coupon_allowed": price.coupon_allowed,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn category_snapshot(node: &CategoryNode) -> Value {
    json!({
        "name": node.name,
        "parent_id": node.parent_id.map(CategoryId::get),
        "icon_key": node.icon_key,
        "sort_no": node.sort_no,
        "hidden": node.hidden,
    })
}

fn product_snapshot(product: &ProductView) -> Value {
    json!({
        "code": product.code,
        "name": product.name,
        "category_id": product.category_id.get(),
        "status": product.status.as_str(),
        "detail_html": product.detail_html,
        "image_keys": product.image_keys,
        "skus": product.skus.iter().map(|sku| json!({
            "sku_id": sku.sku_id.get(),
            "code": sku.code,
            "spec_text": sku.spec_text,
            "base_unit": sku.base_unit,
            "weight_kg_milli": sku.weight_kg_milli,
            "on_sale": sku.on_sale,
            "units": sku.units.iter().map(|unit| json!({
                "sku_unit_id": unit.sku_unit_id.get(),
                "unit_name": unit.unit_name,
                "factor_to_base": unit.factor_to_base,
                "base_price_cent": unit.base_price_cent,
                "min_order_qty": unit.min_order_qty,
                "sellable": unit.sellable,
                "on_sale": unit.on_sale,
                "level_prices": unit.level_prices.iter().map(|price| json!({
                    "level_id": price.level_id.get(),
                    "amount_cent": price.amount_cent,
                    "coupon_allowed": price.coupon_allowed,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn parse_product_status(raw: &str) -> Result<ProductStatus, AppError> {
    ProductStatus::from_literal(raw).ok_or_else(|| {
        AppError::Validation(vec![FieldError::new("status", "只支持 draft / on / off")])
    })
}

fn validate_batch_status(items: &[(i64, String)], idempotency_key: &str) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if items.is_empty() {
        errors.push(FieldError::new("items", "请选择要上下架的商品"));
    }
    if items.len() > MAX_BATCH_STATUS_ITEMS {
        errors.push(FieldError::new(
            "items",
            format!("一次最多处理 {MAX_BATCH_STATUS_ITEMS} 个商品"),
        ));
    }
    if items.iter().any(|(product_id, _)| *product_id <= 0) {
        errors.push(FieldError::new("product_id", "商品 id 必须为正数"));
    }
    if idempotency_key.trim().is_empty() {
        errors.push(FieldError::new(
            "Idempotency-Key",
            "批量上下架必须携带幂等键",
        ));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::{MAX_BATCH_STATUS_ITEMS, validate_batch_status};

    #[test]
    fn batch_status_validates_items_and_idempotency_key() {
        let ok = vec![(1_i64, "on".to_owned()), (2, "off".to_owned())];
        assert!(validate_batch_status(&ok, "key-1").is_ok());

        let too_many: Vec<(i64, String)> = (0..=(MAX_BATCH_STATUS_ITEMS as i64))
            .map(|id| (id, "on".to_owned()))
            .collect();
        let err = validate_batch_status(&too_many, "key-1").unwrap_err();
        assert!(
            err.field_errors()
                .unwrap()
                .iter()
                .any(|field| field.field == "items")
        );

        assert!(validate_batch_status(&ok, "").is_err());
        assert!(validate_batch_status(&[], "key-1").is_err());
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
                tracing::warn!(error = %rollback_err, "商品资料用例回滚失败");
            }
            Err(err)
        }
    }
}
