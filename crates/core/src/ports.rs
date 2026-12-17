//! 端口：事务工作单元（UnitOfWork）与事务句柄的公共契约。
//!
//! 事务边界由**用例层**（workflows）划定：workflow 从 [`UnitOfWork`] 开启事务，把
//! `&mut dyn TransactionHandle` 交给各模块门面；门面只透传，不自己 `begin`，
//! 也不提交/回滚。这样一次用例的所有写入落在同一个事务里，避免「库存扣了、单据没落」。
//!
//! 具体实现（PostgreSQL 连接与 `sqlx::Transaction`）在 `b2b-adapters`，本层不含 SQL 与连接池。

use std::any::Any;
use std::fmt::Debug;
use std::future::Future;
use std::pin::Pin;

use crate::error::AppError;

/// 便于在对象安全（object-safe）的端口方法里返回 `async` 结果。
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 事务句柄（不透明）。
///
/// 门面只把它原样传给 repository 端口，不解读内部结构；适配器在实现里向下转型。
#[allow(clippy::redundant_pub_crate)]
pub trait TransactionHandle: Send + Sync + Debug {
    /// 供适配器向下转型取回具体事务类型。
    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// 提交。消费句柄，防止提交后继续在同一事务里写。
    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>>;

    /// 回滚。未显式调用时由适配器在句柄析构时兜底回滚。
    fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>>;
}

/// 工作单元端口：由 `b2b-adapters` 实现，`app` 装配。
pub trait UnitOfWork: Send + Sync + Debug {
    /// 普通业务事务。连接级默认 `synchronous_commit=off`（见 ADR-002 D8）。
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>>;

    /// 资金类事务：仅支付入账、退款、结算交款、账户调账四类可调用。
    ///
    /// 实现必须在**第一条写语句之前**执行 `SET LOCAL synchronous_commit = on`，
    /// 且与业务 SQL 处于同一事务（AGENTS.md R5）。
    fn begin_funds(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>>;
}
