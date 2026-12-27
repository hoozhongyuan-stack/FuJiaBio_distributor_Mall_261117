//! 发票仓库（PostgreSQL）：抬头、申请、发票登记、红冲与附件鉴权事实。

use b2b_core::ports::BoxFuture;
use b2b_core::{
    AppError, CustomerId, FieldError, IdentityId, OrderId, TransactionHandle, WarehouseId,
};
use b2b_modules::{
    FileAuthRecord, FileBasicRecord, InvoiceApplicationRecord, InvoiceListFilter,
    InvoiceQuotaRecord, InvoiceRecord, InvoiceRedFlushRecord, InvoiceRepository,
    InvoiceTitleRecord, NewInvoice, NewInvoiceApplication, NewRedFlush,
};
use chrono::{DateTime, Utc};
use sqlx::Row;

use crate::pg::{downcast_tx, map_sqlx_error};

/// 发票仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgInvoices;

const APPLICATION_SELECT: &str = r#"
SELECT a.id AS application_id, a.application_no, a.customer_id, a.order_id,
       o.order_no, a.title_type, a.title_name, a.tax_no,
       a.amount_requested_cent, a.status, a.reject_reason,
       a.reviewed_by, a.reviewed_at,
       COALESCE(q.available_cent, 0) AS available_cent,
       inv.invoice_no, inv.status AS invoice_status, inv.issued_date,
       inv.file_id AS invoice_file_id,
       o.warehouse_id, cu.salesperson_id AS customer_salesperson_id,
       o.salesperson_id AS order_salesperson_id, o.placed_at
  FROM invoice_applications a
  JOIN orders o ON o.id = a.order_id
  JOIN customers cu ON cu.id = a.customer_id
  LEFT JOIN v_order_invoice_quota q ON q.order_id = a.order_id
  LEFT JOIN invoices inv ON inv.application_id = a.id
"#;

const INVOICE_SELECT: &str = r#"
SELECT i.id AS invoice_id, i.invoice_no, i.application_id, a.application_no,
       i.order_id, o.order_no, i.customer_id, i.invoice_type,
       i.amount_cent, i.red_flushed_cent, i.status, i.issued_date,
       i.file_id, i.file_version,
       o.warehouse_id, cu.salesperson_id AS customer_salesperson_id,
       o.salesperson_id AS order_salesperson_id, o.placed_at
  FROM invoices i
  JOIN invoice_applications a ON a.id = i.application_id
  JOIN orders o ON o.id = i.order_id
  JOIN customers cu ON cu.id = i.customer_id
"#;

/// 其它业务表对 `files.id` 的既有引用（V2-B-08 安全评审 B1）：
/// 发票认领前必须确保该文件未被退款/结算/签收/采购/素材/装修/导出等单据引用。
pub(crate) const FILE_REFERENCES_SQL: &str = r#"
  SELECT 1 FROM sign_records WHERE proof_file_id = $1
  UNION ALL SELECT 1 FROM customer_visit_checkins WHERE photo_file_id = $1
  UNION ALL SELECT 1 FROM refunds WHERE voucher_file_id = $1
  UNION ALL SELECT 1 FROM purchase_returns WHERE evidence_file_id = $1
  UNION ALL SELECT 1 FROM supplier_payments WHERE voucher_file_id = $1
  UNION ALL SELECT 1 FROM invoices WHERE file_id = $1
  UNION ALL SELECT 1 FROM invoice_red_flushes WHERE file_id = $1
  UNION ALL SELECT 1 FROM settlement_payments WHERE voucher_file_id = $1
  UNION ALL SELECT 1 FROM banners WHERE image_file_id = $1
  UNION ALL SELECT 1 FROM nav_items WHERE image_file_id = $1
  UNION ALL SELECT 1 FROM popup_ads WHERE image_file_id = $1
  UNION ALL SELECT 1 FROM notices WHERE image_file_id = $1
  UNION ALL SELECT 1 FROM materials WHERE file_id = $1
  UNION ALL SELECT 1 FROM export_jobs WHERE file_id = $1
"#;

fn map_title(row: &sqlx::postgres::PgRow) -> Result<InvoiceTitleRecord, AppError> {
    Ok(InvoiceTitleRecord {
        id: row.try_get("id").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        title_type: row.try_get("title_type").map_err(map_sqlx_error)?,
        title_name: row.try_get("title_name").map_err(map_sqlx_error)?,
        tax_no: row.try_get("tax_no").map_err(map_sqlx_error)?,
        contact_phone: row.try_get("contact_phone").map_err(map_sqlx_error)?,
    })
}

fn map_application(row: &sqlx::postgres::PgRow) -> Result<InvoiceApplicationRecord, AppError> {
    Ok(InvoiceApplicationRecord {
        application_id: row.try_get("application_id").map_err(map_sqlx_error)?,
        application_no: row.try_get("application_no").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        order_id: OrderId::new(row.try_get("order_id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        title_type: row.try_get("title_type").map_err(map_sqlx_error)?,
        title_name: row.try_get("title_name").map_err(map_sqlx_error)?,
        tax_no: row.try_get("tax_no").map_err(map_sqlx_error)?,
        amount_requested_cent: row
            .try_get("amount_requested_cent")
            .map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        reject_reason: row.try_get("reject_reason").map_err(map_sqlx_error)?,
        reviewed_by: row.try_get("reviewed_by").map_err(map_sqlx_error)?,
        reviewed_at: row.try_get("reviewed_at").map_err(map_sqlx_error)?,
        available_cent: row.try_get("available_cent").map_err(map_sqlx_error)?,
        invoice_no: row.try_get("invoice_no").map_err(map_sqlx_error)?,
        invoice_status: row.try_get("invoice_status").map_err(map_sqlx_error)?,
        issued_date: row.try_get("issued_date").map_err(map_sqlx_error)?,
        invoice_file_id: row.try_get("invoice_file_id").map_err(map_sqlx_error)?,
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
    })
}

fn map_invoice_base(row: &sqlx::postgres::PgRow) -> Result<InvoiceRecord, AppError> {
    Ok(InvoiceRecord {
        invoice_id: row.try_get("invoice_id").map_err(map_sqlx_error)?,
        invoice_no: row.try_get("invoice_no").map_err(map_sqlx_error)?,
        application_id: row.try_get("application_id").map_err(map_sqlx_error)?,
        application_no: row.try_get("application_no").map_err(map_sqlx_error)?,
        order_id: OrderId::new(row.try_get("order_id").map_err(map_sqlx_error)?),
        order_no: row.try_get("order_no").map_err(map_sqlx_error)?,
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        invoice_type: row.try_get("invoice_type").map_err(map_sqlx_error)?,
        amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
        red_flushed_cent: row.try_get("red_flushed_cent").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        issued_date: row.try_get("issued_date").map_err(map_sqlx_error)?,
        file_id: row.try_get("file_id").map_err(map_sqlx_error)?,
        file_version: row.try_get("file_version").map_err(map_sqlx_error)?,
        warehouse_id: WarehouseId::new(row.try_get("warehouse_id").map_err(map_sqlx_error)?),
        customer_salesperson_id: row
            .try_get::<Option<i64>, _>("customer_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_salesperson_id: row
            .try_get::<Option<i64>, _>("order_salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        order_placed_at: row.try_get("placed_at").map_err(map_sqlx_error)?,
        red_flushes: Vec::new(),
    })
}

async fn load_red_flushes(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    invoice_id: i64,
) -> Result<Vec<InvoiceRedFlushRecord>, AppError> {
    let rows = sqlx::query(
        "SELECT red_invoice_no, amount_cent, reason, file_id, created_at
           FROM invoice_red_flushes
          WHERE invoice_id = $1
          ORDER BY id",
    )
    .bind(invoice_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_error)?;
    rows.iter()
        .map(|row| {
            Ok(InvoiceRedFlushRecord {
                red_invoice_no: row.try_get("red_invoice_no").map_err(map_sqlx_error)?,
                amount_cent: row.try_get("amount_cent").map_err(map_sqlx_error)?,
                reason: row.try_get("reason").map_err(map_sqlx_error)?,
                file_id: row.try_get("file_id").map_err(map_sqlx_error)?,
                created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
            })
        })
        .collect()
}

impl InvoiceRepository for PgInvoices {
    fn list_titles<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<InvoiceTitleRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT id, customer_id, title_type, title_name, tax_no, contact_phone
                   FROM invoice_titles WHERE customer_id = $1 ORDER BY id DESC",
            )
            .bind(customer_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_title).collect()
        })
    }

    fn find_title<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        title_id: i64,
    ) -> BoxFuture<'a, Result<Option<InvoiceTitleRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT id, customer_id, title_type, title_name, tax_no, contact_phone
                   FROM invoice_titles WHERE id = $1",
            )
            .bind(title_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_title).transpose()
        })
    }

    fn insert_title<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        title_type: &'a str,
        title_name: &'a str,
        tax_no: Option<&'a str>,
        contact_phone: &'a str,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO invoice_titles
                   (customer_id, title_type, title_name, tax_no, contact_phone)
                 VALUES ($1, $2, $3, $4, $5) RETURNING id",
            )
            .bind(customer_id.get())
            .bind(title_type)
            .bind(title_name)
            .bind(tax_no)
            .bind(contact_phone)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn update_title<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        title_id: i64,
        title_type: &'a str,
        title_name: &'a str,
        tax_no: Option<&'a str>,
        contact_phone: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE invoice_titles
                    SET title_type = $2, title_name = $3, tax_no = $4,
                        contact_phone = $5, updated_at = now()
                  WHERE id = $1",
            )
            .bind(title_id)
            .bind(title_type)
            .bind(title_name)
            .bind(tax_no)
            .bind(contact_phone)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn delete_title<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        title_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query("DELETE FROM invoice_titles WHERE id = $1")
                .bind(title_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
            Ok(affected == 1)
        })
    }

    fn order_quota<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<InvoiceQuotaRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT paid_cent, refunded_cent, invoiced_net_cent, pending_cent, available_cent
                   FROM v_order_invoice_quota WHERE order_id = $1",
            )
            .bind(order_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(InvoiceQuotaRecord::default());
            };
            Ok(InvoiceQuotaRecord {
                paid_cent: row.try_get("paid_cent").map_err(map_sqlx_error)?,
                refunded_cent: row.try_get("refunded_cent").map_err(map_sqlx_error)?,
                invoiced_net_cent: row.try_get("invoiced_net_cent").map_err(map_sqlx_error)?,
                pending_cent: row.try_get("pending_cent").map_err(map_sqlx_error)?,
                available_cent: row.try_get("available_cent").map_err(map_sqlx_error)?,
            })
        })
    }

    fn insert_application<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewInvoiceApplication<'a>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO invoice_applications
                   (application_no, customer_id, order_id, title_type, title_name, tax_no,
                    amount_requested_cent, created_by, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)
                 RETURNING id",
            )
            .bind(input.application_no)
            .bind(input.customer_id.get())
            .bind(input.order_id.get())
            .bind(input.title_type)
            .bind(input.title_name)
            .bind(input.tax_no)
            .bind(input.amount_requested_cent)
            .bind(input.created_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn find_application_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        application_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceApplicationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{APPLICATION_SELECT} WHERE a.application_no = $1");
            let row = sqlx::query(&sql)
                .bind(application_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(map_application).transpose()
        })
    }

    fn lock_application_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        application_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceApplicationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{APPLICATION_SELECT} WHERE a.application_no = $1 FOR UPDATE OF a");
            let row = sqlx::query(&sql)
                .bind(application_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(map_application).transpose()
        })
    }

    fn list_applications_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        status: Option<&'a str>,
        order_no: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<InvoiceApplicationRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM invoice_applications a
                   JOIN orders o ON o.id = a.order_id
                  WHERE a.customer_id = $1
                    AND ($2::text IS NULL OR a.status = $2)
                    AND ($3::text IS NULL OR o.order_no = $3)",
            )
            .bind(customer_id.get())
            .bind(status)
            .bind(order_no)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let sql = format!(
                "{APPLICATION_SELECT} WHERE a.customer_id = $1
                   AND ($2::text IS NULL OR a.status = $2)
                   AND ($3::text IS NULL OR o.order_no = $3)
                 ORDER BY a.id DESC LIMIT $4 OFFSET $5"
            );
            let rows = sqlx::query(&sql)
                .bind(customer_id.get())
                .bind(status)
                .bind(order_no)
                .bind(page_size)
                .bind(b2b_core::pagination::page_offset(page, page_size))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(map_application)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn find_latest_application_by_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceApplicationRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{APPLICATION_SELECT} WHERE o.order_no = $1 ORDER BY a.id DESC LIMIT 1"
            ))
            .bind(order_no)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_application).transpose()
        })
    }

    fn find_latest_invoice_by_application<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        application_id: i64,
    ) -> BoxFuture<'a, Result<Option<InvoiceRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{INVOICE_SELECT} WHERE i.application_id = $1 ORDER BY i.id DESC LIMIT 1"
            ))
            .bind(application_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref().map(map_invoice_base).transpose()
        })
    }

    fn list_applications_admin<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a InvoiceListFilter,
    ) -> BoxFuture<'a, Result<(Vec<InvoiceApplicationRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::text IS NULL OR a.status = $1)
                  AND ($2::text IS NULL OR o.order_no = $2)
                  AND ($3::bigint IS NULL OR a.customer_id = $3)
                  AND ($4::bigint[] IS NULL OR o.warehouse_id = ANY($4))
                  AND ($5::bigint IS NULL OR cu.salesperson_id = $5)
                  AND ($6::bigint IS NULL OR o.salesperson_id = $6)
                  AND ($7::timestamptz IS NULL OR o.placed_at >= $7)
            "#;
            let scope_owners = filter.customer_id.map(CustomerId::get);
            let count_sql = format!(
                "SELECT count(*)
                   FROM invoice_applications a
                   JOIN orders o ON o.id = a.order_id
                   JOIN customers cu ON cu.id = a.customer_id
                 {WHERE_CLAUSE}"
            );
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.status.as_deref())
                .bind(filter.order_no.as_deref())
                .bind(scope_owners)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_order_salesperson)
                .bind(filter.scope_placed_after)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql = format!(
                "{APPLICATION_SELECT} {WHERE_CLAUSE} ORDER BY a.id DESC LIMIT $8 OFFSET $9"
            );
            let rows = sqlx::query(&sql)
                .bind(filter.status.as_deref())
                .bind(filter.order_no.as_deref())
                .bind(scope_owners)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_order_salesperson)
                .bind(filter.scope_placed_after)
                .bind(filter.page_size)
                .bind(b2b_core::pagination::page_offset(
                    filter.page,
                    filter.page_size,
                ))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(map_application)
                .collect::<Result<Vec<_>, _>>()?;
            Ok((items, total))
        })
    }

    fn mark_application_review<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        application_id: i64,
        to_status: &'a str,
        reject_reason: Option<&'a str>,
        reviewed_by: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE invoice_applications
                    SET status = $2, reject_reason = $3, reviewed_by = $4,
                        reviewed_at = $5, updated_at = $5, version = version + 1
                  WHERE id = $1 AND status = 'submitted'",
            )
            .bind(application_id)
            .bind(to_status)
            .bind(reject_reason)
            .bind(reviewed_by)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn mark_application_issued<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        application_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE invoice_applications
                    SET status = 'issued', updated_at = $2, version = version + 1
                  WHERE id = $1 AND status = 'accepted'",
            )
            .bind(application_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn find_invoice_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        invoice_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{INVOICE_SELECT} WHERE i.invoice_no = $1");
            let row = sqlx::query(&sql)
                .bind(invoice_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let mut record = map_invoice_base(&row)?;
            record.red_flushes = load_red_flushes(tx, record.invoice_id).await?;
            Ok(Some(record))
        })
    }

    fn lock_invoice_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        invoice_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<InvoiceRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!("{INVOICE_SELECT} WHERE i.invoice_no = $1 FOR UPDATE OF i");
            let row = sqlx::query(&sql)
                .bind(invoice_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let mut record = map_invoice_base(&row)?;
            record.red_flushes = load_red_flushes(tx, record.invoice_id).await?;
            Ok(Some(record))
        })
    }

    fn insert_invoice<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewInvoice<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO invoices
                   (invoice_no, application_id, customer_id, order_id, invoice_type,
                    amount_cent, issued_date, file_id, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 RETURNING id",
            )
            .bind(input.invoice_no)
            .bind(input.application_id)
            .bind(input.customer_id.get())
            .bind(input.order_id.get())
            .bind(input.invoice_type)
            .bind(input.amount_cent)
            .bind(input.issued_date)
            .bind(input.file_id)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn list_invoices_admin<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a InvoiceListFilter,
    ) -> BoxFuture<'a, Result<(Vec<InvoiceRecord>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::text IS NULL OR i.status = $1)
                  AND ($2::text IS NULL OR o.order_no = $2)
                  AND ($3::bigint IS NULL OR i.customer_id = $3)
                  AND ($4::bigint[] IS NULL OR o.warehouse_id = ANY($4))
                  AND ($5::bigint IS NULL OR cu.salesperson_id = $5)
                  AND ($6::bigint IS NULL OR o.salesperson_id = $6)
                  AND ($7::timestamptz IS NULL OR o.placed_at >= $7)
            "#;
            let customer = filter.customer_id.map(CustomerId::get);
            let count_sql = format!(
                "SELECT count(*)
                   FROM invoices i
                   JOIN orders o ON o.id = i.order_id
                   JOIN customers cu ON cu.id = i.customer_id
                 {WHERE_CLAUSE}"
            );
            let total: i64 = sqlx::query_scalar(&count_sql)
                .bind(filter.status.as_deref())
                .bind(filter.order_no.as_deref())
                .bind(customer)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_order_salesperson)
                .bind(filter.scope_placed_after)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let sql =
                format!("{INVOICE_SELECT} {WHERE_CLAUSE} ORDER BY i.id DESC LIMIT $8 OFFSET $9");
            let rows = sqlx::query(&sql)
                .bind(filter.status.as_deref())
                .bind(filter.order_no.as_deref())
                .bind(customer)
                .bind(filter.scope_warehouse_ids.clone())
                .bind(filter.scope_owner_salesperson)
                .bind(filter.scope_order_salesperson)
                .bind(filter.scope_placed_after)
                .bind(filter.page_size)
                .bind(b2b_core::pagination::page_offset(
                    filter.page,
                    filter.page_size,
                ))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let mut items = Vec::with_capacity(rows.len());
            for row in &rows {
                let mut record = map_invoice_base(row)?;
                record.red_flushes = load_red_flushes(tx, record.invoice_id).await?;
                items.push(record);
            }
            Ok((items, total))
        })
    }

    fn apply_red_flush<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        invoice_id: i64,
        add_cent: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE invoices
                    SET red_flushed_cent = red_flushed_cent + $2,
                        status = CASE
                          WHEN red_flushed_cent + $2 = amount_cent THEN 'fully_red_flushed'
                          ELSE 'partially_red_flushed'
                        END,
                        file_updated_by = COALESCE(file_updated_by, NULL),
                        file_updated_at = $3
                  WHERE id = $1 AND red_flushed_cent + $2 <= amount_cent",
            )
            .bind(invoice_id)
            .bind(add_cent)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn insert_red_flush<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewRedFlush<'a>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO invoice_red_flushes
                   (red_invoice_no, invoice_id, amount_cent, reason, file_id, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
            )
            .bind(input.red_invoice_no)
            .bind(input.invoice_id)
            .bind(input.amount_cent)
            .bind(input.reason)
            .bind(input.file_id)
            .bind(input.created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn find_red_flush_by_no<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        red_invoice_no: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM invoice_red_flushes WHERE red_invoice_no = $1)",
            )
            .bind(red_invoice_no)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn claim_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
        invoice_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // B1（V2-B-08 安全评审）：认领必须独占——owner_type/owner_id 任一非空即拒绝，
            // 且不得认领已被导出/退款/结算/签收等其它业务表引用的文件；条件更新失败不覆盖。
            // 本事务刚写入的发票/红字票行（id/invoice_id = $2）可引用该文件，其它行一律拒绝。
            let claim_refs = FILE_REFERENCES_SQL
                .replace(
                    "SELECT 1 FROM invoices WHERE file_id = $1",
                    "SELECT 1 FROM invoices WHERE file_id = $1 AND id <> $2",
                )
                .replace(
                    "SELECT 1 FROM invoice_red_flushes WHERE file_id = $1",
                    "SELECT 1 FROM invoice_red_flushes WHERE file_id = $1 AND invoice_id <> $2",
                );
            let sql = format!(
                "UPDATE files
                    SET owner_type = 'invoice', owner_id = $2
                  WHERE id = $1
                    AND visibility = 'private'
                    AND owner_type IS NULL
                    AND owner_id IS NULL
                    AND NOT EXISTS ({claim_refs})"
            );
            let affected = sqlx::query(&sql)
                .bind(file_id)
                .bind(invoice_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected();
            Ok(affected == 1)
        })
    }

    fn find_file_basic<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FileBasicRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!(
                "SELECT id, storage_key, mime, visibility, owner_type, owner_id, created_by,
                        EXISTS({FILE_REFERENCES_SQL}) AS referenced_elsewhere
                   FROM files WHERE id = $1"
            );
            let row = sqlx::query(&sql)
                .bind(file_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(FileBasicRecord {
                    file_id: row.try_get("id").map_err(map_sqlx_error)?,
                    storage_key: row.try_get("storage_key").map_err(map_sqlx_error)?,
                    mime: row.try_get("mime").map_err(map_sqlx_error)?,
                    visibility: row.try_get("visibility").map_err(map_sqlx_error)?,
                    owner_type: row.try_get("owner_type").map_err(map_sqlx_error)?,
                    owner_id: row.try_get("owner_id").map_err(map_sqlx_error)?,
                    created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
                    referenced_elsewhere: row
                        .try_get("referenced_elsewhere")
                        .map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }

    fn insert_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        storage_key: &'a str,
        mime: &'a str,
        size_bytes: i64,
        sha256: &'a str,
        created_by: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO files
                   (storage_key, visibility, mime, size_bytes, sha256, created_by)
                 VALUES ($1, 'private', $2, $3, $4, $5)
                 RETURNING id",
            )
            .bind(storage_key)
            .bind(mime)
            .bind(size_bytes)
            .bind(sha256)
            .bind(created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn find_file_for_auth<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<Option<FileAuthRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT f.id, f.storage_key, f.mime, f.visibility, f.created_by,
                       inv.id AS invoice_id,
                       inv.customer_id AS invoice_customer_id,
                       inv.warehouse_id AS invoice_warehouse_id,
                       inv.customer_salesperson_id AS invoice_customer_salesperson_id,
                       inv.salesperson_id AS invoice_salesperson_id,
                       inv.placed_at AS invoice_placed_at,
                       a.customer_id AS after_sale_customer_id,
                       ao.warehouse_id AS after_sale_warehouse_id,
                       acu.salesperson_id AS after_sale_customer_salesperson_id,
                       ao.salesperson_id AS after_sale_salesperson_id,
                       ao.placed_at AS after_sale_placed_at,
                       ej.created_by AS export_job_created_by,
                       ej.id AS export_job_id,
                       ej.job_no AS export_job_no,
                       visit.id AS visit_id,
                       visit.salesperson_id AS visit_salesperson_id,
                       visit.customer_salesperson_id AS visit_customer_salesperson_id,
                       visit.checked_in_at AS visit_checked_in_at,
                       (SELECT count(*)::bigint FROM customer_visit_checkins vc
                         WHERE vc.photo_file_id = f.id) AS visit_ref_count
                  FROM files f
                  LEFT JOIN LATERAL (
                    SELECT i.id, i.customer_id, o.warehouse_id,
                           cu.salesperson_id AS customer_salesperson_id,
                           o.salesperson_id, o.placed_at
                      FROM invoices i
                      JOIN orders o ON o.id = i.order_id
                      JOIN customers cu ON cu.id = i.customer_id
                     WHERE (f.owner_type = 'invoice' AND f.owner_id = i.id)
                        OR ((f.owner_type IS NULL OR f.owner_id IS NULL)
                            AND (i.file_id = f.id
                                 OR EXISTS (
                                      SELECT 1 FROM invoice_red_flushes rf
                                       WHERE rf.invoice_id = i.id AND rf.file_id = f.id)))
                     ORDER BY i.id
                     LIMIT 1
                  ) inv ON true
                  LEFT JOIN after_sales a
                    ON f.owner_type = 'after_sale_proof' AND a.id = f.owner_id
                  LEFT JOIN orders ao ON ao.id = a.order_id
                  LEFT JOIN customers acu ON acu.id = a.customer_id
                  LEFT JOIN export_jobs ej ON ej.file_id = f.id AND ej.status = 'succeeded'
                  LEFT JOIN LATERAL (
                    SELECT v.id, v.salesperson_id, v.checked_in_at,
                           cu.salesperson_id AS customer_salesperson_id
                      FROM customer_visit_checkins v
                      JOIN customers cu ON cu.id = v.customer_id
                     WHERE v.photo_file_id = f.id
                     ORDER BY v.id DESC
                     LIMIT 1
                  ) visit ON true
                 WHERE f.id = $1
                "#,
            )
            .bind(file_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                let opt_customer = |col: &str| -> Result<Option<CustomerId>, AppError> {
                    Ok(row
                        .try_get::<Option<i64>, _>(col)
                        .map_err(map_sqlx_error)?
                        .map(CustomerId::new))
                };
                let opt_identity = |col: &str| -> Result<Option<IdentityId>, AppError> {
                    Ok(row
                        .try_get::<Option<i64>, _>(col)
                        .map_err(map_sqlx_error)?
                        .map(IdentityId::new))
                };
                Ok(FileAuthRecord {
                    file_id: row.try_get("id").map_err(map_sqlx_error)?,
                    storage_key: row.try_get("storage_key").map_err(map_sqlx_error)?,
                    mime: row.try_get("mime").map_err(map_sqlx_error)?,
                    visibility: row.try_get("visibility").map_err(map_sqlx_error)?,
                    invoice_id: row.try_get("invoice_id").map_err(map_sqlx_error)?,
                    invoice_customer_id: opt_customer("invoice_customer_id")?,
                    invoice_warehouse_id: row
                        .try_get::<Option<i64>, _>("invoice_warehouse_id")
                        .map_err(map_sqlx_error)?
                        .map(WarehouseId::new),
                    invoice_customer_salesperson_id: opt_identity(
                        "invoice_customer_salesperson_id",
                    )?,
                    invoice_salesperson_id: opt_identity("invoice_salesperson_id")?,
                    invoice_placed_at: row.try_get("invoice_placed_at").map_err(map_sqlx_error)?,
                    after_sale_customer_id: opt_customer("after_sale_customer_id")?,
                    after_sale_warehouse_id: row
                        .try_get::<Option<i64>, _>("after_sale_warehouse_id")
                        .map_err(map_sqlx_error)?
                        .map(WarehouseId::new),
                    after_sale_customer_salesperson_id: opt_identity(
                        "after_sale_customer_salesperson_id",
                    )?,
                    after_sale_salesperson_id: opt_identity("after_sale_salesperson_id")?,
                    after_sale_placed_at: row
                        .try_get("after_sale_placed_at")
                        .map_err(map_sqlx_error)?,
                    export_job_created_by: row
                        .try_get("export_job_created_by")
                        .map_err(map_sqlx_error)?,
                    export_job_id: row.try_get("export_job_id").map_err(map_sqlx_error)?,
                    export_job_no: row.try_get("export_job_no").map_err(map_sqlx_error)?,
                    created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
                    visit_id: row.try_get("visit_id").map_err(map_sqlx_error)?,
                    visit_ref_count: row.try_get("visit_ref_count").map_err(map_sqlx_error)?,
                    visit_salesperson_id: opt_identity("visit_salesperson_id")?,
                    visit_customer_salesperson_id: opt_identity("visit_customer_salesperson_id")?,
                    visit_checked_in_at: row
                        .try_get("visit_checked_in_at")
                        .map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }

    fn has_invoice_for_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM invoices WHERE order_id = $1)")
                    .bind(order_id.get())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn list_files_by_owner<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        owner_type: &'a str,
        owner_id: i64,
    ) -> BoxFuture<'a, Result<Vec<i64>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "SELECT id FROM files WHERE owner_type = $1 AND owner_id = $2 ORDER BY id",
            )
            .bind(owner_type)
            .bind(owner_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn claim_file_for_owner<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
        owner_type: &'a str,
        owner_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // M4-07 P2-3：与发票认领同口径——只认领私有且未被任何单据占用的文件，
            // 已被占用（owner_id 非空）或已被其它单据类型占位的一律 0 行。
            let affected = sqlx::query(
                "UPDATE files
                    SET owner_type = $2, owner_id = $3
                  WHERE id = $1
                    AND visibility = 'private'
                    AND owner_id IS NULL
                    AND (owner_type IS NULL OR owner_type = $2)",
            )
            .bind(file_id)
            .bind(owner_type)
            .bind(owner_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected == 1)
        })
    }

    fn upload_usage<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        created_by: i64,
        since: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(i64, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row: (i64, i64) = sqlx::query_as(
                "SELECT count(*)::bigint, COALESCE(sum(size_bytes), 0)::bigint
                   FROM files
                  WHERE created_by = $1 AND created_at >= $2",
            )
            .bind(created_by)
            .bind(since)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(row)
        })
    }

    fn lock_upload_quota<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        created_by: i64,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 事务级咨询锁：命名空间 0x6232_6200（上传配额），键 = 上传人 id；
            // 事务结束自动释放，与停用身份锁（0x6232_6200_0000_0001）不冲突。
            sqlx::query(
                "SELECT pg_advisory_xact_lock(1663002624, (($1::bigint) % 2147483647)::integer)",
            )
            .bind(created_by)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn storage_key_exists<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        storage_key: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM files WHERE storage_key = $1)")
                    .bind(storage_key)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(exists)
        })
    }

    fn insert_public_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        storage_key: &'a str,
        mime: &'a str,
        size_bytes: i64,
        sha256: &'a str,
        created_by: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query_scalar(
                "INSERT INTO files
                   (storage_key, visibility, mime, size_bytes, sha256, created_by)
                 VALUES ($1, 'public', $2, $3, $4, $5)
                 RETURNING id",
            )
            .bind(storage_key)
            .bind(mime)
            .bind(size_bytes)
            .bind(sha256)
            .bind(created_by)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)
        })
    }

    fn delete_public_file<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let deleted = sqlx::query(
                "DELETE FROM files
                  WHERE id = $1 AND visibility = 'public'
                    AND owner_type IS NULL AND owner_id IS NULL",
            )
            .bind(file_id)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if err
                    .as_database_error()
                    .and_then(|db| db.code())
                    .is_some_and(|code| code == "23503")
                {
                    AppError::Validation(vec![FieldError::new(
                        "material_id",
                        "素材仍被业务单据引用，不能删除",
                    )])
                } else {
                    map_sqlx_error(err)
                }
            })?;
            Ok(deleted.rows_affected() == 1)
        })
    }
}
