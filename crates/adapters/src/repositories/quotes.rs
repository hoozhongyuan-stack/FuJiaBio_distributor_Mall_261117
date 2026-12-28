//! 报价仓库（PostgreSQL）：`quotes` / `quote_items` 的唯一写入口。
//!
//! 报价只算不占：这里只写报价单与行，**不碰**库存余额、库存流水、预留与券实例。
//! 版本摘要由模块层按快照算出后传入，仓储不重算，避免两套口径。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, QuoteId, SkuUnitId, TransactionHandle, WarehouseId};
use serde_json::Value;
use sqlx::Row;
use sqlx::types::Json;

use b2b_modules::{QuoteCoupon, QuoteDraft, QuoteLineView, QuoteRepository, QuoteView};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 报价仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgQuotes;

impl QuoteRepository for PgQuotes {
    fn warehouse_active<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let active: Option<bool> =
                sqlx::query_scalar("SELECT status = 'active' FROM warehouses WHERE id = $1")
                    .bind(warehouse_id.get())
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(active.unwrap_or(false))
        })
    }

    fn insert_quote<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        draft: &'a QuoteDraft,
        snapshot: Value,
        version_hash: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let quote_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO quotes
                  (customer_id, acting_user_id, channel, warehouse_id, address_id,
                   goods_amount_cent, discount_cent, payable_cent, expected_slot,
                   price_snapshot, version_hash, status, expires_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'open', $12)
                RETURNING id
                "#,
            )
            .bind(draft.customer_id.get())
            .bind(draft.acting_user_id.map(b2b_core::UserId::get))
            .bind(draft.channel.as_str())
            .bind(draft.warehouse_id.get())
            .bind(draft.address_id)
            .bind(draft.goods_amount.cent())
            .bind(draft.discount.cent())
            .bind(draft.payable.cent())
            .bind(draft.expected_slot.as_deref())
            .bind(Json(snapshot))
            .bind(version_hash)
            .bind(draft.expires_at)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for line in &draft.lines {
                let inserted = sqlx::query(
                    r#"
                    INSERT INTO quote_items
                      (quote_id, sku_id, sku_unit_id, qty, base_qty, unit_price_cent,
                       price_source, coupon_allowed, line_amount_cent, discount_share_cent)
                    SELECT $1, su.sku_id, su.id, $2, $3, $4, $5, $6, $7, $8
                      FROM sku_units su
                     WHERE su.id = $9
                    "#,
                )
                .bind(quote_id)
                .bind(line.qty)
                .bind(line.base_qty()?)
                .bind(line.unit_price.cent())
                .bind(line.source.as_str())
                .bind(line.coupon_allowed)
                .bind(line.line_amount.cent())
                .bind(line.discount_share.cent())
                .bind(line.sku_unit_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if inserted.rows_affected() == 0 {
                    return Err(AppError::Internal(
                        "报价行引用了不存在的销售单位".to_owned(),
                    ));
                }
            }

            Ok(quote_id)
        })
    }

    fn find_quote<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> BoxFuture<'a, Result<Option<QuoteView>, AppError>> {
        Box::pin(async move { load_quote(tx, quote_id, false).await })
    }

    fn lock_quote<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> BoxFuture<'a, Result<Option<QuoteView>, AppError>> {
        // 提交订单专用：行锁到事务结束，同一报价的并发提交在这里排队。
        Box::pin(async move { load_quote(tx, quote_id, true).await })
    }

    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        quote_id: QuoteId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE quotes SET status = 'consumed' WHERE id = $1 AND status = 'open'",
            )
            .bind(quote_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }
}

/// 读取报价（可选行锁）。两个入口共用同一形状，避免两套字段映射。
async fn load_quote(
    tx: &mut dyn TransactionHandle,
    quote_id: QuoteId,
    for_update: bool,
) -> Result<Option<QuoteView>, AppError> {
    let tx = downcast_tx(tx)?;
    let lock = if for_update { " FOR UPDATE" } else { "" };
    let sql = format!(
        r#"
                SELECT id, customer_id, channel, warehouse_id, address_id, expected_slot,
                       goods_amount_cent, discount_cent, payable_cent, status,
                       expires_at, version_hash, price_snapshot
                  FROM quotes
                 WHERE id = $1{lock}
                "#
    );
    let row = sqlx::query(&sql)
        .bind(quote_id.get())
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };

    let snapshot: Json<Value> = row.try_get("price_snapshot").map_err(map_sqlx_error)?;
    let snapshot = snapshot.0;
    let payment_methods = snapshot
        .get("payment_methods")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let min_order_cent = snapshot
        .get("min_order_cent")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    // 券明细只存在快照里（不另建报价券表，避免两套账）。
    let coupons = snapshot
        .get("coupons")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(QuoteCoupon {
                        coupon_instance_id: item.get("coupon_instance_id")?.as_i64()?,
                        coupon_id: item.get("coupon_id")?.as_i64()?,
                        name: item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        face_cent: item.get("face_cent")?.as_i64()?,
                        discount_cent: item.get("discount_cent")?.as_i64()?,
                        sort_no: i32::try_from(item.get("sort_no")?.as_i64()?).ok()?,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let rows = sqlx::query(
        r#"
                SELECT sku_unit_id, qty, base_qty, unit_price_cent, price_source,
                       coupon_allowed, line_amount_cent, discount_share_cent
                  FROM quote_items
                 WHERE quote_id = $1
                 ORDER BY id
                "#,
    )
    .bind(quote_id.get())
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;

    let lines = rows
        .iter()
        .map(|line| {
            Ok(QuoteLineView {
                sku_unit_id: SkuUnitId::new(line.try_get("sku_unit_id").map_err(map_sqlx_error)?),
                qty: line.try_get("qty").map_err(map_sqlx_error)?,
                base_qty: line.try_get("base_qty").map_err(map_sqlx_error)?,
                unit_price_cent: line.try_get("unit_price_cent").map_err(map_sqlx_error)?,
                price_source: line.try_get("price_source").map_err(map_sqlx_error)?,
                coupon_allowed: line.try_get("coupon_allowed").map_err(map_sqlx_error)?,
                line_amount_cent: line.try_get("line_amount_cent").map_err(map_sqlx_error)?,
                discount_share_cent: line
                    .try_get("discount_share_cent")
                    .map_err(map_sqlx_error)?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    Ok(Some(QuoteView {
        quote_id: row.try_get("id").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        channel: row.try_get("channel").map_err(map_sqlx_error)?,
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        address_id: row.try_get("address_id").map_err(map_sqlx_error)?,
        expected_slot: row.try_get("expected_slot").map_err(map_sqlx_error)?,
        goods_amount_cent: row.try_get("goods_amount_cent").map_err(map_sqlx_error)?,
        discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
        payable_cent: row.try_get("payable_cent").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        expires_at: row.try_get("expires_at").map_err(map_sqlx_error)?,
        version_hash: row.try_get("version_hash").map_err(map_sqlx_error)?,
        payment_methods,
        min_order_cent,
        lines,
        coupons,
    }))
}
