//! The capture-date normaliser, frozen in
//! `docs/2026-11-03-phase-2-seam-and-timestamp-contract.md` section 2.
//!
//! One canonical form, `YYYY-MM-DDTHH:MM:SS` (19 ASCII characters, zero
//! padded), which sorts lexicographically in time order. No other place formats
//! a capture date. Dependency free on purpose: the civil-date arithmetic is
//! hand rolled (Howard Hinnant's days-from-civil and civil-from-days).

/// Source name for a date derived from EXIF `DateTimeOriginal`.
pub const CAPTURE_SOURCE_EXIF: &str = "exif";
/// Source name for a date the user set through the sidecar override.
pub const CAPTURE_SOURCE_FOTELLA: &str = "fotella";
/// Source name for a date derived from the file's modification time (UTC).
pub const CAPTURE_SOURCE_MTIME: &str = "mtime";

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Parse exactly `bytes.len()` ASCII digits; anything else is `None`.
fn digits(bytes: &[u8]) -> Option<i64> {
    let mut n = 0i64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n * 10 + i64::from(b - b'0');
    }
    Some(n)
}

fn canonical(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> String {
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
}

/// Normalise a raw capture date to `YYYY-MM-DDTHH:MM:SS`, or `None`.
///
/// Accepts after trimming ASCII whitespace and trailing NUL bytes:
/// `YYYY:MM:DD HH:MM:SS` (EXIF), `YYYY-MM-DDTHH:MM:SS`, `YYYY-MM-DD HH:MM:SS`,
/// `YYYY-MM-DD HH:MM` and `YYYY-MM-DDTHH:MM` (seconds `00`), and `YYYY-MM-DD`
/// (time `00:00:00`). Anything else is rejected, never guessed at.
pub fn normalise_capture_date(raw: &str) -> Option<String> {
    let s = raw
        .trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0')
        .as_bytes();
    if !matches!(s.len(), 10 | 16 | 19) {
        return None;
    }
    let sep = s[4];
    if s[7] != sep || !(sep == b'-' || sep == b':') {
        return None;
    }
    let year = digits(&s[0..4])?;
    let month = digits(&s[5..7])?;
    let day = digits(&s[8..10])?;
    let (mut hour, mut minute, mut second) = (0, 0, 0);
    if s.len() > 10 {
        // The EXIF colon form takes a space only; the dash form a space or T.
        let t = s[10];
        if !(t == b' ' || (t == b'T' && sep == b'-')) || s[13] != b':' {
            return None;
        }
        hour = digits(&s[11..13])?;
        minute = digits(&s[14..16])?;
        if s.len() == 19 {
            if s[16] != b':' {
                return None;
            }
            second = digits(&s[17..19])?;
        }
    } else if sep == b':' {
        // A bare date is only accepted in the dash form.
        return None;
    }
    if year == 0
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    Some(canonical(year, month, day, hour, minute, second))
}

/// The UTC civil date-time of `secs` Unix seconds in canonical form, or `None`
/// outside years 0001 to 9999. Negative (pre-1970) seconds work.
pub fn capture_date_from_unix(secs: i64) -> Option<String> {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Hinnant's civil-from-days.
    let z = days.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    if !(1..=9999).contains(&year) {
        return None;
    }
    Some(canonical(
        year,
        month,
        day,
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANON: &str = "2019-05-05T10:00:00";

    #[test]
    fn every_accepted_form_normalises() {
        assert_eq!(
            normalise_capture_date("2019:05:05 10:00:00").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019-05-05T10:00:00").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019-05-05 10:00:00").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019-05-05 10:00").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019-05-05T10:00").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019-05-05").as_deref(),
            Some("2019-05-05T00:00:00")
        );
    }

    #[test]
    fn whitespace_and_nul_are_trimmed() {
        assert_eq!(
            normalise_capture_date("  2019-05-05 10:00:00\n").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019:05:05 10:00:00\0").as_deref(),
            Some(CANON)
        );
        assert_eq!(
            normalise_capture_date("2019:05:05 10:00:00\0\0 ").as_deref(),
            Some(CANON)
        );
    }

    #[test]
    fn separators_are_strict() {
        // Mixed date separators.
        assert_eq!(normalise_capture_date("2019-05:05 10:00:00"), None);
        assert_eq!(normalise_capture_date("2019:05-05 10:00:00"), None);
        // Other separators.
        assert_eq!(normalise_capture_date("2019/05/05 10:00:00"), None);
        assert_eq!(normalise_capture_date("2019.05.05 10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-05_10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-05 10-00-00"), None);
        // The EXIF colon form is not valid with T or as a bare date.
        assert_eq!(normalise_capture_date("2019:05:05T10:00:00"), None);
        assert_eq!(normalise_capture_date("2019:05:05"), None);
    }

    #[test]
    fn fractions_zones_and_lengths_are_rejected() {
        assert_eq!(normalise_capture_date("2019-05-05T10:00:00.5"), None);
        assert_eq!(normalise_capture_date("2019-05-05T10:00:00.123Z"), None);
        assert_eq!(normalise_capture_date("2019-05-05T10:00:00Z"), None);
        assert_eq!(normalise_capture_date("2019-05-05T10:00:00+01:00"), None);
        assert_eq!(normalise_capture_date(""), None);
        assert_eq!(normalise_capture_date("not a date"), None);
        assert_eq!(normalise_capture_date("2019-5-5"), None);
        assert_eq!(normalise_capture_date("19-05-05"), None);
        assert_eq!(normalise_capture_date("2019-05-05T10"), None);
        assert_eq!(normalise_capture_date("2019-05-05 10:00:0"), None);
    }

    #[test]
    fn non_digits_are_rejected() {
        assert_eq!(normalise_capture_date("20x9-05-05 10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-0a-05 10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-05 1o:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-+5"), None);
        assert_eq!(normalise_capture_date("2019-05-05 10:+0:00"), None);
    }

    #[test]
    fn out_of_range_fields_are_rejected() {
        assert_eq!(normalise_capture_date("0000-01-01T00:00:00"), None);
        assert_eq!(normalise_capture_date("2019-00-05T10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-13-05T10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-00T10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-04-31T10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-32T10:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-05T24:00:00"), None);
        assert_eq!(normalise_capture_date("2019-05-05T10:60:00"), None);
        assert_eq!(normalise_capture_date("2019-05-05T10:00:60"), None);
        assert_eq!(
            normalise_capture_date("2019-05-05T23:59:59").as_deref(),
            Some("2019-05-05T23:59:59")
        );
    }

    #[test]
    fn leap_days_follow_the_gregorian_rule() {
        assert_eq!(
            normalise_capture_date("2024-02-29").as_deref(),
            Some("2024-02-29T00:00:00")
        );
        assert_eq!(normalise_capture_date("2023-02-29"), None);
        assert_eq!(
            normalise_capture_date("2000-02-29").as_deref(),
            Some("2000-02-29T00:00:00")
        );
        assert_eq!(normalise_capture_date("1900-02-29"), None);
    }

    #[test]
    fn the_exif_zero_date_is_rejected() {
        assert_eq!(normalise_capture_date("0000:00:00 00:00:00"), None);
        assert_eq!(normalise_capture_date("0000:00:00 00:00:00\0"), None);
    }

    #[test]
    fn unix_epoch_and_known_values() {
        assert_eq!(
            capture_date_from_unix(0).as_deref(),
            Some("1970-01-01T00:00:00")
        );
        assert_eq!(
            capture_date_from_unix(1_700_000_000).as_deref(),
            Some("2023-11-14T22:13:20")
        );
        assert_eq!(
            capture_date_from_unix(-1).as_deref(),
            Some("1969-12-31T23:59:59")
        );
        assert_eq!(
            capture_date_from_unix(951_782_400).as_deref(),
            Some("2000-02-29T00:00:00")
        );
    }

    #[test]
    fn unix_range_is_years_one_to_9999() {
        assert_eq!(
            capture_date_from_unix(-62_135_596_800).as_deref(),
            Some("0001-01-01T00:00:00")
        );
        assert_eq!(capture_date_from_unix(-62_135_596_801), None);
        assert_eq!(
            capture_date_from_unix(253_402_300_799).as_deref(),
            Some("9999-12-31T23:59:59")
        );
        assert_eq!(capture_date_from_unix(253_402_300_800), None);
        assert_eq!(capture_date_from_unix(i64::MAX), None);
        assert_eq!(capture_date_from_unix(i64::MIN), None);
    }

    #[test]
    fn canonical_output_round_trips_unchanged() {
        for raw in [
            "2019:05:05 10:00:00",
            "2019-05-05",
            "2024-02-29 23:59",
            "0001-01-01",
        ] {
            let c = normalise_capture_date(raw).unwrap();
            assert_eq!(c.len(), 19);
            assert_eq!(normalise_capture_date(&c).as_deref(), Some(c.as_str()));
        }
        for secs in [
            -62_135_596_800,
            -86_400,
            -1,
            0,
            1,
            951_782_400,
            1_700_000_000,
            253_402_300_799,
        ] {
            let c = capture_date_from_unix(secs).unwrap();
            assert_eq!(normalise_capture_date(&c).as_deref(), Some(c.as_str()));
        }
    }

    #[test]
    fn source_names_match_the_column_values() {
        assert_eq!(CAPTURE_SOURCE_EXIF, "exif");
        assert_eq!(CAPTURE_SOURCE_FOTELLA, "fotella");
        assert_eq!(CAPTURE_SOURCE_MTIME, "mtime");
    }
}
