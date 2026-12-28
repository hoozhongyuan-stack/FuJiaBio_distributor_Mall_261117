//! 购物车仓库（PostgreSQL）。
//!
//! 本人购物车 `acting_customer_id IS NULL`；代客购物车按「业务员账号 + 客户」隔离，
//! 读取与写入都带同一个归属条件，不会串到其他客户的行（PRD §4.3 / §7.1）。
//!
//! 合并键是 `(cart_id, sku_unit_id)`：加购用 UPSERT 累加，同规格不同单位天然是两行。
//! 换单位只改行的 `sku_unit_id`，价格由读取路径按当前客户重新取，写路径不算钱。
//!
//! 建车竞态：`carts` 的唯一键含 NULL（本人购物车），Postgres 不把两个 NULL 视为相等，
//! 因此不能靠 `ON CONFLICT` 去重。这里只在「确实没有车」时锁本次账号行（单行锁，
//! 不参与多行锁序），再判存在后插入，避免并发加购建出两台车。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, FieldError, SkuUnitId, TransactionHandle, UserId};
use sqlx::Row;

use b2b_modules::{CartItem, CartRepository, CartSnapshot};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 购物车仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCarts;

/// 可售判定：商品、规格、销售单位都必须在上架/可售状态。
const SELLABLE_SQL: &str = r#"
    SELECT 1
      FROM sku_units su
      JOIN skus s ON s.id = su.sku_id
      JOIN products p ON p.id = s.product_id
     WHERE su.id = $1 AND su.sellable AND su.status = 'on'
       AND s.status = 'on' AND p.status = 'on'
"#;

const OWNER_CONDITION: &str =
    "c.owner_user_id = $1 AND c.acting_customer_id IS NOT DISTINCT FROM $2";

impl PgCarts {
    /// 取（必要时创建）归属为「账号 + 代客客户」的购物车 id。
    async fn ensure_cart(
        tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
    ) -> Result<i64, AppError> {
        let existing: Option<i64> = sqlx::query_scalar(&format!(
            "SELECT c.id FROM carts c WHERE {OWNER_CONDITION} ORDER BY c.id LIMIT 1"
        ))
        .bind(owner_user_id.get())
        .bind(acting_customer_id.map(CustomerId::get))
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
        if let Some(cart_id) = existing {
            return Ok(cart_id);
        }

        // 只有「要建车」时才锁账号行，把同一账号的并发建车串起来。
        sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
            .bind(owner_user_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

        sqlx::query(
            r#"
            INSERT INTO carts (owner_user_id, acting_customer_id)
            SELECT $1, $2::bigint
             WHERE NOT EXISTS (
               SELECT 1 FROM carts
                WHERE owner_user_id = $1
                  AND acting_customer_id IS NOT DISTINCT FROM $2
             )
            "#,
        )
        .bind(owner_user_id.get())
        .bind(acting_customer_id.map(CustomerId::get))
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;

        sqlx::query_scalar::<_, i64>(&format!(
            "SELECT c.id FROM carts c WHERE {OWNER_CONDITION} ORDER BY c.id LIMIT 1"
        ))
        .bind(owner_user_id.get())
        .bind(acting_customer_id.map(CustomerId::get))
        .fetch_one(&mut **tx)
        .await
        .map_err(map_sqlx_error)
    }

    async fn ensure_sellable(
        tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
        sku_unit_id: SkuUnitId,
    ) -> Result<(), AppError> {
        let found: Option<i32> = sqlx::query_scalar(SELLABLE_SQL)
            .bind(sku_unit_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
        if found.is_none() {
            return Err(AppError::Validation(vec![FieldError::new(
                "sku_unit_id",
                "商品已下架或销售单位不可售",
            )]));
        }
        Ok(())
    }
}

impl CartRepository for PgCarts {
    fn load<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
    ) -> BoxFuture<'a, Result<CartSnapshot, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let cart = sqlx::query(
                r#"
                SELECT id FROM carts
                 WHERE owner_user_id = $1 AND acting_customer_id IS NOT DISTINCT FROM $2
                 ORDER BY id LIMIT 1
                "#,
            )
            .bind(owner_user_id.get())
            .bind(acting_customer_id.map(CustomerId::get))
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some(cart) = cart else {
                return Ok(CartSnapshot {
                    cart_id: None,
                    acting_customer_id,
                    items: Vec::new(),
                });
            };
            let cart_id: i64 = cart.try_get("id").map_err(map_sqlx_error)?;

            let rows = sqlx::query(
                r#"
                SELECT ci.id, ci.sku_unit_id, ci.qty,
                       p.name AS product_name, s.spec_text, su.factor_to_base::bigint AS factor_to_base,
                       p.image_keys[1] AS cover_key,
                       CASE
                         WHEN p.status <> 'on' THEN '商品已下架'
                         WHEN s.status <> 'on' THEN '规格已下架'
                         WHEN NOT su.sellable OR su.status <> 'on' THEN '销售单位已停售'
                         ELSE NULL
                       END AS invalid_reason
                  FROM cart_items ci
                  JOIN sku_units su ON su.id = ci.sku_unit_id
                  JOIN skus s ON s.id = su.sku_id
                  JOIN products p ON p.id = s.product_id
                 WHERE ci.cart_id = $1
                 ORDER BY ci.added_at, ci.id
                "#,
            )
            .bind(cart_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let items = rows
                .iter()
                .map(|row| {
                    Ok(CartItem {
                        item_id: row.try_get("id").map_err(map_sqlx_error)?,
                        sku_unit_id: SkuUnitId::new(
                            row.try_get("sku_unit_id").map_err(map_sqlx_error)?,
                        ),
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                        spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
                        factor_to_base: row.try_get("factor_to_base").map_err(map_sqlx_error)?,
                        cover_key: row.try_get("cover_key").map_err(map_sqlx_error)?,
                        invalid_reason: row.try_get("invalid_reason").map_err(map_sqlx_error)?,
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;

            Ok(CartSnapshot {
                cart_id: Some(cart_id),
                acting_customer_id,
                items,
            })
        })
    }

    fn add_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        sku_unit_id: SkuUnitId,
        qty: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            Self::ensure_sellable(tx, sku_unit_id).await?;
            let cart_id = Self::ensure_cart(tx, owner_user_id, acting_customer_id).await?;

            sqlx::query(
                r#"
                INSERT INTO cart_items (cart_id, sku_unit_id, qty)
                VALUES ($1, $2, $3)
                ON CONFLICT (cart_id, sku_unit_id)
                DO UPDATE SET qty = cart_items.qty + EXCLUDED.qty
                "#,
            )
            .bind(cart_id)
            .bind(sku_unit_id.get())
            .bind(qty)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn update_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
        qty: Option<i64>,
        sku_unit_id: Option<SkuUnitId>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            if let Some(target_unit) = sku_unit_id {
                Self::ensure_sellable(tx, target_unit).await?;
                // 目标单位已在本车：不静默合并成一行，交回前端让用户决定改哪一行。
                let occupied: Option<i64> = sqlx::query_scalar(&format!(
                    r#"
                    SELECT ci.id FROM cart_items ci JOIN carts c ON c.id = ci.cart_id
                     WHERE {OWNER_CONDITION} AND ci.sku_unit_id = $3 AND ci.id <> $4
                     LIMIT 1
                    "#
                ))
                .bind(owner_user_id.get())
                .bind(acting_customer_id.map(CustomerId::get))
                .bind(target_unit.get())
                .bind(item_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if occupied.is_some() {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "sku_unit_id",
                        "该单位已在购物车中，请直接修改那一行",
                    )]));
                }
            }

            let updated = sqlx::query(&format!(
                r#"
                UPDATE cart_items ci
                   SET qty = COALESCE($4, ci.qty),
                       sku_unit_id = COALESCE($5, ci.sku_unit_id)
                  FROM carts c
                 WHERE ci.id = $3 AND ci.cart_id = c.id AND {OWNER_CONDITION}
                RETURNING ci.id
                "#
            ))
            .bind(owner_user_id.get())
            .bind(acting_customer_id.map(CustomerId::get))
            .bind(item_id)
            .bind(qty)
            .bind(sku_unit_id.map(SkuUnitId::get))
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| map_unit_conflict(err, sku_unit_id.is_some()))?;

            if updated.is_none() {
                return Err(AppError::NotFound);
            }
            Ok(())
        })
    }

    fn remove_item<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_user_id: UserId,
        acting_customer_id: Option<CustomerId>,
        item_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let deleted = sqlx::query(&format!(
                r#"
                DELETE FROM cart_items ci USING carts c
                 WHERE ci.id = $3 AND ci.cart_id = c.id AND {OWNER_CONDITION}
                "#
            ))
            .bind(owner_user_id.get())
            .bind(acting_customer_id.map(CustomerId::get))
            .bind(item_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(deleted.rows_affected() > 0)
        })
    }
}

/// 换单位撞上 `(cart_id, sku_unit_id)` 唯一键（23505）时按业务冲突返回 422。
///
/// 前面的「目标单位是否已在本车」预检只能挡住顺序场景；两个请求同时把不同行换成
/// 同一单位时，后提交的一方会在唯一键上失败。这里把 23505 翻译成与预检一致的
/// 422（`catalog.rs` 的 `is_unique_violation` 同款写法），不把约束名泄露给前端。
fn map_unit_conflict(err: sqlx::Error, changing_unit: bool) -> AppError {
    if changing_unit && is_unique_violation(&err) {
        return AppError::Validation(vec![FieldError::new(
            "sku_unit_id",
            "该单位已在购物车中，请直接修改那一行",
        )]);
    }
    map_sqlx_error(err)
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}
