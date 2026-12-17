//! 业务模块层。
//!
//! 分层约定（见仓库根 `AGENTS.md`）：
//! - 每个模块只有一个写入主权，其他模块与 HTTP 层只能通过本层门面访问；
//! - 门面方法签名描述「做什么」，不暴露表名、SQL 或事务细节；
//! - 每个模块对外的 repository 端口定义在本层，实现放 `b2b-adapters`，由 `app` 装配；
//! - **门面不开启事务**：事务句柄由用例层传进来（见 `b2b_core::ports::UnitOfWork`）。
//!
//! M0 阶段除取号（platform）外的方法体仍返回 `NOT_IMPLEMENTED`，业务规则随 M1–M5 落地。
//!
//! 模块划分与里程碑归属见 `design/delivery-plan.md` §1；M0 只落 `identity`、`platform`
//! 与两个被主链依赖的写入主权模块 `inventory`、`trade`，其余模块随 M1–M5 增补。

pub mod identity;
pub mod inventory;
pub mod platform;
pub mod trade;

pub use identity::{
    AccessDenied, AccessEntry, AccessGrant, AccessTarget, CustomerScope, DataScope, IdentityFacade,
    IdentityKind, IdentityStatus, NewSession, PERMISSION_CODES, PermissionGroupView,
    SalespersonScope, SessionChannel, SessionRepository, SessionSnapshot, SessionView, StaffLogin,
};
pub use inventory::{InventoryFacade, ReservationLine, ReservationRepository};
pub use platform::{
    AuditEntry, AuditRepository, AuditResult, DocumentSequenceRepository, IdempotencyOutcome,
    IdempotencyRepository, NewOutboxEvent, OutboxEvent, OutboxRepository, PlatformFacade,
    RateLimitOutcome, RateLimitRepository,
};
pub use trade::{OrderRepository, SubmitOrderInput, SubmitOrderLine, TradeFacade};
