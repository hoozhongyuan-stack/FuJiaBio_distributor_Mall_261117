//! 送货单仓库（PostgreSQL，M3-03）。
//!
//! 只做两件事：把端口参数转成 SQL、把结果转成领域类型。
//! - `delivery_notes` 一单一送货单（`order_id` 唯一），`status` 只有 active/void；
//! - `delivery_note_versions` 每版一份 `snapshot`（jsonb）与 `page_total`，
//!   `ux_note_version_active` 保证同一送货单任一时刻仅一版 `active`；
//! - 打印次数与最后出纸时间从 `print_jobs`（只读）派生，不在版本表冗余存。
//!
//! `shop_settings` / `warehouses` 是门店与仓库主数据的**只读**投影，
//! 用于生成快照里的店名/电话/仓名（打印必须能在断网后按快照重现）。
//! 本层不取号（C23）、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, TransactionHandle, WarehouseId};
use serde_json::Value;
use sqlx::Row;
use sqlx::types::Json;

use b2b_modules::{
    DeliveryNoteRecord, DeliveryNoteRepository, DeliveryNoteSnapshot, DeliveryNoteVersionRecord,
    NewDeliveryNote, PrintContext,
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
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let note_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO delivery_notes (note_no, order_id)
                VALUES ($1, $2)
                RETURNING id
                "#,
            )
            .bind(input.note_no.as_str())
            .bind(input.order_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            insert_version(tx, note_id, 1, &input.snapshot, input.snapshot.page_total).await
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
        SELECT v.version_no, v.status, v.page_total, v.void_reason, v.created_at,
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
