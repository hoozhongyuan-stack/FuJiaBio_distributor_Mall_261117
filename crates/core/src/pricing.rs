//! 取价顺序与批量改价的纯计算（无 IO）。
//!
//! 依据 PRD §5.2：同一客户、商品规格和销售单位依次取
//! **客户专属价（一客一价）→ 指定金额的等级价 → 按默认折扣计算的等级价 → 基础价**。
//! 按优先级取值，不自动挑最低价，也不从箱价反推单瓶价；
//! 自动等级价 = 基础价 × 折数 ÷ 10，四舍五入到分。
//!
//! 本模块只做金额运算，不读库、不拼 SQL；取价的数据来源由 `pricing` 模块的
//! repository 端口提供，规则在这里只实现一次（M1 起自主与代客共用）。

use crate::error::FieldError;
use crate::money::Money;

/// 价格来源。字面量与 `contracts/openapi.yaml` 的 `price_source` 枚举一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceSource {
    /// 一客一价（客户专属价）。
    Customer,
    /// 指定金额的等级价。
    LevelFixed,
    /// 按等级默认折扣自动计算。
    LevelDiscount,
    /// 基础价回退。
    Base,
}

impl PriceSource {
    /// 全部取值，供契约一致性测试遍历。
    pub const ALL: [Self; 4] = [
        Self::Customer,
        Self::LevelFixed,
        Self::LevelDiscount,
        Self::Base,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::LevelFixed => "level_fixed",
            Self::LevelDiscount => "level_discount",
            Self::Base => "base",
        }
    }

    #[must_use]
    pub fn from_literal(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.as_str() == raw)
    }
}

impl std::fmt::Display for PriceSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一次取价的结果：金额 + 来源 + 该来源的用券开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedPrice {
    pub amount: Money,
    pub source: PriceSource,
    pub coupon_allowed: bool,
}

/// 批量改价方式（C11）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkPriceMode {
    /// 相对当前生效等级价打折，如 9 折 = 9000。
    Discount { discount_bps: i32 },
    /// 每个销售单位减固定金额（分）。
    Decrease { amount_cent: i64 },
    /// 直接指定金额（分）。
    Fixed { amount_cent: i64 },
}

impl BulkPriceMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Discount { .. } => "discount",
            Self::Decrease { .. } => "decrease",
            Self::Fixed { .. } => "fixed",
        }
    }
}

/// 折扣上限：10 折 = 1000（10 折表示原价）。
pub const MAX_DISCOUNT_BPS: i32 = 1000;

/// 按折扣计算价格（四舍五入到分，正数 half-up）。
///
/// `discount_bps` 的取值域是 `1..=1000`，与 `customer_levels.discount_bps` 一致。
pub fn apply_discount(amount: Money, discount_bps: i32) -> Result<Money, Vec<FieldError>> {
    if !(1..=MAX_DISCOUNT_BPS).contains(&discount_bps) {
        return Err(vec![FieldError::new(
            "discount_bps",
            "折扣必须在 1 到 1000 之间（10 折 = 1000）",
        )]);
    }
    if amount.cent() <= 0 {
        return Err(vec![FieldError::new("amount_cent", "金额必须大于零")]);
    }

    // 先乘后除，全程整数；+5000 实现四舍五入到分。
    let numerator = i128::from(amount.cent()) * i128::from(discount_bps);
    let rounded = (numerator + 5_000) / 10_000;
    let cent = i64::try_from(rounded)
        .map_err(|_| vec![FieldError::new("amount_cent", "金额超出可表示范围")])?;
    if cent <= 0 {
        return Err(vec![FieldError::new(
            "amount_cent",
            "折扣后金额必须大于零",
        )]);
    }
    Ok(Money::from_cent(cent))
}

/// 取价：客户专属价 → 指定等级价 → 自动等级价 → 基础价。
///
/// `level_fixed` 为 `None` 表示等级价按默认折扣自动计算（C11「清空即恢复自动计算」）。
pub fn resolve_price(
    base: Money,
    level_fixed: Option<Money>,
    level_coupon_allowed: bool,
    level_discount_bps: i32,
    customer: Option<(Money, bool)>,
) -> Result<ResolvedPrice, Vec<FieldError>> {
    if base.cent() <= 0 {
        return Err(vec![FieldError::new(
            "base_price_cent",
            "基础价必须大于零",
        )]);
    }

    if let Some((amount, coupon_allowed)) = customer {
        return Ok(ResolvedPrice {
            amount,
            source: PriceSource::Customer,
            coupon_allowed,
        });
    }

    if let Some(amount) = level_fixed {
        return Ok(ResolvedPrice {
            amount,
            source: PriceSource::LevelFixed,
            coupon_allowed: level_coupon_allowed,
        });
    }

    // 等级折扣固定为 10 折（1000）时，自动等级价与基础价同额；来源仍如实标注
    // level_discount，便于账单核对「取的是哪一级价格」。
    let amount = apply_discount(base, level_discount_bps)?;
    Ok(ResolvedPrice {
        amount,
        source: PriceSource::LevelDiscount,
        coupon_allowed: level_coupon_allowed,
    })
}

/// 批量改价的新金额：基数固定为「当前生效的等级价」，不把活动价/专属价当原值。
///
/// 返回 `Ok(None)` 表示该行应跳过（新金额非正，无法写入 `customer_prices`）。
pub fn bulk_price(
    level_amount: Money,
    mode: BulkPriceMode,
) -> Result<Option<Money>, Vec<FieldError>> {
    let result = match mode {
        BulkPriceMode::Discount { discount_bps } => {
            apply_discount(level_amount, discount_bps)?
        }
        BulkPriceMode::Decrease { amount_cent } => {
            if amount_cent <= 0 {
                return Err(vec![FieldError::new(
                    "amount_cent",
                    "批量减额必须大于零",
                )]);
            }
            Money::from_cent(level_amount.cent() - amount_cent)
        }
        BulkPriceMode::Fixed { amount_cent } => {
            if amount_cent <= 0 {
                return Err(vec![FieldError::new("amount_cent", "指定金额必须大于零")]);
            }
            Money::from_cent(amount_cent)
        }
    };

    if result.cent() <= 0 {
        return Ok(None);
    }
    Ok(Some(result))
}

/// 估重（C15）：基础单位重量 × 换算数 × 数量；重量未配置时返回 `None`（显示「—」）。
///
/// 用 `i64` 千克的千分之一做整数运算，不引入浮点。
pub fn estimated_weight_gram(
    weight_kg_milli: Option<i64>,
    factor_to_base: i64,
    qty: i64,
) -> Option<i64> {
    let weight = weight_kg_milli?;
    if factor_to_base <= 0 || qty <= 0 {
        return None;
    }
    weight.checked_mul(factor_to_base)?.checked_mul(qty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_is_customer_then_fixed_then_discount_then_base() {
        let base = Money::from_cent(10_000);

        // U20：专属 82 元优先于指定 85 元与 9 折 90 元。
        let with_customer = resolve_price(
            base,
            Some(Money::from_cent(8_500)),
            true,
            900,
            Some((Money::from_cent(8_200), false)),
        )
        .unwrap();
        assert_eq!(with_customer.amount, Money::from_cent(8_200));
        assert_eq!(with_customer.source, PriceSource::Customer);
        assert!(!with_customer.coupon_allowed);

        // 清空专属价 → 指定等级价 85。
        let without_customer = resolve_price(
            base,
            Some(Money::from_cent(8_500)),
            true,
            900,
            None,
        )
        .unwrap();
        assert_eq!(without_customer.amount, Money::from_cent(8_500));
        assert_eq!(without_customer.source, PriceSource::LevelFixed);

        // 再清空指定等级价 → 自动 9 折 90。
        let auto = resolve_price(base, None, true, 900, None).unwrap();
        assert_eq!(auto.amount, Money::from_cent(9_000));
        assert_eq!(auto.source, PriceSource::LevelDiscount);

        // 10 折 → 原价 100。
        let ten = resolve_price(base, None, true, 1000, None).unwrap();
        assert_eq!(ten.amount, base);
        assert_eq!(ten.source, PriceSource::LevelDiscount);
    }

    #[test]
    fn discount_rounds_half_up_to_cent() {
        // 5 元 9 折 = 4.50
        assert_eq!(
            apply_discount(Money::from_cent(500), 900).unwrap(),
            Money::from_cent(450)
        );
        // 52 元 9 折 = 46.80，PRD §5.4 验收 1
        assert_eq!(
            apply_discount(Money::from_cent(5_200), 900).unwrap(),
            Money::from_cent(4_680)
        );
        // 1 分 9 折 = 0.9 分 → 1 分（half-up），不是 0 分。
        assert_eq!(
            apply_discount(Money::from_cent(1), 900).unwrap(),
            Money::from_cent(1)
        );
        // 5 分 5 折 = 2.5 分 → 3 分
        assert_eq!(
            apply_discount(Money::from_cent(5), 500).unwrap(),
            Money::from_cent(3)
        );
    }

    #[test]
    fn discount_out_of_range_is_rejected() {
        for bad in [0, -1, 1001] {
            assert!(
                apply_discount(Money::from_cent(100), bad).is_err(),
                "{bad} 应被拒绝"
            );
        }
        assert!(apply_discount(Money::ZERO, 900).is_err());
    }

    #[test]
    fn zero_fixed_level_price_is_treated_as_unset() {
        // 0001 约束 amount_cent > 0，因此「清空」就是 NULL → None，由调用方传 None。
        let resolved = resolve_price(Money::from_cent(1_000), None, true, 1000, None).unwrap();
        assert_eq!(resolved.source, PriceSource::LevelDiscount);
        assert_eq!(resolved.amount, Money::from_cent(1_000));
    }

    #[test]
    fn bulk_price_is_relative_to_level_price_and_never_non_positive() {
        let level = Money::from_cent(5_000);
        assert_eq!(
            bulk_price(level, BulkPriceMode::Discount { discount_bps: 900 })
                .unwrap()
                .unwrap(),
            Money::from_cent(4_500)
        );
        assert_eq!(
            bulk_price(level, BulkPriceMode::Decrease { amount_cent: 300 })
                .unwrap()
                .unwrap(),
            Money::from_cent(4_700)
        );
        assert_eq!(
            bulk_price(level, BulkPriceMode::Fixed { amount_cent: 4_200 })
                .unwrap()
                .unwrap(),
            Money::from_cent(4_200)
        );
        // 减额超过等级价：该行跳过而不是写入 0/负数（customer_prices 约束 amount_cent > 0）。
        assert_eq!(
            bulk_price(Money::from_cent(100), BulkPriceMode::Decrease { amount_cent: 300 })
                .unwrap(),
            None
        );
        assert!(
            bulk_price(level, BulkPriceMode::Fixed { amount_cent: 0 }).is_err(),
            "指定金额必须大于零"
        );
    }

    #[test]
    fn price_source_literals_are_stable() {
        assert_eq!(
            PriceSource::ALL.map(PriceSource::as_str),
            ["customer", "level_fixed", "level_discount", "base"]
        );
        for source in PriceSource::ALL {
            assert_eq!(PriceSource::from_literal(source.as_str()), Some(source));
        }
        assert_eq!(PriceSource::from_literal("activity"), None);
    }

    #[test]
    fn estimated_weight_is_none_when_weight_missing() {
        // 未配置重量显示「—」，不是 0（C15）。
        assert_eq!(estimated_weight_gram(None, 12, 3), None);
        // 0.5kg × 12 瓶 × 2 箱 = 12kg = 12_000g
        assert_eq!(estimated_weight_gram(Some(500), 12, 2), Some(12_000));
        assert_eq!(estimated_weight_gram(Some(500), 0, 2), None);
        assert_eq!(estimated_weight_gram(Some(500), 12, 0), None);
    }
}
