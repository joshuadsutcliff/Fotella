//! Whole calendar days for the import destination pattern (WI-16), the
//! toolbar date filter (WI-24) and the batch rename `{date}` token (WI-25).
//!
//! The store owns every date parse of user input and every EXIF read. This
//! module reads only the canonical `YYYY-MM-DD` prefix the store hands over
//! (`CaptureDate::value`) and a file time, and counts days in the proleptic
//! Gregorian calendar, UTC. It needs no date crate.

use std::time::{SystemTime, UNIX_EPOCH};

/// One calendar day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl CivilDate {
    /// The day `days` after 1970-01-01 (negative before it).
    pub fn from_days(days: i64) -> CivilDate {
        // Howard Hinnant's civil_from_days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        CivilDate { year, month, day }
    }

    /// Days after 1970-01-01 (negative before it).
    pub fn to_days(self) -> i64 {
        // Howard Hinnant's days_from_civil.
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let m = i64::from(self.month);
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// The UTC day of a file time.
    pub fn from_system_time(t: SystemTime) -> CivilDate {
        let secs = match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64) - 1,
        };
        CivilDate::from_days(secs.div_euclid(86_400))
    }

    /// The day at the start of `text`, which must begin `YYYY-MM-DD` (the
    /// store's canonical form, so `YYYY-MM-DDTHH:MM:SS` reads too). `None`
    /// for anything else or a day the month does not have.
    pub fn parse_ymd(text: &str) -> Option<CivilDate> {
        let b = text.as_bytes();
        if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        if b.len() > 10 && b[10] != b'T' && b[10] != b' ' {
            return None;
        }
        let num = |r: std::ops::Range<usize>| -> Option<u32> {
            let s = text.get(r)?;
            s.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| s.parse().ok())?
        };
        let date = CivilDate {
            year: num(0..4)? as i32,
            month: num(5..7)?,
            day: num(8..10)?,
        };
        let valid = (1..=12).contains(&date.month)
            && date.day >= 1
            && date.day <= days_in_month(date.year, date.month);
        valid.then_some(date)
    }

    /// `YYYY-MM-DD`.
    pub fn ymd(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn days_round_trip_across_eras_and_leap_days() {
        for days in [-800_000_i64, -1, 0, 1, 10_956, 11_016, 19_782, 2_932_896] {
            assert_eq!(CivilDate::from_days(days).to_days(), days, "{days}");
        }
        assert_eq!(
            CivilDate::from_days(0),
            CivilDate {
                year: 1970,
                month: 1,
                day: 1
            }
        );
        // 2000-02-29 is day 11_016.
        assert_eq!(CivilDate::from_days(11_016).ymd(), "2000-02-29");
    }

    #[test]
    fn a_file_time_reads_as_its_utc_day() {
        let t = UNIX_EPOCH + Duration::from_secs(19_782 * 86_400 + 86_399);
        assert_eq!(CivilDate::from_system_time(t).ymd(), "2024-02-29");
        let before = UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(CivilDate::from_system_time(before).ymd(), "1969-12-31");
    }

    #[test]
    fn parse_reads_the_canonical_prefix_only() {
        assert_eq!(
            CivilDate::parse_ymd("2024-02-29T10:11:12").map(CivilDate::ymd),
            Some("2024-02-29".into())
        );
        assert_eq!(
            CivilDate::parse_ymd("2024-02-29").map(CivilDate::ymd),
            Some("2024-02-29".into())
        );
        for bad in [
            "2023-02-29",
            "2024-13-01",
            "2024-00-10",
            "24-01-01",
            "2024/01/01",
            "2024-01-01x",
            "",
        ] {
            assert_eq!(CivilDate::parse_ymd(bad), None, "{bad}");
        }
    }
}
