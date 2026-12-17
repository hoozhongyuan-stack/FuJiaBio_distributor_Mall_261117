//! inventory 模块：库存余额、预留、出库扣减、成本与流水（唯一写入主权）。
//!
//! 约束（`design/state-machines.md` §7）：
//! - 热行走条件更新 `WHERE on_hand - reserved >= $qty`，0 行即失败，禁止「先查后写」；
//! - 释放锁定必须走统一释放流程，禁止直接改库存数量；
//! - `stock_movements` 只追加（运行账号无 UPDATE/DELETE 权限），`(kind, ref_type, ref_id)` 唯一兜底重复回补。
//!
//! 库存表只允许本模块经 [`ReservationRepository`] 写入；HTTP 层与 workflow 不得出现表名与 SQL。

use std::sync::Arc;

use b2b_core::{AppError, BoxFuture, OrderId, Quantity, SkuId, TransactionHandle, WarehouseId};

/// 一条预留行。
#[derive(Debug, Clone)]
pub struct ReservationLine {
    pub sku_id: SkuId,
    pub qty: Quantity,
}

/// 预留仓库端口（库存写入主权的唯一出口）。
pub trait ReservationRepository: Send + Sync + std::fmt::Debug {
    /// 整单锁定；任一行不足则整单失败（`STOCK_INSUFFICIENT`）。
    fn reserve<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 释放该订单的全部 active 预留（取消/关单/换仓转出）。
    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>>;

    /// 锁定转消耗：扣减 `on_hand` 并追加 `consume` 流水。
    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

/// inventory 门面。HTTP 层与交易层都只能通过它改库存。
#[derive(Debug, Clone)]
pub struct InventoryFacade {
    reservations: Arc<dyn ReservationRepository>,
}

impl InventoryFacade {
    #[must_use]
    pub fn new(reservations: Arc<dyn ReservationRepository>) -> Self {
        Self { reservations }
    }

    /// 整单锁定：任一行不足则整单失败（返回缺口明细，对应 `STOCK_INSUFFICIENT`）。
    pub async fn reserve(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
        warehouse_id: WarehouseId,
        lines: &[ReservationLine],
    ) -> Result<(), AppError> {
        self.reservations
            .reserve(tx, order_id, warehouse_id, lines)
            .await
    }

    /// 释放锁定（取消/关单/换仓转出），必须与券释放同事务。
    pub async fn release(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<(), AppError> {
        self.reservations.release(tx, order_id).await
    }

    /// 确认出库：锁定转消耗、扣减 `on_hand` 并追加 `consume` 流水。
    pub async fn consume(
        &self,
        tx: &mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> Result<(), AppError> {
        self.reservations.consume(tx, order_id).await
    }
}
