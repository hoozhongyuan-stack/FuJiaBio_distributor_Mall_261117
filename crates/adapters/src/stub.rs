//! 无数据库形态的占位实现：本地起壳、集成测试与「未配置 DATABASE_URL」时使用。
//!
//! 只返回 `NOT_IMPLEMENTED`，不伪造成功——避免出现「看起来能下单、实际没落库」的假象。

use b2b_core::ports::{BoxFuture, TransactionHandle, UnitOfWork};
use b2b_core::{AppError, DocumentNo, IdentityId, OrderId, OutboxEventId, SessionId, WarehouseId};
use chrono::NaiveDate;
use serde_json::Value;

use b2b_modules::{
    AuditEntry, AuditRepository, DocumentSequenceRepository, IdempotencyOutcome,
    IdempotencyRepository, IdentityStatus, NewOutboxEvent, NewSession, OrderRepository,
    OutboxEvent, OutboxRepository, PermissionGroupView, RateLimitOutcome, RateLimitRepository,
    ReservationLine, ReservationRepository, SessionRepository, SessionView, StaffLogin,
    SubmitOrderInput,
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

impl AuditRepository for StubRepositories {
    fn append<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _entry: &'a AuditEntry,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::append_audit")) })
    }
}

impl IdempotencyRepository for StubRepositories {
    fn claim<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
        _request_hash: &'a str,
    ) -> BoxFuture<'a, Result<IdempotencyOutcome, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::claim_idempotency")) })
    }

    fn save_response<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _actor: IdentityId,
        _scope: &'a str,
        _key: &'a str,
        _response_code: i32,
        _response_body: &'a Value,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "platform::save_idempotent_response",
            ))
        })
    }
}

impl OutboxRepository for StubRepositories {
    fn enqueue<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _event: NewOutboxEvent<'a>,
    ) -> BoxFuture<'a, Result<Option<OutboxEventId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::enqueue_event")) })
    }

    fn claim_batch<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner: &'a str,
        _limit: i64,
        _lease_seconds: i64,
    ) -> BoxFuture<'a, Result<Vec<OutboxEvent>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::claim_events")) })
    }

    fn mark_done<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner: &'a str,
        _id: OutboxEventId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::mark_event_done")) })
    }

    fn mark_failed<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _owner: &'a str,
        _id: OutboxEventId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::mark_event_failed")) })
    }
}

impl RateLimitRepository for StubRepositories {
    fn hit_fixed_window<'a>(
        &'a self,
        _subject: &'a str,
        _action: &'a str,
        _window_seconds: u64,
        _limit: i32,
    ) -> BoxFuture<'a, Result<RateLimitOutcome, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("platform::hit_rate_limit")) })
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
    ) -> BoxFuture<'a, Result<Option<SessionView>, AppError>> {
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

    fn find_staff_login<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _login_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<StaffLogin>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::find_staff_login")) })
    }

    fn create_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionId, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::create_session")) })
    }

    fn revoke_session<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _session_id: SessionId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::revoke_session")) })
    }

    fn set_identity_status<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
        _status: IdentityStatus,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::set_identity_status")) })
    }

    fn load_permission_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::load_permission_group")) })
    }

    fn group_by_id<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::group_by_id")) })
    }

    fn replace_group_permissions<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
        _permissions: &'a [String],
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "identity::replace_group_permissions",
            ))
        })
    }

    fn identities_in_group<'a>(
        &'a self,
        _tx: &'a mut dyn TransactionHandle,
        _group_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IdentityId>, AppError>> {
        Box::pin(async { Err(AppError::NotImplemented("identity::identities_in_group")) })
    }
}

impl StubRepositories {
    /// 以 `Arc` 形式取出，便于同一实例装配到四个门面。
    #[must_use]
    pub fn shared() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self)
    }
}
