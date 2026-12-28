//! 业务员档案仓库（PostgreSQL，B3/S3）。
//!
//! - `salespeople` 的写入主权在本仓库：新建、改资料、启停；
//! - `users` / `identities` 的写入归 `identity` 模块，本仓库只读 `identities` 投影身份状态，
//!   建档案前做身份绑定校验（R2）；
//! - 同一 `identity_id` 唯一冲突（23505）翻译为 409 `STATE_CONFLICT`，不泄露约束名；
//! - 本层不取号、不开事务；分页由用例层归一化后传入。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, IdentityId, TransactionHandle};
use sqlx::Row;

use b2b_modules::{
    SalespersonAdminView, SalespersonFilter, SalespersonIdentityBinding, SalespersonRepository,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 业务员档案仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSalespeople;

impl SalespersonRepository for PgSalespeople {
    fn list_salespeople<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a SalespersonFilter,
    ) -> BoxFuture<'a, Result<(Vec<SalespersonAdminView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let offset = (filter.page.max(1) - 1).saturating_mul(filter.page_size.max(1));
            let rows = sqlx::query(&format!(
                "{SALESPERSON_ADMIN_SELECT}
                 WHERE ($1::text IS NULL OR s.status = $1)
                   AND ($2::bigint IS NULL OR s.identity_id = $2)
                 ORDER BY s.id
                 LIMIT $3 OFFSET $4"
            ))
            .bind(filter.status.as_deref())
            .bind(filter.scope_identity_id.map(IdentityId::get))
            .bind(filter.page_size)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(salesperson_view)
                .collect::<Result<Vec<_>, _>>()?;

            let total: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint
                   FROM salespeople s
                  WHERE ($1::text IS NULL OR s.status = $1)
                    AND ($2::bigint IS NULL OR s.identity_id = $2)",
            )
            .bind(filter.status.as_deref())
            .bind(filter.scope_identity_id.map(IdentityId::get))
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok((items, total))
        })
    }

    fn find_salesperson<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> BoxFuture<'a, Result<Option<SalespersonAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{SALESPERSON_ADMIN_SELECT} WHERE s.id = $1"))
                .bind(salesperson_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(salesperson_view).transpose()
        })
    }

    fn lock_salesperson<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
    ) -> BoxFuture<'a, Result<Option<SalespersonAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序：salespeople（FOR UPDATE）→ identities（状态同步）；不申请客户/订单锁。
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM salespeople WHERE id = $1 FOR UPDATE")
                    .bind(salesperson_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{SALESPERSON_ADMIN_SELECT} WHERE s.id = $1"))
                .bind(salesperson_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(salesperson_view(&row)?))
        })
    }

    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<SalespersonAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{SALESPERSON_ADMIN_SELECT} WHERE s.identity_id = $1"
            ))
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(salesperson_view).transpose()
        })
    }

    fn find_identity_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<SalespersonIdentityBinding>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT i.id, i.kind, i.status, s.id AS salesperson_id
                   FROM identities i
                   LEFT JOIN salespeople s ON s.identity_id = i.id
                  WHERE i.id = $1",
            )
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(SalespersonIdentityBinding {
                    identity_id: IdentityId::new(row.try_get("id").map_err(map_sqlx_error)?),
                    kind: row.try_get("kind").map_err(map_sqlx_error)?,
                    status: row.try_get("status").map_err(map_sqlx_error)?,
                    salesperson_id: row.try_get("salesperson_id").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }

    fn create_salesperson<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        name: &'a str,
        phone: &'a str,
        region_text: &'a str,
        remark: &'a str,
    ) -> BoxFuture<'a, Result<SalespersonAdminView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO salespeople (identity_id, name, phone, region_text, remark)
                 VALUES ($1, $2, $3, $4, $5)
                 RETURNING id",
            )
            .bind(identity_id.get())
            .bind(name)
            .bind(phone)
            .bind(region_text)
            .bind(remark)
            .fetch_one(&mut **tx)
            .await;
            let salesperson_id = match inserted {
                Ok(id) => id,
                // S3：同一 identity_id 重复建档 23505 → 409（并发兜底；预检分支给出真实状态）。
                Err(err) if is_unique_violation(&err) => {
                    return Err(AppError::StateConflict {
                        current_status: "exists".to_owned(),
                        allowed_actions: Vec::new(),
                    });
                }
                Err(err) => return Err(map_sqlx_error(err)),
            };
            let row = sqlx::query(&format!("{SALESPERSON_ADMIN_SELECT} WHERE s.id = $1"))
                .bind(salesperson_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            salesperson_view(&row)
        })
    }

    fn update_profile<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        name: &'a str,
        phone: &'a str,
        region_text: &'a str,
        remark: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE salespeople
                    SET name = $2,
                        phone = $3,
                        region_text = $4,
                        remark = $5,
                        updated_at = now()
                  WHERE id = $1",
            )
            .bind(salesperson_id)
            .bind(name)
            .bind(phone)
            .bind(region_text)
            .bind(remark)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected)
        })
    }

    fn set_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE salespeople
                    SET status = $3,
                        updated_at = now()
                  WHERE id = $1 AND status = $2",
            )
            .bind(salesperson_id)
            .bind(from_status)
            .bind(to_status)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}

/// 档案投影（含绑定身份状态；`identities.status` 与档案 `status` 分开）。
const SALESPERSON_ADMIN_SELECT: &str = r#"
SELECT s.id AS salesperson_id,
       s.identity_id,
       s.name,
       s.phone,
       s.region_text,
       s.remark,
       s.status,
       i.status AS identity_status,
       s.created_at,
       s.updated_at
  FROM salespeople s
  JOIN identities i ON i.id = s.identity_id
"#;

fn salesperson_view(row: &sqlx::postgres::PgRow) -> Result<SalespersonAdminView, AppError> {
    Ok(SalespersonAdminView {
        salesperson_id: row.try_get("salesperson_id").map_err(map_sqlx_error)?,
        identity_id: IdentityId::new(row.try_get("identity_id").map_err(map_sqlx_error)?),
        name: row.try_get("name").map_err(map_sqlx_error)?,
        phone: row.try_get("phone").map_err(map_sqlx_error)?,
        region_text: row.try_get("region_text").map_err(map_sqlx_error)?,
        remark: row.try_get("remark").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        identity_status: row.try_get("identity_status").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}
