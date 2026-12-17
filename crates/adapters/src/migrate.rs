//! 迁移执行器与版本表。
//!
//! 约束（AGENTS.md §5）：
//! - 文件名 `NNNN_<描述>.sql`，序号递增不复用；
//! - 每个迁移自带事务包裹，失败整体回滚，不留半迁移状态；
//! - 记录 `schema_migrations(version, checksum, applied_at)`，**校验和不一致拒绝继续**，
//!   防止「改了已合并的迁移」导致各环境结构悄悄分叉。
//!
//! 版本表由执行器自己创建（不写进 0001）：它是迁移基础设施，不属于业务模型。

use std::path::Path;

use sha2::{Digest, Sha256};
use sqlx::postgres::PgPool;
use sqlx::{Postgres, Transaction};

use crate::pg::{PgAdapter, map_sqlx_error};

/// 期望的 schema 版本（readiness 用它判断是否迁移到位）。新增迁移时同步 +1。
pub const EXPECTED_SCHEMA_VERSION: i64 = 1;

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

impl PgAdapter {
    /// 迁移入口。连接池不对外暴露，迁移逻辑留在适配器层。
    #[must_use]
    pub fn migrator(&self) -> Migrator {
        Migrator {
            pool: self.pool.clone(),
        }
    }
}

/// 迁移执行器。
#[derive(Debug, Clone)]
pub struct Migrator {
    pool: PgPool,
}

impl Migrator {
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
            sqlx::raw_sql(&sql).execute(&self.pool).await?;
            sqlx::query("INSERT INTO schema_migrations (version, checksum) VALUES ($1, $2)")
                .bind(version)
                .bind(&checksum)
                .execute(&self.pool)
                .await?;

            report.applied.push(version);
        }

        Ok(report)
    }

    async fn ensure_bookkeeping(&self) -> Result<(), MigrationError> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS schema_migrations (
              version    bigint PRIMARY KEY,
              checksum   text NOT NULL,
              applied_at timestamptz NOT NULL DEFAULT now()
            )
            "#,
        )
        .execute(&self.pool)
        .await?;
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
}
