//! 迁移执行器入口：`cargo run --bin b2b-migrate`
//!
//! 读取 `DATABASE_URL`（必填，不提供默认值），按 `migrations/` 下的序号执行迁移并登记版本。
//! 校验和不一致的迁移会被拒绝执行（AGENTS.md §5「已合并的迁移不得修改」）。

use std::path::PathBuf;
use std::process::ExitCode;

use b2b_adapters::migrate::Migrator;
use b2b_adapters::pg::map_sqlx_error;

#[tokio::main]
async fn main() -> ExitCode {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.is_empty() => url,
        _ => {
            eprintln!("缺少 DATABASE_URL（迁移需要显式连接串，不使用默认值）");
            return ExitCode::FAILURE;
        }
    };

    let dir =
        PathBuf::from(std::env::var("MIGRATIONS_DIR").unwrap_or_else(|_| "migrations".to_owned()));
    if !dir.is_dir() {
        eprintln!("迁移目录不存在：{}", dir.display());
        return ExitCode::FAILURE;
    }

    let migrator = match Migrator::connect(&database_url).await {
        Ok(migrator) => migrator,
        Err(err) => {
            // L6：连接失败原文可能带连接串/主机名/账号，只打印脱敏摘要。
            eprintln!("数据库连接失败：{}", map_sqlx_error(err));
            return ExitCode::FAILURE;
        }
    };

    match migrator.apply_dir(&dir).await {
        Ok(report) => {
            println!(
                "迁移完成：执行 {:?}，跳过 {:?}",
                report.applied, report.skipped
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            // L6：数据库错误只落摘要（不含 sqlx message/detail）。
            eprintln!("迁移失败：{}", err.summary());
            ExitCode::FAILURE
        }
    }
}
