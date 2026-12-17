//! PostgreSQL 连接池与事务基元。
//!
//! 参数基线见 ADR-001 §5：单实例连接按「交互 24 + 回调 4 + 任务 4」分配，
//! 本骨架用 `DB_MAX_CONNECTIONS` 注入，默认 24。
//!
//! 事务档位见 ADR-002 D8：连接级默认 `synchronous_commit = off`（部署时注入），
//! 仅支付入账 / 退款 / 结算交款 / 账户调账四类资金事务在事务内显式抬回 `on`。

use std::time::Duration;

use b2b_core::health::Check;
use sqlx::postgres::{PgPool, PgPoolOptions, Postgres};
use sqlx::{Executor, Transaction};
use tracing::warn;

/// 数据库适配器。
#[derive(Debug, Clone)]
pub struct PgAdapter {
    pool: PgPool,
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

    #[must_use]
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// readiness 探针：`SELECT 1`，带超时，不重试。
    pub async fn health_check(&self, timeout: Duration) -> Check {
        match tokio::time::timeout(timeout, sqlx::query("SELECT 1").execute(&self.pool)).await {
            Ok(Ok(_)) => Check::up("database"),
            Ok(Err(err)) => {
                warn!(error = %err, "数据库连通性检查失败");
                Check::down("database", err.to_string())
            }
            Err(_) => {
                warn!("数据库连通性检查超时");
                Check::down("database", format!("check timed out after {timeout:?}"))
            }
        }
    }

    /// readiness 探针：schema 是否已迁移（M0 验收要求「migrations 能在空库跑通」）。
    pub async fn schema_check(&self, timeout: Duration) -> Check {
        let query =
            sqlx::query_scalar::<_, bool>("SELECT to_regclass('public.orders') IS NOT NULL");

        match tokio::time::timeout(timeout, query.fetch_one(&self.pool)).await {
            Ok(Ok(true)) => Check::up("schema"),
            Ok(Ok(false)) => Check::down("schema", "0001_init.sql 尚未执行"),
            Ok(Err(err)) => {
                warn!(error = %err, "schema 检查失败");
                Check::down("schema", err.to_string())
            }
            Err(_) => Check::down("schema", format!("check timed out after {timeout:?}")),
        }
    }

    /// 普通业务事务（默认 `synchronous_commit=off`）。
    pub async fn begin(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        self.pool.begin().await
    }

    /// 资金类事务：白名单四类必须在**第一条写语句之前**显式抬回 `synchronous_commit = on`。
    ///
    /// 适用：支付入账、退款、结算交款、账户调账。白名单之外不得调用本方法（ADR-002 D8）。
    pub async fn begin_funds_transaction(
        &self,
    ) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        // SET LOCAL 随事务结束失效，不影响同一连接上的后续请求。
        tx.execute("SET LOCAL synchronous_commit = on").await?;
        Ok(tx)
    }

    pub async fn close(&self) {
        self.pool.close().await;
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

        let check = adapter.health_check(Duration::from_millis(500)).await;

        assert_eq!(check.name, "database");
        assert_eq!(check.status, b2b_core::CheckStatus::Down);
    }
}
