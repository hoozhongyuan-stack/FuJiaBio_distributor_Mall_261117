//! 回收商品档案仓库（PostgreSQL，M3-11）。
//!
//! - `recovery_products` 的写入主权在本仓库（新增、启停）；
//! - 名称唯一冲突翻译为 422（`field=name`），不泄露约束名；
//! - 停用不改历史 `recovery_items` 快照（快照在签收时落库，本层不触碰）；
//! - 本层不取号、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FieldError, TransactionHandle};
use sqlx::Row;

use b2b_modules::{RecoveryProductRecord, RecoveryProductRepository};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 回收商品档案仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgRecoveryProducts;

impl RecoveryProductRepository for PgRecoveryProducts {
    fn list_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        status: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT id, name, unit_name, unit_price_cent, status
                   FROM recovery_products
                  WHERE ($1::text IS NULL OR status = $1)
                  ORDER BY id",
            )
            .bind(status)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            records(&rows)
        })
    }

    fn find_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: i64,
    ) -> BoxFuture<'a, Result<Option<RecoveryProductRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT id, name, unit_name, unit_price_cent, status
                   FROM recovery_products
                  WHERE id = $1",
            )
            .bind(product_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| record(&row)).transpose()
        })
    }

    fn find_product_by_name<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<RecoveryProductRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT id, name, unit_name, unit_price_cent, status
                   FROM recovery_products
                  WHERE name = $1",
            )
            .bind(name)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| record(&row)).transpose()
        })
    }

    fn create_product<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        unit_name: &'a str,
        unit_price_cent: i64,
    ) -> BoxFuture<'a, Result<RecoveryProductRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO recovery_products (name, unit_name, unit_price_cent)
                 VALUES ($1, $2, $3)
                 RETURNING id",
            )
            .bind(name)
            .bind(unit_name)
            .bind(unit_price_cent)
            .fetch_one(&mut **tx)
            .await;
            let product_id = match inserted {
                Ok(id) => id,
                Err(err) if is_unique_violation(&err) => {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "name",
                        "回收商品名称已存在",
                    )]));
                }
                Err(err) => return Err(map_sqlx_error(err)),
            };
            Ok(RecoveryProductRecord {
                recovery_product_id: product_id,
                name: name.to_owned(),
                unit_name: unit_name.to_owned(),
                unit_price_cent,
                status: "on".to_owned(),
            })
        })
    }

    fn set_product_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        product_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE recovery_products SET status = $3 WHERE id = $1 AND status = $2",
            )
            .bind(product_id)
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

fn record(row: &sqlx::postgres::PgRow) -> Result<RecoveryProductRecord, AppError> {
    Ok(RecoveryProductRecord {
        recovery_product_id: row.try_get("id").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
        unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
    })
}

fn records(rows: &[sqlx::postgres::PgRow]) -> Result<Vec<RecoveryProductRecord>, AppError> {
    rows.iter().map(record).collect()
}
