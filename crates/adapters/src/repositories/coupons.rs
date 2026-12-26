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

use b2b_modules::marketing::sanitize_plain_text;
use b2b_modules::marketing::{
    ClaimableCouponView, ClaimedCoupon, CouponBatchPreview, CouponBatchView, CouponConfigView,
    CouponFacts, CouponRefundFact, CouponRepository, DecorationComponentInput, DecorationPageInput,
    DecorationSlotInput, DecorationSlotKind, DecorationSlotView, MaterialGroupChange,
    MaterialGroupView, MaterialView, MyCouponView, NewCouponBatch, NewCouponConfig, OccupiedCoupon,
    PageComponentView, PageVersionView, PageView, PublishedPageSummary, PublishedPageView,
    coupon_status_actions,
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

    fn list_claimable_coupons<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        customer_id: CustomerId,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<ClaimableCouponView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                r#"
                SELECT c.id, c.name, c.kind, c.face_cent, c.threshold_cent,
                       c.total_qty, c.issued_qty, c.remaining_qty, c.per_user_limit,
                       c.claim_start_at, c.claim_end_at, c.valid_from, c.valid_to,
                       (SELECT count(*) FROM coupon_instances ci
                         WHERE ci.coupon_id = c.id AND ci.customer_id = $1
                           AND ci.status <> 'void')::bigint AS claimed_count
                  FROM coupons c
                 WHERE c.status = 'active'
                   AND c.valid_to > $2
                   AND (c.claim_start_at IS NULL OR c.claim_start_at <= $2)
                   AND (c.claim_end_at IS NULL OR c.claim_end_at > $2)
                 ORDER BY c.face_cent DESC, c.id
                "#,
            )
            .bind(customer_id.get())
            .bind(now)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(ClaimableCouponView {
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
                        claimed_count: row.try_get("claimed_count").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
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
            .bind((page.max(1) - 1).saturating_mul(page_size))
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
            .bind((page.max(1) - 1).saturating_mul(page_size))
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

    fn create_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        input: &'a DecorationPageInput,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let slug = input.slug.trim();
            let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM pages WHERE slug = $1")
                .bind(slug)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            if exists.is_some() {
                return Err(slug_conflict());
            }
            validate_component_refs(tx, &input.components, now).await?;
            let inserted = sqlx::query_scalar(
                "INSERT INTO pages (slug, title, status, created_at, updated_at)
                 VALUES ($1, $2, 'draft', $3, $3) RETURNING id",
            )
            .bind(slug)
            .bind(input.title.trim())
            .bind(now)
            .fetch_one(&mut **tx)
            .await;
            let page_id: i64 = match inserted {
                Ok(id) => id,
                // 并发同名 slug 撞 `pages_slug_key` 唯一约束：统一 409 平铺，不落 500。
                Err(err) if is_unique_violation(&err) => return Err(slug_conflict()),
                Err(err) => return Err(map_sqlx_error(err)),
            };
            let version_id: i64 = sqlx::query_scalar(
                "INSERT INTO page_versions (page_id, version_no, status, title, remark, created_at, updated_at)
                 VALUES ($1, 1, 'draft', $2, $3, $4, $4) RETURNING id",
            )
            .bind(page_id)
            .bind(input.title.trim())
            .bind(input.remark.trim())
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            insert_page_components(tx, version_id, &input.components).await?;
            load_page(tx, page_id)
                .await?
                .ok_or_else(|| AppError::Internal("创建微页面后未读到页面".to_owned()))
        })
    }

    fn list_pages<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<PageView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let total: i64 = sqlx::query_scalar("SELECT count(*) FROM pages")
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM pages ORDER BY updated_at DESC, id DESC LIMIT $1 OFFSET $2",
            )
            .bind(page_size)
            .bind((page.max(1) - 1).saturating_mul(page_size))
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let mut items = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(view) = load_page(tx, id).await? {
                    items.push(view);
                }
            }
            Ok((items, total))
        })
    }

    fn find_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
    ) -> BoxFuture<'a, Result<Option<PageView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            load_page(tx, page_id).await
        })
    }

    fn save_page_draft<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        title: &'a str,
        remark: &'a str,
        components: &'a [DecorationComponentInput],
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT id FROM pages WHERE id = $1 FOR UPDATE")
                    .bind(page_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if exists.is_none() {
                return Err(AppError::NotFound);
            }
            validate_component_refs(tx, components, now).await?;
            let draft_id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM page_versions
                  WHERE page_id = $1 AND status = 'draft'
                  ORDER BY version_no DESC LIMIT 1",
            )
            .bind(page_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let version_id = if let Some(version_id) = draft_id {
                sqlx::query(
                    "UPDATE page_versions SET title = $2, remark = $3, updated_at = $4
                      WHERE id = $1 AND status = 'draft'",
                )
                .bind(version_id)
                .bind(title.trim())
                .bind(remark.trim())
                .bind(now)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                sqlx::query("DELETE FROM page_components WHERE version_id = $1")
                    .bind(version_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                version_id
            } else {
                let next_no: i32 = sqlx::query_scalar(
                    "SELECT COALESCE(MAX(version_no), 0) + 1 FROM page_versions WHERE page_id = $1",
                )
                .bind(page_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                sqlx::query_scalar(
                    "INSERT INTO page_versions (page_id, version_no, status, title, remark, created_at, updated_at)
                     VALUES ($1, $2, 'draft', $3, $4, $5, $5) RETURNING id",
                )
                .bind(page_id)
                .bind(next_no)
                .bind(title.trim())
                .bind(remark.trim())
                .bind(now)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?
            };
            insert_page_components(tx, version_id, components).await?;
            sqlx::query("UPDATE pages SET title = $2, updated_at = $3 WHERE id = $1")
                .bind(page_id)
                .bind(title.trim())
                .bind(now)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            load_page(tx, page_id)
                .await?
                .ok_or_else(|| AppError::Internal("保存草稿后未读到页面".to_owned()))
        })
    }

    fn publish_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let page_status: Option<String> =
                sqlx::query_scalar("SELECT status FROM pages WHERE id = $1 FOR UPDATE")
                    .bind(page_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let Some(page_status) = page_status else {
                return Err(AppError::NotFound);
            };
            let draft: Option<(i64, String, i32)> = sqlx::query_as(
                "SELECT id, title, version_no FROM page_versions
                  WHERE page_id = $1 AND status = 'draft'
                  ORDER BY version_no DESC LIMIT 1",
            )
            .bind(page_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some((draft_id, draft_title, draft_version_no)) = draft else {
                return Err(AppError::StateConflict {
                    current_status: page_status,
                    allowed_actions: Vec::new(),
                });
            };
            // 发布必须版本号单调：草稿必须是页内最新版本，且不得低于当前 published 版本号。
            let max_version_no: i32 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(version_no), 0) FROM page_versions WHERE page_id = $1",
            )
            .bind(page_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let published_no: Option<i32> = sqlx::query_scalar(
                "SELECT version_no FROM page_versions WHERE page_id = $1 AND status = 'published'",
            )
            .bind(page_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if draft_version_no != max_version_no
                || published_no.is_some_and(|published| draft_version_no < published)
            {
                return Err(AppError::StateConflict {
                    current_status: page_status,
                    allowed_actions: vec!["save_draft".to_owned()],
                });
            }
            sqlx::query(
                "UPDATE page_versions SET status = 'archived', updated_at = $2
                  WHERE page_id = $1 AND status = 'published'",
            )
            .bind(page_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let updated = sqlx::query(
                "UPDATE page_versions
                    SET status = 'published', published_at = $2, updated_at = $2
                  WHERE id = $1 AND status = 'draft'",
            )
            .bind(draft_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Err(AppError::Internal(
                    "发布微页面条件更新未命中目标版本".to_owned(),
                ));
            }
            sqlx::query(
                "UPDATE pages SET status = 'published', title = $2, updated_at = $3 WHERE id = $1",
            )
            .bind(page_id)
            .bind(draft_title.trim())
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            load_page(tx, page_id)
                .await?
                .ok_or_else(|| AppError::Internal("发布后未读到页面".to_owned()))
        })
    }

    fn rollback_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        version_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<(PageView, Vec<i64>), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT id FROM pages WHERE id = $1 FOR UPDATE")
                    .bind(page_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if exists.is_none() {
                return Err(AppError::NotFound);
            }
            let target: Option<(String, String, String)> = sqlx::query_as(
                "SELECT title, remark, status FROM page_versions WHERE id = $1 AND page_id = $2",
            )
            .bind(version_id)
            .bind(page_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some((target_title, target_remark, target_status)) = target else {
                return Err(AppError::NotFound);
            };
            if !matches!(target_status.as_str(), "archived" | "offline") {
                return Err(AppError::StateConflict {
                    current_status: target_status,
                    allowed_actions: Vec::new(),
                });
            }
            let next_no: i32 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(version_no), 0) + 1 FROM page_versions WHERE page_id = $1",
            )
            .bind(page_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            // P2-2：回滚前先归档遗留草稿（superseded），避免回滚后再次发布旧草稿造成版本倒退。
            let superseded_drafts: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM page_versions
                  WHERE page_id = $1 AND status = 'draft'
                  ORDER BY version_no ASC, id ASC",
            )
            .bind(page_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            // 锁序：pages → page_versions；先把旧 published 与遗留 draft 置 archived，再插入新 published，
            // 避免与「同页最多一版 published」部分唯一索引冲突。
            sqlx::query(
                "UPDATE page_versions SET status = 'archived', updated_at = $2
                  WHERE page_id = $1 AND status IN ('published', 'draft')",
            )
            .bind(page_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let new_version_id: i64 = sqlx::query_scalar(
                "INSERT INTO page_versions
                   (page_id, version_no, status, title, remark, published_at, created_at, updated_at)
                 VALUES ($1, $2, 'published', $3, $4, $5, $5, $5) RETURNING id",
            )
            .bind(page_id)
            .bind(next_no)
            .bind(target_title.trim())
            .bind(target_remark.trim())
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            sqlx::query(
                "INSERT INTO page_components (version_id, component_type, sort_no, title, config, ref_ids)
                 SELECT $1, component_type, sort_no, title, config, ref_ids
                   FROM page_components WHERE version_id = $2 ORDER BY sort_no, id",
            )
            .bind(new_version_id)
            .bind(version_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            sqlx::query(
                "UPDATE pages SET status = 'published', title = $2, updated_at = $3 WHERE id = $1",
            )
            .bind(page_id)
            .bind(target_title.trim())
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let page = load_page(tx, page_id)
                .await?
                .ok_or_else(|| AppError::Internal("回滚后未读到页面".to_owned()))?;
            Ok((page, superseded_drafts))
        })
    }

    fn offline_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page_id: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<PageView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let page_status: Option<String> =
                sqlx::query_scalar("SELECT status FROM pages WHERE id = $1 FOR UPDATE")
                    .bind(page_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            let Some(page_status) = page_status else {
                return Err(AppError::NotFound);
            };
            let published: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM page_versions WHERE page_id = $1 AND status = 'published'",
            )
            .bind(page_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(published_id) = published else {
                return Err(AppError::StateConflict {
                    current_status: page_status,
                    allowed_actions: Vec::new(),
                });
            };
            let updated = sqlx::query(
                "UPDATE page_versions SET status = 'offline', updated_at = $2
                  WHERE id = $1 AND status = 'published'",
            )
            .bind(published_id)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Err(AppError::Internal(
                    "下线微页面条件更新未命中目标版本".to_owned(),
                ));
            }
            sqlx::query("UPDATE pages SET status = 'offline', updated_at = $2 WHERE id = $1")
                .bind(page_id)
                .bind(now)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            load_page(tx, page_id)
                .await?
                .ok_or_else(|| AppError::Internal("下线后未读到页面".to_owned()))
        })
    }

    fn list_slots<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        status: Option<&'a str>,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<DecorationSlotView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let table = kind.table();
            let select = slot_select(table);
            let (total, rows) = if let Some(status) = status {
                let total: i64 =
                    sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE status = $1"))
                        .bind(status)
                        .fetch_one(&mut **tx)
                        .await
                        .map_err(map_sqlx_error)?;
                let rows = sqlx::query(&format!(
                    "{select} WHERE t.status = $1
                     ORDER BY t.sort_no ASC, t.id ASC LIMIT $2 OFFSET $3"
                ))
                .bind(status)
                .bind(page_size)
                .bind((page.max(1) - 1).saturating_mul(page_size))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                (total, rows)
            } else {
                let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
                let rows = sqlx::query(&format!(
                    "{select} ORDER BY t.sort_no ASC, t.id ASC LIMIT $1 OFFSET $2"
                ))
                .bind(page_size)
                .bind((page.max(1) - 1).saturating_mul(page_size))
                .fetch_all(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
                (total, rows)
            };
            let items = rows
                .iter()
                .map(slot_view)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn find_slot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
    ) -> BoxFuture<'a, Result<Option<DecorationSlotView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let table = kind.table();
            let select = slot_select(table);
            let row = sqlx::query(&format!("{select} WHERE t.id = $1"))
                .bind(slot_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(slot_view).transpose()
        })
    }

    fn create_slot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        input: &'a DecorationSlotInput,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<DecorationSlotView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            validate_slot_file(tx, input).await?;
            let (title, link_ref) = slot_write_text(kind, input)?;
            let table = kind.table();
            let slot_id: i64 = sqlx::query_scalar(&format!(
                "INSERT INTO {table}
                   (title, image_file_id, link_type, link_ref, sort_no, status, start_at, end_at,
                    created_by, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10) RETURNING id"
            ))
            .bind(title)
            .bind(input.image_file_id)
            .bind(&input.link_type)
            .bind(link_ref)
            .bind(input.sort_no)
            .bind(&input.status)
            .bind(input.start_at)
            .bind(input.end_at)
            .bind(created_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_slot_file_write_error)?;
            let select = slot_select(table);
            let row = sqlx::query(&format!("{select} WHERE t.id = $1"))
                .bind(slot_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            slot_view(&row)
        })
    }

    fn update_slot<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
        input: &'a DecorationSlotInput,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<DecorationSlotView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let table = kind.table();
            let current: Option<String> = sqlx::query_scalar(&format!(
                "SELECT status FROM {table} WHERE id = $1 FOR UPDATE"
            ))
            .bind(slot_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(current) = current else {
                return Err(AppError::NotFound);
            };
            if current != input.status {
                // 上下线只走 /status，编辑不得夹带状态变更。
                return Err(AppError::StateConflict {
                    current_status: current,
                    allowed_actions: vec!["set_status".to_owned()],
                });
            }
            validate_slot_file(tx, input).await?;
            let (title, link_ref) = slot_write_text(kind, input)?;
            let updated = sqlx::query(&format!(
                "UPDATE {table}
                    SET title = $2, image_file_id = $3, link_type = $4, link_ref = $5,
                        sort_no = $6, start_at = $7, end_at = $8, updated_at = $9
                  WHERE id = $1 AND status = $10"
            ))
            .bind(slot_id)
            .bind(title)
            .bind(input.image_file_id)
            .bind(&input.link_type)
            .bind(link_ref)
            .bind(input.sort_no)
            .bind(input.start_at)
            .bind(input.end_at)
            .bind(now)
            .bind(&current)
            .execute(&mut **tx)
            .await
            .map_err(map_slot_file_write_error)?;
            if updated.rows_affected() != 1 {
                return Err(AppError::StateConflict {
                    current_status: current,
                    allowed_actions: vec!["set_status".to_owned()],
                });
            }
            let select = slot_select(table);
            let row = sqlx::query(&format!("{select} WHERE t.id = $1"))
                .bind(slot_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            slot_view(&row)
        })
    }

    fn set_slot_status<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        slot_id: i64,
        status: &'a str,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<DecorationSlotView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let table = kind.table();
            let current: Option<(String, Option<DateTime<Utc>>, Option<i64>)> =
                sqlx::query_as(&format!(
                    "SELECT status, end_at, image_file_id FROM {table} WHERE id = $1 FOR UPDATE"
                ))
                .bind(slot_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let Some((current, end_at, image_file_id)) = current else {
                return Err(AppError::NotFound);
            };
            if current == status {
                let other = if status == "enabled" {
                    "disabled"
                } else {
                    "enabled"
                };
                return Err(AppError::StateConflict {
                    current_status: current,
                    allowed_actions: vec![other.to_owned()],
                });
            }
            if status == "enabled" {
                if end_at.is_some_and(|end| end <= now) {
                    return Err(AppError::Validation(vec![FieldError::new(
                        "end_at",
                        "结束时间已过，不能上线",
                    )]));
                }
                // 上线（发布）前复核图片仍为公开文件；私有/缺失一律 422。
                if let Some(file_id) = image_file_id {
                    ensure_public_file(tx, file_id).await?;
                }
            }
            let updated = sqlx::query(&format!(
                "UPDATE {table} SET status = $3, updated_at = $4 WHERE id = $1 AND status = $2"
            ))
            .bind(slot_id)
            .bind(&current)
            .bind(status)
            .bind(now)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Err(AppError::StateConflict {
                    current_status: current,
                    allowed_actions: vec![status.to_owned()],
                });
            }
            let select = slot_select(table);
            let row = sqlx::query(&format!("{select} WHERE t.id = $1"))
                .bind(slot_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            slot_view(&row)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        file_id: i64,
        name: &'a str,
        kind: &'a str,
        group_id: Option<i64>,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<MaterialView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let material_id: i64 = sqlx::query_scalar(
                "INSERT INTO materials (file_id, name, kind, group_id, created_by, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
            )
            .bind(file_id)
            .bind(name.trim())
            .bind(kind)
            .bind(group_id)
            .bind(created_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let row = sqlx::query(&format!("{MATERIAL_SELECT} WHERE m.id = $1"))
                .bind(material_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            material_view(&row)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn list_materials<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: Option<&'a str>,
        group_id: Option<i64>,
        ungrouped: bool,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<MaterialView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let offset = (page.max(1) - 1).saturating_mul(page_size);
            const FILTER: &str = "($1::text IS NULL OR m.kind = $1)
               AND ((NOT $3::boolean AND $2::bigint IS NULL)
                    OR ($3::boolean AND m.group_id IS NULL)
                    OR ($2::bigint IS NOT NULL AND m.group_id = $2))";
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*)::bigint FROM materials m WHERE {FILTER}"
            ))
            .bind(kind)
            .bind(group_id)
            .bind(ungrouped)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let rows = sqlx::query(&format!(
                "{MATERIAL_SELECT} WHERE {FILTER}
                 ORDER BY m.created_at DESC, m.id DESC LIMIT $4 OFFSET $5"
            ))
            .bind(kind)
            .bind(group_id)
            .bind(ungrouped)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(material_view)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn find_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        material_id: i64,
    ) -> BoxFuture<'a, Result<Option<MaterialView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!("{MATERIAL_SELECT} WHERE m.id = $1"))
                .bind(material_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            row.as_ref().map(material_view).transpose()
        })
    }

    fn update_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        material_id: i64,
        name: &'a str,
        kind: &'a str,
        group_change: MaterialGroupChange,
    ) -> BoxFuture<'a, Result<Option<MaterialView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let current = sqlx::query(&format!(
                "{MATERIAL_SELECT} WHERE m.id = $1 FOR UPDATE OF m"
            ))
            .bind(material_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(current) = current else {
                return Ok(None);
            };
            let current_view = material_view(&current)?;
            let next_group_id = match group_change {
                MaterialGroupChange::Keep => current_view.group_id,
                MaterialGroupChange::Set(value) => value,
            };
            let updated = sqlx::query(
                "UPDATE materials SET name = $2, kind = $3, group_id = $4 WHERE id = $1",
            )
            .bind(material_id)
            .bind(name.trim())
            .bind(kind)
            .bind(next_group_id)
            .execute(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if updated.rows_affected() != 1 {
                return Ok(None);
            }
            let row = sqlx::query(&format!("{MATERIAL_SELECT} WHERE m.id = $1"))
                .bind(material_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some(material_view(&row)?))
        })
    }

    fn delete_material<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        material_id: i64,
    ) -> BoxFuture<'a, Result<Option<(MaterialView, String)>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(&format!(
                "{MATERIAL_SELECT} WHERE m.id = $1 FOR UPDATE OF m"
            ))
            .bind(material_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let view = material_view(&row)?;
            let storage_key: String = row.try_get("storage_key").map_err(map_sqlx_error)?;
            // P2-1：先锁 files 行（绑定侧 ensure_public_file 用 FOR KEY SHARE），再统计引用；
            // 保证「绑定 vs 删除」串行，不会出现删除后组件 JSON 仍悬挂引用。
            let locked: Option<i64> =
                sqlx::query_scalar("SELECT id FROM files WHERE id = $1 FOR UPDATE")
                    .bind(view.file_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Err(AppError::Internal(
                    "素材关联文件不存在，数据不一致".to_owned(),
                ));
            }
            let references: i64 = sqlx::query_scalar(
                "SELECT ((SELECT count(*) FROM banners WHERE image_file_id = $1)
                       + (SELECT count(*) FROM nav_items WHERE image_file_id = $1)
                       + (SELECT count(*) FROM popup_ads WHERE image_file_id = $1)
                       + (SELECT count(*) FROM page_components pc
                           WHERE (pc.component_type = 'image' AND $1 = ANY(pc.ref_ids))
                              OR EXISTS (
                                   SELECT 1 FROM jsonb_path_query(pc.config, '$.**.file_id') v
                                    WHERE CASE WHEN jsonb_typeof(v) = 'number'
                                               THEN (v #>> '{}')::numeric = $1 ELSE false END)
                              OR EXISTS (
                                   SELECT 1 FROM jsonb_path_query(pc.config, '$.**.image_file_id') v
                                    WHERE CASE WHEN jsonb_typeof(v) = 'number'
                                               THEN (v #>> '{}')::numeric = $1 ELSE false END)
                              OR EXISTS (
                                   SELECT 1 FROM jsonb_path_query(pc.config, '$.**.ref_ids') v,
                                        LATERAL jsonb_array_elements_text(
                                          CASE WHEN jsonb_typeof(v) = 'array' THEN v ELSE '[]'::jsonb END) elem
                                    WHERE CASE WHEN elem ~ '^[0-9]+$'
                                               THEN elem::bigint = $1 ELSE false END)))::bigint",
            )
            .bind(view.file_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            if references > 0 {
                return Err(AppError::Validation(vec![FieldError::new(
                    "material_id",
                    "素材仍被运营位或页面组件引用，请先解除引用后再删除",
                )]));
            }
            sqlx::query("DELETE FROM materials WHERE id = $1")
                .bind(material_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some((view, storage_key)))
        })
    }

    fn lock_material_group_share<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<bool, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let found: Option<i64> =
                sqlx::query_scalar("SELECT id FROM material_groups WHERE id = $1 FOR SHARE")
                    .bind(group_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            Ok(found.is_some())
        })
    }

    fn create_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        name: &'a str,
        sort_no: i32,
        created_by: Option<i64>,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<MaterialGroupView, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let group_id: i64 = sqlx::query_scalar(
                "INSERT INTO material_groups (name, sort_no, created_by, created_at)
                 VALUES ($1, $2, $3, $4) RETURNING id",
            )
            .bind(name.trim())
            .bind(sort_no)
            .bind(created_by)
            .bind(now)
            .fetch_one(&mut **tx)
            .await
            .map_err(|err| {
                if is_unique_violation(&err) {
                    AppError::Validation(vec![FieldError::new("name", "素材分组名称已存在")])
                } else {
                    map_sqlx_error(err)
                }
            })?;
            material_group_by_id(tx, group_id)
                .await?
                .ok_or_else(|| AppError::Internal("素材分组落库后读不到".to_owned()))
        })
    }

    fn list_material_groups<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        page: i64,
        page_size: i64,
    ) -> BoxFuture<'a, Result<(Vec<MaterialGroupView>, i64), AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let offset = (page.max(1) - 1).saturating_mul(page_size);
            let total: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM material_groups")
                .fetch_one(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            let rows = sqlx::query(
                "SELECT g.id AS group_id, g.name, g.sort_no, g.created_by, g.created_at,
                        COALESCE(c.cnt, 0)::bigint AS material_count
                   FROM material_groups g
                   LEFT JOIN (SELECT group_id, count(*) AS cnt
                                FROM materials
                               WHERE group_id IS NOT NULL
                               GROUP BY group_id) c ON c.group_id = g.id
                  ORDER BY g.sort_no ASC, g.id ASC
                  LIMIT $1 OFFSET $2",
            )
            .bind(page_size)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let items = rows
                .iter()
                .map(material_group_view)
                .collect::<Result<Vec<_>, AppError>>()?;
            Ok((items, total))
        })
    }

    fn find_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<MaterialGroupView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            material_group_by_id(tx, group_id).await
        })
    }

    fn update_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
        name: Option<&'a str>,
        sort_no: Option<i32>,
    ) -> BoxFuture<'a, Result<Option<MaterialGroupView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let updated = sqlx::query(
                "UPDATE material_groups
                    SET name = COALESCE($2, name),
                        sort_no = COALESCE($3, sort_no)
                  WHERE id = $1",
            )
            .bind(group_id)
            .bind(name.map(str::trim))
            .bind(sort_no)
            .execute(&mut **tx)
            .await
            .map_err(|err| {
                if is_unique_violation(&err) {
                    AppError::Validation(vec![FieldError::new("name", "素材分组名称已存在")])
                } else {
                    map_sqlx_error(err)
                }
            })?;
            if updated.rows_affected() != 1 {
                return Ok(None);
            }
            material_group_by_id(tx, group_id).await
        })
    }

    fn delete_material_group<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        group_id: i64,
    ) -> BoxFuture<'a, Result<Option<(MaterialGroupView, i64)>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let locked: Option<i64> =
                sqlx::query_scalar("SELECT id FROM material_groups WHERE id = $1 FOR UPDATE")
                    .bind(group_id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;
            if locked.is_none() {
                return Ok(None);
            }
            let Some(view) = material_group_by_id(tx, group_id).await? else {
                return Ok(None);
            };
            // 删组只删分组行：materials.group_id 由 FK ON DELETE SET NULL 解绑，素材保留。
            sqlx::query("DELETE FROM material_groups WHERE id = $1")
                .bind(group_id)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;
            Ok(Some((view.clone(), view.material_count)))
        })
    }

    fn list_public_slots<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        kind: DecorationSlotKind,
        now: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<Vec<DecorationSlotView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let table = kind.table();
            let select = slot_select(table);
            let rows = sqlx::query(&format!(
                "{select}
                 WHERE t.status = 'enabled'
                   AND (t.start_at IS NULL OR t.start_at <= $1)
                   AND (t.end_at IS NULL OR t.end_at > $1)
                 ORDER BY t.sort_no ASC, t.id ASC"
            ))
            .bind(now)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter().map(slot_view).collect()
        })
    }

    fn list_published_pages<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
    ) -> BoxFuture<'a, Result<Vec<PublishedPageSummary>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let rows = sqlx::query(
                "SELECT p.slug, p.title
                   FROM pages p
                  WHERE p.status = 'published'
                    AND EXISTS (SELECT 1 FROM page_versions v
                                 WHERE v.page_id = p.id AND v.status = 'published')
                  ORDER BY p.id ASC",
            )
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            rows.iter()
                .map(|row| {
                    Ok(PublishedPageSummary {
                        slug: row.try_get("slug").map_err(map_sqlx_error)?,
                        title: sanitize_plain_text(
                            &row.try_get::<String, _>("title").map_err(map_sqlx_error)?,
                            100,
                        ),
                    })
                })
                .collect()
        })
    }

    fn find_published_page<'a>(
        &'a self,
        tx: &'a mut dyn TransactionHandle,
        slug: &'a str,
    ) -> BoxFuture<'a, Result<Option<PublishedPageView>, AppError>> {
        Box::pin(async move {
            let tx = downcast_tx(tx)?;
            let row = sqlx::query(
                "SELECT p.id AS page_id, p.slug, p.title, v.id AS version_id,
                        v.version_no, v.published_at
                   FROM pages p
                   JOIN page_versions v ON v.page_id = p.id AND v.status = 'published'
                  WHERE p.slug = $1 AND p.status = 'published'
                  LIMIT 1",
            )
            .bind(slug.trim())
            .fetch_optional(&mut **tx)
            .await
            .map_err(map_sqlx_error)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let version_id: i64 = row.try_get("version_id").map_err(map_sqlx_error)?;
            let components = load_public_page_components(tx, version_id).await?;
            let raw_title: String = row.try_get("title").map_err(map_sqlx_error)?;
            Ok(Some(PublishedPageView {
                page_id: row.try_get("page_id").map_err(map_sqlx_error)?,
                slug: row.try_get("slug").map_err(map_sqlx_error)?,
                title: sanitize_plain_text(&raw_title, 100),
                version_id,
                version_no: row.try_get("version_no").map_err(map_sqlx_error)?,
                published_at: row.try_get("published_at").map_err(map_sqlx_error)?,
                components,
            }))
        })
    }
}

/// 微页面组件读取（版本内按 `sort_no` 升序）。
async fn load_page_components(
    conn: &mut sqlx::PgConnection,
    version_id: i64,
) -> Result<Vec<PageComponentView>, AppError> {
    let rows = sqlx::query(
        "SELECT id, component_type, sort_no, title, config, ref_ids
           FROM page_components WHERE version_id = $1 ORDER BY sort_no ASC, id ASC",
    )
    .bind(version_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut components = Vec::with_capacity(rows.len());
    for row in &rows {
        let component_type: String = row.try_get("component_type").map_err(map_sqlx_error)?;
        let config: serde_json::Value = row.try_get("config").map_err(map_sqlx_error)?;
        let ref_ids: Vec<i64> = row.try_get("ref_ids").map_err(map_sqlx_error)?;
        // M5-02 遗留收口：读取侧过滤组件内非公开文件引用（文件转 private 后不再回显）。
        let (config, ref_ids) =
            filter_component_files(conn, &component_type, &config, &ref_ids).await?;
        components.push(PageComponentView {
            component_id: row.try_get("id").map_err(map_sqlx_error)?,
            component_type,
            sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
            title: row.try_get("title").map_err(map_sqlx_error)?,
            config,
            ref_ids,
        });
    }
    Ok(components)
}

/// 小程序公共渲染读取：仅公开文件、按组件类型白名单清洗 config、文本去 HTML 标签。
async fn load_public_page_components(
    conn: &mut sqlx::PgConnection,
    version_id: i64,
) -> Result<Vec<PageComponentView>, AppError> {
    let rows = sqlx::query(
        "SELECT id, component_type, sort_no, title, config, ref_ids
           FROM page_components WHERE version_id = $1 ORDER BY sort_no ASC, id ASC",
    )
    .bind(version_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut components = Vec::with_capacity(rows.len());
    for row in &rows {
        let component_type: String = row.try_get("component_type").map_err(map_sqlx_error)?;
        let title: String = row.try_get("title").map_err(map_sqlx_error)?;
        let config: serde_json::Value = row.try_get("config").map_err(map_sqlx_error)?;
        let ref_ids: Vec<i64> = row.try_get("ref_ids").map_err(map_sqlx_error)?;
        let (config, ref_ids) =
            filter_component_files(conn, &component_type, &config, &ref_ids).await?;
        let (config, ref_ids) = sanitize_public_component(&component_type, config, ref_ids);
        components.push(PageComponentView {
            component_id: row.try_get("id").map_err(map_sqlx_error)?,
            component_type,
            sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
            title: sanitize_plain_text(&title, 100),
            config,
            ref_ids,
        });
    }
    Ok(components)
}

async fn public_file_ids(
    conn: &mut sqlx::PgConnection,
    ids: &[i64],
) -> Result<BTreeSet<i64>, AppError> {
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let rows: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM files WHERE id = ANY($1) AND visibility = 'public'")
            .bind(ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    Ok(rows.into_iter().collect())
}

/// 过滤组件内非公开文件引用：`config.file_id`/`config.image_file_id` 非公开则移除；
/// `image` 组件的 `ref_ids` 仅保留公开文件 id。
async fn filter_component_files(
    conn: &mut sqlx::PgConnection,
    component_type: &str,
    config: &serde_json::Value,
    ref_ids: &[i64],
) -> Result<(serde_json::Value, Vec<i64>), AppError> {
    let mut referenced: Vec<i64> = Vec::new();
    collect_json_file_ids(config, &mut referenced);
    let filter_refs = component_type == "image";
    if filter_refs {
        referenced.extend(ref_ids.iter().copied());
    }
    let public = public_file_ids(conn, &referenced).await?;
    let filtered_config = filter_json_file_refs(config, &public);
    let out_refs: Vec<i64> = if filter_refs {
        ref_ids
            .iter()
            .copied()
            .filter(|id| public.contains(id))
            .collect()
    } else {
        ref_ids.to_vec()
    };
    Ok((filtered_config, out_refs))
}

/// 递归收集 config 任意层级的 file_id / image_file_id / ref_ids 整数引用（写入校验用）。
fn collect_config_file_refs(
    value: &serde_json::Value,
    path: &str,
    index: usize,
    out: &mut Vec<(i64, String)>,
    errors: &mut Vec<FieldError>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match key.as_str() {
                    "file_id" | "image_file_id" => {
                        let field = format!("components[{index}].config.{child_path}");
                        if let Some(id) = child.as_i64() {
                            out.push((id, field));
                        } else if !child.is_null() {
                            errors.push(FieldError::at(index, field, "文件 id 必须为整数"));
                        }
                    }
                    "ref_ids" => {
                        let field = format!("components[{index}].config.{child_path}");
                        if let Some(items) = child.as_array() {
                            for (pos, item) in items.iter().enumerate() {
                                let item_field = format!("{field}[{pos}]");
                                if let Some(id) = item.as_i64() {
                                    out.push((id, item_field));
                                } else if !item.is_null() {
                                    errors.push(FieldError::at(
                                        index,
                                        item_field,
                                        "ref_ids 元素必须为整数",
                                    ));
                                }
                            }
                        } else if !child.is_null() {
                            errors.push(FieldError::at(index, field, "ref_ids 必须为整数数组"));
                        }
                    }
                    _ => collect_config_file_refs(child, &child_path, index, out, errors),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for (pos, item) in items.iter().enumerate() {
                let child_path = format!("{path}[{pos}]");
                collect_config_file_refs(item, &child_path, index, out, errors);
            }
        }
        _ => {}
    }
}

/// 递归收集 config 任意层级的文件 id（读侧过滤用，不报错）。
fn collect_json_file_ids(value: &serde_json::Value, out: &mut Vec<i64>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                match key.as_str() {
                    "file_id" | "image_file_id" => {
                        if let Some(id) = child.as_i64() {
                            out.push(id);
                        }
                    }
                    "ref_ids" => {
                        if let Some(items) = child.as_array() {
                            for item in items {
                                if let Some(id) = item.as_i64() {
                                    out.push(id);
                                }
                            }
                        }
                    }
                    _ => collect_json_file_ids(child, out),
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_file_ids(item, out);
            }
        }
        _ => {}
    }
}

/// 递归过滤 config 内非公开文件引用（任意层级 file_id/image_file_id/ref_ids）。
fn filter_json_file_refs(value: &serde_json::Value, public: &BTreeSet<i64>) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, child) in map {
                match key.as_str() {
                    "file_id" | "image_file_id" => {
                        if let Some(id) = child.as_i64() {
                            if public.contains(&id) {
                                out.insert(key.clone(), child.clone());
                            }
                        } else {
                            out.insert(key.clone(), child.clone());
                        }
                    }
                    "ref_ids" => {
                        if let Some(items) = child.as_array() {
                            let filtered: Vec<serde_json::Value> = items
                                .iter()
                                .filter(|item| match item.as_i64() {
                                    Some(id) => public.contains(&id),
                                    None => true,
                                })
                                .cloned()
                                .collect();
                            out.insert(key.clone(), serde_json::Value::Array(filtered));
                        } else {
                            out.insert(key.clone(), child.clone());
                        }
                    }
                    _ => {
                        out.insert(key.clone(), filter_json_file_refs(child, public));
                    }
                }
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .iter()
                .map(|item| filter_json_file_refs(item, public))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 运营位写入撞 files 外键（23503，并发删除窗口）映射 422，不落 500。
fn map_slot_file_write_error(err: sqlx::Error) -> AppError {
    if is_foreign_key_violation(&err) {
        return AppError::Validation(vec![FieldError::new(
            "image_file_id",
            "图片文件不存在或已删除（仅支持 visibility=public 的公开素材）",
        )]);
    }
    map_sqlx_error(err)
}

fn is_foreign_key_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23503")
}

/// 公共渲染 sanitize 契约：按组件类型白名单输出 config；文本字段仅保留纯文本（去 HTML 标签）。
fn sanitize_public_component(
    component_type: &str,
    config: serde_json::Value,
    ref_ids: Vec<i64>,
) -> (serde_json::Value, Vec<i64>) {
    let map = config.as_object().cloned().unwrap_or_default();
    let mut out = serde_json::Map::new();
    match component_type {
        "banner" => {
            for key in ["file_id", "image_file_id"] {
                if let Some(value) = map.get(key) {
                    out.insert(key.to_owned(), value.clone());
                }
            }
            for key in ["link_type", "link_ref"] {
                if let Some(text) = map.get(key).and_then(serde_json::Value::as_str) {
                    out.insert(
                        key.to_owned(),
                        serde_json::Value::String(sanitize_plain_text(text, 500)),
                    );
                }
            }
        }
        "notice" | "rich_text" => {
            if let Some(text) = map.get("text").and_then(serde_json::Value::as_str) {
                out.insert(
                    "text".to_owned(),
                    serde_json::Value::String(sanitize_plain_text(text, 2000)),
                );
            }
        }
        "image" => {
            for key in ["file_id", "image_file_id"] {
                if let Some(value) = map.get(key) {
                    out.insert(key.to_owned(), value.clone());
                }
            }
            if let Some(alt) = map.get("alt").and_then(serde_json::Value::as_str) {
                out.insert(
                    "alt".to_owned(),
                    serde_json::Value::String(sanitize_plain_text(alt, 100)),
                );
            }
        }
        "product_grid" | "category_grid" | "coupon_grid" => {
            if let Some(columns) = map.get("columns").and_then(serde_json::Value::as_i64) {
                if (1..=6).contains(&columns) {
                    out.insert("columns".to_owned(), serde_json::Value::from(columns));
                }
            }
        }
        _ => {}
    }
    (serde_json::Value::Object(out), ref_ids)
}

/// 微页面视图（含版本与组件；`published_version_id` 由状态派生）。
async fn load_page(
    conn: &mut sqlx::PgConnection,
    page_id: i64,
) -> Result<Option<PageView>, AppError> {
    let row = sqlx::query(
        "SELECT id, slug, title, status, created_at, updated_at FROM pages WHERE id = $1",
    )
    .bind(page_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let version_rows = sqlx::query(
        "SELECT id, page_id, version_no, status, title, remark, published_at, created_at
           FROM page_versions WHERE page_id = $1 ORDER BY version_no DESC",
    )
    .bind(page_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx_error)?;
    let mut versions = Vec::with_capacity(version_rows.len());
    let mut published_version_id = None;
    let mut latest_version_no = 0;
    for version_row in &version_rows {
        let version_id: i64 = version_row.try_get("id").map_err(map_sqlx_error)?;
        let version_no: i32 = version_row.try_get("version_no").map_err(map_sqlx_error)?;
        let status: String = version_row.try_get("status").map_err(map_sqlx_error)?;
        if status == "published" {
            published_version_id = Some(version_id);
        }
        if latest_version_no == 0 {
            latest_version_no = version_no;
        }
        let components = load_page_components(&mut *conn, version_id).await?;
        versions.push(PageVersionView {
            version_id,
            page_id: version_row.try_get("page_id").map_err(map_sqlx_error)?,
            version_no,
            status,
            title: version_row.try_get("title").map_err(map_sqlx_error)?,
            remark: version_row.try_get("remark").map_err(map_sqlx_error)?,
            published_at: version_row
                .try_get("published_at")
                .map_err(map_sqlx_error)?,
            created_at: version_row.try_get("created_at").map_err(map_sqlx_error)?,
            components,
        });
    }
    Ok(Some(PageView {
        page_id: row.try_get("id").map_err(map_sqlx_error)?,
        slug: row.try_get("slug").map_err(map_sqlx_error)?,
        title: row.try_get("title").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        latest_version_no,
        published_version_id,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
        versions,
    }))
}

async fn insert_page_components(
    conn: &mut sqlx::PgConnection,
    version_id: i64,
    components: &[DecorationComponentInput],
) -> Result<(), AppError> {
    for component in components {
        // P3：ref_ids 去重（升序）后入库，避免重复引用占用存储与渲染。
        let mut ref_ids = component.ref_ids.clone();
        ref_ids.sort_unstable();
        ref_ids.dedup();
        sqlx::query(
            "INSERT INTO page_components (version_id, component_type, sort_no, title, config, ref_ids)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(version_id)
        .bind(&component.component_type)
        .bind(component.sort_no)
        .bind(component.title.trim())
        .bind(&component.config)
        .bind(&ref_ids)
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}

/// 组件引用存在性（422 定位 `components[i].ref_ids`）：商品在架、分类未隐藏、券启用且未过期。
async fn validate_component_refs(
    conn: &mut sqlx::PgConnection,
    components: &[DecorationComponentInput],
    now: DateTime<Utc>,
) -> Result<(), AppError> {
    let mut errors = Vec::new();
    for (index, component) in components.iter().enumerate() {
        // 64 KiB 边界精确一致：与 0018 库层 CHECK 同一表达式（pg_column_size(config) <= 65536）。
        let config_fits: bool = sqlx::query_scalar("SELECT pg_column_size($1::jsonb) <= 65536")
            .bind(&component.config)
            .fetch_one(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        if !config_fits {
            errors.push(FieldError::at(
                index,
                format!("components[{index}].config"),
                "组件 config 超过 64 KiB（pg_column_size 上限 65536）",
            ));
        }
        let distinct: BTreeSet<i64> = component.ref_ids.iter().copied().collect();
        let ids: Vec<i64> = distinct.iter().copied().collect();
        match component.component_type.as_str() {
            "product_grid" => {
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM products WHERE id = ANY($1) AND status = 'on'",
                )
                .bind(&ids)
                .fetch_one(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
                if count != ids.len() as i64 {
                    errors.push(FieldError::at(
                        index,
                        format!("components[{index}].ref_ids"),
                        "引用的商品不存在或未上架",
                    ));
                }
            }
            "category_grid" => {
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM categories WHERE id = ANY($1) AND hidden = false",
                )
                .bind(&ids)
                .fetch_one(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
                if count != ids.len() as i64 {
                    errors.push(FieldError::at(
                        index,
                        format!("components[{index}].ref_ids"),
                        "引用的分类不存在或已隐藏",
                    ));
                }
            }
            "coupon_grid" => {
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM coupons
                      WHERE id = ANY($1) AND status = 'active' AND valid_to > $2",
                )
                .bind(&ids)
                .bind(now)
                .fetch_one(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
                if count != ids.len() as i64 {
                    errors.push(FieldError::at(
                        index,
                        format!("components[{index}].ref_ids"),
                        "引用的券不存在、未启用或已过期",
                    ));
                }
            }
            _ => {}
        }
        // P2-3/复评：组件内文件引用（递归扫描 config 任意层级 file_id/image_file_id/ref_ids；
        // image 组件顶层 ref_ids）仅允许公开文件；查询加 FOR KEY SHARE 与删除侧 FOR UPDATE 互斥。
        let mut file_refs: Vec<(i64, String)> = Vec::new();
        collect_config_file_refs(&component.config, "", index, &mut file_refs, &mut errors);
        if component.component_type == "image" {
            for file_id in &component.ref_ids {
                file_refs.push((*file_id, format!("components[{index}].ref_ids")));
            }
        }
        if !file_refs.is_empty() {
            let file_ids: Vec<i64> = file_refs
                .iter()
                .map(|(file_id, _)| *file_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let public_ids: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM files WHERE id = ANY($1) AND visibility = 'public'
                  ORDER BY id FOR KEY SHARE",
            )
            .bind(&file_ids)
            .fetch_all(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
            let public_set: BTreeSet<i64> = public_ids.into_iter().collect();
            let mut reported: BTreeSet<String> = BTreeSet::new();
            for (file_id, field) in file_refs {
                if !public_set.contains(&file_id) && reported.insert(field.clone()) {
                    errors.push(FieldError::at(
                        index,
                        field,
                        "引用文件不存在或非公开（仅支持 visibility=public；公共素材上传由 M5-02 的 /admin/materials 提供）",
                    ));
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

async fn ensure_public_file(conn: &mut sqlx::PgConnection, file_id: i64) -> Result<(), AppError> {
    // P2-1：绑定侧对 files 行加 FOR KEY SHARE 锁，与删除侧 FOR UPDATE 互斥。
    let visibility: Option<String> =
        sqlx::query_scalar("SELECT visibility FROM files WHERE id = $1 FOR KEY SHARE")
            .bind(file_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
    if visibility.as_deref() != Some("public") {
        return Err(AppError::Validation(vec![FieldError::new(
            "image_file_id",
            "图片文件不存在或非公开（仅支持 visibility=public；公共素材上传由 M5-02 的 /admin/materials 提供）",
        )]));
    }
    Ok(())
}

async fn validate_slot_file(
    conn: &mut sqlx::PgConnection,
    input: &DecorationSlotInput,
) -> Result<(), AppError> {
    if let Some(file_id) = input.image_file_id {
        ensure_public_file(conn, file_id).await?;
    }
    Ok(())
}

/// 运营位查询：读取侧按同一规则过滤图片（仅 `files.visibility='public'` 才返回 `image_file_id`）。
fn slot_select(table: &str) -> String {
    format!(
        "SELECT t.id, t.title, \
                CASE WHEN f.visibility = 'public' THEN t.image_file_id ELSE NULL END AS image_file_id, \
                t.link_type, t.link_ref, t.sort_no, t.status, t.start_at, t.end_at, \
                t.created_at, t.updated_at \
           FROM {table} t LEFT JOIN files f ON f.id = t.image_file_id"
    )
}

/// 同名 slug 冲突：顺序与并发（含 DB 唯一约束 23505）统一 422 `VALIDATION_FAILED` + `details[].field=slug`。
fn slug_conflict() -> AppError {
    AppError::Validation(vec![FieldError::new("slug", "页面 slug 已存在")])
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code == "23505")
}

/// 公告槽位写入前做纯文本清洗（移除 HTML 标签与控制字符）；其他运营位保持既有口径。
fn slot_write_text(
    kind: DecorationSlotKind,
    input: &DecorationSlotInput,
) -> Result<(String, String), AppError> {
    if kind != DecorationSlotKind::Notice {
        return Ok((
            input.title.trim().to_owned(),
            input.link_ref.trim().to_owned(),
        ));
    }
    let title = sanitize_plain_text(input.title.trim(), 100);
    if title.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "title",
            "标题必填且不超过 100 字",
        )]));
    }
    let link_ref = sanitize_plain_text(input.link_ref.trim(), 500);
    if input.link_type != "none" && link_ref.trim().is_empty() {
        return Err(AppError::Validation(vec![FieldError::new(
            "link_ref",
            "非 none 链接必须填写 link_ref",
        )]));
    }
    Ok((title, link_ref))
}

fn slot_view(row: &sqlx::postgres::PgRow) -> Result<DecorationSlotView, AppError> {
    Ok(DecorationSlotView {
        slot_id: row.try_get("id").map_err(map_sqlx_error)?,
        title: row.try_get("title").map_err(map_sqlx_error)?,
        image_file_id: row.try_get("image_file_id").map_err(map_sqlx_error)?,
        link_type: row.try_get("link_type").map_err(map_sqlx_error)?,
        link_ref: row.try_get("link_ref").map_err(map_sqlx_error)?,
        sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
        status: row.try_get("status").map_err(map_sqlx_error)?,
        start_at: row.try_get("start_at").map_err(map_sqlx_error)?,
        end_at: row.try_get("end_at").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_error)?,
    })
}

/// 素材查询公共列（`materials` 关联 `files` 与 `material_groups`；M5-02/S9）。
const MATERIAL_SELECT: &str = "SELECT m.id AS material_id, m.file_id, m.name, m.kind, \
                               m.group_id, g.name AS group_name, m.created_by, m.created_at, \
                               f.visibility, f.mime, f.size_bytes, f.sha256, f.storage_key \
                          FROM materials m \
                          JOIN files f ON f.id = m.file_id \
                          LEFT JOIN material_groups g ON g.id = m.group_id";

fn material_view(row: &sqlx::postgres::PgRow) -> Result<MaterialView, AppError> {
    Ok(MaterialView {
        material_id: row.try_get("material_id").map_err(map_sqlx_error)?,
        file_id: row.try_get("file_id").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        kind: row.try_get("kind").map_err(map_sqlx_error)?,
        group_id: row.try_get("group_id").map_err(map_sqlx_error)?,
        group_name: row.try_get("group_name").map_err(map_sqlx_error)?,
        visibility: row.try_get("visibility").map_err(map_sqlx_error)?,
        mime: row.try_get("mime").map_err(map_sqlx_error)?,
        size_bytes: row.try_get("size_bytes").map_err(map_sqlx_error)?,
        sha256: row.try_get("sha256").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
}

/// 按 id 查素材分组（含组内素材数）。
async fn material_group_by_id(
    tx: &mut sqlx::PgConnection,
    group_id: i64,
) -> Result<Option<MaterialGroupView>, AppError> {
    let row = sqlx::query(
        "SELECT g.id AS group_id, g.name, g.sort_no, g.created_by, g.created_at,
                (SELECT count(*)::bigint FROM materials m WHERE m.group_id = g.id) AS material_count
           FROM material_groups g
          WHERE g.id = $1",
    )
    .bind(group_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(map_sqlx_error)?;
    row.as_ref().map(material_group_view).transpose()
}

fn material_group_view(row: &sqlx::postgres::PgRow) -> Result<MaterialGroupView, AppError> {
    Ok(MaterialGroupView {
        group_id: row.try_get("group_id").map_err(map_sqlx_error)?,
        name: row.try_get("name").map_err(map_sqlx_error)?,
        sort_no: row.try_get("sort_no").map_err(map_sqlx_error)?,
        material_count: row.try_get("material_count").map_err(map_sqlx_error)?,
        created_by: row.try_get("created_by").map_err(map_sqlx_error)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_error)?,
    })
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
