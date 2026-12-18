//! 定价仓库（PostgreSQL）：等级价、一客一价与取价事实。
//!
//! 这里只提供「事实」：基础价、指定等级价、等级折扣、专属价。
//! 取价顺序与金额运算在 `b2b_core::pricing`，批量改价口径在 `b2b_modules::pricing`。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, SkuId, SkuUnitId, TransactionHandle, UserId};
use sqlx::Row;

use b2b_modules::{CustomerPrice, PricingRepository, UnitPriceFacts};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 定价仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgPricing;

const FACTS_SQL: &str = r#"
    SELECT su.id                 AS sku_unit_id,
           s.id                  AS sku_id,
           p.category_id         AS category_id,
           s.code                AS sku_code,
           p.name                AS product_name,
           s.spec_text           AS spec_text,
           su.unit_name          AS unit_name,
           su.factor_to_base::bigint AS factor_to_base,
           su.base_price_cent    AS base_price_cent,
           su.min_order_qty::bigint AS min_order_qty,
           slp.amount_cent       AS level_fixed_cent,
           COALESCE(slp.coupon_allowed, true) AS level_coupon_allowed,
           COALESCE(cl.discount_bps, 1000)    AS level_discount_bps,
           cp.amount_cent        AS customer_amount_cent,
           COALESCE(cp.coupon_allowed, true)  AS customer_coupon_allowed,
           COALESCE(cr.kind, 'none')          AS commission_kind,
           cr.amount_cent        AS commission_amount_cent,
           cr.ratio_bps          AS commission_ratio_bps,
           COALESCE(dfr.amount_cent, 0)       AS delivery_fee_unit_cent
      FROM sku_units su
      JOIN skus s ON s.id = su.sku_id
      JOIN products p ON p.id = s.product_id
      LEFT JOIN customers c ON c.id = $1
      LEFT JOIN customer_levels cl ON cl.id = c.level_id
      LEFT JOIN sku_level_prices slp
             ON slp.sku_unit_id = su.id AND slp.level_id = c.level_id
      LEFT JOIN customer_prices cp
             ON cp.sku_unit_id = su.id AND cp.customer_id = $1
      LEFT JOIN commission_rules cr ON cr.sku_unit_id = su.id
      LEFT JOIN delivery_fee_rules dfr ON dfr.sku_unit_id = su.id
"#;

fn map_facts(row: &sqlx::postgres::PgRow) -> Result<UnitPriceFacts, AppError> {
    Ok(UnitPriceFacts {
        sku_unit_id: SkuUnitId::new(row.try_get("sku_unit_id").map_err(map_sqlx_error)?),
        sku_id: SkuId::new(row.try_get("sku_id").map_err(map_sqlx_error)?),
        category_id: row.try_get("category_id").map_err(map_sqlx_error)?,
        sku_code: row.try_get("sku_code").map_err(map_sqlx_error)?,
        product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
        spec_text: row.try_get("spec_text").map_err(map_sqlx_error)?,
        unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
        commission_kind: row.try_get("commission_kind").map_err(map_sqlx_error)?,
        commission_amount_cent: row
            .try_get("commission_amount_cent")
            .map_err(map_sqlx_error)?,
        commission_ratio_bps: row
            .try_get("commission_ratio_bps")
            .map_err(map_sqlx_error)?,
        delivery_fee_unit_cent: row
            .try_get("delivery_fee_unit_cent")
            .map_err(map_sqlx_error)?,
        factor_to_base: row.try_get("factor_to_base").map_err(map_sqlx_error)?,
        base_price_cent: row.try_get("base_price_cent").map_err(map_sqlx_error)?,
        min_order_qty: row.try_get("min_order_qty").map_err(map_sqlx_error)?,
        level_fixed_cent: row.try_get("level_fixed_cent").map_err(map_sqlx_error)?,
        level_coupon_allowed: row
            .try_get("level_coupon_allowed")
            .map_err(map_sqlx_error)?,
        level_discount_bps: row.try_get("level_discount_bps").map_err(map_sqlx_error)?,
        customer_amount_cent: row
            .try_get("customer_amount_cent")
            .map_err(map_sqlx_error)?,
        customer_coupon_allowed: row
            .try_get("customer_coupon_allowed")
            .map_err(map_sqlx_error)?,
    })
}

impl PricingRepository for PgPricing {
    fn price_facts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_ids: &'a [SkuUnitId],
    ) -> BoxFuture<'a, Result<Vec<UnitPriceFacts>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids: Vec<i64> = sku_unit_ids.iter().map(|id| id.get()).collect();
            let sql = format!("{FACTS_SQL} WHERE su.id = ANY($2) ORDER BY su.id");
            let rows = sqlx::query(&sql)
                .bind(customer_id.get())
                .bind(&ids)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter().map(map_facts).collect()
        })
    }

    fn all_price_facts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<UnitPriceFacts>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 批量改价候选集：客户侧可售（商品上架、规格上架、单位可售）的全部单位。
            let sql = format!(
                "{FACTS_SQL}
                 WHERE su.sellable AND su.status = 'on' AND s.status = 'on' AND p.status = 'on'
                 ORDER BY p.id, s.id, su.factor_to_base"
            );
            let rows = sqlx::query(&sql)
                .bind(customer_id.get())
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter().map(map_facts).collect()
        })
    }

    fn upsert_customer_price<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
        amount_cent: i64,
        coupon_allowed: bool,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                INSERT INTO customer_prices
                  (customer_id, sku_unit_id, amount_cent, coupon_allowed, updated_by, updated_at)
                VALUES ($1, $2, $3, $4, $5, now())
                ON CONFLICT (customer_id, sku_unit_id) DO UPDATE SET
                  amount_cent = EXCLUDED.amount_cent,
                  coupon_allowed = EXCLUDED.coupon_allowed,
                  updated_by = EXCLUDED.updated_by,
                  updated_at = now()
                "#,
            )
            .bind(customer_id.get())
            .bind(sku_unit_id.get())
            .bind(amount_cent)
            .bind(coupon_allowed)
            .bind(actor_user_id.map(UserId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn delete_customer_price<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        sku_unit_id: SkuUnitId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "DELETE FROM customer_prices WHERE customer_id = $1 AND sku_unit_id = $2",
            )
            .bind(customer_id.get())
            .bind(sku_unit_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected > 0)
        })
    }

    fn customer_prices<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<CustomerPrice>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT sku_unit_id, amount_cent, coupon_allowed
                  FROM customer_prices
                 WHERE customer_id = $1
                 ORDER BY sku_unit_id
                "#,
            )
            .bind(customer_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(CustomerPrice {
                        sku_unit_id: SkuUnitId::new(
                            row.try_get("sku_unit_id").map_err(map_sqlx_error)?,
                        ),
                        amount: b2b_core::Money::from_cent(
                            row.try_get("amount_cent").map_err(map_sqlx_error)?,
                        ),
                        coupon_allowed: row.try_get("coupon_allowed").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}
