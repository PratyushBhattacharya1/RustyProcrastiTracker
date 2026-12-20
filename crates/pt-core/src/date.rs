//! Calendar days.

use std::fmt;
use std::str::FromStr;

/// A calendar day in the proleptic Gregorian calendar, from year 1 to 9999.
///
/// Stored as a count of days since 1970-01-01, so days order, subtract and add like
/// numbers (the C++ app's packed day numbers have gaps and can't).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(i32);

const MIN_DAYS: i32 = days_from_civil(1, 1, 1);
const MAX_DAYS: i32 = days_from_civil(9999, 12, 31);

impl Date {
    /// 0001-01-01.
    pub const MIN: Date = Date(MIN_DAYS);
    /// 9999-12-31.
    pub const MAX: Date = Date(MAX_DAYS);

    /// The given day, if it exists and its year is between 1 and 9999.
    pub fn from_ymd(year: i32, month: u32, day: u32) -> Option<Date> {
        let valid = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day);
        valid.then(|| Date(days_from_civil(year, month, day)))
    }

    /// Year, month (1-12) and day of the month (1-31).
    pub fn ymd(self) -> (i32, u32, u32) {
        civil_from_days(self.0)
    }

    /// The day this many days after 1970-01-01 (negative counts go back), if it falls
    /// between [`Date::MIN`] and [`Date::MAX`].
    pub fn from_days_since_epoch(days: i32) -> Option<Date> {
        (MIN_DAYS..=MAX_DAYS).contains(&days).then_some(Date(days))
    }

    pub fn days_since_epoch(self) -> i32 {
        self.0
    }

    /// The day `days` days later (or earlier, if negative), if it is in range.
    pub fn add_days(self, days: i32) -> Option<Date> {
        self.0
            .checked_add(days)
            .and_then(Date::from_days_since_epoch)
    }

    /// Day of the week, counting Monday as 0 and Sunday as 6.
    pub fn weekday(self) -> u32 {
        // 1970-01-01 was a Thursday.
        (self.0 + 3).rem_euclid(7) as u32
    }

    /// The day as the number `YYYYMMDD`, which is how storage keeps it: compact, in
    /// order, and readable at a glance.
    pub fn to_yyyymmdd(self) -> u32 {
        let (y, m, d) = self.ymd();
        y as u32 * 10_000 + m * 100 + d
    }

    /// The inverse of [`Date::to_yyyymmdd`]; `None` if the number isn't a valid day.
    pub fn from_yyyymmdd(value: u32) -> Option<Date> {
        Date::from_ymd((value / 10_000) as i32, value / 100 % 100, value % 100)
    }
}

impl fmt::Display for Date {
    /// `YYYY-MM-DD`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.ymd();
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

/// Why a string isn't a `YYYY-MM-DD` day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseDateError;

impl fmt::Display for ParseDateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a valid YYYY-MM-DD date between 0001-01-01 and 9999-12-31")
    }
}

impl std::error::Error for ParseDateError {}

impl FromStr for Date {
    type Err = ParseDateError;

    /// Parses `YYYY-MM-DD` exactly: four, two and two digits.
    fn from_str(s: &str) -> Result<Date, ParseDateError> {
        let bytes = s.as_bytes();
        let shape_ok = bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
        if !shape_ok {
            return Err(ParseDateError);
        }
        let num =
            |range: std::ops::Range<usize>| s[range].parse::<u32>().map_err(|_| ParseDateError);
        Date::from_ymd(num(0..4)? as i32, num(5..7)?, num(8..10)?).ok_or(ParseDateError)
    }
}

pub(crate) const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(crate) const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 of a valid date (Howard Hinnant's `days_from_civil`).
const fn days_from_civil(year: i32, month: u32, day: u32) -> i32 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let year_of_era = (y - era * 400) as u32;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era as i32 - 719_468
}

/// The inverse of [`days_from_civil`] (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i32) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let day_of_era = (z - era * 146_097) as u32;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era as i32 + era * 400;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        Date::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn known_days() {
        assert_eq!(d(1970, 1, 1).days_since_epoch(), 0);
        assert_eq!(d(2000, 3, 1).days_since_epoch(), 11_017);
        assert_eq!(d(1969, 12, 31).days_since_epoch(), -1);
        assert_eq!(Date::MIN.ymd(), (1, 1, 1));
        assert_eq!(Date::MAX.ymd(), (9999, 12, 31));
        // 2026-12-20 is a Sunday, 1970-01-01 a Thursday.
        assert_eq!(d(2026, 12, 20).weekday(), 6);
        assert_eq!(d(1970, 1, 1).weekday(), 3);
        assert_eq!(d(2026, 12, 21).weekday(), 0);
    }

    #[test]
    fn every_day_round_trips() {
        let mut expected = Date::MIN;
        for days in MIN_DAYS..=MAX_DAYS {
            let date = Date::from_days_since_epoch(days).unwrap();
            assert_eq!(date, expected);
            let (y, m, day) = date.ymd();
            assert_eq!(Date::from_ymd(y, m, day), Some(date));
            assert_eq!(Date::from_yyyymmdd(date.to_yyyymmdd()), Some(date));
            if days < MAX_DAYS {
                expected = expected.add_days(1).unwrap();
            }
        }
    }

    #[test]
    fn rejects_invalid_days() {
        assert_eq!(Date::from_ymd(2025, 2, 29), None);
        assert!(Date::from_ymd(2024, 2, 29).is_some());
        assert_eq!(Date::from_ymd(1900, 2, 29), None);
        assert!(Date::from_ymd(2000, 2, 29).is_some());
        assert_eq!(Date::from_ymd(2026, 13, 1), None);
        assert_eq!(Date::from_ymd(2026, 4, 31), None);
        assert_eq!(Date::from_ymd(0, 1, 1), None);
        assert_eq!(Date::from_ymd(10_000, 1, 1), None);
        assert_eq!(Date::from_yyyymmdd(20_261_300), None);
        assert_eq!(Date::from_yyyymmdd(0), None);
        assert_eq!(Date::MAX.add_days(1), None);
        assert_eq!(Date::MIN.add_days(-1), None);
        assert_eq!(d(2026, 1, 1).add_days(i32::MAX), None);
    }

    #[test]
    fn parses_and_prints() {
        assert_eq!("2026-12-20".parse(), Ok(d(2026, 12, 20)));
        assert_eq!(d(7, 3, 9).to_string(), "0007-03-09");
        assert_eq!(d(2026, 12, 20).to_yyyymmdd(), 20_261_220);
        for bad in [
            "2026-2-01",
            "2026-02-30",
            "20261220",
            "2026-12-2x",
            "+026-12-20",
            "",
        ] {
            assert_eq!(bad.parse::<Date>(), Err(ParseDateError), "{bad}");
        }
    }
}
