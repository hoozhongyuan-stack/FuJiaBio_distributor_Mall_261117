//! 时钟与业务日期。
//!
//! 单据号里的日期是**店铺时区的业务日期**，不是 UTC 日期：UTC+8 的店在本地 00:30 下单时，
//! 用 UTC 会记成前一天，导致单号与对账口径错位。因此时间源与店铺时区都是显式依赖，
//! 由用例层注入，测试里可以给定「此刻」与偏移。

use chrono::{DateTime, FixedOffset, NaiveDate, Utc};

/// 时间源端口。生产用 [`SystemClock`]，测试用固定时刻。
pub trait Clock: Send + Sync + std::fmt::Debug {
    fn now(&self) -> DateTime<Utc>;
}

/// 系统时钟。
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// 可注入测试时钟（`advance` 推进，无需真实 sleep）。
#[derive(Debug)]
pub struct MockClock {
    current: std::sync::Mutex<DateTime<Utc>>,
}

impl MockClock {
    #[must_use]
    pub fn new(start: DateTime<Utc>) -> Self {
        Self {
            current: std::sync::Mutex::new(start),
        }
    }

    pub fn advance(&self, delta: chrono::Duration) {
        let mut guard = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard += delta;
    }

    pub fn set(&self, ts: DateTime<Utc>) {
        let mut guard = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = ts;
    }
}

impl Clock for MockClock {
    fn now(&self) -> DateTime<Utc> {
        *self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// 店铺时区（业务日期口径）。
///
/// 单商户部署固定一个时区；中国区无夏令时，用固定偏移表达即可，
/// 偏移由配置 `SHOP_TZ_OFFSET_MINUTES` 注入（默认 +480 分钟 = UTC+8）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShopTimeZone {
    offset: FixedOffset,
}

impl ShopTimeZone {
    /// 由 UTC 偏移分钟数构造；超出 ±24h 视为非法配置。
    #[must_use]
    pub fn from_offset_minutes(minutes: i32) -> Option<Self> {
        let seconds = minutes.checked_mul(60)?;
        FixedOffset::east_opt(seconds).map(|offset| Self { offset })
    }

    /// 默认店铺时区：UTC+8。
    #[must_use]
    pub fn default_cn() -> Self {
        Self::from_offset_minutes(8 * 60).expect("UTC+8 是合法偏移")
    }

    /// 把某一时刻折算成店铺时区下的业务日期。
    #[must_use]
    pub fn business_date(&self, instant: DateTime<Utc>) -> NaiveDate {
        instant.with_timezone(&self.offset).date_naive()
    }

    /// 店铺时区相对 UTC 的偏移分钟数（损耗指标按店铺时区归集自然月时用）。
    #[must_use]
    pub fn offset_minutes(&self) -> i32 {
        self.offset.local_minus_utc() / 60
    }

    /// 某一业务日在店铺时区的起点（00:00:00）对应的 UTC 时刻。
    ///
    /// 用于把业务日筛选转成 `[from_start, to_next_start)` 的 UTC 区间，避免依赖
    /// 数据库会话时区做 `timestamptz::date` 换算（评审 P2 #4）。
    #[must_use]
    pub fn business_day_start_utc(&self, date: NaiveDate) -> Option<DateTime<Utc>> {
        let local_midnight = date.and_hms_opt(0, 0, 0)?;
        let utc_midnight =
            local_midnight - chrono::Duration::seconds(i64::from(self.offset.local_minus_utc()));
        Some(DateTime::from_naive_utc_and_offset(utc_midnight, Utc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(raw: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(raw)
            .expect("合法时间")
            .with_timezone(&Utc)
    }

    #[test]
    fn business_date_uses_shop_timezone_not_utc() {
        let tz = ShopTimeZone::default_cn();

        // UTC 2026-12-17 16:30 → 店铺时区 2026-12-18 00:30
        assert_eq!(
            tz.business_date(utc("2026-12-17T16:30:00Z")),
            NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
        );
        // UTC 2026-12-17 15:59 → 店铺时区 2026-12-17 23:59
        assert_eq!(
            tz.business_date(utc("2026-12-17T15:59:00Z")),
            NaiveDate::from_ymd_opt(2026, 12, 17).unwrap()
        );
    }

    #[test]
    fn rejects_out_of_range_offsets() {
        assert!(ShopTimeZone::from_offset_minutes(25 * 60).is_none());
        assert!(ShopTimeZone::from_offset_minutes(-25 * 60).is_none());
        assert!(ShopTimeZone::from_offset_minutes(0).is_some());
    }

    #[test]
    fn business_day_start_uses_shop_timezone() {
        let tz = ShopTimeZone::default_cn();
        let day = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        // 店铺时区 2026-12-18 00:00 = UTC 2026-12-17 16:00
        assert_eq!(
            tz.business_day_start_utc(day),
            Some(utc("2026-12-17T16:00:00Z"))
        );
    }
}
