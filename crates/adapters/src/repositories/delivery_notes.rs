//! 送货单仓库（PostgreSQL，M3-03）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `delivery_notes` 一单一送货单（`order_id` 唯一），`status` 只有 active/void；
//! - `delivery_note_versions` 每版一份 `snapshot`（jsonb）与 `page_total`，
//!   `ux_note_version_active` 保证同一送货单任一时刻仅一版 `active`；
//! - 打印次数与最后出纸时间从 `print_jobs`（只读）派生，不在版本表冗余存。
//!
//! `shop_settings` / `warehouses` 主数据投影用于生成快照里的店名/电话/仓名
//! （打印必须能在断网后按快照重现，故已打印版本只认快照）；
//! `shop_settings` 全店单行打印设置的读取与保存走本仓库的 print-settings 端口（M3-13），
//! 保存只影响下一次打印，不回溯修改已打印版本。
//! 本层不取号（C23）、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle, WarehouseId};
use serde_json::Value;
use sqlx::Row;
use sqlx::types::Json;

use b2b_modules::{
    DeliveryNoteRecord, DeliveryNoteRepository, DeliveryNoteSnapshot, DeliveryNoteVersionRecord,
    NewDeliveryNote, PrintContext, PrintSettingsRecord,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 送货单仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgDeliveryNotes;

impl DeliveryNoteRepository for PgDeliveryNotes {
    fn find_note_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryNoteRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let head = sqlx::query(
                r#"
                SELECT n.id, n.note_no, n.status, o.order_no, ob.outbound_no
                  FROM delivery_notes n
                  JOIN orders o ON o.id = n.order_id
                  LEFT JOIN outbounds ob ON ob.id = n.outbound_id
                 WHERE o.order_no = $1
                "#,
            )
            .bind(order_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            match head {
                Some(row) => Ok(Some(load_record(tx, row).await?)),
                None => Ok(None),
            }
        })
    }

    fn find_note_order_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let order_no: Option<String> = sqlx::query_scalar(
                r#"
                SELECT o.order_no
                  FROM delivery_notes n
                  JOIN orders o ON o.id = n.order_id
                 WHERE n.note_no = $1
                "#,
            )
            .bind(note_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(order_no)
        })
    }

    fn find_note<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<DeliveryNoteRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let head = sqlx::query(
                r#"
                SELECT n.id, n.note_no, n.status, o.order_no, ob.outbound_no
                  FROM delivery_notes n
                  JOIN orders o ON o.id = n.order_id
                  LEFT JOIN outbounds ob ON ob.id = n.outbound_id
                 WHERE n.note_no = $1
                "#,
            )
            .bind(note_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            match head {
                Some(row) => Ok(Some(load_record(tx, row).await?)),
                None => Ok(None),
            }
        })
    }

    fn create_note<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewDeliveryNote,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 唯一冲突不抛错：已存在单头时返回 false，由门面重读后决定 200/409（评审 E）。
            let note_id: Option<i64> = sqlx::query_scalar(
                r#"
                INSERT INTO delivery_notes (note_no, order_id)
                VALUES ($1, $2)
                ON CONFLICT (order_id) DO NOTHING
                RETURNING id
                "#,
            )
            .bind(input.note_no.as_str())
            .bind(input.order_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some(note_id) = note_id else {
                return Ok(false);
            };
            insert_version(tx, note_id, 1, &input.snapshot, input.snapshot.page_total).await?;
            Ok(true)
        })
    }

    fn void_active_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<Option<i32>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let voided: Option<i32> = sqlx::query_scalar(
                r#"
                UPDATE delivery_note_versions v
                   SET status = 'void', void_reason = $2
                 WHERE v.note_id = (SELECT id FROM delivery_notes WHERE note_no = $1)
                   AND v.status = 'active'
                RETURNING v.version_no
                "#,
            )
            .bind(note_no)
            .bind(reason)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(voided)
        })
    }

    fn append_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        note_no: &'a str,
        version_no: i32,
        snapshot: &'a DeliveryNoteSnapshot,
        page_total: i32,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let note_id: i64 =
                sqlx::query_scalar("SELECT id FROM delivery_notes WHERE note_no = $1")
                    .bind(note_no)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            insert_version(tx, note_id, version_no, snapshot, page_total).await
        })
    }

    fn void_note_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
        reason: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 先作废当前有效版本（写原因），再把单头置 void；同一事务，顺序固定。
            sqlx::query(
                r#"
                UPDATE delivery_note_versions v
                   SET status = 'void', void_reason = $2
                 WHERE v.note_id = (
                         SELECT n.id FROM delivery_notes n
                           JOIN orders o ON o.id = n.order_id
                          WHERE o.order_no = $1 AND n.status = 'active')
                   AND v.status = 'active'
                "#,
            )
            .bind(order_no)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let note_no: Option<String> = sqlx::query_scalar(
                r#"
                UPDATE delivery_notes n
                   SET status = 'void'
                 WHERE n.order_id = (SELECT id FROM orders WHERE order_no = $1)
                   AND n.status = 'active'
                RETURNING n.note_no
                "#,
            )
            .bind(order_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(note_no)
        })
    }

    fn find_print_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<PrintSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_print_settings(tx).await
        })
    }

    fn update_print_settings<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        shop_name: &'a str,
        shop_phone: &'a str,
        lines_per_page: i32,
        margin_mm: i32,
        footer_note: &'a str,
    ) -> BoxFuture<'a, Result<PrintSettingsRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE shop_settings
                    SET shop_name = $1, service_phone = $2, print_lines_per_page = $3,
                        print_margin_mm = $4, print_footer_note = $5
                  WHERE id = 1",
            )
            .bind(shop_name)
            .bind(shop_phone)
            .bind(lines_per_page)
            .bind(margin_mm)
            .bind(footer_note)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            load_print_settings(tx).await
        })
    }

    fn has_failed_print_job<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                r#"
                SELECT EXISTS (
                  SELECT 1
                    FROM print_jobs pj
                    JOIN delivery_note_versions v ON v.id = pj.note_version_id
                    JOIN delivery_notes n ON n.id = v.note_id
                    JOIN orders o ON o.id = n.order_id
                   WHERE o.order_no = $1
                     AND v.status = 'active'
                     AND pj.status = 'failed')
                "#,
            )
            .bind(order_no)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn load_print_context<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        warehouse_id: WarehouseId,
    ) -> BoxFuture<'a, Result<PrintContext, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT s.shop_name, s.service_phone, s.print_lines_per_page,
                       w.name AS warehouse_name
                  FROM shop_settings s
                  LEFT JOIN warehouses w ON w.id = $1
                 WHERE s.id = 1
                "#,
            )
            .bind(warehouse_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(PrintContext {
                shop_name: row.try_get("shop_name").map_err(map_sqlx_error)?,
                shop_phone: row.try_get("service_phone").map_err(map_sqlx_error)?,
                warehouse_name: row
                    .try_get::<Option<String>, _>("warehouse_name")
                    .map_err(map_sqlx_error)?
                    .unwrap_or_default(),
                lines_per_page: row
                    .try_get("print_lines_per_page")
                    .map_err(map_sqlx_error)?,
            })
        })
    }
}

async fn load_print_settings(
    conn: &mut sqlx::PgConnection,
) -> Result<PrintSettingsRecord, AppError> {
    let row = sqlx::query(
        "SELECT shop_name, service_phone, print_lines_per_page, print_margin_mm,
                print_footer_note
           FROM shop_settings WHERE id = 1",
    )
    .fetch_one(conn)
    .await
    .map_err(map_sqlx_error)?;
    Ok(PrintSettingsRecord {
        shop_name: row.try_get("shop_name").map_err(map_sqlx_error)?,
        shop_phone: row.try_get("service_phone").map_err(map_sqlx_error)?,
        lines_per_page: row
            .try_get("print_lines_per_page")
            .map_err(map_sqlx_error)?,
        margin_mm: row.try_get("print_margin_mm").map_err(map_sqlx_error)?,
        footer_note: row.try_get("print_footer_note").map_err(map_sqlx_error)?,
    })
}

/// 写入一版（建单与升版共用，状态一律 `active`）。
async fn insert_version(
    tx: &mut sqlx::PgConnection,
    note_id: i64,
    version_no: i32,
    snapshot: &DeliveryNoteSnapshot,
    page_total: i32,
) -> Result<(), AppError> {
    let snapshot: Value = snapshot.to_json();
    sqlx::query(
        r#"
        INSERT INTO delivery_note_versions (note_id, version_no, status, snapshot, page_total)
        VALUES ($1, $2, 'active', $3, $4)
        "#,
    )
    .bind(note_id)
    .bind(version_no)
    .bind(snapshot)
    .bind(page_total)
    .execute(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    Ok(())
}

/// 读单头 + 全部版次（打印次数/最后出纸时间从 `print_jobs` 派生）。
async fn load_record(
    tx: &mut sqlx::PgConnection,
    head: sqlx::postgres::PgRow,
) -> Result<DeliveryNoteRecord, AppError> {
    let note_id: i64 = head.try_get("id").map_err(map_sqlx_error)?;
    let rows = sqlx::query(
        r#"
        SELECT v.id, v.version_no, v.status, v.page_total, v.void_reason, v.created_at,
               v.snapshot,
               (SELECT count(*) FROM print_jobs j
                 WHERE j.note_version_id = v.id AND j.status = 'printed') AS print_count,
               (SELECT max(j.printed_at) FROM print_jobs j
                 WHERE j.note_version_id = v.id AND j.status = 'printed') AS printed_at
          FROM delivery_note_versions v
         WHERE v.note_id = $1
         ORDER BY v.version_no
        "#,
    )
    .bind(note_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;

    let mut versions = Vec::with_capacity(rows.len());
    let mut current_version_no = None;
    for row in rows {
        let status: String = row.try_get("status").map_err(map_sqlx_error)?;
        let version_no: i32 = row.try_get("version_no").map_err(map_sqlx_error)?;
        if status == "active" {
            current_version_no = Some(version_no);
        }
        let Json(snapshot): Json<Value> = row.try_get("snapshot").map_err(map_sqlx_error)?;
        versions.push(DeliveryNoteVersionRecord {
            version_id: row.try_get("id").map_err(map_sqlx_error)?,
            version_no,
            status,
            page_total: row.try_get("page_total").map_err(map_sqlx_error)?,
            print_count: row.try_get("print_count").map_err(map_sqlx_error)?,
            void_reason: row.try_get("void_reason").map_err(map_sqlx_error)?,
            created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
            printed_at: row.try_get("printed_at").map_err(map_sqlx_error)?,
            snapshot,
        });
    }

    Ok(DeliveryNoteRecord {
        note_no: head.try_get("note_no").map_err(map_sqlx_error)?,
        order_no: head.try_get("order_no").map_err(map_sqlx_error)?,
        outbound_no: head.try_get("outbound_no").map_err(map_sqlx_error)?,
        status: head.try_get("status").map_err(map_sqlx_error)?,
        current_version_no,
        versions,
    })
}
