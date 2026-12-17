//! PostgreSQL 连接池、工作单元与事务基元。
//!
//! 参数基线见 ADR-001 §5：单实例连接按「交互 24 + 回调 4 + 任务 4」分配，
//! 本骨架用 `DB_MAX_CONNECTIONS` 注入，默认 24。
//!
//! 事务档位见 ADR-002 D8：连接级默认 `synchronous_commit = off`（部署时注入），
//! 仅支付入账 / 退款 / 结算交款 / 账户调账四类资金事务用 [`UnitOfWork::begin_funds`]
//! 在事务内显式抬回 `on`。

use std::any::Any;
use std::time::Duration;

use b2b_core::ports::{BoxFuture, TransactionHandle, UnitOfWork};
use b2b_core::{AppError, Check};
use sqlx::postgres::{PgPool, PgPoolOptions, Postgres};
use sqlx::{Executor, Transaction};
use tracing::warn;

/// 把 `sqlx` 错误收敛成对内错误；细节只进日志，不回显给客户端。
pub fn map_sqlx_error(err: sqlx::Error) -> AppError {
    AppError::Internal(format!("数据库错误：{err}"))
}

/// 探针细节的对外口径：生产环境只给「不可用」，避免回显连接串/主机名/账号。
fn detail(expose_detail: bool, raw: &str) -> String {
    if expose_detail {
        raw.to_owned()
    } else {
        "不可用".to_owned()
    }
}

/// schema 迁移状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SchemaState {
    Current { version: i64 },
    Outdated { version: i64, expected: i64 },
    NotRecorded,
}

/// 数据库适配器：连接池 + 探针 + 工作单元入口。
#[derive(Debug, Clone)]
pub struct PgAdapter {
    /// 仅适配器层内部可见（含迁移器）：业务层只能经工作单元与 repository 端口访问。
    pub(crate) pool: PgPool,
}

impl PgAdapter {
    /// 建立连接池并校验一次连通性。
    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_secs(3))
            .connect(database_url)
            .await?;
        Ok(Self { pool })
    }

    /// 惰性连接：进程启动不因数据库不可用而退出，由 readiness 反映真实状态。
    pub fn connect_lazy(database_url: &str, max_connections: u32) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_secs(3))
            .connect_lazy(database_url)?;
        Ok(Self { pool })
    }

    /// 工作单元（事务入口）。事务边界由用例层决定。
    #[must_use]
    pub fn unit_of_work(&self) -> PgUnitOfWork {
        PgUnitOfWork {
            pool: self.pool.clone(),
        }
    }

    /// 限频计数仓库：**独立提交**，不与业务事务共用连接（ADR-002 D3）。
    #[must_use]
    pub fn rate_limits(&self) -> crate::repositories::PgRateLimits {
        crate::repositories::PgRateLimits::new(self.pool.clone())
    }

    /// readiness 探针：`SELECT 1`，带超时，不重试。
    ///
    /// `expose_detail = false`（生产）时只回 `不可用`，错误细节只进日志，
    /// 避免把连接串/主机名/账号等通过探针接口暴露出去。
    pub async fn health_check(&self, timeout: Duration, expose_detail: bool) -> Check {
        match tokio::time::timeout(timeout, sqlx::query("SELECT 1").execute(&self.pool)).await {
            Ok(Ok(_)) => Check::up("database"),
            Ok(Err(err)) => {
                warn!(error = %err, "数据库连通性检查失败");
                Check::down("database", detail(expose_detail, &err.to_string()))
            }
            Err(_) => {
                warn!("数据库连通性检查超时");
                Check::down(
                    "database",
                    detail(expose_detail, &format!("check timed out after {timeout:?}")),
                )
            }
        }
    }

    /// readiness 探针：schema 是否已迁移到期望版本（按 `schema_migrations` 判定）。
    pub async fn schema_check(&self, timeout: Duration, expose_detail: bool) -> Check {
        let ok = self.schema_version_at_least(timeout).await;

        match ok {
            Ok(SchemaState::Current { version }) => {
                Check::up("schema").with_detail(format!("version={version}"))
            }
            Ok(SchemaState::Outdated { version, expected }) => Check::down(
                "schema",
                detail(
                    expose_detail,
                    &format!("schema 版本 {version} 低于期望 {expected}"),
                ),
            ),
            Ok(SchemaState::NotRecorded) => Check::down(
                "schema",
                detail(
                    expose_detail,
                    "schema_migrations 未登记版本（请用 b2b-migrate 执行迁移）",
                ),
            ),
            Err(err) => {
                warn!(error = %err, "schema 检查失败");
                Check::down("schema", detail(expose_detail, &err.to_string()))
            }
        }
    }

    /// 读取库内已登记的最高迁移版本，与 [`EXPECTED_SCHEMA_VERSION`] 比较。
    async fn schema_version_at_least(&self, timeout: Duration) -> Result<SchemaState, sqlx::Error> {
        use crate::migrate::EXPECTED_SCHEMA_VERSION;

        let registered = async {
            let has_table: bool =
                sqlx::query_scalar("SELECT to_regclass('public.schema_migrations') IS NOT NULL")
                    .fetch_one(&self.pool)
                    .await?;
            if !has_table {
                return Ok(SchemaState::NotRecorded);
            }

            let version: Option<i64> =
                sqlx::query_scalar("SELECT max(version) FROM schema_migrations")
                    .fetch_one(&self.pool)
                    .await?;

            Ok(match version {
                None => SchemaState::NotRecorded,
                Some(version) if version >= EXPECTED_SCHEMA_VERSION => {
                    SchemaState::Current { version }
                }
                Some(version) => SchemaState::Outdated {
                    version,
                    expected: EXPECTED_SCHEMA_VERSION,
                },
            })
        };

        tokio::time::timeout(timeout, registered)
            .await
            .unwrap_or_else(|_| Err(sqlx::Error::PoolTimedOut))
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// PostgreSQL 工作单元实现。
#[derive(Debug, Clone)]
pub struct PgUnitOfWork {
    pool: PgPool,
}

impl UnitOfWork for PgUnitOfWork {
    fn begin(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async move {
            let tx = self.pool.begin().await.map_err(map_sqlx_error)?;
            Ok(Box::new(PgTransaction { tx: Some(tx) }) as Box<dyn TransactionHandle>)
        })
    }

    fn begin_funds(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async move {
            let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;
            // SET LOCAL 随事务结束失效，不影响同一连接上的后续请求；
            // 必须在第一条写语句之前，且与业务 SQL 同一事务（AGENTS.md R5）。
            tx.execute("SET LOCAL synchronous_commit = on")
                .await
                .map_err(map_sqlx_error)?;
            Ok(Box::new(PgTransaction { tx: Some(tx) }) as Box<dyn TransactionHandle>)
        })
    }
}

/// PostgreSQL 事务句柄。未显式提交时由 `sqlx::Transaction` 析构兜底回滚。
pub struct PgTransaction {
    tx: Option<Transaction<'static, Postgres>>,
}

impl std::fmt::Debug for PgTransaction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgTransaction")
            .field("open", &self.tx.is_some())
            .finish()
    }
}

impl PgTransaction {
    /// 供 repository 端口向下转型后取用底层事务。
    pub(crate) fn take_tx(&mut self) -> Result<&mut Transaction<'static, Postgres>, AppError> {
        self.tx
            .as_mut()
            .ok_or_else(|| AppError::Internal("事务句柄已被消费".to_owned()))
    }
}

/// 把门面传入的不透明句柄还原成 PostgreSQL 事务；类型不符说明装配错了实现。
pub fn downcast_tx(
    handle: &mut dyn TransactionHandle,
) -> Result<&mut Transaction<'static, Postgres>, AppError> {
    let concrete = handle
        .as_any_mut()
        .downcast_mut::<PgTransaction>()
        .ok_or_else(|| AppError::Internal("事务句柄类型与适配器不匹配".to_owned()))?;
    concrete.take_tx()
}

impl TransactionHandle for PgTransaction {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn commit(mut self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
        Box::pin(async move {
            let tx = self
                .tx
                .take()
                .ok_or_else(|| AppError::Internal("事务句柄已被消费".to_owned()))?;
            tx.commit().await.map_err(map_sqlx_error)
        })
    }

    fn rollback(mut self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
        Box::pin(async move {
            let tx = self
                .tx
                .take()
                .ok_or_else(|| AppError::Internal("事务句柄已被消费".to_owned()))?;
            tx.rollback().await.map_err(map_sqlx_error)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unreachable_database_reports_down_check() {
        let adapter =
            PgAdapter::connect_lazy("postgres://b2b_app@127.0.0.1:1/b2b?connect_timeout=1", 1)
                .expect("惰性连接不应在构造时失败");

        let check = adapter.health_check(Duration::from_millis(500), true).await;

        assert_eq!(check.name, "database");
        assert_eq!(check.status, b2b_core::CheckStatus::Down);
    }

    #[tokio::test]
    async fn production_probe_does_not_leak_error_detail() {
        let adapter = PgAdapter::connect_lazy(
            "postgres://b2b_login:secret@127.0.0.1:1/b2b?connect_timeout=1",
            1,
        )
        .expect("惰性连接不应在构造时失败");

        let check = adapter
            .health_check(Duration::from_millis(500), false)
            .await;

        assert_eq!(check.status, b2b_core::CheckStatus::Down);
        assert_eq!(check.detail.as_deref(), Some("不可用"));
    }

    #[test]
    fn downcast_rejects_foreign_transaction_handles() {
        #[derive(Debug)]
        struct ForeignTx;

        impl TransactionHandle for ForeignTx {
            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }

            fn commit(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
                Box::pin(async { Ok(()) })
            }

            fn rollback(self: Box<Self>) -> BoxFuture<'static, Result<(), AppError>> {
                Box::pin(async { Ok(()) })
            }
        }

        let mut foreign = ForeignTx;
        let err = downcast_tx(&mut foreign).unwrap_err();

        assert!(matches!(err, AppError::Internal(_)));
    }
}
