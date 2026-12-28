//! 客户仓库（PostgreSQL）：档案、审核、等级、归属、地址、支付方式、邀请、拜访、跟进。
//!
//! 所有查询带客户/身份维度条件，避免把其他账号的档案或价格带出来；
//! 归属转移与审核用**条件更新**（AGENTS.md R6），受影响行数为 0 时由门面转 409。

use b2b_core::ports::BoxFuture;
use b2b_core::{
    AppError, CustomerId, CustomerLevelId, FileId, IdentityId, TransactionHandle, UserId,
};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, QueryBuilder, Row};

use b2b_modules::{
    AddressInput, ApplicationSubmitOutcome, CustomerAddress, CustomerApplicationInput,
    CustomerFilter, CustomerLevel, CustomerLevelInput, CustomerProfile, CustomerProfileUpdate,
    CustomerRepository, CustomerStatus, FollowUpInput, FollowUpRecord, IdentityProfile,
    InviteAttributionCandidate, InviteResolution, OpeningBalanceInput, OwnershipChange,
    PaymentMethodSet, RecordScope, ReviewDecision, SalespersonInvite, TransferGuard, VisitInput,
    VisitRecord,
};

use super::invoices::FILE_REFERENCES_SQL;
use crate::pg::{downcast_tx, map_sqlx_error};

/// 客户仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCustomers;

const PROFILE_COLUMNS: &str = r#"
    c.id            AS customer_id,
    c.identity_id   AS identity_id,
    i.code          AS identity_code,
    c.level_id      AS level_id,
    l.name          AS level_name,
    l.discount_bps  AS discount_bps,
    c.company_name  AS company_name,
    c.store_short_name AS store_short_name,
    c.group_name    AS group_name,
    c.contact_name  AS contact_name,
    c.phone         AS phone,
    c.status        AS status,
    c.salesperson_id AS salesperson_id,
    c.cod_enabled   AS cod_enabled,
    c.online_pay_enabled AS online_pay_enabled,
    c.reject_reason AS reject_reason,
    c.first_approved_at AS first_approved_at,
    c.reviewed_by   AS reviewed_by,
    c.reviewed_at   AS reviewed_at,
    COALESCE(rsc.login_name, ri.code) AS reviewed_by_name,
    c.created_at    AS created_at
"#;

/// 审核人展示：users.id → 员工身份 → 登录名（无登录名退化为身份编号）。
const PROFILE_REVIEW_JOINS: &str = r#"
    LEFT JOIN identities ri ON ri.user_id = c.reviewed_by AND ri.kind = 'staff'
    LEFT JOIN staff_credentials rsc ON rsc.identity_id = ri.id
"#;

fn map_profile(row: &sqlx::postgres::PgRow) -> Result<CustomerProfile, AppError> {
    let status_raw: String = row.try_get("status").map_err(map_sqlx_error)?;
    let status = CustomerStatus::from_literal(&status_raw)
        .ok_or_else(|| AppError::Internal(format!("未知客户状态：{status_raw}")))?;
    Ok(CustomerProfile {
        customer_id: CustomerId::new(row.try_get("customer_id").map_err(map_sqlx_error)?),
        identity_id: IdentityId::new(row.try_get("identity_id").map_err(map_sqlx_error)?),
        identity_code: row
            .try_get::<Option<String>, _>("identity_code")
            .map_err(map_sqlx_error)?
            .unwrap_or_default(),
        level_id: row
            .try_get::<Option<i64>, _>("level_id")
            .map_err(map_sqlx_error)?
            .map(CustomerLevelId::new),
        level_name: row.try_get("level_name").map_err(map_sqlx_error)?,
        discount_bps: row
            .try_get::<Option<i32>, _>("discount_bps")
            .map_err(map_sqlx_error)?,
        company_name: row.try_get("company_name").map_err(map_sqlx_error)?,
        store_short_name: row.try_get("store_short_name").map_err(map_sqlx_error)?,
        group_name: row.try_get("group_name").map_err(map_sqlx_error)?,
        contact_name: row.try_get("contact_name").map_err(map_sqlx_error)?,
        phone: row.try_get("phone").map_err(map_sqlx_error)?,
        status,
        salesperson_id: row
            .try_get::<Option<i64>, _>("salesperson_id")
            .map_err(map_sqlx_error)?
            .map(IdentityId::new),
        payment: PaymentMethodSet::new(
            row.try_get("cod_enabled").map_err(map_sqlx_error)?,
            row.try_get("online_pay_enabled").map_err(map_sqlx_error)?,
        ),
        reject_reason: row.try_get("reject_reason").map_err(map_sqlx_error)?,
        first_approved_at: row
            .try_get::<Option<DateTime<Utc>>, _>("first_approved_at")
            .map_err(map_sqlx_error)?,
        reviewed_by: row
            .try_get::<Option<i64>, _>("reviewed_by")
            .map_err(map_sqlx_error)?
            .map(UserId::new),
        reviewed_by_name: row.try_get("reviewed_by_name").map_err(map_sqlx_error)?,
        reviewed_at: row
            .try_get::<Option<DateTime<Utc>>, _>("reviewed_at")
            .map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

async fn load_profile(
    tx: &mut sqlx::Transaction<'static, Postgres>,
    customer_id: CustomerId,
) -> Result<Option<CustomerProfile>, AppError> {
    let sql = format!(
        "SELECT {PROFILE_COLUMNS}
           FROM customers c
           JOIN identities i ON i.id = c.identity_id
           LEFT JOIN customer_levels l ON l.id = c.level_id
           {PROFILE_REVIEW_JOINS}
          WHERE c.id = $1"
    );
    let row = sqlx::query(&sql)
        .bind(customer_id.get())
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    row.as_ref().map(map_profile).transpose()
}

impl CustomerRepository for PgCustomers {
    fn find_by_identity<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!(
                "SELECT {PROFILE_COLUMNS}
                   FROM customers c
                   JOIN identities i ON i.id = c.identity_id
                   LEFT JOIN customer_levels l ON l.id = c.level_id
                   {PROFILE_REVIEW_JOINS}
                  WHERE c.identity_id = $1"
            );
            let row = sqlx::query(&sql)
                .bind(identity_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(map_profile).transpose()
        })
    }

    fn find_by_id<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_profile(tx, customer_id).await
        })
    }

    fn find_by_phone<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        phone: &'a str,
    ) -> BoxFuture<'a, Result<Option<CustomerProfile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = format!(
                "SELECT {PROFILE_COLUMNS}
                   FROM customers c
                   JOIN identities i ON i.id = c.identity_id
                   LEFT JOIN customer_levels l ON l.id = c.level_id
                   {PROFILE_REVIEW_JOINS}
                  WHERE c.phone = $1
                  ORDER BY c.id
                  LIMIT 1"
            );
            let row = sqlx::query(&sql)
                .bind(phone)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(map_profile).transpose()
        })
    }

    fn find_by_ids<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_ids: &'a [CustomerId],
    ) -> BoxFuture<'a, Result<Vec<CustomerProfile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if customer_ids.is_empty() {
                return Ok(Vec::new());
            }
            let ids: Vec<i64> = customer_ids.iter().map(|id| id.get()).collect();
            let sql = format!(
                "SELECT {PROFILE_COLUMNS}
                   FROM customers c
                   JOIN identities i ON i.id = c.identity_id
                   LEFT JOIN customer_levels l ON l.id = c.level_id
                   {PROFILE_REVIEW_JOINS}
                  WHERE c.id = ANY($1)
                  ORDER BY c.id"
            );
            let rows = sqlx::query(&sql)
                .bind(&ids)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            rows.iter().map(map_profile).collect()
        })
    }

    fn identity_profile<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
    ) -> BoxFuture<'a, Result<Option<IdentityProfile>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query("SELECT user_id, kind, status FROM identities WHERE id = $1")
                .bind(identity_id.get())
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref()
                .map(|row| {
                    Ok(IdentityProfile {
                        user_id: UserId::new(row.try_get("user_id").map_err(map_sqlx_error)?),
                        kind: row.try_get("kind").map_err(map_sqlx_error)?,
                        status: row.try_get("status").map_err(map_sqlx_error)?,
                    })
                })
                .transpose()
        })
    }

    fn submit_application<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        input: &'a CustomerApplicationInput,
    ) -> BoxFuture<'a, Result<ApplicationSubmitOutcome, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 提交前状态/归属：用于归因门禁（仅新建与驳回重提可写归属）与审计 from。
            let existing = sqlx::query(
                "SELECT status, salesperson_id FROM customers WHERE identity_id = $1 FOR UPDATE",
            )
            .bind(identity_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let (previous_status, previous_salesperson_id) = match existing {
                Some(row) => {
                    let status_raw: String = row.try_get("status").map_err(map_sqlx_error)?;
                    let status = CustomerStatus::from_literal(&status_raw)
                        .ok_or_else(|| AppError::Internal(format!("未知客户状态：{status_raw}")))?;
                    let owner = row
                        .try_get::<Option<i64>, _>("salesperson_id")
                        .map_err(map_sqlx_error)?
                        .map(IdentityId::new);
                    (Some(status), owner)
                }
                None => (None, None),
            };
            // 同一账号只有一份有效申请：identity_id 唯一；驳回后重新申请回到 pending，
            // 并清空上一次审核人/审核时间，避免重提后仍展示旧审核信息。
            let row = sqlx::query(
                r#"
                INSERT INTO customers
                  (identity_id, company_name, store_short_name, group_name, contact_name, phone, status)
                VALUES ($1, $2, $3, $4, $5, $6, 'pending')
                ON CONFLICT (identity_id) DO UPDATE SET
                  company_name = EXCLUDED.company_name,
                  store_short_name = EXCLUDED.store_short_name,
                  group_name = EXCLUDED.group_name,
                  contact_name = EXCLUDED.contact_name,
                  phone = EXCLUDED.phone,
                  status = CASE WHEN customers.status = 'rejected' THEN 'pending' ELSE customers.status END,
                  reject_reason = CASE WHEN customers.status = 'rejected' THEN NULL ELSE customers.reject_reason END,
                  reviewed_by = CASE WHEN customers.status = 'rejected' THEN NULL ELSE customers.reviewed_by END,
                  reviewed_at = CASE WHEN customers.status = 'rejected' THEN NULL ELSE customers.reviewed_at END,
                  version = customers.version + 1
                RETURNING id, status
                "#,
            )
            .bind(identity_id.get())
            .bind(input.company_name.trim())
            .bind(input.store_short_name.trim())
            .bind(input.group_name.trim())
            .bind(input.contact_name.trim())
            .bind(input.phone.trim())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let status_raw: String = row.try_get("status").map_err(map_sqlx_error)?;
            let status = CustomerStatus::from_literal(&status_raw)
                .ok_or_else(|| AppError::Internal(format!("未知客户状态：{status_raw}")))?;
            Ok(ApplicationSubmitOutcome {
                customer_id: CustomerId::new(row.try_get("id").map_err(map_sqlx_error)?),
                status,
                previous_status,
                previous_salesperson_id,
            })
        })
    }

    fn assign_owner_for_application<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        expected_owner: Option<IdentityId>,
        salesperson_id: IdentityId,
        reason: &'a str,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE customers
                   SET salesperson_id = $3,
                       version = version + 1
                 WHERE id = $1
                   AND salesperson_id IS NOT DISTINCT FROM $2
                   AND salesperson_id IS DISTINCT FROM $3
                "#,
            )
            .bind(customer_id.get())
            .bind(expected_owner.map(IdentityId::get))
            .bind(salesperson_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 0 {
                return Ok(false);
            }

            sqlx::query(
                r#"
                INSERT INTO customer_ownership_changes
                  (customer_id, from_salesperson_id, to_salesperson_id, reason, changed_by_user_id)
                VALUES ($1, $2, $3, $4, $5)
                "#,
            )
            .bind(customer_id.get())
            .bind(expected_owner.map(IdentityId::get))
            .bind(salesperson_id.get())
            .bind(reason.trim())
            .bind(actor_user_id.map(UserId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            Ok(true)
        })
    }

    fn find_active_invite_by_token<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Option<InviteAttributionCandidate>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT id, salesperson_identity_id
                  FROM salesperson_invites
                 WHERE token = $1
                   AND status = 'active'
                   AND (expires_at IS NULL OR expires_at > now())
                "#,
            )
            .bind(token)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            row.as_ref()
                .map(|row| {
                    Ok(InviteAttributionCandidate {
                        invite_id: row.try_get("id").map_err(map_sqlx_error)?,
                        salesperson_id: IdentityId::new(
                            row.try_get("salesperson_identity_id")
                                .map_err(map_sqlx_error)?,
                        ),
                    })
                })
                .transpose()
        })
    }

    fn record_invite_hit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        invite_id: i64,
        user_id: Option<UserId>,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            sqlx::query(
                "INSERT INTO salesperson_invite_hits (invite_id, user_id, customer_id) VALUES ($1, $2, $3)",
            )
            .bind(invite_id)
            .bind(user_id.map(UserId::get))
            .bind(customer_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn review<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        decision: &'a ReviewDecision,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let before = load_profile(tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;

            let updated = match decision {
                ReviewDecision::Approve {
                    level_id,
                    payment,
                    salesperson_id,
                } => sqlx::query(
                    r#"
                        UPDATE customers
                           SET status = 'approved',
                               level_id = $2,
                               cod_enabled = $3,
                               online_pay_enabled = $4,
                               salesperson_id = COALESCE($5, customers.salesperson_id),
                               approved_at = now(),
                               first_approved_at = COALESCE(first_approved_at, now()),
                               reviewed_by = $6,
                               reviewed_at = now(),
                               reject_reason = NULL,
                               version = version + 1
                         WHERE id = $1 AND status = 'pending'
                        "#,
                )
                .bind(customer_id.get())
                .bind(level_id.get())
                .bind(payment.cod)
                .bind(payment.online)
                .bind(salesperson_id.map(IdentityId::get))
                .bind(actor_user_id.map(UserId::get))
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected(),
                ReviewDecision::Reject { reason } => sqlx::query(
                    r#"
                        UPDATE customers
                           SET status = 'rejected',
                               reject_reason = $2,
                               reviewed_by = $3,
                               reviewed_at = now(),
                               version = version + 1
                         WHERE id = $1 AND status = 'pending'
                        "#,
                )
                .bind(customer_id.get())
                .bind(reason.trim())
                .bind(actor_user_id.map(UserId::get))
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .rows_affected(),
            };

            if updated == 0 {
                let current = load_profile(tx, customer_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                return Ok(Err(current.status));
            }

            // 审核通过时分配业务员 = 一次归属变更，必须留记录（U02）。
            if let ReviewDecision::Approve {
                salesperson_id: Some(to),
                ..
            } = decision
            {
                if before.salesperson_id != Some(*to) {
                    sqlx::query(
                        r#"
                        INSERT INTO customer_ownership_changes
                          (customer_id, from_salesperson_id, to_salesperson_id, reason, changed_by_user_id)
                        VALUES ($1, $2, $3, $4, $5)
                        "#,
                    )
                    .bind(customer_id.get())
                    .bind(before.salesperson_id.map(IdentityId::get))
                    .bind(to.get())
                    .bind("审核通过时分配业务员")
                    .bind(actor_user_id.map(UserId::get))
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                }
            }

            let profile = load_profile(tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(Ok(profile))
        })
    }

    fn list<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        filter: &'a CustomerFilter,
    ) -> BoxFuture<'a, Result<(Vec<CustomerProfile>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;

            let mut count: QueryBuilder<Postgres> =
                QueryBuilder::new("SELECT count(*) FROM customers c WHERE 1 = 1");
            push_filters(&mut count, filter);
            let total: i64 = count
                .build_query_scalar()
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

            let mut query: QueryBuilder<Postgres> = QueryBuilder::new(format!(
                "SELECT {PROFILE_COLUMNS}
                   FROM customers c
                   JOIN identities i ON i.id = c.identity_id
                   LEFT JOIN customer_levels l ON l.id = c.level_id
                   {PROFILE_REVIEW_JOINS}
                  WHERE 1 = 1"
            ));
            push_filters(&mut query, filter);
            query
                .push(" ORDER BY c.created_at DESC, c.id DESC LIMIT ")
                .push_bind(if filter.page_size <= 0 {
                    20
                } else {
                    filter.page_size
                })
                .push(" OFFSET ")
                .push_bind(
                    filter
                        .page
                        .max(1)
                        .saturating_sub(1)
                        .saturating_mul(filter.page_size.max(1)),
                );

            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let profiles = rows
                .iter()
                .map(map_profile)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((profiles, total))
        })
    }

    fn replace_payment_methods<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_ids: &'a [CustomerId],
        payment: PaymentMethodSet,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids: Vec<i64> = customer_ids
                .iter()
                .map(|id| id.get())
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            let affected = sqlx::query(
                r#"
                UPDATE customers
                   SET cod_enabled = $2,
                       online_pay_enabled = $3,
                       version = version + 1
                 WHERE id = ANY($1)
                   AND ($4::bigint IS NULL OR salesperson_id = $4)
                "#,
            )
            .bind(&ids)
            .bind(payment.cod)
            .bind(payment.online)
            .bind(scope_owner.map(IdentityId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected != ids.len() as u64 {
                return Err(AppError::NotFound);
            }
            Ok(affected)
        })
    }

    fn transfer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        guard: TransferGuard,
        to_salesperson_id: IdentityId,
        reason: &'a str,
        actor_user_id: Option<UserId>,
    ) -> BoxFuture<'a, Result<CustomerProfile, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let expected_owner = guard.expected_owner;
            let scope_owner = guard.scope_owner;
            let affected = sqlx::query(
                r#"
                UPDATE customers
                   SET salesperson_id = $3,
                       version = version + 1
                 WHERE id = $1
                   AND salesperson_id IS NOT DISTINCT FROM $2
                   AND salesperson_id IS DISTINCT FROM $3
                   AND ($4::bigint IS NULL OR salesperson_id = $4)
                "#,
            )
            .bind(customer_id.get())
            .bind(expected_owner.map(IdentityId::get))
            .bind(to_salesperson_id.get())
            .bind(scope_owner.map(IdentityId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();

            if affected == 0 {
                let current = load_profile(tx, customer_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                if scope_owner.is_some() && current.salesperson_id != scope_owner {
                    return Err(AppError::NotFound);
                }
                // 归属已被他人改动：按状态冲突返回，前端刷新后重试。
                return Err(AppError::StateConflict {
                    current_status: current.status.as_str().to_owned(),
                    allowed_actions: current
                        .status
                        .allowed_actions()
                        .iter()
                        .map(|action| (*action).to_owned())
                        .collect(),
                });
            }

            sqlx::query(
                r#"
                INSERT INTO customer_ownership_changes
                  (customer_id, from_salesperson_id, to_salesperson_id, reason, changed_by_user_id)
                VALUES ($1, $2, $3, $4, $5)
                "#,
            )
            .bind(customer_id.get())
            .bind(expected_owner.map(IdentityId::get))
            .bind(to_salesperson_id.get())
            .bind(reason.trim())
            .bind(actor_user_id.map(UserId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            load_profile(tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)
        })
    }

    fn ownership_changes<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<OwnershipChange>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT customer_id, from_salesperson_id, to_salesperson_id, reason, created_at
                  FROM customer_ownership_changes
                 WHERE customer_id = $1
                 ORDER BY created_at DESC, id DESC
                "#,
            )
            .bind(customer_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(OwnershipChange {
                        customer_id: CustomerId::new(
                            row.try_get("customer_id").map_err(map_sqlx_error)?,
                        ),
                        from_salesperson_id: row
                            .try_get::<Option<i64>, _>("from_salesperson_id")
                            .map_err(map_sqlx_error)?
                            .map(IdentityId::new),
                        to_salesperson_id: IdentityId::new(
                            row.try_get("to_salesperson_id").map_err(map_sqlx_error)?,
                        ),
                        reason: row.try_get("reason").map_err(map_sqlx_error)?,
                        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn levels<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        active_only: bool,
    ) -> BoxFuture<'a, Result<Vec<CustomerLevel>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT l.id, l.name, l.discount_bps, l.sort_no, l.status,
                       (SELECT count(*) FROM customers c
                         WHERE c.level_id = l.id AND c.status = 'approved') AS customer_count,
                       (SELECT count(*) FROM sku_level_prices p
                         WHERE p.level_id = l.id) AS level_price_count
                  FROM customer_levels l
                 WHERE (NOT $1::boolean OR l.status = 'active')
                 ORDER BY l.sort_no, l.id
                "#,
            )
            .bind(active_only)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter().map(map_level).collect()
        })
    }

    fn upsert_level<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        level_id: Option<CustomerLevelId>,
        input: &'a CustomerLevelInput,
    ) -> BoxFuture<'a, Result<CustomerLevel, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let status = if input.active { "active" } else { "disabled" };
            let level_id = match level_id {
                Some(id) => {
                    let affected = sqlx::query(
                        r#"
                        UPDATE customer_levels
                           SET name = $2, discount_bps = $3, sort_no = $4, status = $5
                         WHERE id = $1
                        "#,
                    )
                    .bind(id.get())
                    .bind(input.name.trim())
                    .bind(input.discount_bps)
                    .bind(input.sort_no)
                    .bind(status)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_level_conflict)?
                    .rows_affected();
                    if affected == 0 {
                        return Err(AppError::NotFound);
                    }
                    id
                }
                None => {
                    let id: i64 = sqlx::query_scalar(
                        r#"
                        INSERT INTO customer_levels (name, discount_bps, sort_no, status)
                        VALUES ($1, $2, $3, $4)
                        RETURNING id
                        "#,
                    )
                    .bind(input.name.trim())
                    .bind(input.discount_bps)
                    .bind(input.sort_no)
                    .bind(status)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_level_conflict)?;
                    CustomerLevelId::new(id)
                }
            };
            load_level(tx, level_id).await
        })
    }

    fn update_profile<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        input: &'a CustomerProfileUpdate,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<CustomerProfile, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE customers
                   SET company_name = $2,
                       store_short_name = $3,
                       group_name = $4,
                       contact_name = $5,
                       phone = $6,
                       version = version + 1
                 WHERE id = $1
                   AND ($7::bigint IS NULL OR salesperson_id = $7)
                "#,
            )
            .bind(customer_id.get())
            .bind(input.company_name.trim())
            .bind(input.store_short_name.trim())
            .bind(input.group_name.trim())
            .bind(input.contact_name.trim())
            .bind(input.phone.trim())
            .bind(scope_owner.map(IdentityId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected == 0 {
                return Err(AppError::NotFound);
            }
            load_profile(tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)
        })
    }

    fn set_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        target: CustomerStatus,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let (from, to) = match target {
                CustomerStatus::Approved => (CustomerStatus::Disabled, CustomerStatus::Approved),
                CustomerStatus::Disabled => (CustomerStatus::Approved, CustomerStatus::Disabled),
                _ => {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "status",
                        "只支持启用（approved）或停用（disabled）",
                    )]));
                }
            };
            let affected = sqlx::query(
                r#"
                UPDATE customers
                   SET status = $3,
                       version = version + 1
                 WHERE id = $1
                   AND status = $2
                   AND ($4::bigint IS NULL OR salesperson_id = $4)
                "#,
            )
            .bind(customer_id.get())
            .bind(from.as_str())
            .bind(to.as_str())
            .bind(scope_owner.map(IdentityId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();

            if affected == 0 {
                let current = load_profile(tx, customer_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                if scope_owner.is_some() && current.salesperson_id != scope_owner {
                    return Err(AppError::NotFound);
                }
                return Ok(Err(current.status));
            }
            let profile = load_profile(tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(Ok(profile))
        })
    }

    fn assign_level<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        level_id: CustomerLevelId,
        scope_owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<Result<CustomerProfile, CustomerStatus>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE customers
                   SET level_id = $2,
                       version = version + 1
                 WHERE id = $1
                   AND status IN ('approved', 'disabled')
                   AND level_id IS DISTINCT FROM $2
                   AND ($3::bigint IS NULL OR salesperson_id = $3)
                "#,
            )
            .bind(customer_id.get())
            .bind(level_id.get())
            .bind(scope_owner.map(IdentityId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();

            if affected == 0 {
                let current = load_profile(tx, customer_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                if scope_owner.is_some() && current.salesperson_id != scope_owner {
                    return Err(AppError::NotFound);
                }
                // 同等级重复提交视为状态冲突，前端刷新后重试。
                return Ok(Err(current.status));
            }
            let profile = load_profile(tx, customer_id)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(Ok(profile))
        })
    }

    fn addresses<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
    ) -> BoxFuture<'a, Result<Vec<CustomerAddress>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT id, receiver, phone, province, city, district, detail, area_id, is_default
                  FROM customer_addresses
                 WHERE customer_id = $1
                 ORDER BY is_default DESC, id
                "#,
            )
            .bind(customer_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(map_address).collect()
        })
    }

    fn save_address<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: Option<i64>,
        input: &'a AddressInput,
    ) -> BoxFuture<'a, Result<CustomerAddress, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if input.is_default {
                sqlx::query(
                    "UPDATE customer_addresses SET is_default = false WHERE customer_id = $1 AND is_default",
                )
                .bind(customer_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            let row = match address_id {
                Some(id) => sqlx::query(
                    r#"
                    UPDATE customer_addresses
                       SET receiver = $3, phone = $4, province = $5, city = $6,
                           district = $7, detail = $8, area_id = $9, is_default = $10
                     WHERE id = $2 AND customer_id = $1
                     RETURNING id, receiver, phone, province, city, district, detail, area_id, is_default
                    "#,
                )
                .bind(customer_id.get())
                .bind(id)
                .bind(input.receiver.trim())
                .bind(input.phone.trim())
                .bind(input.province.trim())
                .bind(input.city.trim())
                .bind(input.district.trim())
                .bind(input.detail.trim())
                .bind(input.area_id)
                .bind(input.is_default)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
                .ok_or(AppError::NotFound)?,
                None => sqlx::query(
                    r#"
                    INSERT INTO customer_addresses
                      (customer_id, receiver, phone, province, city, district, detail, area_id, is_default)
                    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                    RETURNING id, receiver, phone, province, city, district, detail, area_id, is_default
                    "#,
                )
                .bind(customer_id.get())
                .bind(input.receiver.trim())
                .bind(input.phone.trim())
                .bind(input.province.trim())
                .bind(input.city.trim())
                .bind(input.district.trim())
                .bind(input.detail.trim())
                .bind(input.area_id)
                .bind(input.is_default)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?,
            };
            map_address(&row)
        })
    }

    fn delete_address<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected =
                sqlx::query("DELETE FROM customer_addresses WHERE id = $2 AND customer_id = $1")
                    .bind(customer_id.get())
                    .bind(address_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?
                    .rows_affected();
            Ok(affected > 0)
        })
    }

    fn set_default_address<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        address_id: i64,
    ) -> BoxFuture<'a, Result<CustomerAddress, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM customer_addresses WHERE id = $2 AND customer_id = $1)",
            )
            .bind(customer_id.get())
            .bind(address_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if !exists {
                return Err(AppError::NotFound);
            }

            sqlx::query(
                "UPDATE customer_addresses SET is_default = false WHERE customer_id = $1 AND is_default",
            )
            .bind(customer_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let row = sqlx::query(
                r#"
                UPDATE customer_addresses SET is_default = true
                 WHERE id = $2 AND customer_id = $1
                 RETURNING id, receiver, phone, province, city, district, detail, area_id, is_default
                "#,
            )
            .bind(customer_id.get())
            .bind(address_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            map_address(&row)
        })
    }

    fn create_invite<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        salesperson_id: IdentityId,
        share_target: &'a str,
        share_ref: Option<&'a str>,
    ) -> BoxFuture<'a, Result<SalespersonInvite, AppError>> {
        Box::pin(async move {
            fn generate_scene_key() -> Result<String, AppError> {
                use base64::Engine as _;
                use ring::rand::SecureRandom as _;

                let mut raw = [0u8; 16];
                ring::rand::SystemRandom::new()
                    .fill(&mut raw)
                    .map_err(|_| AppError::Internal("随机源不可用".to_owned()))?;
                Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw))
            }

            let tx = downcast_tx(tx)?;
            // 太阳码承载不透明随机 token；显式写非空 token 与 22 字符 base64url scene_key。
            // 唯一键冲突（23505）回滚到 savepoint 后重新生成重试，最多 3 次尝试，避免整事务 25P02。
            for attempt in 1..=3u8 {
                let token = b2b_core::auth::generate_session_token()?;
                let scene_key = generate_scene_key()?;
                sqlx::query("SAVEPOINT b2b_invite_insert")
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                let inserted = sqlx::query(
                    r#"
                    INSERT INTO salesperson_invites
                      (token, scene_key, salesperson_identity_id, share_target, share_ref, expires_at)
                    VALUES ($1, $2, $3, $4, $5, now() + interval '30 days')
                    RETURNING id, token, salesperson_identity_id, share_target, share_ref, expires_at
                    "#,
                )
                .bind(&token)
                .bind(&scene_key)
                .bind(salesperson_id.get())
                .bind(share_target)
                .bind(share_ref)
                .fetch_one(&mut **tx)
                .await;
                match inserted {
                    Ok(row) => {
                        sqlx::query("RELEASE SAVEPOINT b2b_invite_insert")
                            .execute(&mut **tx)
                            .await
                            .map_err(map_sqlx_error)?;
                        return Ok(SalespersonInvite {
                            invite_id: row.try_get("id").map_err(map_sqlx_error)?,
                            token: row.try_get("token").map_err(map_sqlx_error)?,
                            salesperson_id: IdentityId::new(
                                row.try_get("salesperson_identity_id")
                                    .map_err(map_sqlx_error)?,
                            ),
                            share_target: row.try_get("share_target").map_err(map_sqlx_error)?,
                            share_ref: row.try_get("share_ref").map_err(map_sqlx_error)?,
                            expires_at: row.try_get("expires_at").map_err(map_sqlx_error)?,
                        });
                    }
                    Err(err) => {
                        sqlx::query("ROLLBACK TO SAVEPOINT b2b_invite_insert")
                            .execute(&mut **tx)
                            .await
                            .map_err(map_sqlx_error)?;
                        sqlx::query("RELEASE SAVEPOINT b2b_invite_insert")
                            .execute(&mut **tx)
                            .await
                            .map_err(map_sqlx_error)?;
                        let unique_violation = matches!(
                            &err,
                            sqlx::Error::Database(db)
                                if db.code().as_deref() == Some("23505")
                        );
                        if !unique_violation || attempt == 3 {
                            return Err(map_sqlx_error(err));
                        }
                    }
                }
            }
            Err(AppError::Internal(
                "create_invite 重试循环异常退出".to_owned(),
            ))
        })
    }

    fn resolve_invite<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        token: &'a str,
        user_id: Option<UserId>,
        customer_id: Option<CustomerId>,
    ) -> BoxFuture<'a, Result<InviteResolution, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                SELECT i.id,
                       i.salesperson_identity_id,
                       sp.name AS salesperson_name,
                       ident.kind AS identity_kind,
                       ident.status AS identity_status
                  FROM salesperson_invites i
                  LEFT JOIN salespeople sp ON sp.identity_id = i.salesperson_identity_id
                  LEFT JOIN identities ident ON ident.id = i.salesperson_identity_id
                 WHERE i.token = $1
                   AND i.status = 'active'
                   AND (i.expires_at IS NULL OR i.expires_at > now())
                "#,
            )
            .bind(token)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .ok_or(AppError::NotFound)?;

            let invite_id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
            let salesperson_id = IdentityId::new(
                row.try_get("salesperson_identity_id")
                    .map_err(map_sqlx_error)?,
            );
            let salesperson_name = row
                .try_get::<Option<String>, _>("salesperson_name")
                .map_err(map_sqlx_error)?
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty());
            // D10：resolve 与注册归因同口径——仅按 identities.kind/status 判定可归因性
            // （kind=salesperson 且 status=active 才可归因）；kind≠salesperson 或 status≠active
            // 均可解析 200，但 attributable=false 并附不含敏感信息的原因码，不写归属。
            let identity_kind: Option<String> =
                row.try_get("identity_kind").map_err(map_sqlx_error)?;
            let identity_status: Option<String> =
                row.try_get("identity_status").map_err(map_sqlx_error)?;
            let attributable = identity_kind.as_deref() == Some("salesperson")
                && identity_status.as_deref() == Some("active");
            let attribution_blocked_reason = (!attributable).then_some("inactive_salesperson");

            sqlx::query(
                "INSERT INTO salesperson_invite_hits (invite_id, user_id, customer_id) VALUES ($1, $2, $3)",
            )
            .bind(invite_id)
            .bind(user_id.map(UserId::get))
            .bind(customer_id.map(CustomerId::get))
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            // 只返回来源业务员与当前归属，绝不修改归属（U02）。
            let current_owner: Option<i64> = match customer_id {
                Some(id) => {
                    let row = sqlx::query("SELECT salesperson_id FROM customers WHERE id = $1")
                        .bind(id.get())
                        .fetch_optional(&mut **tx)
                        .await
                        .map_err(map_sqlx_error)?;
                    match row {
                        Some(row) => row
                            .try_get::<Option<i64>, _>("salesperson_id")
                            .map_err(map_sqlx_error)?,
                        None => None,
                    }
                }
                None => None,
            };

            Ok(InviteResolution {
                salesperson_id,
                salesperson_name,
                ownership_changed: false,
                current_owner_id: current_owner.map(IdentityId::new),
                attributable,
                attribution_blocked_reason,
            })
        })
    }

    fn add_visit<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a VisitInput,
    ) -> BoxFuture<'a, Result<VisitRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            ensure_owned_customer(tx, input.customer_id, input.salesperson_id).await?;

            // 安全评审 B1：照片必须存在、私有、本人上传、未绑定任何单据/主体
            // （含 customer_visit_checkins 自身，防旧照片重挂绕过 months_limit）。
            // 锁文件行串行化并发绑定；唯一索引 ux_visit_checkins_photo_file 兜底。
            let file_row = sqlx::query(&format!(
                "SELECT visibility, created_by, owner_type, owner_id,
                        EXISTS({FILE_REFERENCES_SQL}) AS referenced
                   FROM files
                  WHERE id = $1
                  FOR UPDATE"
            ))
            .bind(input.photo_file_id.get())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(file_row) = file_row else {
                return Err(visit_photo_invalid());
            };
            let visibility: String = file_row.try_get("visibility").map_err(map_sqlx_error)?;
            let created_by: Option<i64> = file_row.try_get("created_by").map_err(map_sqlx_error)?;
            let owner_type: Option<String> =
                file_row.try_get("owner_type").map_err(map_sqlx_error)?;
            let owner_id: Option<i64> = file_row.try_get("owner_id").map_err(map_sqlx_error)?;
            let referenced: bool = file_row.try_get("referenced").map_err(map_sqlx_error)?;
            if visibility != "private" || owner_type.is_some() || owner_id.is_some() || referenced {
                return Err(visit_photo_invalid());
            }
            if created_by != Some(input.user_id.get()) {
                return Err(AppError::Forbidden);
            }

            let inserted = sqlx::query(
                r#"
                INSERT INTO customer_visit_checkins
                  (customer_id, salesperson_id, latitude, longitude, address_text, photo_file_id, source)
                VALUES ($1, $2, $3, $4, $5, $6, 'camera')
                RETURNING id, checked_in_at
                "#,
            )
            .bind(input.customer_id.get())
            .bind(input.salesperson_id.get())
            .bind(input.latitude)
            .bind(input.longitude)
            .bind(input.address_text.trim())
            .bind(input.photo_file_id.get())
            .fetch_optional(&mut **tx)
            .await;
            let row = match inserted {
                Ok(Some(row)) => row,
                Ok(None) => return Err(visit_photo_invalid()),
                Err(err) if is_unique_violation(&err) => {
                    return Err(AppError::Validation(vec![b2b_core::FieldError::new(
                        "photo_file_id",
                        "现场照片已被其他拜访绑定，不能重复使用",
                    )]));
                }
                Err(err) => return Err(map_sqlx_error(err)),
            };

            Ok(VisitRecord {
                visit_id: row.try_get("id").map_err(map_sqlx_error)?,
                customer_id: input.customer_id,
                salesperson_id: input.salesperson_id,
                latitude: input.latitude,
                longitude: input.longitude,
                address_text: input.address_text.trim().to_owned(),
                photo_file_id: FileId::new(input.photo_file_id.get()),
                checked_in_at: row.try_get("checked_in_at").map_err(map_sqlx_error)?,
            })
        })
    }

    fn visits<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        scope: &'a RecordScope,
    ) -> BoxFuture<'a, Result<Vec<VisitRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT v.id, v.customer_id, v.salesperson_id,
                       v.latitude::float8 AS latitude, v.longitude::float8 AS longitude,
                       v.address_text, v.photo_file_id, v.checked_in_at
                  FROM customer_visit_checkins v
                  JOIN customers c ON c.id = v.customer_id
                 WHERE ($1::bigint IS NULL OR v.customer_id = $1)
                   AND ($2::bigint IS NULL OR v.salesperson_id = $2)
                   AND ($3::bigint IS NULL OR c.salesperson_id = $3)
                   AND ($4::timestamptz IS NULL OR v.checked_in_at >= $4)
                 ORDER BY v.checked_in_at DESC, v.id DESC
                 LIMIT $5
                "#,
            )
            .bind(scope.customer_id.map(CustomerId::get))
            .bind(scope.salesperson_id.map(IdentityId::get))
            .bind(scope.customer_owner_id.map(IdentityId::get))
            .bind(scope.since)
            .bind(scope.limit)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(VisitRecord {
                        visit_id: row.try_get("id").map_err(map_sqlx_error)?,
                        customer_id: CustomerId::new(
                            row.try_get("customer_id").map_err(map_sqlx_error)?,
                        ),
                        salesperson_id: IdentityId::new(
                            row.try_get("salesperson_id").map_err(map_sqlx_error)?,
                        ),
                        latitude: row.try_get("latitude").map_err(map_sqlx_error)?,
                        longitude: row.try_get("longitude").map_err(map_sqlx_error)?,
                        address_text: row.try_get("address_text").map_err(map_sqlx_error)?,
                        photo_file_id: FileId::new(
                            row.try_get("photo_file_id").map_err(map_sqlx_error)?,
                        ),
                        checked_in_at: row.try_get("checked_in_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn add_follow_up<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a FollowUpInput,
    ) -> BoxFuture<'a, Result<FollowUpRecord, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            ensure_owned_customer(tx, input.customer_id, input.salesperson_id).await?;
            let row = sqlx::query(
                r#"
                INSERT INTO customer_follow_ups (customer_id, salesperson_id, content)
                VALUES ($1, $2, $3)
                RETURNING id, created_at
                "#,
            )
            .bind(input.customer_id.get())
            .bind(input.salesperson_id.get())
            .bind(input.content.trim())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(FollowUpRecord {
                follow_up_id: row.try_get("id").map_err(map_sqlx_error)?,
                customer_id: input.customer_id,
                salesperson_id: input.salesperson_id,
                content: input.content.trim().to_owned(),
                created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
            })
        })
    }

    fn follow_ups<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        scope: &'a RecordScope,
    ) -> BoxFuture<'a, Result<Vec<FollowUpRecord>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT f.id, f.customer_id, f.salesperson_id, f.content, f.created_at
                  FROM customer_follow_ups f
                  JOIN customers c ON c.id = f.customer_id
                 WHERE ($1::bigint IS NULL OR f.customer_id = $1)
                   AND ($2::bigint IS NULL OR f.salesperson_id = $2)
                   AND ($3::bigint IS NULL OR c.salesperson_id = $3)
                   AND ($4::timestamptz IS NULL OR f.created_at >= $4)
                 ORDER BY f.created_at DESC, f.id DESC
                 LIMIT $5
                "#,
            )
            .bind(scope.customer_id.map(CustomerId::get))
            .bind(scope.salesperson_id.map(IdentityId::get))
            .bind(scope.customer_owner_id.map(IdentityId::get))
            .bind(scope.since)
            .bind(scope.limit)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            rows.iter()
                .map(|row| {
                    Ok(FollowUpRecord {
                        follow_up_id: row.try_get("id").map_err(map_sqlx_error)?,
                        customer_id: CustomerId::new(
                            row.try_get("customer_id").map_err(map_sqlx_error)?,
                        ),
                        salesperson_id: IdentityId::new(
                            row.try_get("salesperson_id").map_err(map_sqlx_error)?,
                        ),
                        content: row.try_get("content").map_err(map_sqlx_error)?,
                        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }

    fn count_customers_by_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_name: &'a str,
        owner: Option<IdentityId>,
    ) -> BoxFuture<'a, Result<i64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 按客户账号计数：同一公司两家门店各建一份档案 → 计 2，不按分组计 1（U24）。
            // `owner` 为数据范围：受限组只统计自己名下客户（安全复核 M1）。
            let count: i64 = sqlx::query_scalar(
                "SELECT count(DISTINCT id) FROM customers
                  WHERE group_name = $1 AND status = 'approved'
                    AND ($2::bigint IS NULL OR salesperson_id = $2)",
            )
            .bind(group_name)
            .bind(owner.map(IdentityId::get))
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(count)
        })
    }

    fn upsert_opening_balance<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a OpeningBalanceInput,
        import_batch_id: Option<i64>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            if input.receivable_cent == 0 && input.note.trim().is_empty() {
                return Ok(());
            }
            sqlx::query(
                r#"
                INSERT INTO customer_opening_balances
                  (customer_id, receivable_cent, note, import_batch_id, updated_at)
                VALUES ($1, $2, $3, $4, now())
                ON CONFLICT (customer_id) DO UPDATE SET
                  receivable_cent = EXCLUDED.receivable_cent,
                  note = EXCLUDED.note,
                  import_batch_id = EXCLUDED.import_batch_id,
                  updated_at = now()
                "#,
            )
            .bind(input.customer_id.get())
            .bind(input.receivable_cent)
            .bind(input.note.trim())
            .bind(import_batch_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn find_level_by_name<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
    ) -> BoxFuture<'a, Result<Option<CustomerLevelId>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let id: Option<i64> =
                sqlx::query_scalar("SELECT id FROM customer_levels WHERE name = $1")
                    .bind(name)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(id.map(CustomerLevelId::new))
        })
    }

    fn upsert_imported_customer<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        identity_id: IdentityId,
        company_name: &'a str,
        contact_name: &'a str,
        phone: &'a str,
        group_name: &'a str,
        level_id: Option<CustomerLevelId>,
        payment: PaymentMethodSet,
    ) -> BoxFuture<'a, Result<CustomerId, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                r#"
                INSERT INTO customers
                  (identity_id, level_id, company_name, group_name, contact_name, phone,
                   status, cod_enabled, online_pay_enabled, approved_at, first_approved_at)
                VALUES ($1, $2, $3, $4, $5, $6, 'approved', $7, $8, now(), now())
                ON CONFLICT (identity_id) DO UPDATE SET
                  level_id = EXCLUDED.level_id,
                  company_name = EXCLUDED.company_name,
                  group_name = EXCLUDED.group_name,
                  contact_name = EXCLUDED.contact_name,
                  phone = EXCLUDED.phone,
                  status = 'approved',
                  cod_enabled = EXCLUDED.cod_enabled,
                  online_pay_enabled = EXCLUDED.online_pay_enabled,
                  approved_at = COALESCE(customers.approved_at, now()),
                  first_approved_at = COALESCE(customers.first_approved_at, now()),
                  reject_reason = NULL,
                  version = customers.version + 1
                RETURNING id
                "#,
            )
            .bind(identity_id.get())
            .bind(level_id.map(CustomerLevelId::get))
            .bind(company_name)
            .bind(group_name)
            .bind(contact_name)
            .bind(phone)
            .bind(payment.cod)
            .bind(payment.online)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            Ok(CustomerId::new(row.try_get("id").map_err(map_sqlx_error)?))
        })
    }
}

fn push_filters(builder: &mut QueryBuilder<'_, Postgres>, filter: &CustomerFilter) {
    if let Some(status) = filter.status {
        builder
            .push(" AND c.status = ")
            .push_bind(status.as_str().to_owned());
    }
    if let Some(level_id) = filter.level_id {
        builder.push(" AND c.level_id = ").push_bind(level_id.get());
    }
    if let Some(salesperson_id) = filter.salesperson_id {
        builder
            .push(" AND c.salesperson_id = ")
            .push_bind(salesperson_id.get());
    }
    if filter.unassigned_only {
        builder.push(" AND c.salesperson_id IS NULL");
    }
    if let Some(keyword) = filter
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        let pattern = format!("%{keyword}%");
        builder
            .push(" AND (c.company_name ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR c.store_short_name ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR c.group_name ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR c.contact_name ILIKE ")
            .push_bind(pattern.clone())
            .push(" OR c.phone ILIKE ")
            .push_bind(pattern)
            .push(")");
    }
}

fn map_address(row: &sqlx::postgres::PgRow) -> Result<CustomerAddress, AppError> {
    Ok(CustomerAddress {
        address_id: row.try_get("id").map_err(map_sqlx_error)?,
        receiver: row.try_get("receiver").map_err(map_sqlx_error)?,
        phone: row.try_get("phone").map_err(map_sqlx_error)?,
        province: row.try_get("province").map_err(map_sqlx_error)?,
        city: row.try_get("city").map_err(map_sqlx_error)?,
        district: row.try_get("district").map_err(map_sqlx_error)?,
        detail: row.try_get("detail").map_err(map_sqlx_error)?,
        area_id: row.try_get("area_id").map_err(map_sqlx_error)?,
        is_default: row.try_get("is_default").map_err(map_sqlx_error)?,
    })
}

/// 拜访与跟进只能落在本人客户上；越权按 403 处理（不泄露客户是否存在）。
async fn ensure_owned_customer(
    tx: &mut sqlx::Transaction<'static, Postgres>,
    customer_id: CustomerId,
    salesperson_id: IdentityId,
) -> Result<(), AppError> {
    let row = sqlx::query("SELECT salesperson_id FROM customers WHERE id = $1")
        .bind(customer_id.get())
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Err(AppError::Forbidden);
    };
    let owner: Option<i64> = row.try_get("salesperson_id").map_err(map_sqlx_error)?;
    match owner {
        Some(owner) if owner == salesperson_id.get() => Ok(()),
        _ => Err(AppError::Forbidden),
    }
}

/// 等级名称唯一冲突转 422，而不是把数据库细节回给前端。
fn map_level(row: &sqlx::postgres::PgRow) -> Result<CustomerLevel, AppError> {
    Ok(CustomerLevel {
        level_id: CustomerLevelId::new(row.try_get("id").map_err(map_sqlx_error)?),
        name: row.try_get("name").map_err(map_sqlx_error)?,
        discount_bps: row.try_get("discount_bps").map_err(map_sqlx_error)?,
        sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
        active: row.try_get::<String, _>("status").map_err(map_sqlx_error)? == "active",
        customer_count: row.try_get("customer_count").map_err(map_sqlx_error)?,
        level_price_count: row.try_get("level_price_count").map_err(map_sqlx_error)?,
    })
}

async fn load_level(
    tx: &mut sqlx::Transaction<'static, Postgres>,
    level_id: CustomerLevelId,
) -> Result<CustomerLevel, AppError> {
    let row = sqlx::query(
        r#"
        SELECT l.id, l.name, l.discount_bps, l.sort_no, l.status,
               (SELECT count(*) FROM customers c
                 WHERE c.level_id = l.id AND c.status = 'approved') AS customer_count,
               (SELECT count(*) FROM sku_level_prices p
                 WHERE p.level_id = l.id) AS level_price_count
          FROM customer_levels l
         WHERE l.id = $1
        "#,
    )
    .bind(level_id.get())
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_sqlx_error)?
    .ok_or(AppError::NotFound)?;
    map_level(&row)
}

/// 等级名称唯一冲突转 422，而不是把数据库细节回给前端。
fn map_level_conflict(err: sqlx::Error) -> AppError {
    if is_unique_violation(&err) {
        return AppError::Validation(vec![b2b_core::FieldError::new("name", "等级名称不可重复")]);
    }
    map_sqlx_error(err)
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}

fn visit_photo_invalid() -> AppError {
    AppError::Validation(vec![b2b_core::FieldError::new(
        "photo_file_id",
        "现场照片不存在、不是私密文件或已被其他单据占用，不能打卡",
    )])
}
