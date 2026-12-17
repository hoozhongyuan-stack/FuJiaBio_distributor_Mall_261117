//! 金额与数量。
//!
//! 金额一律 `bigint` 分（`*_cent`），数量一律基础单位（PRD §6.2、ADR-001 D6），
//! 禁止浮点参与金额运算。

use serde::{Deserialize, Serialize};

/// 金额，单位：分。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Money(i64);

impl Money {
    pub const ZERO: Self = Self(0);

    #[must_use]
    pub const fn from_cent(cent: i64) -> Self {
        Self(cent)
    }

    #[must_use]
    pub const fn cent(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.0.checked_add(other.0).map(Self)
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.0.checked_sub(other.0).map(Self)
    }

    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl std::fmt::Display for Money {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 负数不能丢符号：-5 分是「-0.05」而不是「0.05」。
        // 用 unsigned_abs 避免 i64::MIN 取绝对值溢出。
        let cent = self.0;
        let sign = if cent.is_negative() { "-" } else { "" };
        let abs = cent.unsigned_abs();
        write!(f, "{sign}{}.{:02}", abs / 100, abs % 100)
    }
}

/// 数量，单位：基础单位（瓶/只等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Quantity(i64);

impl Quantity {
    #[must_use]
    pub const fn new(qty: i64) -> Self {
        Self(qty)
    }

    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    #[must_use]
    pub const fn is_positive(self) -> bool {
        self.0 > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_formats_as_yuan_with_two_decimals() {
        assert_eq!(Money::from_cent(325).to_string(), "3.25");
        assert_eq!(Money::from_cent(780000).to_string(), "7800.00");
        assert_eq!(Money::from_cent(0).to_string(), "0.00");
    }

    #[test]
    fn negative_money_keeps_sign() {
        // 退款、调账、差额都会出现负数；符号丢了就是账实不符。
        assert_eq!(Money::from_cent(-5).to_string(), "-0.05");
        assert_eq!(Money::from_cent(-99).to_string(), "-0.99");
        assert_eq!(Money::from_cent(-100).to_string(), "-1.00");
        assert_eq!(Money::from_cent(-105).to_string(), "-1.05");
        assert_eq!(Money::from_cent(-780000).to_string(), "-7800.00");
    }

    #[test]
    fn extreme_money_does_not_panic() {
        assert!(Money::from_cent(i64::MIN).to_string().starts_with('-'));
        assert_eq!(
            Money::from_cent(i64::MAX).to_string(),
            "92233720368547758.07"
        );
    }

    #[test]
    fn money_addition_is_checked() {
        assert_eq!(
            Money::from_cent(1).checked_add(Money::from_cent(2)),
            Some(Money::from_cent(3))
        );
        assert_eq!(
            Money::from_cent(i64::MAX).checked_add(Money::from_cent(1)),
            None
        );
    }

    #[test]
    fn quantity_positive_check() {
        assert!(Quantity::new(1).is_positive());
        assert!(!Quantity::new(0).is_positive());
    }
}
