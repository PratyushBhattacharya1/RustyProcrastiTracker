//! The packed day numbers the C++ app stores, and the calendar math to step through them.

use std::fmt;

/// Every month counts as 32 days and every year as 512 in a packed day number.
const MONTH_FACTOR: i32 = 32;
const YEAR_FACTOR: i32 = 512;
/// Packed day numbers count years from this one.
pub const YEAR_BASE: i32 = 2000;
/// The last year a packed day number can hold: 127 * 512 + 12 * 32 + 31 still fits in 16 bits.
pub const YEAR_MAX: i32 = YEAR_BASE + 127;

/// A calendar day packed the way the C++ `dayordering()` does it:
/// `day + month * 32 + (year - 2000) * 512`.
///
/// Packed values sort in date order, but they have gaps (every month has room for
/// 32 days), so stepping from one day to the next has to go through a real date:
/// use [`DayStamp::add_days`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DayStamp(pub u16);

impl DayStamp {
    /// Packs a valid calendar date in the years 2000 to 2127, or returns `None`.
    pub fn from_ymd(year: i32, month: u32, day: u32) -> Option<DayStamp> {
        if !(YEAR_BASE..=YEAR_MAX).contains(&year)
            || !(1..=12).contains(&month)
            || day < 1
            || day > days_in_month(year, month)
        {
            return None;
        }
        Some(Self::pack_unchecked(year, month as i32, day as i32))
    }

    /// Packs any numbers the way the C++ code does, including its wrap into 16 bits.
    /// Old (version 4 and below) files store raw `SYSTEMTIME`s that get packed with this.
    pub fn pack_unchecked(year: i32, month: i32, day: i32) -> DayStamp {
        let packed = day
            .wrapping_add(month.wrapping_mul(MONTH_FACTOR))
            .wrapping_add(year.wrapping_sub(YEAR_BASE).wrapping_mul(YEAR_FACTOR));
        DayStamp(packed as u16)
    }

    /// Unpacks into `(year, month, day)`, the way the C++ `createsystime()` does.
    /// The result is only a real date if the stamp was made from one.
    pub fn ymd(self) -> (i32, u32, u32) {
        let packed = i32::from(self.0);
        let year = packed / YEAR_FACTOR;
        let month = (packed - year * YEAR_FACTOR) / MONTH_FACTOR;
        let day = packed - year * YEAR_FACTOR - month * MONTH_FACTOR;
        (year + YEAR_BASE, month as u32, day as u32)
    }

    /// True if the stamp unpacks to a real calendar date.
    pub fn is_valid(self) -> bool {
        let (y, m, d) = self.ymd();
        Self::from_ymd(y, m, d) == Some(self)
    }

    /// The stamp `days` days later (or earlier, if negative), or `None` if this stamp is
    /// not a real date or the result falls outside the years 2000 to 2127.
    pub fn add_days(self, days: i64) -> Option<DayStamp> {
        let (y, m, d) = self.ymd();
        if !self.is_valid() {
            return None;
        }
        let (y, m, d) = civil_from_days(days_from_civil(y, m, d) + days);
        Self::from_ymd(y, m, d)
    }

    /// Days since 1970-01-01, or `None` if this stamp is not a real date.
    pub fn to_unix_days(self) -> Option<i64> {
        let (y, m, d) = self.ymd();
        self.is_valid().then(|| days_from_civil(y, m, d))
    }

    /// The stamp for a count of days since 1970-01-01, if it falls in the years 2000 to 2127.
    pub fn from_unix_days(days: i64) -> Option<DayStamp> {
        let (y, m, d) = civil_from_days(days);
        Self::from_ymd(y, m, d)
    }
}

impl fmt::Display for DayStamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.ymd();
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date for a count of days since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year as i32, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_like_the_cpp_code() {
        // 9 + 6 * 32 + 19 * 512, the file_format.txt example date.
        assert_eq!(DayStamp::from_ymd(2019, 6, 9), Some(DayStamp(9929)));
        assert_eq!(DayStamp(9929).ymd(), (2019, 6, 9));
        assert_eq!(DayStamp::from_ymd(2000, 1, 1), Some(DayStamp(33)));
        assert_eq!(
            DayStamp::from_ymd(YEAR_MAX, 12, 31),
            Some(DayStamp(127 * 512 + 12 * 32 + 31))
        );
    }

    #[test]
    fn rejects_dates_it_cannot_hold() {
        assert_eq!(DayStamp::from_ymd(1999, 12, 31), None);
        assert_eq!(DayStamp::from_ymd(YEAR_MAX + 1, 1, 1), None);
        assert_eq!(DayStamp::from_ymd(2023, 2, 29), None);
        assert_eq!(DayStamp::from_ymd(2023, 13, 1), None);
        assert_eq!(DayStamp::from_ymd(2023, 4, 31), None);
        assert!(DayStamp::from_ymd(2024, 2, 29).is_some());
        assert!(!DayStamp(0).is_valid());
    }

    #[test]
    fn steps_across_month_year_and_leap_boundaries() {
        let d = |y, m, dd| DayStamp::from_ymd(y, m, dd).unwrap();
        assert_eq!(d(2024, 2, 28).add_days(1), Some(d(2024, 2, 29)));
        assert_eq!(d(2024, 2, 29).add_days(1), Some(d(2024, 3, 1)));
        assert_eq!(d(2023, 2, 28).add_days(1), Some(d(2023, 3, 1)));
        assert_eq!(d(2026, 12, 31).add_days(1), Some(d(2027, 1, 1)));
        assert_eq!(d(2027, 1, 1).add_days(-1), Some(d(2026, 12, 31)));
        assert_eq!(d(2000, 1, 1).add_days(-1), None);
        assert_eq!(d(2020, 1, 1).add_days(366), Some(d(2021, 1, 1)));
    }

    #[test]
    fn civil_conversion_round_trips() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for days in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn displays_as_iso_date() {
        assert_eq!(DayStamp(9929).to_string(), "2019-06-09");
    }
}
