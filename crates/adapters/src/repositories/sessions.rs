//! 会话仓库（PostgreSQL）。
//!
//! 实现 ADR-003 的两段式校验：登录时把 `principal_auth_version.auth_version` 快照进
//! `sessions.auth_version`，之后每个请求回表读一行业务版本并与快照比对。
//! 停用身份（`identities.status = 'disabled'`）与权限变更（bump 版本）都会让旧会话失效，
//! 无需逐条撤销会话。
//!
//! SQL 只出现在本层（AGENTS.md R1/R2）；端口形状见 `b2b_modules::identity`。

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, FieldError, IdentityId, SessionId, TransactionHandle, UserId};
use chrono::{DateTime, Utc};
use sqlx::{FromRow, Row};

use b2b_modules::{
    CustomerScope, DataScope, IdentityKind, IdentityStatus, NewSession, PermissionGroupSummary,
    PermissionGroupView, PhoneIdentityRecord, SalespersonScope, SessionRepository, SessionSnapshot,
    SessionView, StaffDataScope, StaffLogin, WechatUserBinding,
};

/// 权限组摘要投影（S4 只读组列表/详情，含成员数）。
const GROUP_SUMMARY_SELECT: &str = r#"
SELECT pg.id, pg.name, pg.permissions, pg.warehouse_ids, pg.all_warehouses,
       pg.salesperson_scope, pg.customer_scope, pg.months_limit, pg.can_view_cost,
       pg.created_at,
       (SELECT count(*) FROM staff_credentials sc WHERE sc.group_id = pg.id)::bigint AS member_count
  FROM permission_groups pg
"#;

fn group_summary_record(row: &sqlx::postgres::PgRow) -> Result<PermissionGroupSummary, AppError> {
    let salesperson_scope: String = row.try_get("salesperson_scope").map_err(map_sqlx_error)?;
    let customer_scope: String = row.try_get("customer_scope").map_err(map_sqlx_error)?;
    Ok(PermissionGroupSummary {
        group_id: row.try_get("id").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        permissions: row.try_get("permissions").map_err(map_sqlx_error)?,
        data: DataScope {
            warehouse_ids: row.try_get("warehouse_ids").map_err(map_sqlx_error)?,
            all_warehouses: row.try_get("all_warehouses").map_err(map_sqlx_error)?,
            salesperson_scope: SalespersonScope::from_literal(&salesperson_scope).ok_or_else(
                || bad_literal("permission_groups.salesperson_scope", &salesperson_scope),
            )?,
            customer_scope: CustomerScope::from_literal(&customer_scope)
                .ok_or_else(|| bad_literal("permission_groups.customer_scope", &customer_scope))?,
            months_limit: row.try_get("months_limit").map_err(map_sqlx_error)?,
        },
        can_view_cost: row.try_get("can_view_cost").map_err(map_sqlx_error)?,
        member_count: row.try_get("member_count").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

/// 权限组行（9 列），供 `load_permission_group` / `group_by_id` 共用。
type PermissionGroupRow = (
    i64,
    String,
    Vec<String>,
    Vec<i64>,
    bool,
    String,
    String,
    Option<i32>,
    bool,
);

use crate::pg::{downcast_tx, map_sqlx_error};

/// 「最后管理员」判定用的 advisory lock 键（评审 M5 并发窗口）。
///
/// 两名管理员并发互停时，只有先拿到该锁的事务能完成「统计剩余管理员 → 停用」；
/// 后到的事务等前者提交后重新统计，看到 0 就返回 409 `LAST_ADMIN`。
/// 锁序：本锁在身份行写入之前获取，不与其他行锁交叉（AGENTS.md R3）。
const ADMIN_GUARD_LOCK_KEY: i64 = 0x6232_6200_0000_0001;

/// 会话仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgSessions;

#[derive(Debug, FromRow)]
struct SessionRow {
    session_id: i64,
    user_id: i64,
    identity_id: i64,
    kind: String,
    code: String,
    snapshot_version: i64,
    current_version: i64,
    expires_at: DateTime<Utc>,
    status: String,
    group_id: Option<i64>,
    group_name: Option<String>,
    permissions: Option<Vec<String>>,
    warehouse_ids: Option<Vec<i64>>,
    all_warehouses: Option<bool>,
    salesperson_scope: Option<String>,
    customer_scope: Option<String>,
    months_limit: Option<i32>,
    can_view_cost: Option<bool>,
}

fn bad_literal(kind: &str, raw: &str) -> AppError {
    AppError::Internal(format!("库内 {kind} 取值非法：{raw}"))
}

impl SessionRepository for PgSessions {
    fn load_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token_hash: &'a [u8],
    ) -> BoxFuture<'a, Result<Option<SessionView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query_as::<_, SessionRow>(
                r#"
                SELECT s.id               AS session_id,
                       s.user_id          AS user_id,
                       i.id               AS identity_id,
                       i.kind             AS kind,
                       COALESCE(i.code, '') AS code,
                       s.auth_version     AS snapshot_version,
                       COALESCE(v.auth_version, s.auth_version) AS current_version,
                       s.expires_at       AS expires_at,
                       i.status           AS status,
                       pg.id              AS group_id,
                       pg.name            AS group_name,
                       pg.permissions     AS permissions,
                       pg.warehouse_ids   AS warehouse_ids,
                       pg.all_warehouses  AS all_warehouses,
                       pg.salesperson_scope AS salesperson_scope,
                       pg.customer_scope  AS customer_scope,
                       pg.months_limit    AS months_limit,
                       pg.can_view_cost   AS can_view_cost
                  FROM sessions s
                  JOIN identities i ON i.id = s.active_identity_id
                  LEFT JOIN principal_auth_version v ON v.identity_id = i.id
                  LEFT JOIN staff_credentials sc ON sc.identity_id = i.id
                  LEFT JOIN permission_groups pg ON pg.id = sc.group_id
                 WHERE s.token_hash = $1
                   AND s.revoked_at IS NULL
                   AND s.expires_at > now()
                "#,
            )
            .bind(token_hash)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some(row) = row else {
                return Ok(None);
            };

            let kind = IdentityKind::from_literal(&row.kind)
                .ok_or_else(|| bad_literal("identities.kind", &row.kind))?;
            let status = IdentityStatus::from_literal(&row.status)
                .ok_or_else(|| bad_literal("identities.status", &row.status))?;

            let group = match row.group_id {
                Some(group_id) => {
                    let salesperson_scope = row
                        .salesperson_scope
                        .as_deref()
                        .and_then(SalespersonScope::from_literal)
                        .ok_or_else(|| {
                            bad_literal(
                                "permission_groups.salesperson_scope",
                                row.salesperson_scope.as_deref().unwrap_or(""),
                            )
                        })?;
                    let customer_scope = row
                        .customer_scope
                        .as_deref()
                        .and_then(CustomerScope::from_literal)
                        .ok_or_else(|| {
                            bad_literal(
                                "permission_groups.customer_scope",
                                row.customer_scope.as_deref().unwrap_or(""),
                            )
                        })?;
                    PermissionGroupView {
                        group_id: Some(group_id),
                        name: row.group_name.unwrap_or_default(),
                        permissions: row.permissions.unwrap_or_default(),
                        data: DataScope {
                            warehouse_ids: row.warehouse_ids.unwrap_or_default(),
                            all_warehouses: row.all_warehouses.unwrap_or(false),
                            salesperson_scope,
                            customer_scope,
                            months_limit: row.months_limit,
                        },
                        can_view_cost: row.can_view_cost.unwrap_or(false),
                    }
                }
                None => PermissionGroupView::without_group(),
            };

            Ok(Some(SessionView {
                session: SessionSnapshot {
                    session_id: SessionId::new(row.session_id),
                    user_id: UserId::new(row.user_id),
                    identity_id: IdentityId::new(row.identity_id),
                    identity_kind: kind,
                    identity_code: row.code,
                    auth_version: row.snapshot_version,
                    expires_at: row.expires_at,
                },
                identity_status: status,
                current_auth_version: row.current_version,
                group,
            }))
        })
    }

    fn load_staff_data_scope<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        user_id: UserId,
    ) -> BoxFuture<'a, Result<Option<StaffDataScope>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT i.id AS identity_id,
                       pg.warehouse_ids, pg.all_warehouses, pg.salesperson_scope,
                       pg.customer_scope, pg.months_limit
                  FROM staff_credentials sc
                  JOIN identities i ON i.id = sc.identity_id
                  JOIN permission_groups pg ON pg.id = sc.group_id
                 WHERE i.user_id = $1 AND i.kind = 'staff'
                 ORDER BY i.id DESC
                 LIMIT 1
                "#,
            )
            .bind(user_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let salesperson_scope: String =
                row.try_get("salesperson_scope").map_err(map_sqlx_error)?;
            let customer_scope: String = row.try_get("customer_scope").map_err(map_sqlx_error)?;
            let data = DataScope {
                warehouse_ids: row.try_get("warehouse_ids").map_err(map_sqlx_error)?,
                all_warehouses: row.try_get("all_warehouses").map_err(map_sqlx_error)?,
                salesperson_scope: SalespersonScope::from_literal(&salesperson_scope).ok_or_else(
                    || bad_literal("permission_groups.salesperson_scope", &salesperson_scope),
                )?,
                customer_scope: CustomerScope::from_literal(&customer_scope).ok_or_else(|| {
                    bad_literal("permission_groups.customer_scope", &customer_scope)
                })?,
                months_limit: row.try_get("months_limit").map_err(map_sqlx_error)?,
            };
            Ok(Some(StaffDataScope {
                identity_id: IdentityId::new(row.try_get("identity_id").map_err(map_sqlx_error)?),
                data,
            }))
        })
    }

    fn auth_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let version: Option<i64> = sqlx::query_scalar(
                "SELECT auth_version FROM principal_auth_version WHERE identity_id = $1",
            )
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 未建行说明身份从未授权变更过；按初始版本 1 处理，避免把「没有记录」当成失效。
            Ok(version.unwrap_or(1))
        })
    }

    fn bump_auth_version<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let version: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO principal_auth_version (identity_id, auth_version) VALUES ($1, 2)
                ON CONFLICT (identity_id) DO UPDATE
                   SET auth_version = principal_auth_version.auth_version + 1,
                       updated_at  = now()
                RETURNING auth_version
                "#,
            )
            .bind(identity_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(version)
        })
    }

    fn find_staff_login<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        login_name: &'a str,
    ) -> BoxFuture<'a, Result<Option<StaffLogin>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row: Option<(i64, i64, String, String, String, Option<i64>)> = sqlx::query_as(
                r#"
                SELECT i.id, i.user_id, COALESCE(i.code, ''), i.status, sc.password_hash, sc.group_id
                  FROM staff_credentials sc
                  JOIN identities i ON i.id = sc.identity_id
                 WHERE sc.login_name = $1
                "#,
            )
            .bind(login_name)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some((identity_id, user_id, code, status, password_hash, group_id)) = row else {
                return Ok(None);
            };
            let status = IdentityStatus::from_literal(&status)
                .ok_or_else(|| bad_literal("identities.status", &status))?;

            Ok(Some(StaffLogin {
                identity_id: IdentityId::new(identity_id),
                user_id: UserId::new(user_id),
                identity_code: code,
                password_hash,
                identity_status: status,
                group_id,
            }))
        })
    }

    fn find_staff_password_hash<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<String>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let hash: Option<String> = sqlx::query_scalar(
                "SELECT password_hash FROM staff_credentials WHERE identity_id = $1",
            )
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(hash)
        })
    }

    fn create_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        session: NewSession<'a>,
    ) -> BoxFuture<'a, Result<SessionId, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO sessions
                  (user_id, token_hash, channel, active_identity_id, auth_version, expires_at)
                VALUES ($1, $2, $3, $4, $5, $6)
                RETURNING id
                "#,
            )
            .bind(session.user_id.get())
            .bind(session.token_hash)
            .bind(session.channel.as_str())
            .bind(session.identity_id.get())
            .bind(session.auth_version)
            .bind(session.expires_at)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(SessionId::new(id))
        })
    }

    fn revoke_session<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        session_id: SessionId,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                "UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
            )
            .bind(session_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(affected > 0)
        })
    }

    fn set_identity_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        status: IdentityStatus,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected =
                sqlx::query("UPDATE identities SET status = $2 WHERE id = $1 AND status <> $2")
                    .bind(identity_id.get())
                    .bind(status.as_str())
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?
                    .rows_affected();
            Ok(affected)
        })
    }

    fn identity_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<IdentityStatus>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let raw: Option<String> =
                sqlx::query_scalar("SELECT status FROM identities WHERE id = $1")
                    .bind(identity_id.get())
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

            let Some(raw) = raw else {
                return Ok(None);
            };
            IdentityStatus::from_literal(&raw)
                .map(Some)
                .ok_or_else(|| bad_literal("identities.status", &raw))
        })
    }

    fn user_id_of_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<UserId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let user_id: Option<i64> =
                sqlx::query_scalar("SELECT user_id FROM identities WHERE id = $1")
                    .bind(identity_id.get())
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(user_id.map(UserId::new))
        })
    }

    fn active_permission_holder_count<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        permission: &'a str,
        exclude: IdentityId,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 先串行化「统计 + 停用」：事务级 advisory lock 到提交才释放（评审 M5）。
            // `count(*)` 不能直接挂 `FOR UPDATE`，故用 advisory lock 关闭并发窗口。
            sqlx::query("SELECT pg_advisory_xact_lock($1)")
                .bind(ADMIN_GUARD_LOCK_KEY)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let count: i64 = sqlx::query_scalar(
                r#"
                SELECT count(*)
                  FROM identities i
                  JOIN staff_credentials sc ON sc.identity_id = i.id
                  JOIN permission_groups pg ON pg.id = sc.group_id
                 WHERE i.status = 'active'
                   AND $1 = ANY (pg.permissions)
                   AND i.id <> $2
                "#,
            )
            .bind(permission)
            .bind(exclude.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(count)
        })
    }

    fn touch_last_login<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "UPDATE staff_credentials SET last_login_at = now() WHERE identity_id = $1",
            )
            .bind(identity_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn load_permission_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row: Option<PermissionGroupRow> = sqlx::query_as(
                r#"
                SELECT pg.id, pg.name, pg.permissions, pg.warehouse_ids, pg.all_warehouses,
                       pg.salesperson_scope, pg.customer_scope, pg.months_limit, pg.can_view_cost
                  FROM staff_credentials sc
                  JOIN permission_groups pg ON pg.id = sc.group_id
                 WHERE sc.identity_id = $1
                "#,
            )
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some((
                group_id,
                name,
                permissions,
                warehouse_ids,
                all_warehouses,
                salesperson_scope,
                customer_scope,
                months_limit,
                can_view_cost,
            )) = row
            else {
                return Ok(None);
            };

            let salesperson_scope =
                SalespersonScope::from_literal(&salesperson_scope).ok_or_else(|| {
                    bad_literal("permission_groups.salesperson_scope", &salesperson_scope)
                })?;
            let customer_scope = CustomerScope::from_literal(&customer_scope)
                .ok_or_else(|| bad_literal("permission_groups.customer_scope", &customer_scope))?;

            Ok(Some(PermissionGroupView {
                group_id: Some(group_id),
                name,
                permissions,
                data: DataScope {
                    warehouse_ids,
                    all_warehouses,
                    salesperson_scope,
                    customer_scope,
                    months_limit,
                },
                can_view_cost,
            }))
        })
    }

    fn group_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row: Option<PermissionGroupRow> = sqlx::query_as(
                r#"
                SELECT id, name, permissions, warehouse_ids, all_warehouses,
                       salesperson_scope, customer_scope, months_limit, can_view_cost
                  FROM permission_groups
                 WHERE id = $1
                "#,
            )
            .bind(group_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let Some((
                group_id,
                name,
                permissions,
                warehouse_ids,
                all_warehouses,
                salesperson_scope,
                customer_scope,
                months_limit,
                can_view_cost,
            )) = row
            else {
                return Ok(None);
            };

            let salesperson_scope =
                SalespersonScope::from_literal(&salesperson_scope).ok_or_else(|| {
                    bad_literal("permission_groups.salesperson_scope", &salesperson_scope)
                })?;
            let customer_scope = CustomerScope::from_literal(&customer_scope)
                .ok_or_else(|| bad_literal("permission_groups.customer_scope", &customer_scope))?;

            Ok(Some(PermissionGroupView {
                group_id: Some(group_id),
                name,
                permissions,
                data: DataScope {
                    warehouse_ids,
                    all_warehouses,
                    salesperson_scope,
                    customer_scope,
                    months_limit,
                },
                can_view_cost,
            }))
        })
    }

    fn list_permission_groups<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<PermissionGroupSummary>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(&format!("{GROUP_SUMMARY_SELECT} ORDER BY pg.id"))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter()
                .map(group_summary_record)
                .collect::<Result<Vec<_>, AppError>>()
        })
    }

    fn permission_group_summary<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<PermissionGroupSummary>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{GROUP_SUMMARY_SELECT} WHERE pg.id = $1"))
                .bind(group_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.map(|row| group_summary_record(&row)).transpose()
        })
    }

    fn replace_group_permissions<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
        permissions: &'a [String],
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected =
                sqlx::query("UPDATE permission_groups SET permissions = $2 WHERE id = $1")
                    .bind(group_id)
                    .bind(permissions)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?
                    .rows_affected();
            Ok(affected)
        })
    }

    fn identities_in_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Vec<IdentityId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT identity_id FROM staff_credentials WHERE group_id = $1 ORDER BY identity_id",
            )
            .bind(group_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(ids.into_iter().map(IdentityId::new).collect())
        })
    }

    fn group_has_non_staff_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let has_non_staff: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1
                       FROM staff_credentials sc
                       JOIN identities i ON i.id = sc.identity_id
                      WHERE sc.group_id = $1 AND i.kind <> 'staff'
                 )",
            )
            .bind(group_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(has_non_staff)
        })
    }

    fn find_identities_by_phone<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<Vec<PhoneIdentityRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT u.id AS user_id, i.id AS identity_id, i.kind, i.status
                   FROM users u
                   JOIN identities i ON i.user_id = u.id
                  WHERE u.phone = $1
                  ORDER BY i.id",
            )
            .bind(phone)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(PhoneIdentityRecord {
                        user_id: UserId::new(
                            sqlx::Row::try_get(row, "user_id").map_err(map_sqlx_error)?,
                        ),
                        identity_id: IdentityId::new(
                            sqlx::Row::try_get(row, "identity_id").map_err(map_sqlx_error)?,
                        ),
                        kind: sqlx::Row::try_get(row, "kind").map_err(map_sqlx_error)?,
                        status: sqlx::Row::try_get(row, "status").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn ensure_customer_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 手机号是账号维度唯一键（C01）：先按手机号复用账号，再按 (user, kind) 复用身份。
            let user_row = sqlx::query(
                r#"
                SELECT id FROM users WHERE phone = $1
                "#,
            )
            .bind(phone)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let user_id: i64 = match user_row {
                Some(row) => sqlx::Row::try_get(&row, "id").map_err(map_sqlx_error)?,
                None => {
                    let row = sqlx::query(
                        r#"
                        INSERT INTO users (openid, phone) VALUES ($1, $2) RETURNING id
                        "#,
                    )
                    .bind(format!("import:{phone}"))
                    .bind(phone)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    sqlx::Row::try_get(&row, "id").map_err(map_sqlx_error)?
                }
            };

            // 角色守卫（与 `ensure_courier_identity` 对称）：命中既有用户时检查其全部身份。
            // - 已有任何非 `customer` 身份 → 422，禁止静默给配送员/员工/业务员补建客户身份；
            // - 仅有 `customer` 身份 → 复用（停用则 403 `IDENTITY_DISABLED`）；
            // - 无任何身份 → 新建 `customer` 身份。
            let rows = sqlx::query(
                "SELECT id, kind, status FROM identities WHERE user_id = $1 ORDER BY id",
            )
            .bind(user_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut customer_identity: Option<(i64, String)> = None;
            for row in &rows {
                let kind: String = sqlx::Row::try_get(row, "kind").map_err(map_sqlx_error)?;
                if kind != "customer" {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "phone",
                        "该手机号已关联其他身份，不能创建或登录客户身份",
                    )]));
                }
                let id: i64 = sqlx::Row::try_get(row, "id").map_err(map_sqlx_error)?;
                let status: String = sqlx::Row::try_get(row, "status").map_err(map_sqlx_error)?;
                customer_identity = Some((id, status));
            }
            if let Some((identity_id, status)) = customer_identity {
                if status != "active" {
                    return Err(AppError::IdentityDisabled);
                }
                return Ok((UserId::new(user_id), IdentityId::new(identity_id), false));
            }

            let row = sqlx::query(
                r#"
                INSERT INTO identities (user_id, kind) VALUES ($1, 'customer') RETURNING id
                "#,
            )
            .bind(user_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let identity_id: i64 = sqlx::Row::try_get(&row, "id").map_err(map_sqlx_error)?;
            // 客户编号：KH + 6 位档案号（C22），落库后回填。
            sqlx::query("UPDATE identities SET code = $2 WHERE id = $1")
                .bind(identity_id)
                .bind(format!("KH{identity_id:06}"))
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            Ok((UserId::new(user_id), IdentityId::new(identity_id), true))
        })
    }

    fn ensure_courier_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 手机号是账号维度唯一键（C01）：按手机号复用或新建账号。
            // `ON CONFLICT (phone)` 复用既有账号行并返回 id，并发同手机号不会撞唯一键。
            let user_id: i64 = sqlx::query_scalar(
                "INSERT INTO users (openid, phone)
                 VALUES ('courier:' || gen_random_uuid()::text, $1)
                 ON CONFLICT (phone) DO UPDATE SET phone = EXCLUDED.phone
                 RETURNING id",
            )
            .bind(phone)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 角色授予守卫：命中既有用户时检查其全部身份。
            // - 已有任何非 `courier` 身份 → 422，要求改用显式 `identity_id`（避免把客户/员工账号静默扩成配送员）；
            // - 仅有 `courier` 身份 → 复用（停用则 422，需先启用身份）；
            // - 无任何身份 → 新建 `courier` 身份。
            let rows = sqlx::query(
                "SELECT id, kind, status FROM identities WHERE user_id = $1 ORDER BY id",
            )
            .bind(user_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut courier_identity: Option<(i64, String)> = None;
            for row in &rows {
                let kind: String = sqlx::Row::try_get(row, "kind").map_err(map_sqlx_error)?;
                if kind != "courier" {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "phone",
                        "该手机号已关联其他身份，请改用 identity_id 显式绑定配送员身份",
                    )]));
                }
                let id: i64 = sqlx::Row::try_get(row, "id").map_err(map_sqlx_error)?;
                let status: String = sqlx::Row::try_get(row, "status").map_err(map_sqlx_error)?;
                courier_identity = Some((id, status));
            }
            if let Some((identity_id, status)) = courier_identity {
                if status != "active" {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "identity_id",
                        "该配送员身份已停用，请先启用身份",
                    )]));
                }
                return Ok((UserId::new(user_id), IdentityId::new(identity_id), false));
            }

            // 并发下同账号补建 `courier` 身份由 `(user_id, kind)` 唯一约束收敛：
            // 输家 `ON CONFLICT DO NOTHING` 后回读既有身份，不抛 23505。
            let inserted: Option<i64> = sqlx::query_scalar(
                "INSERT INTO identities (user_id, kind)
                 VALUES ($1, 'courier')
                 ON CONFLICT (user_id, kind) DO NOTHING
                 RETURNING id",
            )
            .bind(user_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if let Some(identity_id) = inserted {
                return Ok((UserId::new(user_id), IdentityId::new(identity_id), true));
            }
            let identity_id: i64 = sqlx::query_scalar(
                "SELECT id FROM identities WHERE user_id = $1 AND kind = 'courier'",
            )
            .bind(user_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok((UserId::new(user_id), IdentityId::new(identity_id), false))
        })
    }

    fn ensure_salesperson_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<(UserId, IdentityId, bool), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 手机号是账号维度唯一键（C01）：按手机号复用或新建账号。
            let user_id: i64 = sqlx::query_scalar(
                "INSERT INTO users (openid, phone)
                 VALUES ('salesman:' || gen_random_uuid()::text, $1)
                 ON CONFLICT (phone) DO UPDATE SET phone = EXCLUDED.phone
                 RETURNING id",
            )
            .bind(phone)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 角色授予守卫：命中既有用户时检查其全部身份。
            // - 已有任何非 `salesperson` 身份 → 422，要求改用显式 `identity_id`（避免把客户/员工账号静默扩成业务员）；
            // - 仅有 `salesperson` 身份 → 复用（停用则 422，需先启用身份）；
            // - 无任何身份 → 新建 `salesperson` 身份。
            let rows = sqlx::query(
                "SELECT id, kind, status FROM identities WHERE user_id = $1 ORDER BY id",
            )
            .bind(user_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut salesperson_identity: Option<(i64, String)> = None;
            for row in &rows {
                let kind: String = sqlx::Row::try_get(row, "kind").map_err(map_sqlx_error)?;
                if kind != "salesperson" {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "phone",
                        "该手机号已关联其他身份，请改用 identity_id 显式绑定业务员身份",
                    )]));
                }
                let id: i64 = sqlx::Row::try_get(row, "id").map_err(map_sqlx_error)?;
                let status: String = sqlx::Row::try_get(row, "status").map_err(map_sqlx_error)?;
                salesperson_identity = Some((id, status));
            }
            if let Some((identity_id, status)) = salesperson_identity {
                if status != "active" {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "identity_id",
                        "该业务员身份已停用，请先启用身份",
                    )]));
                }
                return Ok((UserId::new(user_id), IdentityId::new(identity_id), false));
            }

            // 并发下同账号补建 `salesperson` 身份由 `(user_id, kind)` 唯一约束收敛：
            // 输家 `ON CONFLICT DO NOTHING` 后回读既有身份，不抛 23505。
            let inserted: Option<i64> = sqlx::query_scalar(
                "INSERT INTO identities (user_id, kind)
                 VALUES ($1, 'salesperson')
                 ON CONFLICT (user_id, kind) DO NOTHING
                 RETURNING id",
            )
            .bind(user_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if let Some(identity_id) = inserted {
                return Ok((UserId::new(user_id), IdentityId::new(identity_id), true));
            }
            let identity_id: i64 = sqlx::query_scalar(
                "SELECT id FROM identities WHERE user_id = $1 AND kind = 'salesperson'",
            )
            .bind(user_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok((UserId::new(user_id), IdentityId::new(identity_id), false))
        })
    }

    fn lock_wechat_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        scope_key: &'a str,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(scope_key)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn find_wechat_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        app_id: &'a str,
        openid: &'a str,
    ) -> BoxFuture<'a, Result<Option<WechatUserBinding>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT user_id, identity_id, unionid FROM wechat_user_bindings WHERE app_id = $1 AND openid = $2",
            )
            .bind(app_id)
            .bind(openid)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(WechatUserBinding {
                    user_id: UserId::new(row.try_get("user_id").map_err(map_sqlx_error)?),
                    identity_id: IdentityId::new(
                        row.try_get("identity_id").map_err(map_sqlx_error)?,
                    ),
                    unionid: row.try_get("unionid").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_wechat_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        app_id: &'a str,
        openid: &'a str,
        user_id: UserId,
        identity_id: IdentityId,
        unionid: Option<&'a str>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result = sqlx::query(
                r#"
                INSERT INTO wechat_user_bindings
                    (app_id, openid, user_id, identity_id, unionid, last_login_at, created_at)
                VALUES ($1, $2, $3, $4, $5, $6, $6)
                ON CONFLICT (app_id, openid) DO NOTHING
                "#,
            )
            .bind(app_id)
            .bind(openid)
            .bind(user_id.get())
            .bind(identity_id.get())
            .bind(unionid)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(result.rows_affected() == 1)
        })
    }

    fn touch_wechat_binding<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        app_id: &'a str,
        openid: &'a str,
        unionid: Option<&'a str>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // b2b_login 只有 (last_login_at, unionid) 两列 UPDATE 权限；归属列绝不更新。
            sqlx::query(
                "UPDATE wechat_user_bindings SET last_login_at = $3, unionid = COALESCE($4, unionid) WHERE app_id = $1 AND openid = $2",
            )
            .bind(app_id)
            .bind(openid)
            .bind(now)
            .bind(unionid)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn find_identity_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<PhoneIdentityRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT user_id, id AS identity_id, kind, status FROM identities WHERE id = $1",
            )
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok(PhoneIdentityRecord {
                    user_id: UserId::new(row.try_get("user_id").map_err(map_sqlx_error)?),
                    identity_id: IdentityId::new(
                        row.try_get("identity_id").map_err(map_sqlx_error)?,
                    ),
                    kind: row.try_get("kind").map_err(map_sqlx_error)?,
                    status: row.try_get("status").map_err(map_sqlx_error)?,
                })
            })
            .transpose()
        })
    }
}
