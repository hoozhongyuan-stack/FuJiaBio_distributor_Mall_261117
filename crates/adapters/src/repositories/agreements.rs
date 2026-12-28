//! 协议与版本仓库（PostgreSQL，B3/S10）。
//!
//! - `agreements` 只读（主档由迁移预置）；
//! - `agreement_versions` 新建草稿 / 状态迁移（发布、归档、下线）；
//! - 同一协议最多一版 `published`：部分唯一索引 `ux_agreement_published` 兜底，
//!   23505 翻译为 409 `STATE_CONFLICT`（不泄露约束名）；
//! - 本层不开事务、不清洗 HTML（由用例层调用既有 `sanitize_detail_html`）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use sqlx::Row;

use b2b_modules::{
    AgreementRecord, AgreementRepository, AgreementVersionRecord, PublicAgreementRecord,
};

use crate::pg::{downcast_tx, map_sqlx_error};

const VERSION_SELECT: &str = r#"
SELECT id, agreement_id, version_no, title, content_html, status,
       published_at, created_by, created_at
  FROM agreement_versions
"#;

/// 协议仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgAgreements;

impl AgreementRepository for PgAgreements {
    fn list_agreements<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<AgreementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query("SELECT id, code, name, created_at FROM agreements ORDER BY id")
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter().map(agreement_record).collect()
        })
    }

    fn find_agreement_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<AgreementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row =
                sqlx::query("SELECT id, code, name, created_at FROM agreements WHERE code = $1")
                    .bind(code)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            row.as_ref().map(agreement_record).transpose()
        })
    }

    fn lock_agreement_by_code<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<AgreementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序：事务级 advisory lock（按协议 code 命名空间隔离）→ agreement_versions；
            // 同协议的新建/发布/下线在此排队（agreements 对 b2b_app 只读，不授予 UPDATE，
            // 因此不用 SELECT ... FOR UPDATE）。
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext('agreement'), hashtext($1))")
                .bind(code)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let row =
                sqlx::query("SELECT id, code, name, created_at FROM agreements WHERE code = $1")
                    .bind(code)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            row.as_ref().map(agreement_record).transpose()
        })
    }

    fn list_versions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<Vec<AgreementVersionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "{VERSION_SELECT} WHERE agreement_id = $1 ORDER BY version_no DESC"
            ))
            .bind(agreement_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(version_record).collect()
        })
    }

    fn find_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<Option<AgreementVersionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{VERSION_SELECT} WHERE agreement_id = $1 AND version_no = $2"
            ))
            .bind(agreement_id)
            .bind(version_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(version_record).transpose()
        })
    }

    fn lock_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<Option<AgreementVersionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{VERSION_SELECT} WHERE agreement_id = $1 AND version_no = $2 FOR UPDATE"
            ))
            .bind(agreement_id)
            .bind(version_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(version_record).transpose()
        })
    }

    fn find_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<Option<AgreementVersionRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{VERSION_SELECT} WHERE agreement_id = $1 AND status = 'published'"
            ))
            .bind(agreement_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(version_record).transpose()
        })
    }

    fn next_version_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<i32, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let next: i32 = sqlx::query_scalar(
                "SELECT COALESCE(max(version_no), 0)::integer + 1
                   FROM agreement_versions
                  WHERE agreement_id = $1",
            )
            .bind(agreement_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(next)
        })
    }

    fn create_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
        title: &'a str,
        content_html: &'a str,
        created_by: Option<i64>,
    ) -> BoxFuture<'a, Result<AgreementVersionRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO agreement_versions
                   (agreement_id, version_no, title, content_html, created_by)
                 VALUES ($1, $2, $3, $4, $5)
                 RETURNING id",
            )
            .bind(agreement_id)
            .bind(version_no)
            .bind(title)
            .bind(content_html)
            .bind(created_by)
            .fetch_one(&mut **tx)
            .await;
            let version_id = match inserted {
                Ok(id) => id,
                Err(err) if is_unique_violation(&err) => {
                    return Err(AppError::StateConflict {
                        current_status: "exists".to_owned(),
                        allowed_actions: Vec::new(),
                    });
                }
                Err(err) => return Err(map_sqlx_error(err)),
            };
            let row = sqlx::query(&format!("{VERSION_SELECT} WHERE id = $1"))
                .bind(version_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            version_record(&row)
        })
    }

    fn archive_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE agreement_versions
                    SET status = 'archived'
                  WHERE agreement_id = $1 AND status = 'published'",
            )
            .bind(agreement_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn mark_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result = sqlx::query(
                "UPDATE agreement_versions
                    SET status = 'published',
                        published_at = now()
                  WHERE agreement_id = $1 AND version_no = $2 AND status = 'draft'",
            )
            .bind(agreement_id)
            .bind(version_no)
            .execute(&mut **tx)
            .await;
            match result {
                Ok(done) => Ok(done.rows_affected() == 1),
                // 并发发布兜底：部分唯一索引 ux_agreement_published 23505 → 409。
                Err(err) if is_unique_violation(&err) => Err(AppError::StateConflict {
                    current_status: "published".to_owned(),
                    allowed_actions: Vec::new(),
                }),
                Err(err) => Err(map_sqlx_error(err)),
            }
        })
    }

    fn mark_archived<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        agreement_id: i64,
        version_no: i32,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE agreement_versions
                    SET status = 'archived'
                  WHERE agreement_id = $1 AND version_no = $2 AND status = 'published'",
            )
            .bind(agreement_id)
            .bind(version_no)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn find_public_published<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        code: &'a str,
    ) -> BoxFuture<'a, Result<Option<PublicAgreementRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT a.code, a.name, v.version_no, v.title, v.content_html, v.published_at
                   FROM agreements a
                   JOIN agreement_versions v
                     ON v.agreement_id = a.id AND v.status = 'published'
                  WHERE a.code = $1",
            )
            .bind(code)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(PublicAgreementRecord {
                    code: row.try_get("code").map_err(map_sqlx_error)?,
                    name: row.try_get("name").map_err(map_sqlx_error)?,
                    version_no: row.try_get("version_no").map_err(map_sqlx_error)?,
                    title: row.try_get("title").map_err(map_sqlx_error)?,
                    content_html: row.try_get("content_html").map_err(map_sqlx_error)?,
                    published_at: row.try_get("published_at").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}

fn agreement_record(row: &sqlx::postgres::PgRow) -> Result<AgreementRecord, AppError> {
    Ok(AgreementRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        code: row.try_get("code").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

fn version_record(row: &sqlx::postgres::PgRow) -> Result<AgreementVersionRecord, AppError> {
    Ok(AgreementVersionRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        agreement_id: row.try_get("agreement_id").map_err(map_sqlx_error)?,
        version_no: row.try_get("version_no").map_err(map_sqlx_error)?,
        title: row.try_get("title").map_err(map_sqlx_error)?,
        content_html: row.try_get("content_html").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        published_at: row.try_get("published_at").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}
