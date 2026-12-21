//! 券仓库（PostgreSQL）：我的券、自领、券事实读取、占用/释放/核销（M2-05）。
//!
//! 券实例加锁一律按 `coupon_instance_id` 升序（AGENTS.md R3）；占用/释放/核销都用
//! 条件更新（`WHERE status = ...`），0 行即冲突，禁止先查后写。
//! 领取锁 `coupons` 行后再动余量，保证并发领取不超发。

use std::collections::{BTreeMap, BTreeSet};

use b2b_core::ports::BoxFuture;
use b2b_core::{AppError, CustomerId, FieldError, OrderId, TransactionHandle};
use chrono::{DateTime, Utc};
use sqlx::Row;

use b2b_modules::marketing::{
    ClaimedCoupon, CouponBatchPreview, CouponBatchView, CouponConfigView, CouponFacts,
    CouponRefundFact, CouponRepository, MyCouponView, NewCouponBatch, NewCouponConfig,
    OccupiedCoupon, coupon_status_actions,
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
                       ci.status, ci.source, ci.claimed_at, ci.expires_at, c.status AS coupon_status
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
                    claimed_at: row.try_get("claimed_at").map_err(map_sqlx_error)?,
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
                "SELECT count(*) FROM coupon_instances
                  WHERE coupon_id = $1 AND customer_id = $2 AND status <> 'void'",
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

    fn lock_refund_coupons<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<CouponRefundFact>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT oc.id AS order_coupon_id, oc.coupon_instance_id, oc.coupon_id,
                       oc.face_cent, oc.discount_cent, oc.sort_no, oc.restored_cent,
                       (ci.expires_at > $2 AND cp.status = 'active') AS restorable,
                       ci.status AS instance_status, ci.used_order_id, ci.occupied_order_id
                  FROM order_coupons oc
                  JOIN coupon_instances ci ON ci.id = oc.coupon_instance_id
                  JOIN coupons cp ON cp.id = oc.coupon_id
                 WHERE oc.order_id = $1
                 ORDER BY oc.coupon_instance_id
                   FOR UPDATE OF ci
                "#,
            )
            .bind(order_id.get())
            .bind(now)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(CouponRefundFact {
                        order_coupon_id: row.try_get("order_coupon_id").map_err(map_sqlx_error)?,
                        coupon_instance_id: row
                            .try_get("coupon_instance_id")
                            .map_err(map_sqlx_error)?,
                        coupon_id: row.try_get("coupon_id").map_err(map_sqlx_error)?,
                        face_cent: row.try_get("face_cent").map_err(map_sqlx_error)?,
                        discount_cent: row.try_get("discount_cent").map_err(map_sqlx_error)?,
                        sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
                        restored_cent: row.try_get("restored_cent").map_err(map_sqlx_error)?,
                        restorable: row.try_get("restorable").map_err(map_sqlx_error)?,
                        instance_status: row.try_get("instance_status").map_err(map_sqlx_error)?,
                        used_order_id: row
                            .try_get::<Option<i64>, _>("used_order_id")
                            .map_err(map_sqlx_error)?
                            .map(OrderId::new),
                        occupied_order_id: row
                            .try_get::<Option<i64>, _>("occupied_order_id")
                            .map_err(map_sqlx_error)?
                            .map(OrderId::new),
                    })
                })
                .collect()
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_coupon_restore<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        order_id: OrderId,
        order_coupon_id: i64,
        coupon_instance_id: i64,
        add_cent: i64,
        restored_status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let affected = sqlx::query(
                r#"
                UPDATE order_coupons
                   SET restored_cent = restored_cent + $2,
                       restored_status = $3,
                       restored_at = $4
                 WHERE id = $1
                   AND restored_cent + $2 <= discount_cent
                   AND restored_cent + $2 <= face_cent
                "#,
            )
            .bind(order_coupon_id)
            .bind(add_cent)
            .bind(restored_status)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            if affected != 1 {
                return Err(AppError::Internal(format!(
                    "券回退累计超上限或订单券不存在：order_coupon={order_coupon_id}"
                )));
            }
            // B1：只有实例仍绑定本单时才恢复状态并清归属；绑定已转移（其它订单
            // 已核销/占用）时保持实例事实不变，仅累计 order_coupons 账务额。
            let restored = sqlx::query(
                r#"
                UPDATE coupon_instances
                   SET status = $2,
                       used_order_id = CASE WHEN used_order_id = $3 THEN NULL ELSE used_order_id END,
                       used_at = CASE WHEN used_order_id = $3 THEN NULL ELSE used_at END,
                       occupied_order_id = CASE WHEN occupied_order_id = $3 THEN NULL ELSE occupied_order_id END
                 WHERE id = $1
                   AND (
                     (status = 'used' AND used_order_id = $3
                      AND (occupied_order_id IS NULL OR occupied_order_id = $3))
                     OR
                     (status = 'occupied' AND occupied_order_id = $3 AND used_order_id IS NULL)
                   )
                "#,
            )
            .bind(coupon_instance_id)
            .bind(restored_status)
            .bind(order_id.get())
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected();
            Ok(restored == 1)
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
            // 未出库取消时：占用中的券（occupied）与零元单提交时已核销的券（used）
            // 同口径退回 available/expired，并清空占用/核销归属。
            let rows = sqlx::query(
                r#"
                SELECT id, status FROM coupon_instances
                 WHERE (occupied_order_id = $1 AND status = 'occupied')
                    OR (used_order_id = $1 AND status = 'used')
                 ORDER BY id
                 FOR UPDATE
                "#,
            )
            .bind(order_id.get())
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut released = 0_u64;
            for row in &rows {
                let id: i64 = row.try_get("id").map_err(map_sqlx_error)?;
                let status: String = row.try_get("status").map_err(map_sqlx_error)?;
                let updated = if status == "used" {
                    sqlx::query(
                        r#"
                        UPDATE coupon_instances
                           SET status = CASE WHEN expires_at > $2 THEN 'available' ELSE 'expired' END,
                               used_order_id = NULL,
                               used_at = NULL
                         WHERE id = $1 AND status = 'used'
                        "#,
                    )
                    .bind(id)
                    .bind(now)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?
                } else {
                    sqlx::query(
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
                    .map_err(map_sqlx_error)?
                };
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

    fn list_configs<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        status: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<CouponConfigView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM coupons WHERE ($1::text IS NULL OR status = $1)",
            )
            .bind(status)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let rows = sqlx::query(&format!(
                "{} WHERE ($1::text IS NULL OR c.status = $1)
                 ORDER BY c.id DESC
                 LIMIT $2 OFFSET $3",
                CONFIG_SELECT
            ))
            .bind(status)
            .bind(page_size)
            .bind((page - 1).max(0) * page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            let mut views = Vec::with_capacity(rows.len());
            for row in &rows {
                views.push(config_view(row)?);
            }
            Ok((views, total))
        })
    }

    fn find_config<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        coupon_id: i64,
        for_update: bool,
    ) -> BoxFuture<'a, Result<Option<CouponConfigView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let sql = if for_update {
                format!("{CONFIG_SELECT} WHERE c.id = $1 FOR UPDATE OF c")
            } else {
                format!("{CONFIG_SELECT} WHERE c.id = $1")
            };
            let row = sqlx::query(&sql)
                .bind(coupon_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            match row {
                None => Ok(None),
                Some(row) => Ok(Some(config_view(&row)?)),
            }
        })
    }

    fn create_config<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        config: &'a NewCouponConfig,
    ) -> BoxFuture<'a, Result<CouponConfigView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 新建一律 draft；可发余量等于总量（C13：发放即扣减）。
            let coupon_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO coupons
                  (name, kind, face_cent, threshold_cent, total_qty, remaining_qty, issued_qty,
                   per_user_limit, claim_start_at, claim_end_at, valid_from, valid_to, status)
                VALUES ($1, $2, $3, $4, $5, $5, 0, $6, $7, $8, $9, $10, 'draft')
                RETURNING id
                "#,
            )
            .bind(&config.name)
            .bind(&config.kind)
            .bind(config.face_cent)
            .bind(config.threshold_cent)
            .bind(config.total_qty)
            .bind(config.per_user_limit)
            .bind(config.claim_start_at)
            .bind(config.claim_end_at)
            .bind(config.valid_from)
            .bind(config.valid_to)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for level_id in &config.level_ids {
                sqlx::query("INSERT INTO coupon_levels (coupon_id, level_id) VALUES ($1, $2)")
                    .bind(coupon_id)
                    .bind(level_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            }
            for category_id in &config.category_ids {
                sqlx::query("INSERT INTO coupon_scopes (coupon_id, category_id) VALUES ($1, $2)")
                    .bind(coupon_id)
                    .bind(category_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            }
            for sku_id in &config.sku_ids {
                sqlx::query("INSERT INTO coupon_scopes (coupon_id, sku_id) VALUES ($1, $2)")
                    .bind(coupon_id)
                    .bind(sku_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            }

            let row = sqlx::query(&format!("{CONFIG_SELECT} WHERE c.id = $1"))
                .bind(coupon_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            config_view(&row)
        })
    }

    fn set_config_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        coupon_id: i64,
        expected: &'a str,
        next: &'a str,
    ) -> BoxFuture<'a, Result<u64, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let result =
                sqlx::query("UPDATE coupons SET status = $3 WHERE id = $1 AND status = $2")
                    .bind(coupon_id)
                    .bind(expected)
                    .bind(next)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(result.rows_affected())
        })
    }

    fn list_batches<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        coupon_id: Option<i64>,
        status: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<CouponBatchView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            const WHERE_CLAUSE: &str = r#"
                WHERE ($1::bigint IS NULL OR coupon_id = $1)
                  AND ($2::text IS NULL
                       OR ($2 = 'issued' AND withdrawn_at IS NULL)
                       OR ($2 = 'withdrawn' AND withdrawn_at IS NOT NULL))
            "#;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM coupon_batches {WHERE_CLAUSE}"
            ))
            .bind(coupon_id)
            .bind(status)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "{BATCH_SELECT} {WHERE_CLAUSE} ORDER BY id DESC LIMIT $3 OFFSET $4"
            ))
            .bind(coupon_id)
            .bind(status)
            .bind(page_size)
            .bind((page - 1).max(0) * page_size)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut views = Vec::with_capacity(rows.len());
            for row in &rows {
                views.push(batch_view(row)?);
            }
            Ok((views, total))
        })
    }

    fn find_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
    ) -> BoxFuture<'a, Result<Option<CouponBatchView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{BATCH_SELECT} WHERE batch_no = $1"))
                .bind(batch_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            match row {
                None => Ok(None),
                Some(row) => Ok(Some(batch_view(&row)?)),
            }
        })
    }

    fn issue_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCouponBatch,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<CouponBatchView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 锁序（AGENTS.md R3）：批次号已在用例层取号 → coupons（FOR UPDATE）
            // → coupon_batches（INSERT）→ coupon_instances（INSERT，客户 id 升序）。
            let coupon = sqlx::query(
                r#"
                SELECT status, remaining_qty, per_user_limit, valid_to
                  FROM coupons
                 WHERE id = $1
                 FOR UPDATE
                "#,
            )
            .bind(input.coupon_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(coupon) = coupon else {
                return Err(AppError::NotFound);
            };
            let coupon_status: String = coupon.try_get("status").map_err(map_sqlx_error)?;
            let remaining_qty: i32 = coupon.try_get("remaining_qty").map_err(map_sqlx_error)?;
            let per_user_limit: i32 = coupon.try_get("per_user_limit").map_err(map_sqlx_error)?;
            let valid_to: DateTime<Utc> = coupon.try_get("valid_to").map_err(map_sqlx_error)?;
            if coupon_status != "active" {
                let allowed = coupon_status_actions(&coupon_status);
                return Err(AppError::StateConflict {
                    current_status: coupon_status,
                    allowed_actions: allowed,
                });
            }
            if valid_to <= now {
                return Err(AppError::Validation(vec![FieldError::new(
                    "coupon_id",
                    "券已过期，不能定向发放",
                )]));
            }

            let applicable_levels: Vec<i64> = sqlx::query_scalar(
                "SELECT level_id FROM coupon_levels WHERE coupon_id = $1 ORDER BY level_id",
            )
            .bind(input.coupon_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if applicable_levels.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "coupon_id",
                    "券未配置适用等级，不能定向发放",
                )]));
            }

            let targets: Vec<(i64, String, Option<i64>)> = match input.target_type.as_str() {
                "customers" => {
                    let mut ids = input.customer_ids.clone();
                    ids.sort_unstable();
                    ids.dedup();
                    let rows = sqlx::query(
                        "SELECT id, status, level_id FROM customers WHERE id = ANY($1) ORDER BY id",
                    )
                    .bind(&ids)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    if rows.len() != ids.len() {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "customer_ids",
                            "客户名单中存在不存在的客户 id",
                        )]));
                    }
                    rows.iter()
                        .map(|row| {
                            Ok((
                                row.try_get::<i64, _>("id").map_err(map_sqlx_error)?,
                                row.try_get::<String, _>("status").map_err(map_sqlx_error)?,
                                row.try_get::<Option<i64>, _>("level_id")
                                    .map_err(map_sqlx_error)?,
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()?
                }
                "level" => {
                    let level_id: i64 = input.target_ref.trim().parse().map_err(|_| {
                        AppError::Validation(vec![FieldError::new(
                            "target_ref",
                            "按等级发放时 target_ref 必须是等级 id",
                        )])
                    })?;
                    let exists: Option<i64> =
                        sqlx::query_scalar("SELECT id FROM customer_levels WHERE id = $1")
                            .bind(level_id)
                            .fetch_optional(&mut **tx)
                            .await
                            .map_err(map_sqlx_error)?;
                    if exists.is_none() {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "target_ref",
                            format!("等级 {level_id} 不存在"),
                        )]));
                    }
                    let rows = sqlx::query(
                        "SELECT id, status, level_id FROM customers
                          WHERE level_id = $1 AND status = 'approved' ORDER BY id",
                    )
                    .bind(level_id)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    rows.iter()
                        .map(|row| {
                            Ok((
                                row.try_get::<i64, _>("id").map_err(map_sqlx_error)?,
                                row.try_get::<String, _>("status").map_err(map_sqlx_error)?,
                                row.try_get::<Option<i64>, _>("level_id")
                                    .map_err(map_sqlx_error)?,
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()?
                }
                "group" => {
                    let rows = sqlx::query(
                        "SELECT id, status, level_id FROM customers
                          WHERE group_name = $1 AND status = 'approved' ORDER BY id",
                    )
                    .bind(input.target_ref.trim())
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    rows.iter()
                        .map(|row| {
                            Ok((
                                row.try_get::<i64, _>("id").map_err(map_sqlx_error)?,
                                row.try_get::<String, _>("status").map_err(map_sqlx_error)?,
                                row.try_get::<Option<i64>, _>("level_id")
                                    .map_err(map_sqlx_error)?,
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()?
                }
                _ => {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "target_type",
                        "目标类型只支持 customers / level / group",
                    )]));
                }
            };
            if targets.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "target_ref",
                    "目标客户为空",
                )]));
            }
            let target_count = i32::try_from(targets.len()).map_err(|_| {
                AppError::Validation(vec![FieldError::new("target_ref", "目标客户数量过大")])
            })?;
            if remaining_qty < target_count {
                return Err(AppError::Validation(vec![FieldError::new(
                    "coupon_id",
                    format!("可发余量 {remaining_qty} 不足本次目标 {target_count} 人"),
                )]));
            }

            let ids: Vec<i64> = targets.iter().map(|(id, _, _)| *id).collect();
            let existing_rows = sqlx::query(
                "SELECT customer_id, count(*)::bigint AS cnt
                   FROM coupon_instances
                  WHERE coupon_id = $1 AND customer_id = ANY($2) AND status <> 'void'
                  GROUP BY customer_id",
            )
            .bind(input.coupon_id)
            .bind(&ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut existing: BTreeMap<i64, i64> = BTreeMap::new();
            for row in &existing_rows {
                existing.insert(
                    row.try_get("customer_id").map_err(map_sqlx_error)?,
                    row.try_get("cnt").map_err(map_sqlx_error)?,
                );
            }
            // 失败口径（D-M5-03）：非 approved、客户等级不在券适用等级内（含未设等级）、
            // 或该券在该客户名下（不含已作废）已达每人限领 → 计入 fail_count、不生成实例；
            // 余量仍按 target_count 整批预扣，撤回时只回补失败名额（Q08 ①）。
            let success_ids: Vec<i64> = targets
                .iter()
                .filter(|(id, status, level_id)| {
                    status == "approved"
                        && level_id.is_some_and(|level| applicable_levels.contains(&level))
                        && existing.get(id).copied().unwrap_or(0) < i64::from(per_user_limit)
                })
                .map(|(id, _, _)| *id)
                .collect();
            let success_count = i32::try_from(success_ids.len()).map_err(|_| {
                AppError::Validation(vec![FieldError::new("target_ref", "目标客户数量过大")])
            })?;
            let fail_count = target_count - success_count;

            let batch_id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO coupon_batches
                  (batch_no, coupon_id, target_type, target_ref, target_count, deducted_qty,
                   success_count, fail_count, issued_by, created_at)
                VALUES ($1, $2, $3, $4, $5, $5, $6, $7, $8, $9)
                RETURNING id
                "#,
            )
            .bind(&input.batch_no)
            .bind(input.coupon_id)
            .bind(&input.target_type)
            .bind(input.target_ref.trim())
            .bind(target_count)
            .bind(success_count)
            .bind(fail_count)
            .bind(input.issued_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;

            for customer_id in &success_ids {
                sqlx::query(
                    r#"
                    INSERT INTO coupon_instances
                      (coupon_id, customer_id, status, source, batch_id, claimed_at, expires_at)
                    VALUES ($1, $2, 'available', 'directed', $3, $4, $5)
                    "#,
                )
                .bind(input.coupon_id)
                .bind(customer_id)
                .bind(batch_id)
                .bind(now)
                .bind(valid_to)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            }

            // Q08 ①：按 target_count 整批预扣余量，issued_qty 只计实际成功发出的券；
            // 失败名额不生成实例，撤回时按 fail_count 回补 remaining_qty。
            let updated = sqlx::query(
                r#"
                UPDATE coupons
                   SET remaining_qty = remaining_qty - $2,
                       issued_qty = issued_qty + $3
                 WHERE id = $1 AND remaining_qty >= $2
                "#,
            )
            .bind(input.coupon_id)
            .bind(target_count)
            .bind(success_count)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Err(AppError::Internal(
                    "定向发券余量扣减未命中目标行".to_owned(),
                ));
            }

            let row = sqlx::query(&format!("{BATCH_SELECT} WHERE id = $1"))
                .bind(batch_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            batch_view(&row)
        })
    }

    fn preview_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a NewCouponBatch,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<CouponBatchPreview, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 只读预览：与发放同校验、同目标解析、同失败分类；不加锁、不取号、不写库、不占名额。
            let coupon = sqlx::query(
                "SELECT status, remaining_qty, per_user_limit, valid_to FROM coupons WHERE id = $1",
            )
            .bind(input.coupon_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(coupon) = coupon else {
                return Err(AppError::NotFound);
            };
            let coupon_status: String = coupon.try_get("status").map_err(map_sqlx_error)?;
            let remaining_qty: i32 = coupon.try_get("remaining_qty").map_err(map_sqlx_error)?;
            let per_user_limit: i32 = coupon.try_get("per_user_limit").map_err(map_sqlx_error)?;
            let valid_to: DateTime<Utc> = coupon.try_get("valid_to").map_err(map_sqlx_error)?;
            if coupon_status != "active" {
                return Err(AppError::StateConflict {
                    current_status: coupon_status.clone(),
                    allowed_actions: coupon_status_actions(&coupon_status),
                });
            }
            if valid_to <= now {
                return Err(AppError::Validation(vec![FieldError::new(
                    "coupon_id",
                    "券已过期，不能定向发放",
                )]));
            }
            let applicable_levels: Vec<i64> = sqlx::query_scalar(
                "SELECT level_id FROM coupon_levels WHERE coupon_id = $1 ORDER BY level_id",
            )
            .bind(input.coupon_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if applicable_levels.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "coupon_id",
                    "券未配置适用等级，不能定向发放",
                )]));
            }
            let targets: Vec<(i64, String, Option<i64>)> = match input.target_type.as_str() {
                "customers" => {
                    let mut ids = input.customer_ids.clone();
                    ids.sort_unstable();
                    ids.dedup();
                    let rows = sqlx::query(
                        "SELECT id, status, level_id FROM customers WHERE id = ANY($1) ORDER BY id",
                    )
                    .bind(&ids)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    if rows.len() != ids.len() {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "customer_ids",
                            "客户名单中存在不存在的客户 id",
                        )]));
                    }
                    rows.iter()
                        .map(|row| {
                            Ok((
                                row.try_get::<i64, _>("id").map_err(map_sqlx_error)?,
                                row.try_get::<String, _>("status").map_err(map_sqlx_error)?,
                                row.try_get::<Option<i64>, _>("level_id")
                                    .map_err(map_sqlx_error)?,
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()?
                }
                "level" => {
                    let level_id: i64 = input.target_ref.trim().parse().map_err(|_| {
                        AppError::Validation(vec![FieldError::new(
                            "target_ref",
                            "按等级发放时 target_ref 必须是等级 id",
                        )])
                    })?;
                    let exists: Option<i64> =
                        sqlx::query_scalar("SELECT id FROM customer_levels WHERE id = $1")
                            .bind(level_id)
                            .fetch_optional(&mut **tx)
                            .await
                            .map_err(map_sqlx_error)?;
                    if exists.is_none() {
                        return Err(AppError::Validation(vec![FieldError::new(
                            "target_ref",
                            format!("等级 {level_id} 不存在"),
                        )]));
                    }
                    let rows = sqlx::query(
                        "SELECT id, status, level_id FROM customers
                          WHERE level_id = $1 AND status = 'approved' ORDER BY id",
                    )
                    .bind(level_id)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    rows.iter()
                        .map(|row| {
                            Ok((
                                row.try_get::<i64, _>("id").map_err(map_sqlx_error)?,
                                row.try_get::<String, _>("status").map_err(map_sqlx_error)?,
                                row.try_get::<Option<i64>, _>("level_id")
                                    .map_err(map_sqlx_error)?,
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()?
                }
                "group" => {
                    let rows = sqlx::query(
                        "SELECT id, status, level_id FROM customers
                          WHERE group_name = $1 AND status = 'approved' ORDER BY id",
                    )
                    .bind(input.target_ref.trim())
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                    rows.iter()
                        .map(|row| {
                            Ok((
                                row.try_get::<i64, _>("id").map_err(map_sqlx_error)?,
                                row.try_get::<String, _>("status").map_err(map_sqlx_error)?,
                                row.try_get::<Option<i64>, _>("level_id")
                                    .map_err(map_sqlx_error)?,
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()?
                }
                _ => {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "target_type",
                        "目标类型只支持 customers / level / group",
                    )]));
                }
            };
            if targets.is_empty() {
                return Err(AppError::Validation(vec![FieldError::new(
                    "target_ref",
                    "目标客户为空",
                )]));
            }
            let target_count = i32::try_from(targets.len()).map_err(|_| {
                AppError::Validation(vec![FieldError::new("target_ref", "目标客户数量过大")])
            })?;
            let ids: Vec<i64> = targets.iter().map(|(id, _, _)| *id).collect();
            let existing_rows = sqlx::query(
                "SELECT customer_id, count(*)::bigint AS cnt
                   FROM coupon_instances
                  WHERE coupon_id = $1 AND customer_id = ANY($2) AND status <> 'void'
                  GROUP BY customer_id",
            )
            .bind(input.coupon_id)
            .bind(&ids)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut existing: BTreeMap<i64, i64> = BTreeMap::new();
            for row in &existing_rows {
                existing.insert(
                    row.try_get("customer_id").map_err(map_sqlx_error)?,
                    row.try_get("cnt").map_err(map_sqlx_error)?,
                );
            }
            // 分类优先级（与发放失败枚举一致）：非 approved → 等级不符/未设等级 → 每人限领（不含 void）→ 预计发放。
            let (mut skip_status, mut skip_level, mut skip_limit, mut expected_issue) =
                (0_i32, 0_i32, 0_i32, 0_i32);
            for (id, status, level_id) in &targets {
                if status != "approved" {
                    skip_status += 1;
                } else if !level_id.is_some_and(|level| applicable_levels.contains(&level)) {
                    skip_level += 1;
                } else if existing.get(id).copied().unwrap_or(0) >= i64::from(per_user_limit) {
                    skip_limit += 1;
                } else {
                    expected_issue += 1;
                }
            }
            let skip_total_count = skip_status + skip_level + skip_limit;
            let required_qty = target_count;
            let sufficient = remaining_qty >= required_qty;
            let shortage_qty = if sufficient {
                0
            } else {
                required_qty - remaining_qty
            };
            Ok(CouponBatchPreview {
                coupon_id: input.coupon_id,
                target_type: input.target_type.clone(),
                target_count,
                expected_issue_count: expected_issue,
                skip_status_count: skip_status,
                skip_level_count: skip_level,
                skip_limit_count: skip_limit,
                skip_total_count,
                remaining_qty,
                required_qty,
                sufficient,
                shortage_qty,
            })
        })
    }

    fn withdraw_batch<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        batch_no: &'a str,
        reason: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<CouponBatchView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            // 无锁读批次取 coupon_id，再按「coupons → coupon_batches → coupon_instances」加锁。
            let coupon_id: Option<i64> =
                sqlx::query_scalar("SELECT coupon_id FROM coupon_batches WHERE batch_no = $1")
                    .bind(batch_no)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let Some(coupon_id) = coupon_id else {
                return Err(AppError::NotFound);
            };
            let _coupon: Option<i64> =
                sqlx::query_scalar("SELECT id FROM coupons WHERE id = $1 FOR UPDATE")
                    .bind(coupon_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let row = sqlx::query(&format!("{BATCH_SELECT} WHERE batch_no = $1 FOR UPDATE"))
                .bind(batch_no)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Err(AppError::NotFound);
            };
            let batch = batch_view(&row)?;
            if batch.withdrawn_at.is_some() {
                return Err(AppError::StateConflict {
                    current_status: "withdrawn".to_owned(),
                    allowed_actions: Vec::new(),
                });
            }

            let voided = sqlx::query(
                r#"
                UPDATE coupon_instances
                   SET status = 'void', void_reason = $2
                 WHERE batch_id = $1 AND status = 'available'
                "#,
            )
            .bind(batch.batch_id)
            .bind(reason)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?
            .rows_affected() as i32;
            let occupied: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM coupon_instances WHERE batch_id = $1 AND status = 'occupied'",
            )
            .bind(batch.batch_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let used: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM coupon_instances WHERE batch_id = $1 AND status = 'used'",
            )
            .bind(batch.batch_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            // Q08 ①：只回补发放失败名额（发放时已按 target_count 整批预扣）。
            let restored = batch.fail_count;
            if restored > 0 {
                let refunded = sqlx::query(
                    "UPDATE coupons SET remaining_qty = remaining_qty + $2 WHERE id = $1",
                )
                .bind(coupon_id)
                .bind(restored)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                if refunded.rows_affected() != 1 {
                    return Err(AppError::Internal(
                        "定向发券撤回回补余量未命中目标行".to_owned(),
                    ));
                }
            }
            let updated = sqlx::query(
                r#"
                UPDATE coupon_batches
                   SET restored_qty = $2, voided_instances = $3, occupied_skipped = $4,
                       used_untouched = $5, withdrawn_at = $6
                 WHERE id = $1 AND withdrawn_at IS NULL
                "#,
            )
            .bind(batch.batch_id)
            .bind(restored)
            .bind(voided)
            .bind(i32::try_from(occupied).unwrap_or(i32::MAX))
            .bind(i32::try_from(used).unwrap_or(i32::MAX))
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Err(AppError::Internal(
                    "批次撤回条件更新未命中目标行".to_owned(),
                ));
            }
            let row = sqlx::query(&format!("{BATCH_SELECT} WHERE id = $1"))
                .bind(batch.batch_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            batch_view(&row)
        })
    }
}

/// 券配置查询的公共列（列表与单条复用；`c` 为 `coupons` 别名）。
const CONFIG_SELECT: &str = r#"
    SELECT c.id, c.name, c.kind, c.face_cent, c.threshold_cent, c.total_qty, c.issued_qty,
           c.remaining_qty, c.per_user_limit, c.claim_start_at, c.claim_end_at,
           c.valid_from, c.valid_to, c.status,
           COALESCE((SELECT array_agg(cl.level_id ORDER BY cl.level_id)
                       FROM coupon_levels cl WHERE cl.coupon_id = c.id), '{}') AS level_ids,
           COALESCE((SELECT array_agg(cs.category_id ORDER BY cs.category_id)
                       FROM coupon_scopes cs
                      WHERE cs.coupon_id = c.id AND cs.category_id IS NOT NULL), '{}') AS category_ids,
           COALESCE((SELECT array_agg(cs.sku_id ORDER BY cs.sku_id)
                       FROM coupon_scopes cs
                      WHERE cs.coupon_id = c.id AND cs.sku_id IS NOT NULL), '{}') AS sku_ids
      FROM coupons c
"#;

/// 行 → 券配置视图。
fn config_view(row: &sqlx::postgres::PgRow) -> Result<CouponConfigView, AppError> {
    Ok(CouponConfigView {
        coupon_id: row.try_get("id").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        kind: row.try_get("kind").map_err(map_sqlx_error)?,
        face_cent: row.try_get("face_cent").map_err(map_sqlx_error)?,
        threshold_cent: row.try_get("threshold_cent").map_err(map_sqlx_error)?,
        total_qty: row.try_get("total_qty").map_err(map_sqlx_error)?,
        issued_qty: row.try_get("issued_qty").map_err(map_sqlx_error)?,
        remaining_qty: row.try_get("remaining_qty").map_err(map_sqlx_error)?,
        per_user_limit: row.try_get("per_user_limit").map_err(map_sqlx_error)?,
        claim_start_at: row.try_get("claim_start_at").map_err(map_sqlx_error)?,
        claim_end_at: row.try_get("claim_end_at").map_err(map_sqlx_error)?,
        valid_from: row.try_get("valid_from").map_err(map_sqlx_error)?,
        valid_to: row.try_get("valid_to").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        level_ids: row.try_get("level_ids").map_err(map_sqlx_error)?,
        category_ids: row.try_get("category_ids").map_err(map_sqlx_error)?,
        sku_ids: row.try_get("sku_ids").map_err(map_sqlx_error)?,
    })
}

/// 批次查询公共列（`coupon_batches`）。
const BATCH_SELECT: &str = r#"
    SELECT id, batch_no, coupon_id, target_type, target_ref, target_count, deducted_qty,
           success_count, fail_count, restored_qty, voided_instances, occupied_skipped,
           used_untouched, issued_by, created_at, withdrawn_at
      FROM coupon_batches
"#;

/// 行 → 定向发放批次视图（`status` 由 `withdrawn_at` 派生）。
fn batch_view(row: &sqlx::postgres::PgRow) -> Result<CouponBatchView, AppError> {
    let withdrawn_at: Option<DateTime<Utc>> =
        row.try_get("withdrawn_at").map_err(map_sqlx_error)?;
    Ok(CouponBatchView {
        batch_id: row.try_get("id").map_err(map_sqlx_error)?,
        batch_no: row.try_get("batch_no").map_err(map_sqlx_error)?,
        coupon_id: row.try_get("coupon_id").map_err(map_sqlx_error)?,
        target_type: row.try_get("target_type").map_err(map_sqlx_error)?,
        target_ref: row.try_get("target_ref").map_err(map_sqlx_error)?,
        target_count: row.try_get("target_count").map_err(map_sqlx_error)?,
        deducted_qty: row.try_get("deducted_qty").map_err(map_sqlx_error)?,
        success_count: row.try_get("success_count").map_err(map_sqlx_error)?,
        fail_count: row.try_get("fail_count").map_err(map_sqlx_error)?,
        restored_qty: row.try_get("restored_qty").map_err(map_sqlx_error)?,
        voided_instances: row.try_get("voided_instances").map_err(map_sqlx_error)?,
        occupied_skipped: row.try_get("occupied_skipped").map_err(map_sqlx_error)?,
        used_untouched: row.try_get("used_untouched").map_err(map_sqlx_error)?,
        status: if withdrawn_at.is_some() {
            "withdrawn".to_owned()
        } else {
            "issued".to_owned()
        },
        issued_by: row.try_get("issued_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        withdrawn_at,
    })
}
