//! 多券叠加、分摊与回退计算（纯函数，无 IO）。
//!
//! 依据 PRD V1.4 §11.1（D-01 已拍板「一单多张、同一活动券每单限一张」）与
//! `docs/M2-方案与验收用例.md` §3.5：
//!
//! - **各券独立校验**：门槛只看该券自己覆盖的明细之和，不共享门槛、不合并计算；
//! - **抵扣顺序**：面额降序 → 到期早者优先 → 创建早者优先 → 实例 id 兜底，得到 `sort_no`；
//! - **总优惠上限**：每张券抵扣 ≤ 面额、≤ 其覆盖明细的剩余可优惠金额；每行跨券合计 ≤ 行金额；
//! - **分摊到分**：按行剩余可优惠金额占比、最大余数法分摊，尾差给余数大的行，同值按明细顺序；
//! - **回退**：按实付比例、`sort_no` 降序、单张上限 `min(面额, 已分摊)`，尾差归最后一张。
//!
//! 「券覆盖哪些明细」由调用方（marketing 模块）按 `coupon_levels`/`coupon_scopes`
//! 与行的 `coupon_allowed` 算好后传入，本模块只管金额与顺序，保证 M4 退款能直接复用。

use chrono::{DateTime, Utc};

/// 一张可选券（调用方已按等级/范围过滤，并给出覆盖明细下标）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouponCandidate {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub face_cent: i64,
    pub threshold_cent: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    /// 该券可覆盖的明细下标（已排除禁券行），可重复传入本模块做门槛与分摊。
    pub eligible_lines: Vec<usize>,
}

/// 一条待优惠明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouponLine {
    pub amount_cent: i64,
}

/// 已参与计算的券（含分摊明细）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedCoupon {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
    /// `(明细下标, 本券在该行的分摊额)`，只包含分摊额 > 0 的行。
    pub shares: Vec<(usize, i64)>,
}

/// 被拒绝的券（前端「我的优惠券」与报价 `unavailable_reason` 用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedCoupon {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub name: String,
    pub reason: String,
}

/// 一次多券计算的完整结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscountPlan {
    /// 按 `sort_no` 升序（1 起）。
    pub coupons: Vec<AppliedCoupon>,
    pub rejected: Vec<RejectedCoupon>,
    /// 总优惠 = Σ `coupons[].discount_cent`。
    pub discount_cent: i64,
    /// 每行跨券合计分摊额，长度等于明细数。
    pub line_shares: Vec<i64>,
}

/// 计算多券抵扣与分摊。
///
/// 门槛不满足或没有可用明细的券进 `rejected`，不参与抵扣，也不影响其它券的计算。
#[must_use]
pub fn plan_discount(candidates: &[CouponCandidate], lines: &[CouponLine]) -> DiscountPlan {
    let mut line_shares = vec![0_i64; lines.len()];
    let mut rejected = Vec::new();

    // 抵扣顺序：面额降序 → 到期早 → 创建早 → 实例 id 兜底（保证确定性）。
    let mut ordered: Vec<&CouponCandidate> = candidates.iter().collect();
    ordered.sort_by(|a, b| {
        b.face_cent
            .cmp(&a.face_cent)
            .then_with(|| a.expires_at.cmp(&b.expires_at))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.coupon_instance_id.cmp(&b.coupon_instance_id))
    });

    let mut coupons = Vec::new();
    for candidate in ordered {
        let eligible: Vec<usize> = candidate
            .eligible_lines
            .iter()
            .copied()
            .filter(|index| *index < lines.len() && lines[*index].amount_cent > 0)
            .collect();
        if eligible.is_empty() {
            rejected.push(RejectedCoupon {
                coupon_instance_id: candidate.coupon_instance_id,
                coupon_id: candidate.coupon_id,
                name: candidate.name.clone(),
                reason: "本单没有该券可用的商品".to_owned(),
            });
            continue;
        }

        // 门槛只看该券覆盖的明细金额之和（不共享门槛、不合并计算）。
        let eligible_sum: i64 = eligible.iter().map(|index| lines[*index].amount_cent).sum();
        if eligible_sum < candidate.threshold_cent {
            rejected.push(RejectedCoupon {
                coupon_instance_id: candidate.coupon_instance_id,
                coupon_id: candidate.coupon_id,
                name: candidate.name.clone(),
                reason: format!("还差 {} 分可用", candidate.threshold_cent - eligible_sum),
            });
            continue;
        }

        // 本券最多抵到「面额」与「覆盖明细剩余可优惠金额」的较小者。
        let remaining: i64 = eligible
            .iter()
            .map(|index| lines[*index].amount_cent - line_shares[*index])
            .sum();
        let discount = candidate.face_cent.min(eligible_sum).min(remaining);
        if discount <= 0 {
            rejected.push(RejectedCoupon {
                coupon_instance_id: candidate.coupon_instance_id,
                coupon_id: candidate.coupon_id,
                name: candidate.name.clone(),
                reason: "本单可优惠金额已被其它券抵扣完".to_owned(),
            });
            continue;
        }

        // 按行剩余可优惠金额占比、最大余数法分摊到分。
        let weights: Vec<(usize, i64)> = eligible
            .iter()
            .map(|index| (*index, lines[*index].amount_cent - line_shares[*index]))
            .filter(|(_, weight)| *weight > 0)
            .collect();
        let total_weight: i64 = weights.iter().map(|(_, weight)| *weight).sum();
        let shares = allocate(discount, &weights, total_weight);

        let mut applied = 0_i64;
        for (index, share) in &shares {
            line_shares[*index] += *share;
            applied += *share;
        }
        debug_assert_eq!(applied, discount, "分摊必须等于抵扣额");

        let sort_no = i32::try_from(coupons.len() + 1).unwrap_or(i32::MAX);
        coupons.push(AppliedCoupon {
            coupon_instance_id: candidate.coupon_instance_id,
            coupon_id: candidate.coupon_id,
            name: candidate.name.clone(),
            face_cent: candidate.face_cent,
            discount_cent: applied,
            sort_no,
            shares,
        });
    }

    let discount_cent = coupons.iter().map(|coupon| coupon.discount_cent).sum();
    DiscountPlan {
        coupons,
        rejected,
        discount_cent,
        line_shares,
    }
}

/// 最大余数法把 `amount` 分摊到各行，和恰好等于 `amount`。
fn allocate(amount: i64, weights: &[(usize, i64)], total_weight: i64) -> Vec<(usize, i64)> {
    debug_assert!(total_weight > 0);
    let mut shares: Vec<(usize, i64)> = weights
        .iter()
        .map(|(index, weight)| (*index, amount * *weight / total_weight))
        .collect();
    let allocated: i64 = shares.iter().map(|(_, share)| *share).sum();
    let mut rest = amount - allocated;

    // 余数大的先补 1 分；同余数按明细顺序（weights 已按明细顺序传入）。
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|a, b| {
        let ra = (amount * weights[*a].1) % total_weight;
        let rb = (amount * weights[*b].1) % total_weight;
        rb.cmp(&ra).then_with(|| weights[*a].0.cmp(&weights[*b].0))
    });
    let mut cursor = 0;
    while rest > 0 && !order.is_empty() {
        shares[order[cursor % order.len()]].1 += 1;
        rest -= 1;
        cursor += 1;
    }
    shares.retain(|(_, share)| *share > 0);
    shares
}

/// 订单券明细（回退计算输入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderCouponRow {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub face_cent: i64,
    pub discount_cent: i64,
    pub sort_no: i32,
    /// 回退后该券能否恢复 `available`（有效期与活动状态由调用方判定）。
    pub restorable: bool,
}

/// 单张券的回退结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouponRefundPlan {
    pub coupon_instance_id: i64,
    pub coupon_id: i64,
    pub sort_no: i32,
    pub refund_cent: i64,
    /// `available` 或 `expired`（M4 按它更新状态，M2 只计算不写库）。
    pub restored_status: &'static str,
}

/// 按实付比例、反向抵扣顺序计算券回退额。
///
/// `refund_cent` 是本次退款金额，`payable_cent` 是订单实付；退款 ≥ 实付视为整单退款。
/// 恒等式：`Σ refund_cent == round(总优惠 × refund / payable)`。
#[must_use]
pub fn plan_coupon_refund(
    rows: &[OrderCouponRow],
    payable_cent: i64,
    refund_cent: i64,
) -> Vec<CouponRefundPlan> {
    if rows.is_empty() || payable_cent <= 0 || refund_cent <= 0 {
        return Vec::new();
    }
    let refund = refund_cent.min(payable_cent);
    let total_discount: i64 = rows.iter().map(|row| row.discount_cent).sum();
    if total_discount <= 0 {
        return Vec::new();
    }
    let target = round_ratio(total_discount, refund, payable_cent);

    // 反向抵扣顺序：sort_no 降序。
    let mut ordered: Vec<&OrderCouponRow> = rows.iter().collect();
    ordered.sort_by(|a, b| b.sort_no.cmp(&a.sort_no));

    let mut plans: Vec<CouponRefundPlan> = ordered
        .iter()
        .map(|row| {
            let cap = row.face_cent.min(row.discount_cent);
            let refund_i = round_ratio(row.discount_cent, refund, payable_cent).min(cap);
            CouponRefundPlan {
                coupon_instance_id: row.coupon_instance_id,
                coupon_id: row.coupon_id,
                sort_no: row.sort_no,
                refund_cent: refund_i,
                restored_status: if row.restorable {
                    "available"
                } else {
                    "expired"
                },
            }
        })
        .collect();

    // 尾差归最后一张（仍不超过单张上限），保证总和等于 target。
    let mut diff = target - plans.iter().map(|plan| plan.refund_cent).sum::<i64>();
    let last = plans.len() - 1;
    let last_cap = ordered[last].face_cent.min(ordered[last].discount_cent);
    match diff.cmp(&0) {
        std::cmp::Ordering::Greater => {
            let room = last_cap - plans[last].refund_cent;
            let add = diff.min(room);
            plans[last].refund_cent += add;
            diff -= add;
            // 最后一张装不下时按顺序往前补，绝不超出各自的 min(面额, 分摊)。
            let mut cursor = last;
            while diff > 0 && cursor > 0 {
                cursor -= 1;
                let cap = ordered[cursor].face_cent.min(ordered[cursor].discount_cent);
                let room = cap - plans[cursor].refund_cent;
                let add = diff.min(room.max(0));
                plans[cursor].refund_cent += add;
                diff -= add;
            }
        }
        std::cmp::Ordering::Less => {
            let cut = (-diff).min(plans[last].refund_cent);
            plans[last].refund_cent -= cut;
        }
        std::cmp::Ordering::Equal => {}
    }

    plans
}

/// `value × numerator / denominator` 四舍五入（整数运算，不引入浮点）。
fn round_ratio(value: i64, numerator: i64, denominator: i64) -> i64 {
    debug_assert!(denominator > 0);
    let scaled = i128::from(value) * i128::from(numerator);
    let half = i128::from(denominator) / 2;
    i64::try_from((scaled + half) / i128::from(denominator)).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32) -> DateTime<Utc> {
        chrono::TimeZone::with_ymd_and_hms(&Utc, 2026, 12, day, 0, 0, 0).unwrap()
    }

    fn candidate(
        id: i64,
        coupon_id: i64,
        face: i64,
        threshold: i64,
        lines: Vec<usize>,
    ) -> CouponCandidate {
        CouponCandidate {
            coupon_instance_id: id,
            coupon_id,
            name: format!("券{id}"),
            face_cent: face,
            threshold_cent: threshold,
            expires_at: at(31),
            created_at: at(1),
            eligible_lines: lines,
        }
    }

    #[test]
    fn three_coupons_follow_face_desc_and_allocate_to_coupon_lines_only() {
        // U67：12000 + 10000 可券、9000 禁券；满 200 减 30 / 满 100 减 10 / 满 50 减 5。
        let lines = [
            CouponLine {
                amount_cent: 12_000,
            },
            CouponLine {
                amount_cent: 10_000,
            },
            CouponLine { amount_cent: 9_000 },
        ];
        let candidates = [
            candidate(11, 101, 3_000, 20_000, vec![0, 1]),
            candidate(12, 102, 1_000, 10_000, vec![0, 1]),
            candidate(13, 103, 500, 5_000, vec![0, 1]),
        ];
        let plan = plan_discount(&candidates, &lines);
        assert_eq!(plan.discount_cent, 4_500);
        assert_eq!(
            plan.coupons
                .iter()
                .map(|coupon| (coupon.coupon_instance_id, coupon.sort_no))
                .collect::<Vec<_>>(),
            vec![(11, 1), (12, 2), (13, 3)]
        );
        assert_eq!(plan.line_shares, vec![2_454, 2_046, 0]);
        assert_eq!(plan.rejected, Vec::new());
    }

    #[test]
    fn threshold_is_independent_per_coupon() {
        // U33：禁券行不计入门槛；满 200 减 20 差 80 元。
        let lines = [
            CouponLine {
                amount_cent: 12_000,
            },
            CouponLine { amount_cent: 9_000 },
        ];
        let plan = plan_discount(&[candidate(1, 1, 2_000, 20_000, vec![0])], &lines);
        assert_eq!(plan.discount_cent, 0);
        assert_eq!(plan.rejected.len(), 1);
        assert!(plan.rejected[0].reason.contains("8000"));
    }

    #[test]
    fn per_line_share_never_exceeds_line_amount() {
        // 两张券都覆盖同一行：第二张只能吃到剩下的金额。
        let lines = [CouponLine { amount_cent: 1_000 }];
        let plan = plan_discount(
            &[
                candidate(1, 1, 800, 0, vec![0]),
                candidate(2, 2, 800, 0, vec![0]),
            ],
            &lines,
        );
        assert_eq!(plan.discount_cent, 1_000);
        assert_eq!(plan.line_shares, vec![1_000]);
        assert_eq!(plan.coupons[1].discount_cent, 200);
    }

    #[test]
    fn remainder_goes_to_first_line_on_tie() {
        // 3 分按 1:1:1 分摊，尾差给余数相同里的先出现行。
        let lines = [
            CouponLine { amount_cent: 1_000 },
            CouponLine { amount_cent: 1_000 },
            CouponLine { amount_cent: 1_000 },
        ];
        let plan = plan_discount(&[candidate(1, 1, 100, 0, vec![0, 1, 2])], &lines);
        assert_eq!(plan.line_shares, vec![34, 33, 33]);
    }

    #[test]
    fn refund_follows_reverse_sort_order_and_rounding_identity() {
        // U69：实付 26500，退 7954 → Σ 退回 = round(4500 × 7954 / 26500) = 1351。
        let rows = [
            OrderCouponRow {
                coupon_instance_id: 11,
                coupon_id: 101,
                face_cent: 3_000,
                discount_cent: 2_400,
                sort_no: 1,
                restorable: true,
            },
            OrderCouponRow {
                coupon_instance_id: 12,
                coupon_id: 102,
                face_cent: 1_000,
                discount_cent: 1_500,
                sort_no: 2,
                restorable: true,
            },
            OrderCouponRow {
                coupon_instance_id: 13,
                coupon_id: 103,
                face_cent: 500,
                discount_cent: 600,
                sort_no: 3,
                restorable: false,
            },
        ];
        let plan = plan_coupon_refund(&rows, 26_500, 7_954);
        let total: i64 = plan.iter().map(|item| item.refund_cent).sum();
        assert_eq!(total, 1_351);
        // 反向顺序：sort_no 3 → 2 → 1
        assert_eq!(
            plan.iter().map(|item| item.sort_no).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        // 单张不超过 min(面额, 分摊)
        assert!(plan[0].refund_cent <= 500);
        assert_eq!(plan[0].restored_status, "expired");
    }

    #[test]
    fn full_refund_returns_total_discount() {
        let rows = [OrderCouponRow {
            coupon_instance_id: 1,
            coupon_id: 1,
            face_cent: 500,
            discount_cent: 500,
            sort_no: 1,
            restorable: true,
        }];
        let plan = plan_coupon_refund(&rows, 5_000, 5_000);
        assert_eq!(plan[0].refund_cent, 500);
        assert_eq!(plan[0].restored_status, "available");
    }
}
