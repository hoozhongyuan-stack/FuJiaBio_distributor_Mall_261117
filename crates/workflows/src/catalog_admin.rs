//! 商品资料维护用例：分类、商品、上下架、等级价（B2/S2）。
//!
//! 等级价由 catalog 模块维护（资料主权），一客一价由 pricing 模块维护（价格主权），
//! 两者不混用：清空等级价只删 `sku_level_prices` 行，不动任何客户专属价。
//!
//! 所有写操作在业务同一事务内写 `audit_logs`（敏感操作带 before/after）；
//! 批量上下架按「逐条独立事务、部分成功」处理，整体 200，失败明细给出 code/reason；
//! 批量端点要求 `Idempotency-Key`，同键同参重放首次响应、同键不同参 409。

use std::sync::Arc;
use std::time::{Duration, Instant};

use b2b_core::ports::UnitOfWork;
use b2b_core::quote::quote_version_hash;
use b2b_core::{
    AppError, CategoryId, CustomerLevelId, FieldError, ProductId, SkuUnitId, TransactionHandle,
};
use b2b_modules::{
    AuditEntry, BATCH_LEASE_SECONDS, BATCH_RENEW_INTERVAL_SECONDS, CatalogFacade, CategoryNode,
    IdempotencyOutcome, InvoiceFacade, MAX_DETAIL_HTML_CHARS, PlatformFacade, ProductFilter,
    ProductInput, ProductStatus, ProductUpdateInput, ProductView, SessionView,
    TwoPhaseClaimOutcome, sanitize_detail_html,
};
use serde_json::{Value, json};

use crate::batch::{
    batch_audit_entry, batch_failure_reason, is_server_failure, lease_lost_error,
    release_batch_placeholder, renew_batch_placeholder_or_fail,
};

/// 批量上下架幂等作用域（与契约一致）。
pub const BATCH_PRODUCT_STATUS_SCOPE: &str = "catalog.product.batch_status";
/// 批量上下架单条幂等作用域（外层回滚/重放时避免重复执行与重复审计）。
pub const BATCH_PRODUCT_STATUS_ITEM_SCOPE: &str = "catalog.product.batch_status.item";
/// 批量上下架单次上限。
pub const MAX_BATCH_STATUS_ITEMS: usize = 200;

/// 商品资料维护用例。
#[derive(Clone)]
pub struct CatalogAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    catalog: Arc<CatalogFacade>,
    platform: Arc<PlatformFacade>,
    invoices: Arc<InvoiceFacade>,
}

impl CatalogAdminWorkflow {
    #[must_use]
    pub fn new(
        uow: Arc<dyn UnitOfWork>,
        catalog: Arc<CatalogFacade>,
        platform: Arc<PlatformFacade>,
        invoices: Arc<InvoiceFacade>,
    ) -> Self {
        Self {
            uow,
            catalog,
            platform,
            invoices,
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
        sort_no: Option<i32>,
        hidden: Option<bool>,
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
                    parent_id.or(before.parent_id),
                    icon_key.or(before.icon_key.as_deref()),
                    sort_no.unwrap_or(before.sort_no),
                    hidden.unwrap_or(before.hidden),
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
            let mut input = input.clone();
            input.detail_html = sanitize_detail_field(&input.detail_html)?;
            input.image_keys = self
                .validate_image_keys(&mut *tx, &input.image_keys)
                .await?;
            let product = self.catalog.create_product(&mut *tx, &input).await?;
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
            let mut input = input.clone();
            if let Some(detail_html) = input.detail_html.as_mut() {
                *detail_html = sanitize_detail_field(detail_html)?;
            }
            if let Some(image_keys) = input.image_keys.as_mut() {
                *image_keys = self.validate_image_keys(&mut *tx, image_keys).await?;
            }
            // 商品 PUT 收回价格旁路：实际变更价格（含清空等级价）时追加 price.edit 校验。
            if price_changed(&before, &input) && !session.group.has_permission("price.edit") {
                return Err(AppError::Forbidden);
            }
            let updated = self
                .catalog
                .update_product(&mut *tx, product_id, &input)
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

    async fn validate_image_keys(
        &self,
        tx: &mut dyn TransactionHandle,
        keys: &[String],
    ) -> Result<Vec<String>, AppError> {
        let mut normalized = Vec::with_capacity(keys.len());
        for key in keys {
            let trimmed = key.trim();
            let Some(file_id) = trimmed.parse::<i64>().ok().filter(|id| *id > 0) else {
                return Err(AppError::Validation(vec![FieldError::new(
                    "image_keys",
                    format!("图片键只接受公开文件 id：{trimmed}"),
                )]));
            };
            let file = self
                .invoices
                .find_file_basic(tx, file_id)
                .await?
                .ok_or_else(|| {
                    AppError::Validation(vec![FieldError::new(
                        "image_keys",
                        format!("公开文件不存在：{trimmed}"),
                    )])
                })?;
            if file.visibility != "public" {
                return Err(AppError::Validation(vec![FieldError::new(
                    "image_keys",
                    format!("图片键只接受公开文件 id：{trimmed}"),
                )]));
            }
            if !file.mime.to_ascii_lowercase().starts_with("image/") {
                return Err(AppError::Validation(vec![FieldError::new(
                    "image_keys",
                    format!("图片键只接受 image/* 类型的公开文件：{trimmed}"),
                )]));
            }
            let normalized_id = file_id.to_string();
            if !normalized.contains(&normalized_id) {
                normalized.push(normalized_id);
            }
        }
        Ok(normalized)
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
            // 状态未变化时短路：不写库、不写审计（回滚后重放也不重复执行）。
            if before.status == status {
                return Ok(before);
            }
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

    /// 批量上下架：两阶段短事务占位/回填、逐条独立事务、部分成功，整体 200。
    ///
    /// 幂等占位在第一段短事务提交后立即释放连接；每条使用独立短事务与内层幂等键，
    /// 5xx/池超时整批快速失败并释放外层占位，重放不重复执行/不重复写审计。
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
        let actor = session.session.identity_id;

        // 第一阶段：短事务占位/重放判定，提交后立即归还连接。
        let mut claim_tx = self.uow.begin_batch().await?;
        let claim_id = match self
            .platform
            .claim_idempotency_two_phase(
                &mut *claim_tx,
                actor,
                scope,
                idempotency_key,
                &hash,
                BATCH_LEASE_SECONDS,
            )
            .await
        {
            Ok(TwoPhaseClaimOutcome::Replay { response_body, .. }) => {
                claim_tx.commit().await?;
                return Ok((true, response_body));
            }
            Ok(TwoPhaseClaimOutcome::Conflict) => {
                claim_tx.rollback().await?;
                return Err(AppError::IdempotencyKeyReused);
            }
            Ok(TwoPhaseClaimOutcome::InFlight) => {
                claim_tx.rollback().await?;
                return Err(AppError::StateConflict {
                    current_status: "processing".to_owned(),
                    allowed_actions: vec!["retry".to_owned()],
                });
            }
            Ok(TwoPhaseClaimOutcome::Proceed { claim_id }) => {
                claim_tx.commit().await?;
                claim_id
            }
            Err(err) => {
                if let Err(rollback_err) = claim_tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "批量上下架占位失败后回滚也失败");
                }
                return Err(err);
            }
        };

        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        let mut failed_items = Vec::new();
        let mut last_renew = Instant::now();
        for (index, (product_id, status_label)) in items.iter().enumerate() {
            match self
                .set_product_status_batch_item(
                    session,
                    *product_id,
                    status_label,
                    idempotency_key,
                    &hash,
                    index,
                    request_id,
                )
                .await
            {
                Ok(item) => succeeded.push(item),
                Err(err) => {
                    if is_server_failure(&err) {
                        release_batch_placeholder(
                            self.uow.as_ref(),
                            self.platform.as_ref(),
                            actor,
                            scope,
                            idempotency_key,
                            &hash,
                            claim_id,
                        )
                        .await;
                        return Err(err);
                    }
                    let code = err.code();
                    failed_items.push(json!({"product_id": product_id, "code": code}));
                    failed.push(json!({
                        "product_id": product_id,
                        "code": code,
                        "reason": batch_failure_reason(&err),
                    }));
                }
            }
            // 按时间阈值节流续租，且最后一条之后不再单独开续租事务。
            if index + 1 < items.len()
                && last_renew.elapsed() >= Duration::from_secs(BATCH_RENEW_INTERVAL_SECONDS as u64)
            {
                renew_batch_placeholder_or_fail(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    scope,
                    idempotency_key,
                    &hash,
                    claim_id,
                    BATCH_LEASE_SECONDS,
                )
                .await?;
                last_renew = Instant::now();
            }
        }
        let response = json!({
            "total": items.len(),
            "succeeded": succeeded,
            "failed": failed,
        });

        // 第二阶段：短事务回填响应 + 整批审计；重放分支不会走到这里。
        let mut finalize_tx = match self.uow.begin_batch().await {
            Ok(tx) => tx,
            Err(err) => {
                release_batch_placeholder(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    scope,
                    idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                return Err(err);
            }
        };
        let finalize = async {
            let saved = self
                .platform
                .save_idempotent_response_owned(
                    &mut *finalize_tx,
                    actor,
                    scope,
                    idempotency_key,
                    &hash,
                    claim_id,
                    200,
                    &response,
                )
                .await?;
            if saved == 0 {
                return Err(lease_lost_error());
            }
            let audit = batch_audit_entry(
                session,
                request_id,
                "catalog.product.batch_status",
                "product",
                idempotency_key,
                items.len(),
                succeeded.len(),
                failed.len(),
                failed_items,
            );
            self.platform
                .append_audit(&mut *finalize_tx, &audit)
                .await?;
            Ok::<(), AppError>(())
        }
        .await;
        match finalize {
            Ok(()) => match finalize_tx.commit().await {
                Ok(()) => Ok((false, response)),
                Err(err) => {
                    release_batch_placeholder(
                        self.uow.as_ref(),
                        self.platform.as_ref(),
                        actor,
                        scope,
                        idempotency_key,
                        &hash,
                        claim_id,
                    )
                    .await;
                    Err(err)
                }
            },
            Err(err) => {
                if let Err(rollback_err) = finalize_tx.rollback().await {
                    tracing::warn!(error = %rollback_err, "批量上下架回填失败后回滚也失败");
                }
                release_batch_placeholder(
                    self.uow.as_ref(),
                    self.platform.as_ref(),
                    actor,
                    scope,
                    idempotency_key,
                    &hash,
                    claim_id,
                )
                .await;
                Err(err)
            }
        }
    }

    /// 单条上下架：独立短事务 + 内层幂等键；状态未变化时不写库、不写审计。
    #[allow(clippy::too_many_arguments)]
    async fn set_product_status_batch_item(
        &self,
        session: &SessionView,
        product_id: i64,
        status_label: &str,
        batch_key: &str,
        request_hash: &str,
        index: usize,
        request_id: Option<&str>,
    ) -> Result<Value, AppError> {
        let status = parse_product_status(status_label)?;
        // 内层键带外层请求哈希：同请求体重试哈希不变，已提交条目可复放；
        // 不同请求体哈希不同，跨代接管也不会撞旧键。
        let item_key = format!("{batch_key}:{request_hash}:{index}");
        let item_hash = quote_version_hash(&json!({
            "product_id": product_id,
            "status": status.as_str(),
        }));
        let mut tx = self.uow.begin_batch().await?;
        let result = async {
            match self
                .platform
                .claim_idempotency(
                    &mut *tx,
                    session.session.identity_id,
                    BATCH_PRODUCT_STATUS_ITEM_SCOPE,
                    &item_key,
                    &item_hash,
                )
                .await?
            {
                IdempotencyOutcome::Replay { response_body, .. } => return Ok(response_body),
                IdempotencyOutcome::Conflict => return Err(AppError::IdempotencyKeyReused),
                IdempotencyOutcome::Proceed => {}
            }
            let before = self
                .catalog
                .product(&mut *tx, ProductId::new(product_id))
                .await?
                .ok_or(AppError::NotFound)?;
            let product = if before.status == status {
                before
            } else {
                let product = self
                    .catalog
                    .set_product_status(&mut *tx, ProductId::new(product_id), status)
                    .await?;
                self.append_audit(
                    &mut *tx,
                    session,
                    request_id,
                    "catalog.product.status_changed",
                    "product",
                    Some(product_id),
                    Some(json!({"status": before.status.as_str()})),
                    Some(json!({"status": product.status.as_str()})),
                )
                .await?;
                product
            };
            let response = json!({
                "product_id": product.product_id.get(),
                "status": product.status.as_str(),
            });
            self.platform
                .save_idempotent_response(
                    &mut *tx,
                    session.session.identity_id,
                    BATCH_PRODUCT_STATUS_ITEM_SCOPE,
                    &item_key,
                    200,
                    &response,
                )
                .await?;
            Ok(response)
        }
        .await;
        finish(tx, result).await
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

fn sanitize_detail_field(raw: &str) -> Result<String, AppError> {
    if raw.chars().count() > MAX_DETAIL_HTML_CHARS {
        return Err(AppError::Validation(vec![FieldError::new(
            "detail_html",
            format!("商品详情最多 {MAX_DETAIL_HTML_CHARS} 字"),
        )]));
    }
    Ok(sanitize_detail_html(raw))
}

/// 判断 `PUT /admin/products/{id}` 是否实际变更了价格（含清空等级价）。
fn price_changed(before: &ProductView, input: &ProductUpdateInput) -> bool {
    let Some(skus) = input.skus.as_ref() else {
        return false;
    };
    for sku in skus {
        let Some(sku_id) = sku.sku_id else {
            if sku.units.iter().any(|unit| unit.base_price_cent > 0) {
                return true;
            }
            continue;
        };
        let Some(before_sku) = before.skus.iter().find(|item| item.sku_id == sku_id) else {
            return true;
        };
        for unit in &sku.units {
            let Some(unit_id) = unit.sku_unit_id else {
                return true;
            };
            let Some(before_unit) = before_sku
                .units
                .iter()
                .find(|item| item.sku_unit_id == unit_id)
            else {
                return true;
            };
            if before_unit.base_price_cent != unit.base_price_cent {
                return true;
            }
            for level in &unit.level_prices {
                match before_unit
                    .level_prices
                    .iter()
                    .find(|item| item.level_id == level.level_id)
                {
                    Some(existing) => {
                        if existing.amount_cent != level.amount_cent
                            || existing.coupon_allowed != level.coupon_allowed
                        {
                            return true;
                        }
                    }
                    None => {
                        if level.amount_cent.is_some() {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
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
    let mut seen = std::collections::HashSet::new();
    let mut duplicated = Vec::new();
    for (product_id, _) in items {
        if !seen.insert(*product_id) {
            duplicated.push(*product_id);
        }
    }
    if !duplicated.is_empty() {
        duplicated.sort_unstable();
        duplicated.dedup();
        errors.push(FieldError::new(
            "items",
            format!("同批不能重复商品 id：{duplicated:?}"),
        ));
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
