//! 移动加权平均成本分摊（唯一实现）。
//!
//! 出库结转（M3-02）与退货回库（M4 `0008`）都必须调用本函数，禁止各写一套：
//! 两处口径不一致会直接表现为「出库结转金额 ≠ 退货回补金额」，账实对不上。
//!
//! 口径（PRD §6.4、`design/state-machines.md` §7）：
//! - 单位成本 = 该仓当前 `cost_value / on_hand`（移动加权平均），8 位小数；
//! - 普通出库：`amount = round8(cost_value × qty / on_hand)`，残余留在余额里；
//! - **出清**（`qty = on_hand`）：`amount` 必须**恰好等于** `cost_value`，
//!   使扣减后 `cost_value = 0`，满足库层 `CHECK ((on_hand = 0) = (cost_value = 0))`；
//! - 浮点一律不用：调用方拿到的是 `Decimal`（对应库内 `numeric(28,8)`），
//!   由 sqlx 直接绑定，不经过 `f64`。
//!
//! 唯一的兜底：非出清时若四舍五入把 `amount` 抹到等于 `cost_value`，
//! 会把「还有库存」的余额压成 0 金额并触发上面那条 CHECK；
//! 此时按最小刻度 1e-8 回退，保证 `on_hand > 0 ⇒ cost_value > 0`。

use rust_decimal::Decimal;

/// 成本小数位（与 `numeric(28,8)` 一致）。
pub const COST_SCALE: u32 = 8;

/// 一次结转的成本结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CostAllocation {
    /// 单位成本（元，8 位小数）。
    pub unit_cost: Decimal,
    /// 本次结转金额（元，8 位小数）。
    pub amount: Decimal,
}

/// 按移动加权平均分摊一次出库/回库成本。
///
/// 返回 `None` 表示入参不成立（数量非正、库存为 0、结转量超过在手量），
/// 调用方必须把它当作账实异常显式失败，而不是当成 0 成本放过。
#[must_use]
pub fn allocate(qty: i64, on_hand: i64, cost_value: Decimal) -> Option<CostAllocation> {
    if qty <= 0 || on_hand <= 0 || qty > on_hand {
        return None;
    }
    let qty_dec = Decimal::from(qty);
    let on_hand_dec = Decimal::from(on_hand);
    let cost_value = cost_value.max(Decimal::ZERO);

    // 出清：金额一次结平，避免留下「库存 0、金额 1e-8」的脏余额。
    if qty == on_hand {
        return Some(CostAllocation {
            unit_cost: (cost_value / qty_dec).round_dp(COST_SCALE),
            amount: cost_value,
        });
    }

    let mut amount = (cost_value * qty_dec / on_hand_dec).round_dp(COST_SCALE);
    if cost_value - amount <= Decimal::ZERO {
        // 四舍五入吃掉了全部余额金额：回退一个最小刻度，保住 CHECK 不变式。
        amount = cost_value - Decimal::new(1, COST_SCALE);
        if amount < Decimal::ZERO {
            amount = Decimal::ZERO;
        }
    }

    Some(CostAllocation {
        unit_cost: (amount / qty_dec).round_dp(COST_SCALE),
        amount,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::prelude::FromPrimitive;

    fn dec(value: f64) -> Decimal {
        Decimal::from_f64(value).expect("测试常量可精确表示")
    }

    /// 两次入库后的加权平均：24 瓶 / 78.00 元 → 单位成本 3.25。
    #[test]
    fn uses_weighted_average_of_two_receipts() {
        let out = allocate(12, 24, dec(78.0)).expect("可结转");
        assert_eq!(out.unit_cost, dec(3.25));
        assert_eq!(out.amount, dec(39.0));
        // 剩余 12 瓶、39.00 元，均价不变。
        let rest = allocate(12, 12, dec(78.0) - out.amount).expect("整单出清");
        assert_eq!(rest.amount, dec(39.0));
        assert_eq!(rest.unit_cost, dec(3.25));
    }

    /// 出清必须把金额一次结平（U125）：12 瓶 / 39.00 元 → 金额 39.00，余额归零。
    #[test]
    fn clearing_takes_whole_cost_value() {
        let out = allocate(12, 12, dec(39.0)).expect("可结转");
        assert_eq!(out.amount, dec(39.0));
        assert_eq!(out.unit_cost, dec(3.25));
        let residual = dec(39.0) - out.amount;
        assert_eq!(residual, Decimal::ZERO);
    }

    /// 小数精度：10.00 元 / 7 瓶，出 3 瓶 → 金额 4.28571429，8 位小数不丢精度。
    #[test]
    fn keeps_eight_decimal_places() {
        let out = allocate(3, 7, dec(10.0)).expect("可结转");
        assert_eq!(out.amount.to_string(), "4.28571429");
        assert_eq!(out.unit_cost.to_string(), "1.42857143");
        assert_eq!(
            (dec(10.0) - out.amount).to_string(),
            "5.71428571",
            "残余金额必须留在余额里"
        );
    }

    /// 四舍五入不得把「还有库存」的余额压成 0 金额（否则触发 CHECK）。
    #[test]
    fn never_zeroes_cost_value_while_stock_remains() {
        let tiny = Decimal::new(1, COST_SCALE); // 0.00000001
        let out = allocate(2, 3, tiny).expect("可结转");
        assert!(out.amount < tiny, "回退后金额必须小于余额金额");
        assert!(tiny - out.amount > Decimal::ZERO, "余额金额不得为 0");
    }

    #[test]
    fn rejects_impossible_inputs() {
        assert!(allocate(0, 10, dec(1.0)).is_none());
        assert!(allocate(11, 10, dec(1.0)).is_none(), "超出手在量");
        assert!(allocate(1, 0, Decimal::ZERO).is_none(), "无库存");
    }
}
