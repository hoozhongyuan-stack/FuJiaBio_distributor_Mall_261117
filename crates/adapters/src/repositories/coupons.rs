//! 券仓库（PostgreSQL）：我的券、自领、券事实读取、占用/释放/核销（M2-05）。
//!
//! 券实例加锁一律按 `coupon_instance_id` 升序（AGENTS.md R3）；占用/释放/核销都用
//! 条件更新（`WHERE status = ...`），0 行即冲突，禁止先查后写。
//! 领取锁 `coupons` 行后再动余量，保证并发领取不超发。

use std::collections::{BTreeMap, BTreeSet};

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, OrderId, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::marketing::{
    ClaimedCoupon, CouponFacts, CouponRepository, MyCouponView, OccupiedCoupon,
};

use crate::pg::{downcast_tx, map_sqlx_error};

/// 券仓库（PostgreSQL）。
#[derive(Debug, Default, Clone, Copy)]
pub struct PgCoupons;

impl CouponRepository for PgCoupons {
    fn list_customer_coupons<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<MyCouponView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT ci.id, ci.coupon_id, c.name, c.kind, c.face_cent, c.threshold_cent,
                       ci.status, ci.source, ci.expires_at, c.status AS coupon_status
                  FROM coupon_instances ci
                  JOIN coupons c ON c.id = ci.coupon_id
                 WHERE ci.customer_id = $1
                 ORDER BY (ci.status = 'available') DESC, ci.expires_at, ci.id
                "#,
            )
            .bind(customer_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut coupons = Vec::with_capacity(rows.len());
            for row in &rows {
                let status: String = row.try_get("status").map_err(map_sqlx_error)?;
                let coupon_status: String = row.try_get("coupon_status").map_err(map_sqlx_error)?;
                let expires_at: DateTime<Utc> =
                    row.try_get("expires_at").map_err(map_sqlx_error)?;
                let unavailable_reason = if status == "available" {
                    if coupon_status != "active" {
                        Some("券活动已暂停或结束".to_owned())
                    } else if expires_at <= now {
                        Some("该券已过期".to_owned())
                    } else {
                        None
                    }
                } else {
                    Some(match status.as_str() {
                        "occupied" => "已用于待支付订单".to_owned(),
                        "used" => "已使用".to_owned(),
                        "expired" => "已过期".to_owned(),
                        _ => "已作废".to_owned(),
                    })
                };
                coupons.push(MyCouponView {
                    coupon_instance_id: row.try_get("id").map_err(map_sqlx_error)?,
                    coupon_id: row.try_get("coupon_id").map_err(map_sqlx_error)?,
                    name: row.try_get("name").map_err(map_sqlx_error)?,
                    kind: row.try_get("kind").map_err(map_sqlx_error)?,
                    face_cent: row.try_get("face_cent").map_err(map_sqlx_error)?,
                    threshold_cent: row.try_get("threshold_cent").map_err(map_sqlx_error)?,
                    status,
                    source: row.try_get("source").map_err(map_sqlx_error)?,
                    expires_at,
                    unavailable_reason,
                });
            }
            Ok(coupons)
        })
    }

    fn claim<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        coupon_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<ClaimedCoupon, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let coupon = sqlx::query(
                r#"
                SELECT status, remaining_qty, per_user_limit, claim_start_at, claim_end_at,
                       valid_from, valid_to
                  FROM coupons
                 WHERE id = $1
                 FOR UPDATE
                "#,
            )
            .bind(coupon_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(coupon) = coupon else {
                return Err(AppError::NotFound);
            };

            let status: String = coupon.try_get("status").map_err(map_sqlx_error)?;
            if status != "active" {
                return Err(AppError::StateConflict {
                    current_status: status,
                    allowed_actions: Vec::new(),
                });
            }
            let claim_start: Option<DateTime<Utc>> =
                coupon.try_get("claim_start_at").map_err(map_sqlx_error)?;
            let claim_end: Option<DateTime<Utc>> =
                coupon.try_get("claim_end_at").map_err(map_sqlx_error)?;
            if claim_start.is_some_and(|start| now < start)
                || claim_end.is_some_and(|end| now >= end)
            {
                return Err(AppError::CouponUnavailable("不在领取时间内".to_owned()));
            }
            let remaining: i32 = coupon.try_get("remaining_qty").map_err(map_sqlx_error)?;
            if remaining <= 0 {
                return Err(AppError::CouponUnavailable("已领完".to_owned()));
            }

            let limit: i32 = coupon.try_get("per_user_limit").map_err(map_sqlx_error)?;
            let claimed: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM coupon_instances WHERE coupon_id = $1 AND customer_id = $2",
            )
            .bind(coupon_id)
            .bind(customer_id.get())
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if claimed >= i64::from(limit) {
                return Err(AppError::CouponUnavailable("已达每人限领".to_owned()));
            }

            let expires_at: DateTime<Utc> = coupon.try_get("valid_to").map_err(map_sqlx_error)?;
            let instance = sqlx::query(
                r#"
                INSERT INTO coupon_instances
                  (coupon_id, customer_id, status, source, claimed_at, expires_at)
                VALUES ($1, $2, 'available', 'self', $3, $4)
                RETURNING id, expires_at
                "#,
            )
            .bind(coupon_id)
            .bind(customer_id.get())
            .bind(now)
            .bind(expires_at)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let updated = sqlx::query(
                r#"
                UPDATE coupons
                   SET remaining_qty = remaining_qty - 1, issued_qty = issued_qty + 1
                 WHERE id = $1 AND remaining_qty > 0
                "#,
            )
            .bind(coupon_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() == 0 {
                return Err(AppError::CouponUnavailable("已领完".to_owned()));
            }

            Ok(ClaimedCoupon {
                coupon_instance_id: instance.try_get("id").map_err(map_sqlx_error)?,
                coupon_id,
                expires_at: instance.try_get("expires_at").map_err(map_sqlx_error)?,
            })
        })
    }

    fn load_facts<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        coupon_instance_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<Vec<CouponFacts>, AppError>> {
        Box::pin(async move {
            if coupon_instance_ids.is_empty() {
                return Ok(Vec::new());
            }
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT ci.id, ci.coupon_id, c.name, c.face_cent, c.threshold_cent,
                       ci.status, c.status AS coupon_status,
                       c.valid_from, c.valid_to, ci.expires_at, ci.claimed_at
                  FROM coupon_instances ci
                  JOIN coupons c ON c.id = ci.coupon_id
                 WHERE ci.customer_id = $1 AND ci.id = ANY($2)
                "#,
            )
            .bind(customer_id.get())
            .bind(coupon_instance_ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let coupon_ids: Vec<i64> = rows
                .iter()
                .map(|row| row.try_get("coupon_id").map_err(map_sqlx_error))
                .collect::<Result<Vec<_>, _>>()?;

            let mut levels: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            if !coupon_ids.is_empty() {
                let level_rows = sqlx::query(
                    "SELECT coupon_id, level_id FROM coupon_levels WHERE coupon_id = ANY($1)",
                )
                .bind(&coupon_ids)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                for row in &level_rows {
                    let coupon_id: i64 = row.try_get("coupon_id").map_err(map_sqlx_error)?;
                    let level_id: i64 = row.try_get("level_id").map_err(map_sqlx_error)?;
                    levels.entry(coupon_id).or_default().push(level_id);
                }
            }

            let mut scope_skus: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            let mut scope_categories: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            if !coupon_ids.is_empty() {
                let scope_rows = sqlx::query(
                    "SELECT coupon_id, sku_id, category_id FROM coupon_scopes WHERE coupon_id = ANY($1)",
                )
                .bind(&coupon_ids)
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                for row in &scope_rows {
                    let coupon_id: i64 = row.try_get("coupon_id").map_err(map_sqlx_error)?;
                    if let Some(sku_id) = row
                        .try_get::<Option<i64>, _>("sku_id")
                        .map_err(map_sqlx_error)?
                    {
                        scope_skus.entry(coupon_id).or_default().push(sku_id);
                    }
                    if let Some(category_id) = row
                        .try_get::<Option<i64>, _>("category_id")
                        .map_err(map_sqlx_error)?
                    {
                        scope_categories
                            .entry(coupon_id)
                            .or_default()
                            .push(category_id);
                    }
                }
            }

            let mut facts = Vec::with_capacity(rows.len());
            for row in &rows {
                let coupon_id: i64 = row.try_get("coupon_id").map_err(map_sqlx_error)?;
                facts.push(CouponFacts {
                    coupon_instance_id: row.try_get("id").map_err(map_sqlx_error)?,
                    coupon_id,
                    name: row.try_get("name").map_err(map_sqlx_error)?,
                    face_cent: row.try_get("face_cent").map_err(map_sqlx_error)?,
                    threshold_cent: row.try_get("threshold_cent").map_err(map_sqlx_error)?,
                    instance_status: row.try_get("status").map_err(map_sqlx_error)?,
                    coupon_status: row.try_get("coupon_status").map_err(map_sqlx_error)?,
                    valid_from: row.try_get("valid_from").map_err(map_sqlx_error)?,
                    valid_to: row.try_get("valid_to").map_err(map_sqlx_error)?,
                    expires_at: row.try_get("expires_at").map_err(map_sqlx_error)?,
                    claimed_at: row.try_get("claimed_at").map_err(map_sqlx_error)?,
                    level_ids: levels.get(&coupon_id).cloned().unwrap_or_default(),
                    scope_sku_ids: scope_skus.get(&coupon_id).cloned().unwrap_or_default(),
                    scope_category_ids: scope_categories
                        .get(&coupon_id)
                        .cloned()
                        .unwrap_or_default(),
                });
            }
            Ok(facts)
        })
    }

    fn occupy<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        order_id: Option<OrderId>,
        coupon_instance_ids: &'a [i64],
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<OccupiedCoupon>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 去重后按 id 升序：加锁顺序确定（R3），同一实例只占一次。
            let ids: BTreeSet<i64> = coupon_instance_ids.iter().copied().collect();
            let mut occupied = Vec::with_capacity(ids.len());
            for id in ids {
                let row = sqlx::query(
                    r#"
                    UPDATE coupon_instances ci
                       SET status = 'occupied', occupied_order_id = $3
                      FROM coupons c
                     WHERE ci.id = $1 AND ci.coupon_id = c.id
                       AND ci.customer_id = $2
                       AND ci.status = 'available'
                       AND ci.expires_at > $4
                    RETURNING ci.coupon_id, c.face_cent
                    "#,
                )
                .bind(id)
                .bind(customer_id.get())
                .bind(order_id.map(OrderId::get))
                .bind(now)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                let Some(row) = row else {
                    return Err(AppError::CouponUnavailable(
                        "优惠券已被占用、已过期或不属于当前客户".to_owned(),
                    ));
                };
                occupied.push(OccupiedCoupon {
                    coupon_instance_id: id,
                    coupon_id: row.try_get("coupon_id").map_err(map_sqlx_error)?,
                    face_cent: row.try_get("face_cent").map_err(map_sqlx_error)?,
                });
            }
            Ok(occupied)
        })
    }

    fn attach_order<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        coupon_instance_ids: &'a [i64],
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 与占用同序（id 升序），保证多张券的写入顺序确定。
            let ids: BTreeSet<i64> = coupon_instance_ids.iter().copied().collect();
            for id in ids {
                let attached = sqlx::query(
                    r#"
                    UPDATE coupon_instances
                       SET occupied_order_id = $2
                     WHERE id = $1 AND status = 'occupied' AND occupied_order_id IS NULL
                    "#,
                )
                .bind(id)
                .bind(order_id.get())
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if attached.rows_affected() != 1 {
                    // 占用与回填之间被改走：账实不一致，必须显式失败。
                    return Err(AppError::Internal(format!(
                        "券回填订单失败：instance={id} order={}",
                        order_id.get()
                    )));
                }
            }
            Ok(())
        })
    }

    fn release<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序与 occupy 一致：按券实例 id 升序一次性 FOR UPDATE，再逐张条件更新。
            let ids: Vec<i64> = sqlx::query_scalar(
                r#"
                SELECT id FROM coupon_instances
                 WHERE occupied_order_id = $1 AND status = 'occupied'
                 ORDER BY id
                 FOR UPDATE
                "#,
            )
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut released = 0_u64;
            for id in ids {
                let updated = sqlx::query(
                    r#"
                    UPDATE coupon_instances
                       SET status = CASE WHEN expires_at > $2 THEN 'available' ELSE 'expired' END,
                           occupied_order_id = NULL
                     WHERE id = $1 AND status = 'occupied'
                    "#,
                )
                .bind(id)
                .bind(now)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                released += updated.rows_affected();
            }
            Ok(released)
        })
    }

    fn consume<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let ids: Vec<i64> = sqlx::query_scalar(
                r#"
                SELECT id FROM coupon_instances
                 WHERE occupied_order_id = $1 AND status = 'occupied'
                 ORDER BY id
                 FOR UPDATE
                "#,
            )
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut used = 0_u64;
            for id in ids {
                let updated = sqlx::query(
                    r#"
                    UPDATE coupon_instances
                       SET status = 'used', used_order_id = occupied_order_id, used_at = $2
                     WHERE id = $1 AND status = 'occupied'
                    "#,
                )
                .bind(id)
                .bind(now)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                used += updated.rows_affected();
            }
            Ok(used)
        })
    }
}
