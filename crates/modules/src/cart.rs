//! cart 模块：本人/代客购物车（按业务员 + 客户隔离）。
//!
//! 读取的价格口径与列表/搜索/详情/分享一致（PRD §3.2）：价格由 `pricing` 按当前客户重算，
//! 购物车本身只存「哪一行、多少数量」。
//!
//! 写入口径（M2-02，PRD §4.3 / §7.1）：
//! - 合并键 `(cart_id, sku_unit_id)`：同规格同单位加购只累加数量，不产生第二行；
//! - 同规格**不同单位**是两行，不做换算合并（箱与瓶各自计价）；
//! - 换单位只改行的 `sku_unit_id`，价格在读取时按新单位重新取，不在写入路径算钱；
//! - 代客购物车按 `(owner_user_id, acting_customer_id)` 严格隔离，切客户读不到他人行；
//! - 删除幂等：行不存在或不属于本车一律按「已删除」处理，不泄露他人行的存在性。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, CustomerId, FieldError, SkuUnitId, TransactionHandle, UserId};

/// 购物车行（只含定位与数量，价格由 `pricing` 按当前客户重新计算）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CartItem {
    pub item_id: i64,
    pub sku_unit_id: SkuUnitId,
    pub qty: i64,
    pub product_name: String,
    pub spec_text: String,
    pub factor_to_base: i64,
    /// 商品封面键（取 `products.image_keys[1]`；无图为 `None`，B-13 购物车缩略图）。
    pub cover_key: Option<String>,
    /// 下架/停售原因；非空时该行不可结算，价格也不返回（契约 `invalid_reason`）。
    pub invalid_reason: Option<String>,
}

/// 购物车快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CartSnapshot {
    pub cart_id: Option<i64>,
    pub acting_customer_id: Option<CustomerId>,
    pub items: Vec<CartItem>,
}

/// cart 数据入口。
pub trait CartRepository: Send + Sync + std::fmt::Debug {
    /// `acting_customer_id = None` 读本人购物车；`Some` 读该业务员的代客购物车。
    fn load<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
    ) -> BoxFuture<'a, Result<CartSnapshot, AppError>>;

    /// 加购：不存在购物车时先建；同 `(cart_id, sku_unit_id)` 累加数量。
    fn add_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        sku_unit_id: SkuUnitId,
        qty: i64,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 改量/换单位：只动本车本行；`qty = None` 保留原数量。
    fn update_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
        qty: Option<i64>,
        sku_unit_id: Option<SkuUnitId>,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 删除本车本行；返回是否真的删掉了一行（幂等，删不到不算错）。
    fn remove_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>>;
}

/// cart 门面。
#[derive(Debug, Clone)]
pub struct CartFacade {
    repo: Arc<dyn CartRepository>,
}

impl CartFacade {
    #[must_use]
    pub fn new(repo: Arc<dyn CartRepository>) -> Self {
        Self { repo }
    }

    pub async fn load(
        &self,
        tx: &mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<CartSnapshot, AppError> {
        self.repo.load(tx, owner_user_id, acting_customer_id).await
    }

    /// 加购。`qty <= 0` 直接 422，不进入仓储。
    pub async fn add(
        &self,
        tx: &mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        sku_unit_id: SkuUnitId,
        qty: i64,
    ) -> Result<(), AppError> {
        ensure_positive_qty(qty)?;
        self.repo
            .add_item(tx, owner_user_id, acting_customer_id, sku_unit_id, qty)
            .await
    }

    /// 改量/换单位。两个字段不能同时为空；换单位时数量按调用方确认值处理。
    pub async fn update(
        &self,
        tx: &mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
        qty: Option<i64>,
        sku_unit_id: Option<SkuUnitId>,
    ) -> Result<(), AppError> {
        if qty.is_none() && sku_unit_id.is_none() {
            return Err(AppError::Validation(vec![FieldError::new(
                "qty",
                "至少提供 qty 或 sku_unit_id",
            )]));
        }
        if let Some(qty) = qty {
            ensure_positive_qty(qty)?;
        }
        self.repo
            .update_item(
                tx,
                owner_user_id,
                acting_customer_id,
                item_id,
                qty,
                sku_unit_id,
            )
            .await
    }

    pub async fn remove(
        &self,
        tx: &mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
    ) -> Result<bool, AppError> {
        self.repo
            .remove_item(tx, owner_user_id, acting_customer_id, item_id)
            .await
    }
}

fn ensure_positive_qty(qty: i64) -> Result<(), AppError> {
    if qty <= 0 {
        return Err(AppError::Validation(vec![FieldError::new(
            "qty",
            "数量必须大于零",
        )]));
    }
    Ok(())
}
