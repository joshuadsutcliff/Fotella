//! WI-24: the toolbar date filter in the gallery. The pure range tests sit
//! in `gallery::date_filter::tests`.

use super::*;
use crate::gallery::date_view::{read_capture_days, DateMsg};
use crate::metadata::{CaptureDate, CaptureSource, MetaField};

/// A store with dates: `a.png` has an override on 2024-01-01 over EXIF in
/// another month, `b.png` has EXIF 2024-01-05, `c.png` has no date. Only
/// `a.png` is starred.
struct DatedMeta;

impl MetadataStore for DatedMeta {
    fn load(&self, photo: &std::path::Path) -> Result<PhotoMeta, String> {
        let capture = match photo.to_str() {
            Some("a.png") => Some(CaptureDate {
                value: "2024-01-01T09:00:00".into(),
                source: CaptureSource::Fotella,
            }),
            Some("b.png") => Some(CaptureDate {
                value: "2024-01-05T10:00:00".into(),
                source: CaptureSource::Exif,
            }),
            _ => None,
        };
        Ok(PhotoMeta {
            star: photo.to_str() == Some("a.png"),
            capture,
            ..PhotoMeta::default()
        })
    }
    fn save(&self, _: &std::path::Path, _: MetaField, _: &PhotoMeta) -> Result<(), String> {
        Ok(())
    }
    fn matching(&self, filter: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
        Ok(Some(
            ["a.png", "b.png", "c.png"]
                .iter()
                .map(PathBuf::from)
                .filter(|p| filter.admits(&self.load(p).unwrap()))
                .collect(),
        ))
    }
    fn capture_months(&self) -> Result<Option<Vec<(PathBuf, Option<String>)>>, String> {
        // The month index holds the photo's EXIF month, which the override
        // replaced; the day must come from the effective date.
        Ok(Some(vec![
            ("a.png".into(), Some("2023-12".into())),
            ("b.png".into(), Some("2024-01".into())),
            ("c.png".into(), None),
        ]))
    }
}

fn dated_gallery() -> Gallery {
    let store: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
    let mut config = three_photos(store);
    config.metadata = Arc::new(DatedMeta);
    let mut g = Gallery::new(config).0;
    let days = read_capture_days(&DatedMeta).unwrap();
    let serial = g.date.serial;
    let _ = g.update(Message::Date(DateMsg::Loaded(serial, days)));
    g
}

fn names(g: &Gallery) -> Vec<String> {
    g.shown
        .iter()
        .map(|&i| file_name(&g.config.entries[i].path))
        .collect()
}

fn day(s: &str) -> i64 {
    crate::gallery::date_filter::capture_day(s).unwrap()
}

#[test]
fn date_filter_uses_effective_capture_date() {
    let days: std::collections::HashMap<_, _> = read_capture_days(&DatedMeta)
        .unwrap()
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(
        days[&PathBuf::from("a.png")],
        Some(day("2024-01-01")),
        "the override wins"
    );
    assert_eq!(days[&PathBuf::from("b.png")], Some(day("2024-01-05")));
    assert_eq!(days[&PathBuf::from("c.png")], None);
    // A store with no dates gives none, and the slider stays off.
    assert_eq!(
        read_capture_days(&crate::metadata::NoMetadata).unwrap(),
        None
    );
}

#[test]
fn date_filter_spans_the_library_and_hides_undated() {
    let mut g = dated_gallery();
    let span = g.date.span.unwrap();
    assert_eq!(
        (span.first, span.last),
        (day("2024-01-01"), day("2024-01-05"))
    );
    assert_eq!(
        names(&g),
        ["a.png", "b.png", "c.png"],
        "no filter shows all"
    );
    let _ = g.update(Message::Date(DateMsg::To(day("2024-01-04"))));
    assert_eq!(names(&g), ["a.png"]);
    let banner = g.date_banner().unwrap();
    assert!(banner.contains("2024-01-01 to 2024-01-04"), "{banner}");
    assert!(banner.contains("1 photo has no date"), "{banner}");
    let _ = g.update(Message::Date(DateMsg::To(day("2024-01-05"))));
    assert_eq!(names(&g), ["a.png", "b.png"], "the boundary day is in");
}

#[test]
fn date_filter_composes_with_star_and_search() {
    let mut g = dated_gallery();
    let _ = g.update(Message::Date(DateMsg::From(day("2024-01-01"))));
    assert_eq!(names(&g), ["a.png", "b.png"]);
    let _ = g.update(Message::Search("b".into()));
    assert_eq!(names(&g), ["b.png"], "date AND search");
    let _ = g.update(Message::Search(String::new()));
    let _ = g.update(Message::StarredOnly(true));
    assert_eq!(names(&g), ["a.png"], "date AND star");
    let _ = g.update(Message::Date(DateMsg::From(day("2024-01-02"))));
    assert!(names(&g).is_empty(), "nothing is both starred and in range");
}

#[test]
fn date_filter_reset() {
    let mut g = dated_gallery();
    let _ = g.update(Message::Date(DateMsg::From(day("2024-01-03"))));
    assert_eq!(names(&g), ["b.png"]);
    // Esc in the library resets it.
    let _ = g.update(press(Key::Named(Named::Escape), false));
    assert_eq!(g.date.filter, None);
    assert_eq!(names(&g), ["a.png", "b.png", "c.png"]);
    assert_eq!(g.date_banner(), None);
    // The double-click and the status line's button send Reset.
    let _ = g.update(Message::Date(DateMsg::From(day("2024-01-03"))));
    let _ = g.update(Message::Date(DateMsg::Reset));
    assert_eq!(names(&g).len(), 3);
}

#[test]
fn date_filter_keeps_a_renamed_photo_and_drops_stale_reads() {
    let mut g = dated_gallery();
    let _ = g.update(Message::Date(DateMsg::To(day("2024-01-04"))));
    assert_eq!(names(&g), ["a.png"]);
    // A rename moves the day with the photo, so it stays in range.
    g.renamed(0, PathBuf::from("z.png"));
    g.refilter();
    assert_eq!(names(&g), ["z.png"]);
    // An answer to an older read is dropped. A failed read keeps the range.
    let old = g.date.serial;
    let _ = g.read_dates();
    let _ = g.update(Message::Date(DateMsg::Loaded(old, Some(Vec::new()))));
    assert_eq!(names(&g), ["z.png"], "the stale empty answer is ignored");
    let now = g.date.serial;
    let _ = g.update(Message::Date(DateMsg::Failed(now, "index busy".into())));
    assert_eq!(names(&g), ["z.png"]);
    assert!(g.date.off.as_deref().unwrap().contains("index busy"));
}

#[test]
fn date_filter_reads_dates_once_a_scan_ends() {
    let library = Arc::new(FakeLibrary::default());
    let mut g = library_gallery(&library);
    library.set(2, &["a.png", "b.png"], true);
    let before = g.date.serial;
    // A busy projection is adopted at most once a second.
    g.library_adopted_at = Instant::now() - Duration::from_secs(2);
    let _ = g.library_tick();
    assert_eq!(g.config.entries.len(), 2, "the busy projection is adopted");
    assert_eq!(g.date.serial, before, "no date read while the scan runs");
    assert!(g.date.needs_read);
    library.set(3, &["a.png", "b.png"], false);
    let _ = g.library_tick();
    assert_eq!(g.date.serial, before + 1, "one read when the scan ends");
    assert!(!g.date.needs_read);
}

/// A re-read whose span moved away from the active range keeps both handles
/// inside the new span, on the same days the label shows, and the grid follows.
#[test]
fn date_filter_holds_both_handles_inside_a_moved_span() {
    let mut g = dated_gallery();
    let _ = g.update(Message::Date(DateMsg::From(day("2024-01-01"))));
    let _ = g.update(Message::Date(DateMsg::To(day("2024-01-02"))));
    assert_eq!(names(&g), ["a.png"]);

    // The library is read again and every photo is now dated later: a.png on
    // 2024-03-01, b.png on 2024-03-09.
    let moved = vec![
        (PathBuf::from("a.png"), Some(day("2024-03-01"))),
        (PathBuf::from("b.png"), Some(day("2024-03-09"))),
        (PathBuf::from("c.png"), None),
    ];
    let _ = g.read_dates();
    let serial = g.date.serial;
    let _ = g.update(Message::Date(DateMsg::Loaded(serial, Some(moved))));
    let (span, f) = (g.date.span.unwrap(), g.date.filter.unwrap());
    assert_eq!(span.first, day("2024-03-01"));
    assert!(
        span.first <= f.from && f.from <= f.to && f.to <= span.last,
        "{f:?}"
    );
    assert_eq!(f.label(), "2024-03-01 to 2024-03-01");
    assert_eq!(names(&g), ["a.png"], "the grid follows the held range");

    // The same, the other way: every photo is now dated earlier.
    let earlier = vec![
        (PathBuf::from("a.png"), Some(day("2023-05-01"))),
        (PathBuf::from("b.png"), Some(day("2023-05-04"))),
    ];
    let _ = g.read_dates();
    let serial = g.date.serial;
    let _ = g.update(Message::Date(DateMsg::Loaded(serial, Some(earlier))));
    let (span, f) = (g.date.span.unwrap(), g.date.filter.unwrap());
    assert!(
        span.first <= f.from && f.from <= f.to && f.to <= span.last,
        "{f:?}"
    );
}

/// Dragging one handle past the other stops it on the other, a one-day span
/// still filters, and a library with no dated photo switches the slider off
/// and drops the range.
#[test]
fn date_filter_handles_cross_a_one_day_span_and_an_empty_one() {
    let mut g = dated_gallery();
    let _ = g.update(Message::Date(DateMsg::To(day("2024-01-02"))));
    let _ = g.update(Message::Date(DateMsg::From(day("2024-01-05"))));
    let f = g.date.filter.unwrap();
    assert_eq!(f.from, f.to, "the from handle stops on the to handle");
    assert_eq!(f.from, day("2024-01-02"));
    let _ = g.update(Message::Date(DateMsg::To(day("2023-01-01"))));
    let f = g.date.filter.unwrap();
    assert_eq!(
        (f.from, f.to),
        (day("2024-01-02"), day("2024-01-02")),
        "the to handle stops on the from handle"
    );

    // One dated day: the slider still has a span, and the range shows it.
    let one = vec![
        (PathBuf::from("a.png"), Some(day("2024-02-02"))),
        (PathBuf::from("b.png"), Some(day("2024-02-02"))),
        (PathBuf::from("c.png"), None),
    ];
    let _ = g.read_dates();
    let serial = g.date.serial;
    let _ = g.update(Message::Date(DateMsg::Loaded(serial, Some(one))));
    let span = g.date.span.unwrap();
    assert_eq!(span.first, span.last);
    let _ = g.update(Message::Date(DateMsg::From(day("2024-02-02"))));
    assert_eq!(names(&g), ["a.png", "b.png"], "undated c.png is hidden");
    let _ = g.view();

    // No dated photo at all: the slider is off with its reason, no range.
    let none = vec![
        (PathBuf::from("a.png"), None),
        (PathBuf::from("b.png"), None),
    ];
    let _ = g.read_dates();
    let serial = g.date.serial;
    let _ = g.update(Message::Date(DateMsg::Loaded(serial, Some(none))));
    assert!(g.date.span.is_none() && g.date.filter.is_none());
    assert!(g.date.off.is_some());
    assert_eq!(names(&g), ["a.png", "b.png", "c.png"]);
    let _ = g.update(Message::Date(DateMsg::From(day("2024-02-02"))));
    assert!(
        g.date.filter.is_none(),
        "a handle move with no span is ignored"
    );
}
