//! inventory 模块：库存余额、预留、出库扣减、成本与流水（唯一写入主权）。
//!
//! 约束（`design/state-machines.md` §7）：
//! - 热行走条件更新 `WHERE on_hand - reserved >= $qty`，0 行即失败，禁止「先查后写」；
//! - 释放锁定必须走统一释放流程，禁止直接改库存数量；
//! - `stock_movements` 只追加（运行账号无 UPDATE/DELETE 权限），`(kind, ref_type, ref_id)` 唯一兜底重复回补。

use b2b_core::{AppError, OrderId, Quantity, SkuId, WarehouseId};

/// 一条预留行。
#[derive(Debug, Clone)]
pub struct ReservationLine {
    pub sku_id: SkuId,
    pub qty: Quantity,
}

/// inventory 门面。HTTP 层与交易层都只能通过它改库存。
#[derive(Debug, Clone, Default)]
pub struct InventoryFacade;

impl InventoryFacade {
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// 整单锁定：任一行不足则整单失败（返回缺口明细，对应 `STOCK_INSUFFICIENT`）。
    pub async fn reserve(
        &self,
        _order_id: OrderId,
        _warehouse_id: WarehouseId,
        _lines: &[ReservationLine],
    ) -> Result<(), AppError> {
        Err(AppError::NotImplemented("inventory::reserve"))
    }

    /// 释放锁定（取消/关单/换仓转出），必须与券释放同事务。
    pub async fn release(&self, _order_id: OrderId) -> Result<(), AppError> {
        Err(AppError::NotImplemented("inventory::release"))
    }

    /// 确认出库：锁定转消耗、扣减 `on_hand` 并追加 `consume` 流水。
    pub async fn consume(&self, _order_id: OrderId) -> Result<(), AppError> {
        Err(AppError::NotImplemented("inventory::consume"))
    }
}
