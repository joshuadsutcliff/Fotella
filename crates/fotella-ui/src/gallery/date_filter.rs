//! The toolbar date filter (WI-24): a from and a to day over the effective
//! capture dates of the library snapshot. Pure logic, so the slider, the
//! status line and the grid filter all read one answer.
//!
//! Days count from 1970-01-01 ([`super::civil::CivilDate::to_days`]). The
//! effective capture date is the store's: override, then EXIF, then file
//! time, the order the timeline uses.

use super::civil::CivilDate;

/// The earliest and latest dated day in the snapshot, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateSpan {
    pub first: i64,
    pub last: i64,
}

impl DateSpan {
    /// The span of every dated day in `days`, or `None` when no photo has a
    /// date, so the slider has nothing to span.
    pub fn of(days: impl IntoIterator<Item = Option<i64>>) -> Option<DateSpan> {
        days.into_iter().flatten().fold(None, |span, d| {
            Some(match span {
                None => DateSpan { first: d, last: d },
                Some(DateSpan { first, last }) => DateSpan {
                    first: first.min(d),
                    last: last.max(d),
                },
            })
        })
    }

    /// The whole span as a filter, which still hides undated photos.
    pub fn whole(self) -> DateFilter {
        DateFilter {
            from: self.first,
            to: self.last,
        }
    }
}

/// The active range: both ends inclusive, whole days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateFilter {
    pub from: i64,
    pub to: i64,
}

impl DateFilter {
    /// Whether a photo dated `day` shows. A photo with no usable date is
    /// hidden while the filter is active.
    pub fn admits(self, day: Option<i64>) -> bool {
        day.is_some_and(|d| self.from <= d && d <= self.to)
    }

    /// Move the from handle to `day`, held inside `span` and at or before
    /// the to handle.
    pub fn with_from(self, day: i64, span: DateSpan) -> DateFilter {
        let from = day.clamp(span.first, span.last).min(self.to);
        DateFilter { from, ..self }
    }

    /// Move the to handle to `day`, held inside `span` and at or after the
    /// from handle.
    pub fn with_to(self, day: i64, span: DateSpan) -> DateFilter {
        let to = day.clamp(span.first, span.last).max(self.from);
        DateFilter { to, ..self }
    }

    /// The range held inside `span` after the library's span changed, both
    /// ends independently, then ordered. Moving one end and then the other
    /// leaves an end outside the span when the whole range lies beyond it.
    pub fn held_in(self, span: DateSpan) -> DateFilter {
        let from = self.from.clamp(span.first, span.last);
        let to = self.to.clamp(span.first, span.last).max(from);
        DateFilter { from, to }
    }

    /// `2024-01-02 to 2024-03-04`, for the tooltip and the status line.
    pub fn label(self) -> String {
        format!(
            "{} to {}",
            CivilDate::from_days(self.from).ymd(),
            CivilDate::from_days(self.to).ymd()
        )
    }
}

/// The day of a canonical capture value (`YYYY-MM-DDTHH:MM:SS`), or `None`.
pub fn capture_day(value: &str) -> Option<i64> {
    CivilDate::parse_ymd(value).map(CivilDate::to_days)
}

/// The status line's undated count, or `None` when every photo has a date.
pub fn undated_line(undated: usize) -> Option<String> {
    match undated {
        0 => None,
        1 => Some("1 photo has no date".into()),
        n => Some(format!("{n} photos have no date")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> i64 {
        capture_day(s).unwrap()
    }

    #[test]
    fn date_filter_includes_boundaries_and_excludes_undated() {
        let f = DateFilter {
            from: day("2024-01-02"),
            to: day("2024-01-04"),
        };
        assert!(f.admits(Some(day("2024-01-02"))));
        assert!(f.admits(Some(day("2024-01-04"))));
        assert!(!f.admits(Some(day("2024-01-01"))));
        assert!(!f.admits(Some(day("2024-01-05"))));
        assert!(!f.admits(None));
        assert_eq!(f.label(), "2024-01-02 to 2024-01-04");
    }

    #[test]
    fn date_filter_span_and_handles_stay_ordered() {
        let span = DateSpan::of([None, Some(10), Some(3), Some(7), None]).unwrap();
        assert_eq!(span, DateSpan { first: 3, last: 10 });
        assert_eq!(DateSpan::of([None, None]), None);
        let f = span.whole();
        assert_eq!(f, DateFilter { from: 3, to: 10 });
        assert_eq!(f.with_from(1, span).from, 3);
        assert_eq!(
            f.with_to(5, span).with_from(9, span),
            DateFilter { from: 5, to: 5 }
        );
        assert_eq!(
            f.with_from(8, span).with_to(2, span),
            DateFilter { from: 8, to: 8 }
        );
        assert_eq!(undated_line(0), None);
        assert_eq!(undated_line(1).as_deref(), Some("1 photo has no date"));
        assert_eq!(undated_line(12).as_deref(), Some("12 photos have no date"));
    }

    #[test]
    fn a_range_beyond_a_changed_span_is_held_inside_it() {
        let span = DateSpan {
            first: 100,
            last: 110,
        };
        let held = |from, to| DateFilter { from, to }.held_in(span);
        assert_eq!(held(102, 108), DateFilter { from: 102, to: 108 }, "inside");
        assert_eq!(held(90, 120), span.whole(), "wider than the span");
        assert_eq!(
            held(10, 20),
            DateFilter { from: 100, to: 100 },
            "all before"
        );
        assert_eq!(
            held(200, 300),
            DateFilter { from: 110, to: 110 },
            "all after"
        );
        assert_eq!(
            held(95, 105),
            DateFilter { from: 100, to: 105 },
            "straddles"
        );
        // A one-day span holds every range to that day.
        let one = DateSpan { first: 7, last: 7 };
        assert_eq!(
            DateFilter { from: 1, to: 99 }.held_in(one),
            DateFilter { from: 7, to: 7 }
        );
    }

    #[test]
    fn date_filter_reads_the_canonical_capture_value() {
        assert_eq!(capture_day("1970-01-02T00:00:00"), Some(1));
        assert_eq!(capture_day("not a date"), None);
    }
}
