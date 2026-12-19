//! 配送员档案仓库（PostgreSQL，M3-05 可用性 + M3-11 档案 CRUD）。
//!
//! - `couriers` 的写入主权在本仓库：新建档案、启停状态；派单/抢单只读可用性；
//! - `users`/`identities` 的写入归 `identity` 模块（`PgSessions::ensure_courier_identity`），
//!   本仓库只读 `identities` 做绑定/可用性/身份状态投影，不写该表（R2）；
//! - 停用前在途任务校验在用例层完成，本层只提供 `FOR UPDATE` 锁读与在途计数；
//! - `identity_id` 唯一冲突翻译为 422（`field=identity_id`），不泄露约束名；
//! - 本层不取号、不开事务。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FieldError, IdentityId, TransactionHandle};
use sqlx::Row;

use b2b_modules::{CourierAdminView, CourierIdentityBinding, CourierRecord, CourierRepository};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 配送员仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCouriers;

impl CourierRepository for PgCouriers {
    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{COURIER_SELECT} WHERE c.identity_id = $1"))
                .bind(identity_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| courier_record(&row)).transpose()
        })
    }

    fn find_available<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{COURIER_SELECT}
                 WHERE c.id = $1 AND c.status = 'active' AND i.status = 'active'"
            ))
            .bind(courier_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| courier_record(&row)).transpose()
        })
    }

    fn lock_available<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3）：订单 → 任务 → couriers → identities。
            // `FOR SHARE OF c, i` 与停用事务的 UPDATE 互斥，校验后到提交前状态稳定。
            let row = sqlx::query(&format!(
                "{COURIER_SELECT}
                 WHERE c.id = $1 AND c.status = 'active' AND i.status = 'active'
                 FOR SHARE OF c, i"
            ))
            .bind(courier_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| courier_record(&row)).transpose()
        })
    }

    fn list_couriers<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        status: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<CourierAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!(
                "{COURIER_ADMIN_SELECT}
                 WHERE ($1::text IS NULL OR c.status = $1)
                 ORDER BY c.id"
            ))
            .bind(status)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(courier_admin_view).collect()
        })
    }

    fn find_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{COURIER_ADMIN_SELECT} WHERE c.id = $1"))
                .bind(courier_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| courier_admin_view(&row)).transpose()
        })
    }

    fn lock_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3）：停用/启用 = couriers（FOR UPDATE）→ 读在途任务计数
            // （只读不加锁）→ 条件更新；与派单/转单的 `FOR SHARE OF c, i` 互斥，
            // 但本事务不再申请订单/任务锁，不构成环。
            let locked: Option<i32> =
                sqlx::query_scalar("SELECT 1 FROM couriers WHERE id = $1 FOR UPDATE")
                    .bind(courier_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{COURIER_ADMIN_SELECT} WHERE c.id = $1"))
                .bind(courier_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(courier_admin_view(&row)?))
        })
    }

    fn find_identity_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: i64,
    ) -> BoxFuture<'a, Result<Option<CourierIdentityBinding>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            fetch_identity_binding(tx, identity_id).await
        })
    }

    fn find_courier_by_phone<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<Option<CourierAdminView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{COURIER_ADMIN_SELECT} WHERE c.phone = $1 ORDER BY c.id LIMIT 1"
            ))
            .bind(phone)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| courier_admin_view(&row)).transpose()
        })
    }

    fn create_courier<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        name: &'a str,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<CourierAdminView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
                "INSERT INTO couriers (identity_id, name, phone)
                 VALUES ($1, $2, $3)
                 RETURNING id",
            )
            .bind(identity_id.get())
            .bind(name)
            .bind(phone)
            .fetch_one(&mut **tx)
            .await;
            let courier_id = match inserted {
                Ok(id) => id,
                Err(err) if is_unique_violation(&err) => {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "identity_id",
                        "该身份已绑定配送员档案",
                    )]));
                }
                Err(err) => return Err(map_sqlx_error(err)),
            };
            Ok(CourierAdminView {
                courier_id,
                name: name.to_owned(),
                phone: phone.to_owned(),
                identity_id,
                status: "active".to_owned(),
                identity_status: "active".to_owned(),
                active_task_count: 0,
            })
        })
    }

    fn count_active_tasks<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint
                   FROM delivery_tasks
                  WHERE courier_id = $1
                    AND status IN ('pending_delivery', 'delivering')",
            )
            .bind(courier_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(count)
        })
    }

    fn set_courier_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        courier_id: i64,
        from_status: &'a str,
        to_status: &'a str,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected =
                sqlx::query("UPDATE couriers SET status = $3 WHERE id = $1 AND status = $2")
                    .bind(courier_id)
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

async fn fetch_identity_binding(
    conn: &mut sqlx::PgConnection,
    identity_id: i64,
) -> Result<Option<CourierIdentityBinding>, AppError> {
    let row = sqlx::query(
        "SELECT i.id, i.kind, i.status, c.id AS courier_id
           FROM identities i
           LEFT JOIN couriers c ON c.identity_id = i.id
          WHERE i.id = $1",
    )
    .bind(identity_id)
    .fetch_optional(conn)
    .await
    .map_err(map_sqlx_error)?;
    row.map(|row| {
        Ok(CourierIdentityBinding {
            identity_id: IdentityId::new(row.try_get("id").map_err(map_sqlx_error)?),
            kind: row.try_get("kind").map_err(map_sqlx_error)?,
            status: row.try_get("status").map_err(map_sqlx_error)?,
            courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
        })
    })
    .transpose()
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}

/// 配送员可用性投影（名字/电话/两种状态）。
const COURIER_SELECT: &str = r#"
SELECT c.id, c.identity_id, c.name, c.phone, c.status, i.status AS identity_status
  FROM couriers c
  JOIN identities i ON i.id = c.identity_id
"#;

/// 档案投影（含绑定身份状态与在途任务数：`pending_delivery` / `delivering`）。
const COURIER_ADMIN_SELECT: &str = r#"
SELECT c.id AS courier_id, c.name, c.phone, c.identity_id, c.status,
       i.status AS identity_status,
       (SELECT count(*)::bigint
          FROM delivery_tasks t
         WHERE t.courier_id = c.id
           AND t.status IN ('pending_delivery', 'delivering')) AS active_task_count
  FROM couriers c
  JOIN identities i ON i.id = c.identity_id
"#;

fn courier_record(row: &sqlx::postgres::PgRow) -> Result<CourierRecord, AppError> {
    Ok(CourierRecord {
        courier_id: row.try_get("id").map_err(map_sqlx_error)?,
        identity_id: IdentityId::new(row.try_get("identity_id").map_err(map_sqlx_error)?),
        name: row.try_get("name").map_err(map_sqlx_error)?,
        phone: row.try_get("phone").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        identity_status: row.try_get("identity_status").map_err(map_sqlx_error)?,
    })
}

fn courier_admin_view(row: &sqlx::postgres::PgRow) -> Result<CourierAdminView, AppError> {
    Ok(CourierAdminView {
        courier_id: row.try_get("courier_id").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        phone: row.try_get("phone").map_err(map_sqlx_error)?,
        identity_id: IdentityId::new(row.try_get("identity_id").map_err(map_sqlx_error)?),
        status: row.try_get("status").map_err(map_sqlx_error)?,
        identity_status: row.try_get("identity_status").map_err(map_sqlx_error)?,
        active_task_count: row.try_get("active_task_count").map_err(map_sqlx_error)?,
    })
}
