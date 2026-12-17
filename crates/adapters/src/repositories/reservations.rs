//! 预留仓库（PostgreSQL）。
//!
//! M0 不写库存：整单锁定、释放、扣减的 SQL 属 M2 业务规则（条件更新 + 只追加流水），
//! 这里只固定端口形状，调用即返回 `NOT_IMPLEMENTED`，避免半成品 SQL 把库存写歪。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, OrderId, TransactionHandle, WarehouseId};

use b2b_modules::{ReservationLine, ReservationRepository};

/// 预留仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgReservations;

impl ReservationRepository for PgReservations {
    fn reserve<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _warehouse_id: WarehouseId,
        _lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("inventory::reserve")) })
    }

    fn release<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("inventory::release")) })
    }

    fn consume<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move { Err(AppError::NotImplemented("inventory::consume")) })
    }
}
