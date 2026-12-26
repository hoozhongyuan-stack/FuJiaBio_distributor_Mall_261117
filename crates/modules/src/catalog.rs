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
    /// 按商品 id 批量查询（V2-B-06 装修 `product_grid.ref_ids` 解析）：非空时按传入顺序返回。
    pub ids: Option<Vec<i64>>,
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

    /// 按 `sku_unit_id` 批量读单位信息（手工入库建单校验/落库用；只读）。
    fn sku_units_by_ids<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _sku_unit_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<SkuUnitRef>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("catalog::sku_units_by_ids")) })
    }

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

    /// 按 `sku_unit_id` 批量读单位信息（手工入库建单校验/落库用；只读）。
    pub async fn sku_units_by_ids(
        &self,
        tx: &mut dyn TransactionHandle,
        sku_unit_ids: &[i64],
    ) -> Result<Vec<SkuUnitRef>, AppError> {
        self.repo.sku_units_by_ids(tx, sku_unit_ids).await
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

/// 商品详情 HTML 长度上限（字符数）。
pub const MAX_DETAIL_HTML_CHARS: usize = 50_000;

const DETAIL_ALLOWED_TAGS: &[&str] = &[
    "p",
    "br",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "ul",
    "ol",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "div",
    "span",
    "table",
    "thead",
    "tbody",
    "tr",
    "th",
    "td",
    "blockquote",
    "code",
    "pre",
    "a",
    "img",
];

/// 识别从 `start` 开始的合法 HTML 实体（`&amp;` / `&lt;` / `&#62;` / `&#x3e;`），
/// 返回实体结束分号后的字节下标；非法则返回 `None`。
fn valid_entity_end(raw: &str, start: usize) -> Option<usize> {
    let rest = &raw[start..];
    let after_amp = rest.strip_prefix('&')?;
    let bytes = after_amp.as_bytes();
    let (body_start, hex) = match bytes.first() {
        Some(b'#') => {
            if matches!(bytes.get(1), Some(b'x' | b'X')) {
                (2, true)
            } else {
                (1, false)
            }
        }
        _ => (0, false),
    };
    let mut index = body_start;
    if hex {
        while index < bytes.len() && bytes[index].is_ascii_hexdigit() && index - body_start < 6 {
            index += 1;
        }
        if index == body_start || bytes.get(index) != Some(&b';') {
            return None;
        }
        return Some(start + 1 + index + 1);
    }
    if body_start == 0 {
        if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
            return None;
        }
        while index < bytes.len() && bytes[index].is_ascii_alphanumeric() && index < 32 {
            index += 1;
        }
    } else {
        while index < bytes.len() && bytes[index].is_ascii_digit() && index - body_start < 7 {
            index += 1;
        }
        if index == body_start {
            return None;
        }
    }
    if bytes.get(index) != Some(&b';') {
        return None;
    }
    Some(start + 1 + index + 1)
}

/// 转义文本/属性，但保留已经合法的 HTML 实体，避免把 `&amp;` / `&lt;` 二次转义成 `&amp;amp;`。
fn push_escaped_html(raw: &str, escape_quotes: bool, output: &mut String) {
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let ch = raw[cursor..].chars().next().expect("cursor 位于字符边界");
        match ch {
            '&' => {
                if let Some(end) = valid_entity_end(raw, cursor) {
                    output.push_str(&raw[cursor..end]);
                    cursor = end;
                } else {
                    output.push_str("&amp;");
                    cursor += 1;
                }
            }
            '<' => {
                output.push_str("&lt;");
                cursor += 1;
            }
            '>' => {
                output.push_str("&gt;");
                cursor += 1;
            }
            '"' if escape_quotes => {
                output.push_str("&quot;");
                cursor += 1;
            }
            _ => {
                output.push(ch);
                cursor += ch.len_utf8();
            }
        }
    }
}

fn escape_html_text(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    push_escaped_html(raw, false, &mut output);
    output
}

fn escape_html_attr(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    push_escaped_html(raw, true, &mut output);
    output
}

/// HTML5 ASCII 空白：只有这 5 个字符算空白；VT、NBSP、全角空格都不算。
fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

/// 找标签结束 `>`（按 HTML5 标签/属性状态机）：只有引号属性值内的 `>` 不算结束，
/// 无引号属性值里的 `"`/`'` 只是普通字符，不会让标签“吞掉”后续属性。
fn find_tag_end(rest: &str) -> Option<usize> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        TagName,
        BeforeAttrName,
        AttrName,
        AfterAttrName,
        BeforeAttrValue,
        DoubleQuoted,
        SingleQuoted,
        UnquotedValue,
    }

    let mut state = State::TagName;
    for (index, ch) in rest.char_indices() {
        match state {
            State::TagName => {
                if ch == '>' {
                    return Some(index);
                }
                if is_html_space(ch) || ch == '/' {
                    state = State::BeforeAttrName;
                }
            }
            State::BeforeAttrName => {
                if ch == '>' {
                    return Some(index);
                }
                if !is_html_space(ch) && ch != '/' {
                    state = State::AttrName;
                }
            }
            State::AttrName => {
                if ch == '>' {
                    return Some(index);
                }
                if ch == '=' {
                    state = State::BeforeAttrValue;
                } else if is_html_space(ch) {
                    state = State::AfterAttrName;
                } else if ch == '/' {
                    state = State::BeforeAttrName;
                }
            }
            State::AfterAttrName => {
                if ch == '>' {
                    return Some(index);
                }
                if ch == '=' {
                    state = State::BeforeAttrValue;
                } else if ch == '/' {
                    state = State::BeforeAttrName;
                } else if !is_html_space(ch) {
                    state = State::AttrName;
                }
            }
            State::BeforeAttrValue => {
                if ch == '>' {
                    return Some(index);
                }
                if ch == '"' {
                    state = State::DoubleQuoted;
                } else if ch == '\'' {
                    state = State::SingleQuoted;
                } else if !is_html_space(ch) {
                    // 非 HTML5 空白（如 VT/NBSP/全角空格）按无引号值首字符处理；
                    // 随后的 `"` 属于无引号值，不进入引号态。
                    state = State::UnquotedValue;
                }
            }
            State::DoubleQuoted => {
                if ch == '"' {
                    state = State::BeforeAttrName;
                }
            }
            State::SingleQuoted => {
                if ch == '\'' {
                    state = State::BeforeAttrName;
                }
            }
            State::UnquotedValue => {
                if ch == '>' {
                    return Some(index);
                }
                if is_html_space(ch) {
                    state = State::BeforeAttrName;
                }
            }
        }
    }
    None
}

fn extract_attr(attrs: &str, target: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        let trimmed = rest.trim_start();
        let eq = trimmed.find('=')?;
        let name_part = trimmed[..eq].trim();
        let name = name_part
            .split(|ch: char| ch.is_whitespace() || ch == '/')
            .next_back()
            .unwrap_or("")
            .to_ascii_lowercase();
        let after_eq = trimmed[eq + 1..].trim_start();
        let (value, consumed) = match after_eq.chars().next()? {
            '"' | '\'' => {
                let quote = after_eq.chars().next()?;
                let inner = &after_eq[1..];
                let end = inner.find(quote)?;
                (inner[..end].to_owned(), end + 2)
            }
            _ => {
                let end = after_eq
                    .find(|ch: char| ch.is_whitespace() || ch == '>')
                    .unwrap_or(after_eq.len());
                (after_eq[..end].to_owned(), end)
            }
        };
        if name == target {
            return Some(value);
        }
        let consumed_in_eq = trimmed.len() - after_eq.len();
        let total = (rest.len() - trimmed.len()) + consumed_in_eq + consumed;
        if total >= rest.len() {
            return None;
        }
        rest = &rest[total..];
    }
}

/// 只解码一轮 HTML 实体（与浏览器解析属性值的行为一致）。
fn decode_html_entities_once(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find('&') {
        output.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some((decoded, consumed)) = decode_one_entity(after) {
            output.push(decoded);
            rest = &after[consumed..];
        } else {
            output.push('&');
            rest = &after[1..];
        }
    }
    output.push_str(rest);
    output
}

fn decode_one_entity(value: &str) -> Option<(char, usize)> {
    let semi = value[1..].find(';')?;
    let body = &value[1..1 + semi];
    if body.is_empty() || body.len() > 16 {
        return None;
    }
    let consumed = semi + 2;
    if let Some(number) = body.strip_prefix('#') {
        let code = if let Some(hex) = number
            .strip_prefix('x')
            .or_else(|| number.strip_prefix('X'))
        {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(code).map(|ch| (ch, consumed));
    }
    let ch = match body.to_ascii_lowercase().as_str() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "sol" => '/',
        "bsol" => '\\',
        "colon" => ':',
        "tab" => '\t',
        "newline" => '\n',
        "num" => '#',
        "lpar" => '(',
        "rpar" => ')',
        _ => return None,
    };
    Some((ch, consumed))
}

/// 解码后是否仍残留实体形态（如二次编码 `&amp;#47;`），防止浏览器多轮解码绕过。
fn contains_entity_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &value[i + 1..];
            if rest.starts_with('#') {
                return true;
            }
            for (idx, ch) in rest.char_indices() {
                if ch == ';' {
                    if idx > 0 {
                        return true;
                    }
                    break;
                }
                if !ch.is_ascii_alphanumeric() || idx >= 16 {
                    break;
                }
            }
        }
        i += 1;
    }
    false
}

/// 校验链接属性值：先解码一轮 HTML 实体再判断，堵住 `&#47;`、`&sol;`、`&#92;`、
/// `&bsol;` 等解码后变成跨站 `//host` 或反斜杠路径的绕过；返回解码后的安全值。
fn sanitize_href_value(raw: &str) -> Option<String> {
    let decoded = decode_html_entities_once(raw.trim());
    if contains_entity_like(&decoded) {
        return None;
    }
    let trimmed = decoded.trim();
    if trimmed.contains('\\') || trimmed.chars().any(char::is_control) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let safe = lower.starts_with("https://")
        || lower.starts_with("http://")
        || (trimmed.starts_with('/') && !trimmed.starts_with("//"));
    safe.then(|| trimmed.to_owned())
}

/// 图片地址收敛到受控文件路径：只接受 `/api/v1/files/<数字>` 或 `/files/<数字>`。
fn is_safe_img_src(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.contains('\\') || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Some(rest) = trimmed
        .strip_prefix("/api/v1/files/")
        .or_else(|| trimmed.strip_prefix("/files/"))
    else {
        return false;
    };
    let suffix = rest.split('?').next().unwrap_or("");
    !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit())
}

fn skip_raw_element(raw: &str, from: usize, tag: &str) -> usize {
    let lower = raw[from..].to_ascii_lowercase();
    let needle = format!("</{tag}");
    match lower.find(&needle) {
        Some(rel) => {
            let close_start = from + rel;
            match raw[close_start..].find('>') {
                Some(end) => close_start + end + 1,
                None => raw.len(),
            }
        }
        None => raw.len(),
    }
}

fn truncate_html_chars(raw: String, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        return raw;
    }
    let mut truncated: String = raw.chars().take(max_chars).collect();
    if let (Some(open), Some(close)) = (truncated.rfind('<'), truncated.rfind('>')) {
        if open > close {
            truncated.truncate(open);
        }
    }
    truncated
}

fn is_void_detail_tag(name: &str) -> bool {
    name == "br" || name == "img"
}

/// 从已清洗的 HTML 中重算仍处于打开状态的标签栈（用于截断后补齐闭合）。
fn open_tags_in(html: &str) -> Vec<String> {
    let mut stack: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_lt) = html[cursor..].find('<') {
        let lt = cursor + rel_lt;
        let Some(rel_gt) = html[lt..].find('>') else {
            break;
        };
        let gt = lt + rel_gt;
        let inner = html[lt + 1..gt].trim();
        if let Some(rest) = inner.strip_prefix('/') {
            let name = rest
                .trim()
                .split(|ch: char| ch.is_whitespace() || ch == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some(pos) = stack.iter().rposition(|open| open == &name) {
                stack.truncate(pos);
            }
        } else if !inner.ends_with('/') {
            let name = inner
                .split(|ch: char| ch.is_whitespace() || ch == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if DETAIL_ALLOWED_TAGS.contains(&name.as_str()) && !is_void_detail_tag(&name) {
                stack.push(name);
            }
        }
        cursor = gt + 1;
    }
    stack
}

/// 按字符上限截断并补齐闭合标签，保证输出不超上限且标签闭合；返回 `(输出, 是否截断)`。
fn truncate_balanced_html(body: String, stack: &[String], max_chars: usize) -> (String, bool) {
    let closers_len: usize = stack.iter().map(|name| name.len() + 3).sum();
    if body.chars().count() + closers_len <= max_chars {
        let mut output = body;
        for name in stack.iter().rev() {
            output.push_str(&format!("</{name}>"));
        }
        return (output, false);
    }
    let budget = max_chars.saturating_sub(closers_len);
    let truncated = truncate_html_chars(body, budget);
    let remaining = open_tags_in(&truncated);
    let mut output = truncated;
    for name in remaining.iter().rev() {
        output.push_str(&format!("</{name}>"));
    }
    (output, true)
}

/// `<` 后是否像一个标签起点（字母 / `/字母` / `!` / `?`）；否则是裸 `<`，必须转义为文本。
fn looks_like_tag_start(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        Some(ch) if ch.is_ascii_alphabetic() => true,
        Some('/') => chars.next().is_some_and(|next| next.is_ascii_alphabetic()),
        Some('!') | Some('?') => true,
        _ => false,
    }
}

/// 商品详情 HTML 服务端白名单清洗：只保留安全排版标签，剥离脚本/样式/事件属性，
/// 仅允许安全链接与受控文件图片地址；保留合法 HTML 实体，裸 `<` 按文本转义；
/// 维护开标签栈并在结束/截断时补齐闭合标签。
#[must_use]
pub fn sanitize_detail_html(raw: &str) -> String {
    sanitize_detail_html_inner(raw, MAX_DETAIL_HTML_CHARS).0
}

/// 与 [`sanitize_detail_html`] 同一套白名单清洗，但输出超过 `max_chars` 时返回 `None`
/// （不静默截断）；供需要「清洗后长度超限即拒绝」的调用方使用（如协议正文）。
#[must_use]
pub fn sanitize_detail_html_bounded(raw: &str, max_chars: usize) -> Option<String> {
    let (clean, truncated) = sanitize_detail_html_inner(raw, max_chars);
    (!truncated).then_some(clean)
}

fn sanitize_detail_html_inner(raw: &str, max_chars: usize) -> (String, bool) {
    let mut output = String::with_capacity(raw.len().min(max_chars * 4));
    let mut stack: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let Some(rel_lt) = raw[cursor..].find('<') else {
            output.push_str(&escape_html_text(&raw[cursor..]));
            break;
        };
        let lt = cursor + rel_lt;
        if lt > cursor {
            output.push_str(&escape_html_text(&raw[cursor..lt]));
        }
        if raw[lt..].starts_with("<!--") {
            if let Some(end) = raw[lt..].find("-->") {
                cursor = lt + end + 3;
                continue;
            }
            break;
        }
        if !looks_like_tag_start(&raw[lt + 1..]) {
            output.push_str("&lt;");
            cursor = lt + 1;
            continue;
        }
        let Some(rel_gt) = find_tag_end(&raw[lt + 1..]) else {
            output.push_str("&lt;");
            cursor = lt + 1;
            continue;
        };
        let gt = lt + 1 + rel_gt;
        let inner = raw[lt + 1..gt].trim();
        if inner.starts_with('!') || inner.starts_with('?') {
            cursor = gt + 1;
            continue;
        }
        let (closing, rest) = match inner.strip_prefix('/') {
            Some(rest) => (true, rest.trim()),
            None => (false, inner),
        };
        let name_end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '/')
            .unwrap_or(rest.len());
        let name = rest[..name_end].to_ascii_lowercase();
        if !DETAIL_ALLOWED_TAGS.contains(&name.as_str()) {
            if !closing && (name == "script" || name == "style") {
                cursor = skip_raw_element(raw, gt + 1, &name);
                continue;
            }
            cursor = gt + 1;
            continue;
        }
        if closing {
            if !is_void_detail_tag(&name) {
                if let Some(pos) = stack.iter().rposition(|open| open == &name) {
                    while stack.len() > pos {
                        if let Some(open) = stack.pop() {
                            output.push_str(&format!("</{open}>"));
                        }
                    }
                }
            }
        } else {
            let attrs = &rest[name_end..];
            match name.as_str() {
                "img" => {
                    if let Some(src) = extract_attr(attrs, "src") {
                        if is_safe_img_src(&src) {
                            output.push_str(&format!(
                                "<img src=\"{}\"",
                                escape_html_attr(src.trim())
                            ));
                            if let Some(alt) = extract_attr(attrs, "alt") {
                                output.push_str(&format!(" alt=\"{}\"", escape_html_attr(&alt)));
                            }
                            output.push('>');
                        }
                    }
                }
                "a" => {
                    let href = extract_attr(attrs, "href")
                        .and_then(|href| sanitize_href_value(&href))
                        .map(|href| format!(" href=\"{}\"", escape_html_attr(href.trim())))
                        .unwrap_or_default();
                    output.push_str(&format!("<a{href} rel=\"noopener noreferrer\">"));
                    stack.push(name);
                }
                _ => {
                    output.push_str(&format!("<{name}>"));
                    if !is_void_detail_tag(&name) {
                        stack.push(name);
                    }
                }
            }
        }
        cursor = gt + 1;
    }
    truncate_balanced_html(output, &stack, max_chars)
}

fn is_dangerous_detail_attr(name: &str, value: Option<&str>) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("on") || lower == "srcdoc" {
        return true;
    }
    if !matches!(
        lower.as_str(),
        "href" | "src" | "action" | "formaction" | "poster" | "data" | "xlink:href"
    ) {
        return false;
    }
    let Some(value) = value else {
        return false;
    };
    let decoded = decode_html_entities_once(value);
    let compact: String = decoded
        .chars()
        .filter(|ch| !ch.is_whitespace() && !ch.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    compact.starts_with("javascript:")
        || compact.starts_with("vbscript:")
        || compact.starts_with("data:text/html")
        || compact.starts_with("data:image/svg")
}

/// 按 HTML5 属性解析语义清洗标签属性：`/` 只是属性分隔符（不终止解析，也不终止无引号值），
/// 无引号属性值只在 ASCII 空白处结束；`on*` 事件与危险 URL 属性整项丢弃，
/// 其余属性统一重序列化为 `name="escaped_value"`（值解码一轮后按双引号属性转义）。
fn strip_dangerous_detail_attrs(attrs: &str) -> String {
    let bytes = attrs.as_bytes();
    let mut output = String::with_capacity(attrs.len());
    let mut i = 0usize;
    while i < bytes.len() {
        // 跳过空白与 `/` 分隔符：`<img/src=x>`、`<img/onerror=...>` 的 `/` 后仍是属性。
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &attrs[name_start..i];
        if name.is_empty() {
            // 游离 `=`：跳过一个字符继续，保证循环前进。
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value: Option<&str> = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = Some(&attrs[value_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let value_start = i;
                // HTML5：无引号属性值只在空白处结束，`/` 属于值本身。
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = Some(&attrs[value_start..i]);
            }
        }
        if is_dangerous_detail_attr(name, value) {
            continue;
        }
        let decoded = decode_html_entities_once(value.unwrap_or(""));
        if !output.is_empty() {
            output.push(' ');
        }
        output.push_str(name);
        output.push_str("=\"");
        output.push_str(&escape_html_attr(&decoded));
        output.push('"');
    }
    output
}

/// 公开详情读侧的只读安全兜底：**不改写安全原文**（不再转义实体/不改大小写），
/// 只剥离 `script`/`style` 元素、`on*` 事件属性与 `javascript:` 等危险 URL，
/// 避免库内脏行经匿名读接口直接输出。写侧仍只做一次 [`sanitize_detail_html`]。
#[must_use]
pub fn sanitize_detail_html_readonly(raw: &str) -> String {
    if raw.is_empty() || !raw.contains('<') {
        return raw.to_owned();
    }
    let mut output = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let Some(rel_lt) = raw[cursor..].find('<') else {
            output.push_str(&raw[cursor..]);
            break;
        };
        let lt = cursor + rel_lt;
        if lt > cursor {
            output.push_str(&raw[cursor..lt]);
        }
        if raw[lt..].starts_with("<!--") {
            if let Some(end) = raw[lt..].find("-->") {
                cursor = lt + end + 3;
                continue;
            }
            break;
        }
        let Some(rel_gt) = find_tag_end(&raw[lt + 1..]) else {
            // 未闭合标签不能原样输出：与写侧一致只转义 `<` 后继续按文本/后续标签处理。
            output.push_str("&lt;");
            cursor = lt + 1;
            continue;
        };
        let gt = lt + 1 + rel_gt;
        let inner = &raw[lt + 1..gt];
        let trimmed = inner.trim();
        if trimmed.starts_with('!') || trimmed.starts_with('?') {
            cursor = gt + 1;
            continue;
        }
        let (closing, rest) = match trimmed.strip_prefix('/') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, trimmed),
        };
        let name_end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '/')
            .unwrap_or(rest.len());
        let name = rest[..name_end].to_ascii_lowercase();
        if name == "base" {
            // `<base>` 会改写文档 baseURI，连带把站内相对链接解析到外站；读侧兜底直接剥掉。
            cursor = gt + 1;
            continue;
        }
        if name == "script" || name == "style" {
            cursor = if closing {
                gt + 1
            } else {
                skip_raw_element(raw, gt + 1, &name)
            };
            continue;
        }
        let attrs = &rest[name_end..];
        let kept_attrs = strip_dangerous_detail_attrs(attrs);
        output.push('<');
        if closing {
            output.push('/');
        }
        output.push_str(&rest[..name_end]);
        if !kept_attrs.is_empty() {
            output.push(' ');
            output.push_str(&kept_attrs);
        }
        output.push('>');
        cursor = gt + 1;
    }
    output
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

    #[test]
    fn detail_html_whitelist_strips_scripts_and_event_attributes() {
        let dirty = r#"<p onclick="alert(1)">ok</p><script>alert('x')</script><img src="javascript:alert(1)" onerror="x"><a href="javascript:alert(1)">bad</a><a href="/api/v1/files/12">good</a>"#;
        let clean = sanitize_detail_html(dirty);
        assert!(clean.contains("<p>ok</p>"));
        assert!(!clean.contains("script"));
        assert!(!clean.contains("onerror"));
        assert!(!clean.contains("javascript:"));
        assert!(clean.contains("href=\"/api/v1/files/12\""));
        let long = "a".repeat(MAX_DETAIL_HTML_CHARS + 10);
        assert_eq!(
            sanitize_detail_html(&long).chars().count(),
            MAX_DETAIL_HTML_CHARS
        );
    }

    #[test]
    fn detail_html_preserves_entities_and_escapes_bare_lt_instead_of_dropping() {
        let input = "<p>A & B &amp; C &lt;tag&gt; 1 < 2 > 0 &#62; &#x3e;</p>";
        let clean = sanitize_detail_html(input);
        assert_eq!(
            clean,
            "<p>A &amp; B &amp; C &lt;tag&gt; 1 &lt; 2 &gt; 0 &#62; &#x3e;</p>"
        );
        // 幂等：已清洗内容再清洗不会出现 &amp;amp; 或二次转义
        assert_eq!(sanitize_detail_html(&clean), clean);
    }

    #[test]
    fn detail_html_closes_open_tags_on_end_and_mismatched_close() {
        assert_eq!(sanitize_detail_html("<div><p>hi"), "<div><p>hi</p></div>");
        assert_eq!(
            sanitize_detail_html("<div><p>hi</div>"),
            "<div><p>hi</p></div>"
        );
        assert_eq!(
            sanitize_detail_html("<strong><em>x</strong>"),
            "<strong><em>x</em></strong>"
        );
    }

    #[test]
    fn detail_html_rejects_backslash_urls_and_limits_img_src_to_managed_files() {
        let dirty = r#"<a href="/\evil.example/x">bad</a><a href="https://ok.example/?a=1&amp;b=2">ok</a><img src="https://evil.example/x.png"><img src="/api/v1/files/12" alt="a &amp; b">"#;
        let clean = sanitize_detail_html(dirty);
        assert!(!clean.contains("evil.example"), "危险地址必须剔除：{clean}");
        assert!(!clean.contains("\\"), "反斜杠 URL 必须拒绝：{clean}");
        assert!(clean.contains("href=\"https://ok.example/?a=1&amp;b=2\""));
        assert!(!clean.contains("img src=\"https://"));
        assert!(clean.contains("<img src=\"/api/v1/files/12\" alt=\"a &amp; b\">"));
    }

    #[test]
    fn detail_html_href_decodes_entities_once_before_scheme_check() {
        let dirty = r#"<a href="&#47;&#47;evil.example/a">1</a><a href="&sol;&sol;evil.example/b">2</a><a href="&#92;evil.example/c">3</a><a href="&bsol;&bsol;evil.example/d">4</a><a href="https:&#47;&#47;ok.example/x?a=1&amp;b=2">ok</a><a href="/rel/path">rel</a>"#;
        let clean = sanitize_detail_html(dirty);
        assert!(!clean.contains("evil.example"), "实体绕过必须拒绝：{clean}");
        assert!(
            clean.contains("href=\"https://ok.example/x?a=1&amp;b=2\""),
            "合法 https 解码后应按原文实体输出：{clean}"
        );
        assert!(clean.contains("href=\"/rel/path\""));
        // 二次编码仍拒绝
        let double = sanitize_detail_html(r#"<a href="&amp;#47;&#47;evil.example">x</a>"#);
        assert!(
            !double.contains("evil.example"),
            "二次编码绕过必须拒绝：{double}"
        );
    }

    #[test]
    fn detail_html_readonly_fallback_keeps_safe_source_and_strips_dangerous() {
        let safe = r#"<p>原文 &amp; 实体</p><a href="https://ok.example/?a=1&amp;b=2">link</a><img src="/api/v1/files/12" alt="图">"#;
        assert_eq!(sanitize_detail_html_readonly(safe), safe);

        let dirty = r#"<p onclick="alert(1)">ok</p><script>alert('x')</script><style>p{}</style><img src="javascript:alert(1)" onerror="x"><a href="java&#115;cript:alert(1)">bad</a><a href="/ok">fine</a>"#;
        let clean = sanitize_detail_html_readonly(dirty);
        assert!(!clean.to_ascii_lowercase().contains("<script"));
        assert!(!clean.contains("alert('x')"));
        assert!(!clean.to_ascii_lowercase().contains("<style"));
        assert!(!clean.contains("onclick"));
        assert!(!clean.contains("onerror"));
        assert!(!clean.to_ascii_lowercase().contains("javascript:"));
        assert!(clean.contains("<p>ok</p>"));
        assert!(clean.contains("href=\"/ok\""));
    }

    #[test]
    fn detail_html_readonly_parses_attrs_per_html5_and_strips_base() {
        let cases = [
            (
                r#"<img/src=x/onerror=alert(1)>"#,
                r#"<img src="x/onerror=alert(1)">"#,
            ),
            // 标签名后直接 `/onerror=`：`/` 后无属性值，事件属性仍必须剥离。
            (r#"<img/src/onerror=alert(1)>"#, r#"<img src="">"#),
            (r#"<img src=x/ onerror=alert(1)>"#, r#"<img src="x/">"#),
            (r#"<a/href="javascript:alert(1)">x</a>"#, "<a>x</a>"),
            (r#"<svg/onload=alert(1)>"#, "<svg>"),
            (
                r#"<IMG/SRC=x/ONERROR=alert(1)>"#,
                r#"<IMG SRC="x/ONERROR=alert(1)">"#,
            ),
            (r#"<IMG SRC=x/ ONERROR=alert(1)>"#, r#"<IMG SRC="x/">"#),
            (r#"<A/HREF="javascript:alert(1)">x</A>"#, "<A>x</A>"),
            (r#"<SVG/ONLOAD=alert(1)>"#, "<SVG>"),
            (
                r#"<base href="https://example.com/sub/"><a href="cart.html">去购物车</a>"#,
                r#"<a href="cart.html">去购物车</a>"#,
            ),
            (
                r#"<BASE HREF="https://example.com/sub/"><A HREF="cart.html">去购物车</A>"#,
                r#"<A HREF="cart.html">去购物车</A>"#,
            ),
            // 无引号属性值里的 `"` 不进入引号态，标签仍在 `>` 处结束，后续 onerror 被剥掉。
            (r#"<img src=x" onerror=alert(1)>"#, r#"<img src="x&quot;">"#),
            // find_tag_end 返回 None 时不得原样输出剩余原文。
            (
                "<p title=\"unclosed><img/src/onerror=alert(1)>",
                "&lt;p title=\"unclosed><img src=\"\">",
            ),
            // VT/NBSP/全角空格不是 HTML5 空白：不能误入引号态吞掉后续 `>` 与 onerror/base。
            (
                "<p title=\u{0b}\"><img src=x onerror=alert(1)>",
                "<p title=\"\u{0b}&quot;\"><img src=\"x\">",
            ),
            (
                "<p title=\u{00a0}\"><img src=x onerror=alert(1)>",
                "<p title=\"\u{00a0}&quot;\"><img src=\"x\">",
            ),
            (
                "<p title=\u{3000}\"><base href=\"https://example.com/sub/\"><a href=\"cart.html\">去购物车</a>",
                "<p title=\"\u{3000}&quot;\"><a href=\"cart.html\">去购物车</a>",
            ),
        ];
        for (dirty, expected) in cases {
            let clean = sanitize_detail_html_readonly(dirty);
            assert_eq!(clean, expected, "输入：{dirty}");
        }
    }

    #[test]
    fn find_tag_end_uses_html5_ascii_whitespace_only() {
        // 非 HTML5 空白后紧跟 `"` 按无引号值处理，`>` 正常结束标签。
        assert!(find_tag_end("p title=\u{0b}\"x>tail").is_some());
        assert!(find_tag_end("p title=\u{00a0}\"x>tail").is_some());
        assert!(find_tag_end("p title=\u{3000}\"x>tail").is_some());
        // 真正未闭合的引号仍返回 None。
        assert_eq!(find_tag_end("p title=\"unclosed>tail"), None);
    }
}
