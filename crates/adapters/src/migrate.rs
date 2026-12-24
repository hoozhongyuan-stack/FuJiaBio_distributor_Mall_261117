//! 迁移执行器与版本表。
//!
//! 约束（AGENTS.md §5）：
//! - 文件名 `NNNN_<描述>.sql`，序号递增不复用；
//! - 每个迁移自带事务包裹，失败整体回滚，不留半迁移状态；
//! - 记录 `schema_migrations(version, checksum, applied_at)`，**校验和不一致拒绝继续**，
//!   防止「改了已合并的迁移」导致各环境结构悄悄分叉。
//!
//! 版本表由执行器自己创建（不写进 0001）：它是迁移基础设施，不属于业务模型。
//!
//! ## 角色（P0-1）
//!
//! 执行器不假设部署方给的是哪种登录身份：建版本表与执行每个迁移前都 `SET ROLE b2b_migrator`。
//! 这样 `schema_migrations` 与 0001 建出的对象都归迁移角色所有，
//! 0001 §16 的 `ALTER DEFAULT PRIVILEGES FOR ROLE b2b_migrator` 才对后续对象真正生效。
//!
//! 另因版本表建在 0001 之前，默认权限覆盖不到它，执行器显式授予读权限并收回写权限：
//! `b2b_app`（进而 `b2b_login`）与 `b2b_ro` 只有 `SELECT`，readiness 的 `max(version)` 不会 42501。
//!
//! 前提：迁移用的登录角色必须是 `b2b_migrator` 本身，或它的成员/超级用户，
//! 否则 `SET ROLE` 会直接报 42501（部署见 `deploy/postgres/10_bootstrap_roles.sh`）。
//!
//! 历史遗留：早期环境的 `schema_migrations` 可能是别的角色建的，执行器不再自动改属主
//! （`SET LOCAL ROLE b2b_migrator` 之后不具备该权限，改了也必然失败），需 **DBA 手工**
//! `ALTER TABLE schema_migrations OWNER TO b2b_migrator;` 纠正一次，README 有说明。
//!
//! 已知缺口（N7，暂不修）：执行器没有 advisory lock。多实例同时执行迁移时靠
//! `schema_migrations` 主键冲突兜底报错，而不是排队；单机 compose 场景可接受。

use std::path::Path;

use sha2::{Digest, Sha256};
use sqlx::postgres::PgPool;
use sqlx::{Postgres, Transaction};

use crate::pg::map_sqlx_error;

/// 期望的 schema 版本（readiness 用它判断是否迁移到位）。新增迁移时同步 +1。
pub const EXPECTED_SCHEMA_VERSION: i64 = 26;

/// 迁移角色名。`SET ROLE` 不能参数化，SQL 里按此字面量拼接/书写。
const MIGRATION_ROLE: &str = "b2b_migrator";

/// 迁移错误。
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("读取迁移目录失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("数据库错误：{0}")]
    Db(#[from] sqlx::Error),
    #[error("迁移文件名不合规（必须 NNNN_描述.sql）：{0}")]
    BadFileName(String),
    #[error(
        "迁移 {version} 的校验和不一致（库内 {expected}，文件 {actual}）：已合并的迁移不得修改"
    )]
    ChecksumMismatch {
        version: i64,
        expected: String,
        actual: String,
    },
    #[error("迁移版本重复：{0}")]
    DuplicateVersion(i64),
}

/// 执行结果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    /// 本次实际执行的版本。
    pub applied: Vec<i64>,
    /// 已存在且校验和一致的版本（跳过）。
    pub skipped: Vec<i64>,
}

impl MigrationError {
    /// 可安全落盘的摘要。
    ///
    /// L6：`Db` 分支只给错误类别 / SQLSTATE / 表名 / 约束名，**不带** sqlx 原文——
    /// 约束 `detail` 会回显业务字段值（例如唯一键的 `Key (...)=(值)`）。
    /// 非数据库分支（文件名/校验和）本身只含版本号与摘要，可直接使用。
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Db(err) => crate::pg::summarize_sqlx_error(err),
            other => other.to_string(),
        }
    }
}

/// 迁移执行器。
#[derive(Debug, Clone)]
pub struct Migrator {
    pool: PgPool,
}

impl Migrator {
    /// 迁移器独立连接池：**不复用业务连接池**，不注入批量短事务的 lock/statement 超时，
    /// 避免等锁迁移与长 SQL 被业务池的会话级保护打断。
    pub async fn connect(database_url: &str) -> Result<Self, sqlx::Error> {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_secs(30))
            .connect(database_url)
            .await?;
        Ok(Self { pool })
    }

    /// 按序号从小到大执行目录下的迁移。
    pub async fn apply_dir(&self, dir: &Path) -> Result<MigrationReport, MigrationError> {
        self.ensure_bookkeeping().await?;

        let files = collect_migrations(dir)?;
        let mut report = MigrationReport::default();

        for (version, path) in files {
            let sql = std::fs::read_to_string(&path)?;
            let checksum = checksum(&sql);

            match self.recorded_checksum(version).await? {
                Some(existing) if existing == checksum => {
                    report.skipped.push(version);
                    continue;
                }
                Some(existing) => {
                    return Err(MigrationError::ChecksumMismatch {
                        version,
                        expected: existing,
                        actual: checksum,
                    });
                }
                None => {}
            }

            // 迁移文件自带 BEGIN/COMMIT：要么整体成功，要么整体回滚。
            self.apply_one(version, &checksum, &sql).await?;
            report.applied.push(version);
        }

        // 0001 的 `GRANT ... ON ALL TABLES` 会把版本表也授成可写，这里收回，只留 SELECT。
        self.restrict_bookkeeping().await?;

        Ok(report)
    }

    /// 建版本表。在 `SET LOCAL ROLE b2b_migrator` 下创建，保证属主是迁移角色。
    async fn ensure_bookkeeping(&self) -> Result<(), MigrationError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(&format!("SET LOCAL ROLE {MIGRATION_ROLE}"))
            .execute(&mut *tx)
            .await?;

        sqlx::raw_sql(
            r#"
            CREATE TABLE IF NOT EXISTS schema_migrations (
              version    bigint PRIMARY KEY,
              checksum   text NOT NULL,
              applied_at timestamptz NOT NULL DEFAULT now()
            )
            "#,
        )
        .execute(&mut *tx)
        .await?;

        // 版本表先于 0001 存在，默认权限覆盖不到，必须显式授予。
        sqlx::raw_sql("GRANT SELECT ON schema_migrations TO b2b_app, b2b_ro")
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    /// 版本表对运行账号只读（P0-1）：应用只能查版本，不能改迁移台账。
    async fn restrict_bookkeeping(&self) -> Result<(), MigrationError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(&format!("SET LOCAL ROLE {MIGRATION_ROLE}"))
            .execute(&mut *tx)
            .await?;
        sqlx::raw_sql(
            "REVOKE INSERT, UPDATE, DELETE ON schema_migrations FROM b2b_app;
             GRANT SELECT ON schema_migrations TO b2b_app, b2b_ro;",
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// 在迁移角色下执行单个迁移并登记版本。
    ///
    /// 迁移文件自带 BEGIN/COMMIT，不能用外层事务包，因此用会话级 `SET ROLE` + `RESET ROLE`；
    /// 失败时直接关闭该连接，避免带着已切换的角色回到池里。
    async fn apply_one(
        &self,
        version: i64,
        checksum: &str,
        sql: &str,
    ) -> Result<(), MigrationError> {
        let mut conn = self.pool.acquire().await?;

        let result = async {
            sqlx::query(&format!("SET ROLE {MIGRATION_ROLE}"))
                .execute(&mut *conn)
                .await?;
            sqlx::raw_sql(sql).execute(&mut *conn).await?;
            sqlx::query("INSERT INTO schema_migrations (version, checksum) VALUES ($1, $2)")
                .bind(version)
                .bind(checksum)
                .execute(&mut *conn)
                .await?;
            sqlx::query("RESET ROLE").execute(&mut *conn).await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;

        if let Err(err) = result {
            let _ = conn.close().await;
            return Err(err.into());
        }
        Ok(())
    }

    async fn recorded_checksum(&self, version: i64) -> Result<Option<String>, MigrationError> {
        let checksum: Option<String> =
            sqlx::query_scalar("SELECT checksum FROM schema_migrations WHERE version = $1")
                .bind(version)
                .fetch_optional(&self.pool)
                .await?;
        Ok(checksum)
    }

    /// 当前库已登记的最高版本；未登记任何迁移时为 `None`。
    pub async fn current_version(&self) -> Result<Option<i64>, MigrationError> {
        let version: Option<i64> = sqlx::query_scalar("SELECT max(version) FROM schema_migrations")
            .fetch_one(&self.pool)
            .await?;
        Ok(version)
    }
}

/// 迁移文件内容摘要（sha256）。
#[must_use]
pub fn checksum(sql: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(sql.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 收集并校验迁移文件，返回 `(version, path)` 升序列表。
fn collect_migrations(dir: &Path) -> Result<Vec<(i64, std::path::PathBuf)>, MigrationError> {
    let mut out: Vec<(i64, std::path::PathBuf)> = Vec::new();

    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "sql") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| MigrationError::BadFileName(path.display().to_string()))?
            .to_owned();

        let (prefix, _) = name
            .split_once('_')
            .ok_or_else(|| MigrationError::BadFileName(name.clone()))?;
        if prefix.len() != 4 || !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(MigrationError::BadFileName(name));
        }
        let version: i64 = prefix
            .parse()
            .map_err(|_| MigrationError::BadFileName(name.clone()))?;

        if out.iter().any(|(existing, _)| *existing == version) {
            return Err(MigrationError::DuplicateVersion(version));
        }
        out.push((version, path));
    }

    out.sort_by_key(|(version, _)| *version);
    Ok(out)
}

/// 事务内执行一段 SQL（用于测试与后续数据迁移脚本）。
pub async fn execute_in_transaction(
    tx: &mut Transaction<'static, Postgres>,
    sql: &str,
) -> Result<(), b2b_core::AppError> {
    sqlx::raw_sql(sql)
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(map_sqlx_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_is_stable_and_sensitive_to_content() {
        assert_eq!(checksum("SELECT 1"), checksum("SELECT 1"));
        assert_ne!(checksum("SELECT 1"), checksum("SELECT 2"));
        assert_eq!(checksum("SELECT 1").len(), 64);
    }

    #[test]
    fn rejects_files_without_numeric_prefix() {
        let dir = std::env::temp_dir().join("b2b-migrate-bad");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("init.sql"), "-- no prefix").unwrap();

        let err = collect_migrations(&dir).unwrap_err();
        assert!(matches!(err, MigrationError::BadFileName(_)));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn collects_migrations_in_version_order() {
        let dir = std::env::temp_dir().join("b2b-migrate-order");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0002_second.sql"), "-- 2").unwrap();
        std::fs::write(dir.join("0001_first.sql"), "-- 1").unwrap();
        std::fs::write(dir.join("README.md"), "-- 不是迁移").unwrap();

        let files = collect_migrations(&dir).unwrap();
        assert_eq!(
            files.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
            vec![1, 2]
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn expected_schema_version_matches_latest_migration_file() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("migrations");
        let files = collect_migrations(&dir).expect("读取 migrations/ 失败");
        let latest = files
            .iter()
            .map(|(version, _)| *version)
            .max()
            .expect("migrations/ 至少应有一个迁移文件");
        assert_eq!(
            EXPECTED_SCHEMA_VERSION, latest,
            "新增迁移后必须同步 EXPECTED_SCHEMA_VERSION（当前常量 {}，目录最大序号 {latest}）",
            EXPECTED_SCHEMA_VERSION
        );
    }

    #[test]
    fn duplicate_versions_are_rejected() {
        let dir = std::env::temp_dir().join("b2b-migrate-dup");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0001_a.sql"), "-- a").unwrap();
        std::fs::write(dir.join("0001_b.sql"), "-- b").unwrap();

        assert!(matches!(
            collect_migrations(&dir),
            Err(MigrationError::DuplicateVersion(1))
        ));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn migrator_connection_has_no_batch_session_timeouts() {
        let Ok(url) = std::env::var("B2B_TEST_DATABASE_URL") else {
            return;
        };
        if url.trim().is_empty() {
            return;
        }
        let migrator = Migrator::connect(&url).await.expect("连接迁移池");
        let lock: String = sqlx::query_scalar("SHOW lock_timeout")
            .fetch_one(&migrator.pool)
            .await
            .expect("读 lock_timeout");
        let statement: String = sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(&migrator.pool)
            .await
            .expect("读 statement_timeout");
        assert_eq!(lock, "0", "迁移器独立连接不得继承业务池等锁超时");
        assert_eq!(statement, "0", "迁移器独立连接不得继承业务池语句超时");
    }
}
