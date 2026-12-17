//! 商品资料维护用例：分类、商品、上下架、等级价。
//!
//! 等级价由 catalog 模块维护（资料主权），一客一价由 pricing 模块维护（价格主权），
//! 两者不混用：清空等级价只删 `sku_level_prices` 行，不动任何客户专属价。

use std::sync::Arc;

use b2b_core::ports::UnitOfWork;
use b2b_core::{AppError, CategoryId, CustomerLevelId, ProductId, SkuUnitId, TransactionHandle};
use b2b_modules::{CatalogFacade, CategoryNode, ProductInput, ProductStatus, ProductView};

/// 商品资料维护用例。
#[derive(Clone)]
pub struct CatalogAdminWorkflow {
    uow: Arc<dyn UnitOfWork>,
    catalog: Arc<CatalogFacade>,
}

impl CatalogAdminWorkflow {
    #[must_use]
    pub fn new(uow: Arc<dyn UnitOfWork>, catalog: Arc<CatalogFacade>) -> Self {
        Self { uow, catalog }
    }

    pub async fn create_category(
        &self,
        name: &str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&str>,
        sort_no: i32,
    ) -> Result<CategoryNode, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .catalog
            .create_category(&mut *tx, name, parent_id, icon_key, sort_no)
            .await;
        finish(tx, result).await
    }

    pub async fn create_product(&self, input: &ProductInput) -> Result<ProductView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self.catalog.create_product(&mut *tx, input).await;
        finish(tx, result).await
    }

    pub async fn set_product_status(
        &self,
        product_id: ProductId,
        status: ProductStatus,
    ) -> Result<ProductView, AppError> {
        let mut tx = self.uow.begin().await?;
        let result = self
            .catalog
            .set_product_status(&mut *tx, product_id, status)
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
