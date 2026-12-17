//! 取号仓库：调用迁移里已验证的 `next_document_no()` 函数（C23）。
//!
//! 取号与单据创建必须同事务：流水一旦分配即不回收，因此本实现不自己开事务，
//! 只使用门面传入的句柄。
//!
//! 这里是**第一条 `query!`**：SQL 与结果类型在编译期由数据库校验（类型、可空性都对齐），
//! 元数据提交在 `.sqlx/`，CI 用 `SQLX_OFFLINE=true` 离线构建、用
//! `cargo sqlx prepare --check` 卡漂移。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, DocumentNo, TransactionHandle};
use chrono::NaiveDate;

use crate::pg::{downcast_tx, map_sqlx_error};
use b2b_modules::DocumentSequenceRepository;

/// 取号仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgDocumentSequence;

impl DocumentSequenceRepository for PgDocumentSequence {
    fn next_document_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        prefix: &'a str,
        business_date: NaiveDate,
    ) -> BoxFuture<'a, Result<DocumentNo, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // `&mut **tx` 解引用到 PgConnection：sqlx 的 Executor 实现在连接上，而非 Transaction 包装器上。
            let record = sqlx::query!(
                r#"SELECT next_document_no($1, $2) AS "document_no!""#,
                prefix,
                business_date
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            DocumentNo::parse(record.document_no)
                .map_err(|err| AppError::Internal(err.to_string()))
        })
    }
}
