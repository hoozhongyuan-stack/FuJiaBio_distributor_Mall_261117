//! catalog 模块：分类、商品、规格、销售单位与换算、重量（唯一写入主权）。
//!
//! 依据 PRD §5.1：
//! - 二级分类，一级分类可上传图标；
//! - 同一规格的销售单位不可重复换算倍数，库存与成本从仓库记录读取；
//! - 重量未配置时估重显示「—」而不是 0（C15）；
//! - 「仅采购用」单位（`sellable = false`）不得出现在客户侧价格与下单页（C30）。
//!
//! 本模块只提供资料事实，不决定「谁能看到价」——那是 `pricing` 与调用方资格判定的事。

use std::sync::Arc;

use b2b_core::{
    AppError, BoxFuture, CategoryId, CustomerLevelId, Money, ProductId, SkuId, SkuUnitId,
    TransactionHandle,
};

/// 分类节点（一级 `parent_id = None`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryNode {
    pub category_id: CategoryId,
    pub name: String,
    pub parent_id: Option<CategoryId>,
    pub icon_key: Option<String>,
    pub sort_no: i32,
    pub hidden: bool,
    pub product_count: i64,
}

/// 商品状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductStatus {
    Draft,
    On,
    Off,
}

impl ProductStatus {
    pub const ALL: [Self; 3] = [Self::Draft, Self::On, Self::Off];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == raw)
    }

    /// 只有上架商品出现在客户侧可购列表（PRD §5.1）。
    #[must_use]
    pub const fn is_on_sale(self) -> bool {
        matches!(self, Self::On)
    }
}

/// 销售单位的等级价（后台商品详情/编辑返回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelPriceView {
    pub level_id: CustomerLevelId,
    /// `None` = 按等级折扣自动计算。
    pub amount_cent: Option<i64>,
    pub coupon_allowed: bool,
}

/// 一个销售单位。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkuUnitView {
    pub sku_unit_id: SkuUnitId,
    pub unit_name: String,
    /// 换算到基础单位的倍数，如 1 箱 = 12 瓶 → 12。
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    pub min_order_qty: i64,
    /// false = 仅采购用，不得出现在客户侧价格与下单页（C30）。
    pub sellable: bool,
    pub on_sale: bool,
    /// 等级价列表（后台详情用；客户侧不输出该字段）。
    pub level_prices: Vec<LevelPriceView>,
}

impl SkuUnitView {
    #[must_use]
    pub fn base_price(&self) -> Money {
        Money::from_cent(self.base_price_cent)
    }
}

/// 一个规格（SKU）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkuView {
    pub sku_id: SkuId,
    pub code: String,
    pub spec_text: String,
    pub base_unit: String,
    /// 基础单位重量，千分之一千克（`numeric(10,3) kg`）；`None` 表示未配置。
    pub weight_kg_milli: Option<i64>,
    pub on_sale: bool,
    pub units: Vec<SkuUnitView>,
}

/// 商品（列表与详情共用同一份资料）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductView {
    pub product_id: ProductId,
    pub code: String,
    pub name: String,
    pub category_id: CategoryId,
    pub category_name: String,
    pub status: ProductStatus,
    pub image_keys: Vec<String>,
    pub detail_html: String,
    pub skus: Vec<SkuView>,
}

impl ProductView {
    /// 客户侧可售规格：上架商品下的上架规格与可售单位。
    pub fn purchasable_units(&self) -> impl Iterator<Item = (&SkuView, &SkuUnitView)> {
        self.skus.iter().filter(|sku| sku.on_sale).flat_map(|sku| {
            sku.units
                .iter()
                .filter(|unit| unit.sellable && unit.on_sale)
                .map(move |unit| (sku, unit))
        })
    }

    /// 基础价区间（按可售单位）；没有可售单位时返回 `None`，调用方按资格决定是否返回。
    #[must_use]
    pub fn price_range_cent(&self) -> Option<(i64, i64)> {
        let mut range: Option<(i64, i64)> = None;
        for (_, unit) in self.purchasable_units() {
            range = Some(match range {
                None => (unit.base_price_cent, unit.base_price_cent),
                Some((min, max)) => (min.min(unit.base_price_cent), max.max(unit.base_price_cent)),
            });
        }
        range
    }
}

/// 商品列表筛选。
#[derive(Debug, Clone, Default)]
pub struct ProductFilter {
    pub category_id: Option<CategoryId>,
    pub keyword: Option<String>,
    pub only_on_sale: bool,
    /// 后台列表按商品状态筛选（`draft` / `on` / `off`）。
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

/// 商品编辑时的销售单位入参（带既有 id 则原地更新，否则新增）。
#[derive(Debug, Clone)]
pub struct SkuUnitUpdateInput {
    pub sku_unit_id: Option<SkuUnitId>,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    pub min_order_qty: i64,
    pub sellable: bool,
    pub level_prices: Vec<LevelPriceInput>,
}

/// 商品编辑时的规格入参（带既有 id 则原地更新，否则新增）。
#[derive(Debug, Clone)]
pub struct SkuUpdateInput {
    pub sku_id: Option<SkuId>,
    pub code: Option<String>,
    pub spec_text: String,
    pub base_unit: String,
    pub weight_kg_milli: Option<i64>,
    pub units: Vec<SkuUnitUpdateInput>,
}

/// 后台商品编辑入参；未提供的可选字段保持原值。
#[derive(Debug, Clone)]
pub struct ProductUpdateInput {
    pub code: Option<String>,
    pub name: String,
    pub category_id: CategoryId,
    pub status: Option<ProductStatus>,
    pub detail_html: Option<String>,
    pub image_keys: Option<Vec<String>>,
    pub skus: Option<Vec<SkuUpdateInput>>,
}

/// 销售单位入参。
#[derive(Debug, Clone)]
pub struct SkuUnitInput {
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
    pub min_order_qty: i64,
    pub sellable: bool,
}

/// 等级价入参：`amount_cent = None` 表示按等级折扣自动计算。
#[derive(Debug, Clone)]
pub struct LevelPriceInput {
    pub level_id: CustomerLevelId,
    pub amount_cent: Option<i64>,
    pub coupon_allowed: bool,
}

/// 规格入参。
#[derive(Debug, Clone)]
pub struct SkuInput {
    pub code: Option<String>,
    pub spec_text: String,
    pub base_unit: String,
    pub weight_kg_milli: Option<i64>,
    pub units: Vec<SkuUnitInput>,
    pub level_prices: Vec<LevelPriceInput>,
}

/// 商品入参。
#[derive(Debug, Clone)]
pub struct ProductInput {
    pub code: Option<String>,
    pub name: String,
    pub category_id: CategoryId,
    pub status: ProductStatus,
    pub detail_html: String,
    pub image_keys: Vec<String>,
    pub skus: Vec<SkuInput>,
}

/// 按旧编码定位销售单位（期初库存/商品导入用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkuUnitRef {
    pub sku_unit_id: SkuUnitId,
    pub sku_id: SkuId,
    pub sku_code: String,
    pub unit_name: String,
    pub factor_to_base: i64,
    pub base_price_cent: i64,
}

/// 规格状态引用（M4-08：停用规格 / 商品拦截，关闭 M4-07 N3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkuStatusRef {
    pub sku_id: i64,
    pub code: String,
    /// `skus.status`：`on` / `off`。
    pub status: String,
    /// `products.status`。
    pub product_status: String,
}

impl SkuStatusRef {
    /// 规格与商品都必须在启用中。
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.status == "on" && self.product_status == "on"
    }
}

/// catalog 数据入口。
pub trait CatalogRepository: Send + Sync + std::fmt::Debug {
    fn categories<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        include_hidden: bool,
    ) -> BoxFuture<'a, Result<Vec<CategoryNode>, AppError>>;

    fn products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a ProductFilter,
    ) -> BoxFuture<'a, Result<(Vec<ProductView>, i64), AppError>>;

    fn product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: ProductId,
    ) -> BoxFuture<'a, Result<Option<ProductView>, AppError>>;

    fn create_category<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&'a str>,
        sort_no: i32,
    ) -> BoxFuture<'a, Result<CategoryNode, AppError>>;

    /// 编辑分类（改名/排序/图标/显隐/父级）。
    #[allow(clippy::too_many_arguments)]
    fn update_category<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _category_id: CategoryId,
        _name: &'a str,
        _parent_id: Option<CategoryId>,
        _icon_key: Option<&'a str>,
        _sort_no: i32,
        _hidden: bool,
    ) -> BoxFuture<'a, Result<CategoryNode, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::update_category")) })
    }

    /// 删除分类（仅无子分类且无商品引用时允许）。
    fn delete_category<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _category_id: CategoryId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::delete_category")) })
    }

    fn create_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a ProductInput,
    ) -> BoxFuture<'a, Result<ProductView, AppError>>;

    /// 编辑商品（含规格/单位/等级价/主图/详情；编号仅允许改一次）。
    fn update_product<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _product_id: ProductId,
        _input: &'a ProductUpdateInput,
    ) -> BoxFuture<'a, Result<ProductView, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::update_product")) })
    }

    fn set_product_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: ProductId,
        status: ProductStatus,
    ) -> BoxFuture<'a, Result<ProductView, AppError>>;

    /// 等级价维护：`amount_cent = None` 清空 → 恢复按等级折扣自动计算。
    fn set_level_price<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_unit_id: SkuUnitId,
        level_id: CustomerLevelId,
        amount_cent: Option<i64>,
        coupon_allowed: bool,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    fn find_sku_unit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        sku_code: &'a str,
        unit_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<SkuUnitRef>, AppError>>;

    fn find_category_by_name<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        parent_id: Option<CategoryId>,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<CategoryId>, AppError>>;

    fn find_product_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<ProductId>, AppError>>;

    /// 启用中的仓库（默认仓在前），供报价/下单选择 `warehouse_id`。
    fn warehouses<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<WarehouseView>, AppError>>;

    /// 按规格 id 批量读规格 / 商品状态（M4-08 停用拦截；只读）。
    fn sku_statuses<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<SkuStatusRef>, AppError>>;

    /// 分类下的全部规格（盘点 `scope=category` 取快照范围；只读）。
    fn skus_in_category<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _category_id: i64,
    ) -> BoxFuture<'a, Result<Vec<SkuStatusRef>, AppError>>;
}

/// 仓库视图（契约 `GET /warehouses`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarehouseView {
    pub warehouse_id: i64,
    pub code: String,
    pub name: String,
    pub is_default: bool,
}

/// catalog 门面。
#[derive(Debug, Clone)]
pub struct CatalogFacade {
    repo: Arc<dyn CatalogRepository>,
}

impl CatalogFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn CatalogRepository>) -> Self {
        Self { repo }
    }

    pub async fn categories(
        &self,
        tx: &mut dyn TransactionHandle,
        include_hidden: bool,
    ) -> Result<Vec<CategoryNode>, AppError> {
        self.repo.categories(tx, include_hidden).await
    }

    pub async fn products(
        &self,
        tx: &mut dyn TransactionHandle,
        filter: &ProductFilter,
    ) -> Result<(Vec<ProductView>, i64), AppError> {
        self.repo.products(tx, filter).await
    }

    pub async fn product(
        &self,
        tx: &mut dyn TransactionHandle,
        product_id: ProductId,
    ) -> Result<Option<ProductView>, AppError> {
        self.repo.product(tx, product_id).await
    }

    pub async fn warehouses(
        &self,
        tx: &mut dyn TransactionHandle,
    ) -> Result<Vec<WarehouseView>, AppError> {
        self.repo.warehouses(tx).await
    }

    /// 规格 / 商品状态（停用拦截用；只读）。
    pub async fn sku_statuses(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_ids: &[i64],
    ) -> Result<Vec<SkuStatusRef>, AppError> {
        self.repo.sku_statuses(tx, sku_ids).await
    }

    /// 分类下的全部规格（只读）。
    pub async fn skus_in_category(
        &self,
        tx: &mut dyn TransactionHandle,
        category_id: i64,
    ) -> Result<Vec<SkuStatusRef>, AppError> {
        self.repo.skus_in_category(tx, category_id).await
    }

    pub async fn create_category(
        &self,
        tx: &mut dyn TransactionHandle,
        name: &str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&str>,
        sort_no: i32,
    ) -> Result<CategoryNode, AppError> {
        if name.trim().is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "name",
                "分类名称不能为空",
            )]));
        }
        self.repo
            .create_category(tx, name.trim(), parent_id, icon_key, sort_no)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_category(
        &self,
        tx: &mut dyn TransactionHandle,
        category_id: CategoryId,
        name: &str,
        parent_id: Option<CategoryId>,
        icon_key: Option<&str>,
        sort_no: i32,
        hidden: bool,
    ) -> Result<CategoryNode, AppError> {
        if name.trim().is_empty() {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "name",
                "分类名称不能为空",
            )]));
        }
        self.repo
            .update_category(
                tx,
                category_id,
                name.trim(),
                parent_id,
                icon_key,
                sort_no,
                hidden,
            )
            .await
    }

    pub async fn delete_category(
        &self,
        tx: &mut dyn TransactionHandle,
        category_id: CategoryId,
    ) -> Result<(), AppError> {
        self.repo.delete_category(tx, category_id).await
    }

    pub async fn create_product(
        &self,
        tx: &mut dyn TransactionHandle,
        input: &ProductInput,
    ) -> Result<ProductView, AppError> {
        validate_product(input)?;
        self.repo.create_product(tx, input).await
    }

    pub async fn update_product(
        &self,
        tx: &mut dyn TransactionHandle,
        product_id: ProductId,
        input: &ProductUpdateInput,
    ) -> Result<ProductView, AppError> {
        validate_product_update(input)?;
        self.repo.update_product(tx, product_id, input).await
    }

    pub async fn set_product_status(
        &self,
        tx: &mut dyn TransactionHandle,
        product_id: ProductId,
        status: ProductStatus,
    ) -> Result<ProductView, AppError> {
        self.repo.set_product_status(tx, product_id, status).await
    }

    pub async fn set_level_price(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_unit_id: SkuUnitId,
        level_id: CustomerLevelId,
        amount_cent: Option<i64>,
        coupon_allowed: bool,
    ) -> Result<(), AppError> {
        if amount_cent.is_some_and(|cent| cent <= 0) {
            return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                "amount_cent",
                "等级价金额必须大于零；清空请传 null",
            )]));
        }
        self.repo
            .set_level_price(tx, sku_unit_id, level_id, amount_cent, coupon_allowed)
            .await
    }

    pub async fn find_sku_unit(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_code: &str,
        unit_name: &str,
    ) -> Result<Option<SkuUnitRef>, AppError> {
        self.repo.find_sku_unit(tx, sku_code, unit_name).await
    }

    pub async fn find_category_by_name(
        &self,
        tx: &mut dyn TransactionHandle,
        parent_id: Option<CategoryId>,
        name: &str,
    ) -> Result<Option<CategoryId>, AppError> {
        self.repo.find_category_by_name(tx, parent_id, name).await
    }

    pub async fn find_product_by_code(
        &self,
        tx: &mut dyn TransactionHandle,
        code: &str,
    ) -> Result<Option<ProductId>, AppError> {
        self.repo.find_product_by_code(tx, code).await
    }
}

fn validate_product(input: &ProductInput) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if input.name.trim().is_empty() {
        errors.push(b2b_core::FieldError::new("name", "商品名称不能为空"));
    }
    if input.status.is_on_sale() && input.skus.is_empty() {
        errors.push(b2b_core::FieldError::new("skus", "上架前至少需要一个规格"));
    }
    for sku in &input.skus {
        if sku.base_unit.trim().is_empty() {
            errors.push(b2b_core::FieldError::new(
                "base_unit",
                "库存基础单位不能为空",
            ));
        }
        if sku.units.is_empty() {
            errors.push(b2b_core::FieldError::new(
                "units",
                "每个规格至少需要一个销售单位",
            ));
        }
        let mut names = std::collections::HashSet::new();
        let mut factors = std::collections::HashSet::new();
        for unit in &sku.units {
            if unit.unit_name.trim().is_empty() {
                errors.push(b2b_core::FieldError::new(
                    "unit_name",
                    "销售单位名称不能为空",
                ));
            }
            if unit.factor_to_base <= 0 {
                errors.push(b2b_core::FieldError::new(
                    "factor_to_base",
                    "换算倍数必须大于零",
                ));
            }
            if unit.base_price_cent <= 0 {
                errors.push(b2b_core::FieldError::new(
                    "base_price_cent",
                    "基础价必须大于零",
                ));
            }
            if unit.min_order_qty <= 0 {
                errors.push(b2b_core::FieldError::new(
                    "min_order_qty",
                    "起订量必须大于零",
                ));
            }
            if !names.insert(unit.unit_name.trim().to_owned()) {
                errors.push(b2b_core::FieldError::new(
                    "unit_name",
                    "同一规格的销售单位不可重复",
                ));
            }
            if !factors.insert(unit.factor_to_base) {
                errors.push(b2b_core::FieldError::new(
                    "factor_to_base",
                    "同一规格的换算倍数不可重复",
                ));
            }
        }
        if sku.weight_kg_milli.is_some_and(|weight| weight <= 0) {
            errors.push(b2b_core::FieldError::new(
                "weight_kg",
                "重量必须大于零；未配置请传 null",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

fn validate_product_update(input: &ProductUpdateInput) -> Result<(), AppError> {
    let mut errors = Vec::new();
    if input.name.trim().is_empty() {
        errors.push(b2b_core::FieldError::new("name", "商品名称不能为空"));
    }
    if input.skus.as_ref().is_some_and(Vec::is_empty) {
        errors.push(b2b_core::FieldError::new(
            "skus",
            "编辑商品至少保留一个规格",
        ));
    }
    for sku in input.skus.iter().flatten() {
        if sku.base_unit.trim().is_empty() {
            errors.push(b2b_core::FieldError::new(
                "base_unit",
                "库存基础单位不能为空",
            ));
        }
        if sku.units.is_empty() {
            errors.push(b2b_core::FieldError::new(
                "units",
                "每个规格至少需要一个销售单位",
            ));
        }
        if sku.weight_kg_milli.is_some_and(|weight| weight <= 0) {
            errors.push(b2b_core::FieldError::new(
                "weight_kg",
                "重量必须大于零；未配置请传 null",
            ));
        }
        let mut names = std::collections::HashSet::new();
        let mut factors = std::collections::HashSet::new();
        for unit in &sku.units {
            if unit.unit_name.trim().is_empty() {
                errors.push(b2b_core::FieldError::new(
                    "unit_name",
                    "销售单位名称不能为空",
                ));
            }
            if unit.factor_to_base <= 0 {
                errors.push(b2b_core::FieldError::new(
                    "factor_to_base",
                    "换算倍数必须大于零",
                ));
            }
            if unit.base_price_cent <= 0 {
                errors.push(b2b_core::FieldError::new(
                    "base_price_cent",
                    "基础价必须大于零",
                ));
            }
            if unit.min_order_qty <= 0 {
                errors.push(b2b_core::FieldError::new(
                    "min_order_qty",
                    "起订量必须大于零",
                ));
            }
            if !names.insert(unit.unit_name.trim().to_owned()) {
                errors.push(b2b_core::FieldError::new(
                    "unit_name",
                    "同一规格的销售单位不可重复",
                ));
            }
            if !factors.insert(unit.factor_to_base) {
                errors.push(b2b_core::FieldError::new(
                    "factor_to_base",
                    "同一规格的换算倍数不可重复",
                ));
            }
            if unit
                .level_prices
                .iter()
                .any(|price| price.amount_cent.is_some_and(|cent| cent <= 0))
            {
                errors.push(b2b_core::FieldError::new(
                    "amount_cent",
                    "等级价金额必须大于零；清空请传 null",
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn product_with_units(units: Vec<SkuUnitView>) -> ProductView {
        ProductView {
            product_id: ProductId::new(1),
            code: "P000001".to_owned(),
            name: "测试商品".to_owned(),
            category_id: CategoryId::new(1),
            category_name: "测试分类".to_owned(),
            status: ProductStatus::On,
            image_keys: Vec::new(),
            detail_html: String::new(),
            skus: vec![SkuView {
                sku_id: SkuId::new(1),
                code: "S000001".to_owned(),
                spec_text: "330ml".to_owned(),
                base_unit: "瓶".to_owned(),
                weight_kg_milli: Some(500),
                on_sale: true,
                units,
            }],
        }
    }

    fn unit(id: i64, name: &str, factor: i64, price: i64, sellable: bool) -> SkuUnitView {
        SkuUnitView {
            sku_unit_id: SkuUnitId::new(id),
            unit_name: name.to_owned(),
            factor_to_base: factor,
            base_price_cent: price,
            min_order_qty: 1,
            sellable,
            on_sale: true,
            level_prices: Vec::new(),
        }
    }

    #[test]
    fn price_range_ignores_purchase_only_units() {
        let product = product_with_units(vec![
            unit(1, "瓶", 1, 500, true),
            unit(2, "箱", 12, 5_200, true),
            // 仅采购用单位不得出现在客户侧价格（C30）
            unit(3, "托盘", 120, 45_000, false),
        ]);
        assert_eq!(product.price_range_cent(), Some((500, 5_200)));
    }

    #[test]
    fn purchasing_units_exclude_unsellable_and_off_sale() {
        let mut off = unit(4, "提", 6, 2_800, true);
        off.on_sale = false;
        let product = product_with_units(vec![unit(1, "瓶", 1, 500, true), off]);
        let names: Vec<_> = product
            .purchasable_units()
            .map(|(_, unit)| unit.unit_name.as_str())
            .collect();
        assert_eq!(names, ["瓶"]);
    }

    #[test]
    fn product_status_literals_are_stable() {
        assert_eq!(
            ProductStatus::ALL.map(ProductStatus::as_str),
            ["draft", "on", "off"]
        );
        assert!(ProductStatus::On.is_on_sale());
        assert!(!ProductStatus::Off.is_on_sale());
        assert_eq!(ProductStatus::from_literal("online"), None);
    }

    #[test]
    fn duplicate_unit_names_and_factors_are_rejected() {
        let input = ProductInput {
            code: None,
            name: "商品".to_owned(),
            category_id: CategoryId::new(1),
            status: ProductStatus::On,
            detail_html: String::new(),
            image_keys: Vec::new(),
            skus: vec![SkuInput {
                code: None,
                spec_text: String::new(),
                base_unit: "瓶".to_owned(),
                weight_kg_milli: None,
                units: vec![
                    SkuUnitInput {
                        unit_name: "箱".to_owned(),
                        factor_to_base: 12,
                        base_price_cent: 5_200,
                        min_order_qty: 1,
                        sellable: true,
                    },
                    SkuUnitInput {
                        unit_name: "箱".to_owned(),
                        factor_to_base: 12,
                        base_price_cent: 5_200,
                        min_order_qty: 1,
                        sellable: true,
                    },
                ],
                level_prices: Vec::new(),
            }],
        };
        let err = validate_product(&input).unwrap_err();
        let details = err.field_errors().unwrap();
        let fields: Vec<_> = details.iter().map(|field| field.field.as_str()).collect();
        assert!(fields.contains(&"unit_name"));
        assert!(fields.contains(&"factor_to_base"));
    }
}
