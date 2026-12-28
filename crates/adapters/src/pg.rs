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

use b2b_core::ports::{BoxFuture, FundsTx, TransactionHandle, UnitOfWork};
use b2b_core::{AppError, Check};
use sqlx::postgres::{PgPool, PgPoolOptions, Postgres};
use sqlx::{Executor, Transaction};
use tracing::warn;

/// 把 `sqlx` 错误收敛成对内错误；细节只进日志，不回显给客户端。
///
/// L6：**不把 sqlx 原文整串带进 `AppError::Internal`**。数据库的错误原文里带着
/// 业务字段值（唯一约束的 `detail` 形如 `Key (login_name)=(alice) already exists`，
/// 检查约束会回显整行），一旦进日志就是凭据/客户信息泄露。
/// 这里只保留可安全落盘的摘要：错误类别、SQLSTATE、表名、约束名。
pub fn map_sqlx_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db) = &err {
        match db.code().as_deref() {
            Some("55P03") => return AppError::DbLockTimeout,
            Some("57014") => return AppError::DbStatementTimeout,
            // 数值越界（numeric_value_out_of_range）统一收敛为 422 字段级校验错误，
            // 不得冒 500 INTERNAL（B3/S13 返工）。
            Some("22003") => {
                return AppError::Validation(vec![b2b_core::FieldError::new(
                    "value",
                    "数值超出允许范围",
                )]);
            }
            // 非法/不可转换字符（含 NUL、编码不兼容）：受控 422 兜底，不得冒 500。
            Some("22P05") | Some("22021") => {
                return AppError::Validation(vec![b2b_core::FieldError::new(
                    "value",
                    "包含不支持的字符",
                )]);
            }
            _ => {}
        }
    }
    AppError::Internal(summarize_sqlx_error(&err))
}

/// 生成可安全落日志的 sqlx 错误摘要（不含 `message` / `detail` / `hint`）。
pub(crate) fn summarize_sqlx_error(err: &sqlx::Error) -> String {
    match err {
        sqlx::Error::Database(db) => {
            let mut summary = format!(
                "数据库错误 kind={:?} sqlstate={}",
                db.kind(),
                db.code().as_deref().unwrap_or("unknown")
            );
            if let Some(table) = db.table() {
                summary.push_str(&format!(" table={table}"));
            }
            if let Some(constraint) = db.constraint() {
                summary.push_str(&format!(" constraint={constraint}"));
            }
            // 故意丢弃 db.message()：Postgres 的 message/detail 会回显业务字段值。
            summary
        }
        other => format!("数据库错误 kind={}", error_kind(other)),
    }
}

/// 非数据库返回类错误的类别名（同样不带原文：连接串可能出现在配置错误里）。
fn error_kind(err: &sqlx::Error) -> &'static str {
    match err {
        sqlx::Error::Configuration(_) => "configuration",
        sqlx::Error::InvalidArgument(_) => "invalid_argument",
        sqlx::Error::Database(_) => "database",
        sqlx::Error::Io(_) => "io",
        sqlx::Error::Tls(_) => "tls",
        sqlx::Error::Protocol(_) => "protocol",
        sqlx::Error::RowNotFound => "row_not_found",
        sqlx::Error::TypeNotFound { .. } => "type_not_found",
        sqlx::Error::ColumnIndexOutOfBounds { .. } => "column_index_out_of_bounds",
        sqlx::Error::ColumnNotFound(_) => "column_not_found",
        sqlx::Error::ColumnDecode { .. } => "column_decode",
        sqlx::Error::Encode(_) => "encode",
        sqlx::Error::Decode(_) => "decode",
        sqlx::Error::PoolTimedOut => "pool_timed_out",
        sqlx::Error::PoolClosed => "pool_closed",
        sqlx::Error::WorkerCrashed => "worker_crashed",
        _ => "other",
    }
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
    /// G5-5 监控快照短 TTL 缓存（互斥锁兼作单飞，避免匿名抓取放大聚合查询）。
    monitoring_cache: std::sync::Arc<
        tokio::sync::Mutex<Option<(std::time::Instant, crate::monitoring::MonitoringSnapshot)>>,
    >,
}

/// 批量短事务保护（仅在 `UnitOfWork::begin_batch` 事务内 `SET LOCAL`）：
/// 等锁最长 5 秒、单条语句最长 30 秒、空闲事务最长 60 秒。
///
/// **不得设到全局池的 `after_connect`**：普通业务撞行锁等 5 秒就会 500，迁移器/长 SQL
/// 也会被 30 秒打断。普通业务事务不设这些上限；只有批量短事务显式启用且随事务结束失效。
const BATCH_GUARDS_SQL: &[&str] = &[
    "SET LOCAL lock_timeout = '5s'",
    "SET LOCAL statement_timeout = '30s'",
    "SET LOCAL idle_in_transaction_session_timeout = '60s'",
];

fn pool_options(max_connections: u32) -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(3))
}

impl PgAdapter {
    /// 建立连接池并校验一次连通性。
    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, sqlx::Error> {
        let pool = pool_options(max_connections).connect(database_url).await?;
        Ok(Self {
            pool,
            monitoring_cache: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
        })
    }

    /// 惰性连接：进程启动不因数据库不可用而退出，由 readiness 反映真实状态。
    pub fn connect_lazy(database_url: &str, max_connections: u32) -> Result<Self, sqlx::Error> {
        let pool = pool_options(max_connections).connect_lazy(database_url)?;
        Ok(Self {
            pool,
            monitoring_cache: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
        })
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
                // L6：日志同样只留脱敏摘要；响应侧按 `expose_detail` 决定是否回显。
                warn!(
                    error = %summarize_sqlx_error(&err),
                    "数据库连通性检查失败"
                );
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
                warn!(error = %summarize_sqlx_error(&err), "schema 检查失败");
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

    /// G5-5 监控快照：只读聚合现有业务表/审计表，供 `/metrics` 输出。
    ///
    /// 短 TTL 缓存 + 互斥单飞：并发抓取只执行一轮聚合查询，其余等待并复用结果；
    /// `cache_ttl` 为 0 时禁用缓存命中（仍更新缓存），供真库用例验证数据变化。
    pub async fn monitoring_snapshot(
        &self,
        timeout: Duration,
        policy: &crate::monitoring::MonitoringPolicy,
        notification_events: &[&str],
        cache_ttl: Duration,
    ) -> Result<crate::monitoring::MonitoringSnapshot, sqlx::Error> {
        let mut guard = self.monitoring_cache.lock().await;
        if !cache_ttl.is_zero() {
            if let Some((fetched_at, snapshot)) = guard.as_ref() {
                if fetched_at.elapsed() < cache_ttl {
                    return Ok(snapshot.clone());
                }
            }
        }
        let snapshot = crate::monitoring::fetch_snapshot_with_timeout(
            &self.pool,
            timeout,
            policy,
            notification_events,
        )
        .await?;
        *guard = Some((std::time::Instant::now(), snapshot.clone()));
        Ok(snapshot)
    }

    /// G5-5 readiness 独立探测：只看数据库连通与 schema 版本，不依赖监控聚合。
    pub async fn monitoring_readiness(
        &self,
        timeout: Duration,
    ) -> crate::monitoring::MonitoringReadiness {
        crate::monitoring::fetch_readiness(&self.pool, timeout).await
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

    fn begin_batch(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async move {
            let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;
            for sql in BATCH_GUARDS_SQL {
                tx.execute(*sql).await.map_err(map_sqlx_error)?;
            }
            Ok(Box::new(PgTransaction { tx: Some(tx) }) as Box<dyn TransactionHandle>)
        })
    }

    fn begin_repeatable_read(&self) -> BoxFuture<'_, Result<Box<dyn TransactionHandle>, AppError>> {
        Box::pin(async move {
            let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;
            // 必须在事务内第一条语句/查询之前设置，快照在同一事务内保持一致（M5-05 P2-3）。
            tx.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await
                .map_err(map_sqlx_error)?;
            Ok(Box::new(PgTransaction { tx: Some(tx) }) as Box<dyn TransactionHandle>)
        })
    }

    fn begin_funds(&self) -> BoxFuture<'_, Result<FundsTx, AppError>> {
        Box::pin(async move {
            let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;
            // SET LOCAL 随事务结束失效，不影响同一连接上的后续请求；
            // 必须在第一条写语句之前，且与业务 SQL 同一事务（AGENTS.md R5）。
            tx.execute("SET LOCAL synchronous_commit = on")
                .await
                .map_err(map_sqlx_error)?;
            Ok(FundsTx::from_handle(Box::new(PgTransaction {
                tx: Some(tx),
            })))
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

    /// 伪造一条 Postgres 唯一约束冲突：`detail` 里带业务字段值（登录名）。
    #[derive(Debug)]
    struct FakeUniqueViolation;

    impl std::fmt::Display for FakeUniqueViolation {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            // 真实驱动把 detail 拼进 Display，这里模拟同样的泄露面。
            write!(
                f,
                "duplicate key value violates unique constraint \"uq_users_login_name\": \
                 Key (login_name)=(alice@example.com) already exists."
            )
        }
    }

    impl std::error::Error for FakeUniqueViolation {}

    impl sqlx::error::DatabaseError for FakeUniqueViolation {
        fn message(&self) -> &str {
            "duplicate key value violates unique constraint \"uq_users_login_name\""
        }

        fn code(&self) -> Option<std::borrow::Cow<'_, str>> {
            Some("23505".into())
        }

        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }

        fn constraint(&self) -> Option<&str> {
            Some("uq_users_login_name")
        }

        fn table(&self) -> Option<&str> {
            Some("users")
        }

        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::UniqueViolation
        }
    }

    #[test]
    fn sqlx_error_summary_keeps_sqlstate_but_drops_business_values() {
        let err = sqlx::Error::Database(Box::new(FakeUniqueViolation));
        let AppError::Internal(detail) = map_sqlx_error(err) else {
            panic!("数据库错误必须收敛成 Internal");
        };

        assert!(
            detail.contains("sqlstate=23505"),
            "必须保留 SQLSTATE：{detail}"
        );
        assert!(detail.contains("users"), "必须保留表名：{detail}");
        assert!(
            detail.contains("uq_users_login_name"),
            "必须保留约束名：{detail}"
        );
        assert!(
            !detail.contains("alice@example.com"),
            "唯一约束 detail 的业务字段值不得进日志：{detail}"
        );
        assert!(
            !detail.contains("already exists"),
            "数据库原文不得整串带进日志：{detail}"
        );
    }

    #[derive(Debug)]
    struct FakeDbError(&'static str);

    impl std::fmt::Display for FakeDbError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "fake database error {}", self.0)
        }
    }

    impl std::error::Error for FakeDbError {}

    impl sqlx::error::DatabaseError for FakeDbError {
        fn message(&self) -> &str {
            "fake"
        }

        fn code(&self) -> Option<std::borrow::Cow<'_, str>> {
            Some(self.0.into())
        }

        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }

        fn kind(&self) -> sqlx::error::ErrorKind {
            sqlx::error::ErrorKind::Other
        }
    }

    #[test]
    fn lock_and_statement_timeouts_map_to_controlled_retryable_errors() {
        let lock = map_sqlx_error(sqlx::Error::Database(Box::new(FakeDbError("55P03"))));
        assert_eq!(lock.code(), "DB_LOCK_TIMEOUT");
        assert_eq!(lock.http_status(), 503);
        assert_eq!(lock.retry_after_seconds(), Some(1));
        assert!(matches!(lock, AppError::DbLockTimeout));

        let timeout = map_sqlx_error(sqlx::Error::Database(Box::new(FakeDbError("57014"))));
        assert_eq!(timeout.code(), "DB_STATEMENT_TIMEOUT");
        assert_eq!(timeout.http_status(), 503);
        assert_eq!(timeout.retry_after_seconds(), Some(1));
        assert!(matches!(timeout, AppError::DbStatementTimeout));

        let overflow = map_sqlx_error(sqlx::Error::Database(Box::new(FakeDbError("22003"))));
        assert_eq!(overflow.code(), "VALIDATION_FAILED");
        assert_eq!(overflow.http_status(), 422);
        assert!(matches!(overflow, AppError::Validation(_)));

        for sqlstate in ["22P05", "22021"] {
            let invalid = map_sqlx_error(sqlx::Error::Database(Box::new(FakeDbError(sqlstate))));
            assert_eq!(invalid.code(), "VALIDATION_FAILED");
            assert_eq!(invalid.http_status(), 422);
            assert!(matches!(invalid, AppError::Validation(_)));
        }
    }

    #[test]
    fn sqlx_error_summary_for_connection_errors_has_no_connection_string() {
        let err = sqlx::Error::Configuration("postgres://b2b_app:secret@db/b2b".into());
        let AppError::Internal(detail) = map_sqlx_error(err) else {
            panic!("配置错误必须收敛成 Internal");
        };

        assert_eq!(detail, "数据库错误 kind=configuration");
        assert!(!detail.contains("secret"), "连接串不得进日志：{detail}");
    }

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
