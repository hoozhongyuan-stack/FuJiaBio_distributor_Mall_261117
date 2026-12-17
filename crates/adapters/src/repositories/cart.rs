//! 购物车仓库（PostgreSQL，M1 只读）。
//!
//! 本人购物车 `acting_customer_id IS NULL`；代客购物车按「业务员账号 + 客户」隔离，
//! 读取时不会串到其他客户的行（PRD §4.3 / §7.1）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, SkuUnitId, TransactionHandle, UserId};
use sqlx::Row;

use b2b_modules::{CartItem, CartRepository, CartSnapshot};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 购物车仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCarts;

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
                       p.name AS product_name, s.spec_text, su.factor_to_base::bigint AS factor_to_base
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
}
