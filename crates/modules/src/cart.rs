//! cart 模块：本人/代客购物车（按业务员 + 客户隔离）。
//!
//! M1 只需要「读」：价格脱敏要在**购物车**这一处与列表/搜索/详情/分享保持一致（PRD §3.2）。
//! 加购、改数量与结算属 M2，本模块在 M1 不提供写入方法，避免出现半成品的写入路径。
//! 代客购物车按「业务员 + 客户」隔离，读不到其他客户的行（§4.3）。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, CustomerId, SkuUnitId, TransactionHandle, UserId};

/// 购物车行（只含定位与数量，价格由 `pricing` 按当前客户重新计算）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CartItem {
    pub item_id: i64,
    pub sku_unit_id: SkuUnitId,
    pub qty: i64,
    pub product_name: String,
    pub spec_text: String,
    pub factor_to_base: i64,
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
        self.repo
            .load(tx, owner_user_id, acting_customer_id)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_snapshot_has_no_cart() {
        let snapshot = CartSnapshot::default();
        assert!(snapshot.cart_id.is_none());
        assert!(snapshot.items.is_empty());
    }
}
