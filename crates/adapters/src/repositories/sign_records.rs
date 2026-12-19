//! 签收仓库（PostgreSQL，M3-07）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `sign_records`（`task_id` 唯一）/ `sign_items` / `recovery_items` 只由本层写入；
//! - 少货退货入库单（`source='delivery_shortage'`）在签收同事务创建，
//!   M3-09 的验收只做状态迁移与库存回补，不复用本层创建语义；
//! - 代收行（`cash_collections`）按「实际代收额」建 `pending` 行，交款确认属 M3-10；
//! - 本层不取号、不开事务，锁序由用例层保证（订单 → 任务 → 券实例）；
//! - 金额一律 `bigint` 分（R8）。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle};
use sqlx::Row;

use b2b_modules::{
    NewRecoveryItem, NewShortageInbound, NewSignItem, NewSignRecord, RecoveryProductRecord,
    SignOrderLine, SignProofFile, SignRecord, SignRepository,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 签收仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSigns;

impl SignRepository for PgSigns {
    fn load_sign_lines<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: i64,
    ) -> BoxFuture<'a, Result<Vec<SignOrderLine>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT id AS order_item_id, qty, delivery_fee_cent
                  FROM order_items
                 WHERE order_id = $1
                 ORDER BY id
                "#,
            )
            .bind(order_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(SignOrderLine {
                        order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                        qty: row.try_get("qty").map_err(map_sqlx_error)?,
                        unit_delivery_fee_cent: row
                            .try_get("delivery_fee_cent")
                            .map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn list_recovery_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT id, name, unit_name, unit_price_cent, status
                  FROM recovery_products
                 WHERE status = 'on'
                 ORDER BY id
                "#,
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            recovery_records(&rows)
        })
    }

    fn find_recovery_products<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        recovery_product_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<RecoveryProductRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if recovery_product_ids.is_empty() {
                return Ok(Vec::new());
            }
            let rows = sqlx::query(
                r#"
                SELECT id, name, unit_name, unit_price_cent, status
                  FROM recovery_products
                 WHERE id = ANY($1)
                 ORDER BY id
                "#,
            )
            .bind(recovery_product_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            recovery_records(&rows)
        })
    }

    fn find_sign_by_task<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
    ) -> BoxFuture<'a, Result<Option<SignRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let head = sqlx::query(
                r#"
                SELECT id, task_id, courier_id, signer_name, pay_channel,
                       actual_collected_cent, proof_file_id, signed_at
                  FROM sign_records
                 WHERE task_id = $1
                "#,
            )
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(head) = head else {
                return Ok(None);
            };
            let sign = sign_record(&head, Vec::new(), Vec::new())?;
            let items = load_sign_items(tx, sign.sign_id).await?;
            let recovery_items = load_recovery_items(tx, sign.sign_id).await?;
            Ok(Some(SignRecord {
                items,
                recovery_items,
                ..sign
            }))
        })
    }

    fn create_sign<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewSignRecord,
    ) -> BoxFuture<'a, Result<SignRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let head = sqlx::query(
                r#"
                INSERT INTO sign_records
                  (task_id, signer_name, courier_id, pay_channel,
                   actual_collected_cent, proof_file_id, signed_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                RETURNING id, task_id, courier_id, signer_name, pay_channel,
                          actual_collected_cent, proof_file_id, signed_at
                "#,
            )
            .bind(input.task_id)
            .bind(&input.signer_name)
            .bind(input.courier_id)
            .bind(input.pay_channel.as_deref())
            .bind(input.actual_collected_cent)
            .bind(input.proof_file_id)
            .bind(input.signed_at)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let sign = sign_record(&head, Vec::new(), Vec::new())?;

            for item in &input.items {
                sqlx::query(
                    r#"
                    INSERT INTO sign_items (sign_id, order_item_id, qty_received)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind(sign.sign_id)
                .bind(item.order_item_id)
                .bind(item.qty_received)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            for item in &input.recovery_items {
                sqlx::query(
                    r#"
                    INSERT INTO recovery_items
                      (sign_id, recovery_product_id, product_name, unit_price_cent, qty, amount_cent)
                    VALUES ($1, $2, $3, $4, $5, $6)
                    "#,
                )
                .bind(sign.sign_id)
                .bind(item.recovery_product_id)
                .bind(&item.product_name)
                .bind(item.unit_price_cent)
                .bind(item.qty)
                .bind(item.amount_cent)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            Ok(SignRecord {
                items: input.items.clone(),
                recovery_items: input.recovery_items.clone(),
                ..sign
            })
        })
    }

    fn find_shortage_inbound_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                r#"
                SELECT inbound_no
                  FROM return_inbounds
                 WHERE delivery_task_id = $1 AND source = 'delivery_shortage'
                "#,
            )
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn create_shortage_inbound<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewShortageInbound,
    ) -> BoxFuture<'a, Result<String, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inbound_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO return_inbounds
                  (inbound_no, source, delivery_task_id, order_id, warehouse_id, status)
                VALUES ($1, 'delivery_shortage', $2, $3, $4, 'pending')
                RETURNING id
                "#,
            )
            .bind(&input.inbound_no)
            .bind(input.task_id)
            .bind(input.order_id)
            .bind(input.warehouse_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for item in &input.items {
                sqlx::query(
                    r#"
                    INSERT INTO return_inbound_items (inbound_id, order_item_id, qty_expected)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind(inbound_id)
                .bind(item.order_item_id)
                .bind(item.qty_expected)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }
            Ok(input.inbound_no.clone())
        })
    }

    fn create_cash_collection<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        task_id: i64,
        receivable_cent: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                r#"
                INSERT INTO cash_collections (task_id, receivable_cent, status)
                VALUES ($1, $2, 'pending')
                "#,
            )
            .bind(task_id)
            .bind(receivable_cent)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn find_proof_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<Option<SignProofFile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT id, created_by, visibility
                  FROM files
                 WHERE id = $1
                "#,
            )
            .bind(file_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(SignProofFile {
                    file_id: row.try_get("id").map_err(map_sqlx_error)?,
                    created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
                    visibility: row.try_get("visibility").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }
}

fn recovery_records(
    rows: &[sqlx::postgres::PgRow],
) -> Result<Vec<RecoveryProductRecord>, AppError> {
    rows.iter()
        .map(|row| {
            Ok(RecoveryProductRecord {
                recovery_product_id: row.try_get("id").map_err(map_sqlx_error)?,
                name: row.try_get("name").map_err(map_sqlx_error)?,
                unit_name: row.try_get("unit_name").map_err(map_sqlx_error)?,
                unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
                status: row.try_get("status").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

fn sign_record(
    row: &sqlx::postgres::PgRow,
    items: Vec<NewSignItem>,
    recovery_items: Vec<NewRecoveryItem>,
) -> Result<SignRecord, AppError> {
    Ok(SignRecord {
        sign_id: row.try_get("id").map_err(map_sqlx_error)?,
        task_id: row.try_get("task_id").map_err(map_sqlx_error)?,
        courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
        signer_name: row.try_get("signer_name").map_err(map_sqlx_error)?,
        pay_channel: row.try_get("pay_channel").map_err(map_sqlx_error)?,
        actual_collected_cent: row
            .try_get("actual_collected_cent")
            .map_err(map_sqlx_error)?,
        proof_file_id: row.try_get("proof_file_id").map_err(map_sqlx_error)?,
        signed_at: row.try_get("signed_at").map_err(map_sqlx_error)?,
        items,
        recovery_items,
    })
}

async fn load_sign_items(
    tx: &mut sqlx::PgConnection,
    sign_id: i64,
) -> Result<Vec<NewSignItem>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT order_item_id, qty_received
          FROM sign_items
         WHERE sign_id = $1
         ORDER BY order_item_id
        "#,
    )
    .bind(sign_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(NewSignItem {
                order_item_id: row.try_get("order_item_id").map_err(map_sqlx_error)?,
                qty_received: row.try_get("qty_received").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

async fn load_recovery_items(
    tx: &mut sqlx::PgConnection,
    sign_id: i64,
) -> Result<Vec<NewRecoveryItem>, AppError> {
    let rows = sqlx::query(
        r#"
        SELECT recovery_product_id, product_name, unit_price_cent, qty, amount_cent
          FROM recovery_items
         WHERE sign_id = $1
         ORDER BY recovery_product_id
        "#,
    )
    .bind(sign_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(NewRecoveryItem {
                recovery_product_id: row.try_get("recovery_product_id").map_err(map_sqlx_error)?,
                product_name: row.try_get("product_name").map_err(map_sqlx_error)?,
                unit_price_cent: row.try_get("unit_price_cent").map_err(map_sqlx_error)?,
                qty: row.try_get("qty").map_err(map_sqlx_error)?,
                amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}
