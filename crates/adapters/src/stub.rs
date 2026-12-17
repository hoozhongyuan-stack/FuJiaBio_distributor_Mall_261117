//! 无数据库形态的占位实现：本地起壳、集成测试与「未配置 DATABASE_URL」时使用。
//!
//! 只返回 `NOT_IMPLEMENTED`，不伪造成功——避免出现「看起来能下单、实际没落库」的假象。

use b2b_core::ports::{BoxFuture, TransactionHandle, UnitOfWork};
use b2b_core::{AppError, DocumentNo, IdentityId, OrderId, WarehouseId};
use chrono::NaiveDate;

use b2b_modules::{
    DocumentSequenceRepository, OrderRepository, ReservationLine, ReservationRepository,
    SessionRepository, SessionSnapshot, SubmitOrderInput,
};

/// 未装配数据库时的事务入口：开启即失败。
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopUnitOfWork;

impl UnitOfWork for NoopUnitOfWork {
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async { Err(AppError::Internal("未配置数据库".to_owned())) })
    }

    fn begin_funds(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async { Err(AppError::Internal("未配置数据库".to_owned())) })
    }
}

/// 未装配数据库时的仓库集合：所有端口都返回 `NOT_IMPLEMENTED`。
#[derive(Debug, Default, Clone, Copy)]
pub struct StubRepositories;

impl DocumentSequenceRepository for StubRepositories {
    fn next_document_no<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _prefix: &'a str,
        _business_date: NaiveDate,
    ) -> BoxFuture<'a, Result<DocumentNo, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::next_document_no")) })
    }
}

impl OrderRepository for StubRepositories {
    fn allocate_order_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<OrderId, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::allocate_order_id")) })
    }

    fn submit_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _order_no: &'a DocumentNo,
        _input: &'a SubmitOrderInput,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::submit_order")) })
    }

    fn cancel_order<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_no: &'a DocumentNo,
        _reason: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("trade::cancel_order")) })
    }
}

impl ReservationRepository for StubRepositories {
    fn reserve<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
        _warehouse_id: WarehouseId,
        _lines: &'a [ReservationLine],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::reserve")) })
    }

    fn release<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::release")) })
    }

    fn consume<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _order_id: OrderId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("inventory::consume")) })
    }
}

impl SessionRepository for StubRepositories {
    fn load_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _token_hash: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<SessionSnapshot>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::load_session")) })
    }

    fn auth_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::auth_version")) })
    }

    fn bump_auth_version<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::bump_auth_version")) })
    }
}

impl StubRepositories {
    /// 以 `Arc` 形式取出，便于同一实例装配到四个门面。
    #[must_use]
    pub fn shared() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self)
    }
}
