//! The toolbar date filter in the gallery (WI-24): the two handles, the
//! live grid filter, the reset and the status line.
//!
//! The slider spans the earliest to the latest effective capture day in the
//! library snapshot, in whole days. The filter combines by AND with search,
//! star, hidden and album filters, because [`Gallery::refilter`] asks every
//! one of them. Photos with no usable date are hidden while the filter is
//! active and counted in the status line.

use std::collections::HashMap;
use std::path::PathBuf;

use iced::widget::{column, mouse_area, row, slider, text};
use iced::{Alignment, Element, Length, Task};

use super::date_filter::{capture_day, undated_line, DateFilter, DateSpan};
use super::{Gallery, Message};
use crate::metadata::MetadataStore;
use crate::theme;

/// What the date filter does.
#[derive(Debug, Clone)]
pub(crate) enum DateMsg {
    /// The capture days, read off the window's thread, for read `serial`.
    /// `None` means the store keeps no dates.
    Loaded(u64, Option<CaptureDays>),
    /// The read for `serial` failed, with the reason.
    Failed(u64, String),
    /// The from handle moved, to this day.
    From(i64),
    /// The to handle moved, to this day.
    To(i64),
    /// Double-click on the slider, Esc, or the status line's button.
    Reset,
}

/// The date filter's state.
#[derive(Debug, Clone, Default)]
pub(super) struct DateState {
    /// Each photo's effective capture day, `None` when it has no usable date.
    pub days: HashMap<PathBuf, Option<i64>>,
    pub span: Option<DateSpan>,
    /// The active range. `None` shows every photo, dated or not.
    pub filter: Option<DateFilter>,
    /// Why the slider is off: dates are loading, there are none, or the
    /// read failed.
    pub off: Option<String>,
    /// The newest read asked for. An older answer is dropped.
    pub serial: u64,
    /// A projection was adopted while the library was busy, so the read
    /// waits for the scan to end. A read per adoption would read every
    /// sidecar about once a second.
    pub needs_read: bool,
}

impl DateState {
    /// A photo moved from `old` to `at` keeps its capture day.
    pub fn rekey(&mut self, old: &std::path::Path, at: &std::path::Path) {
        if let Some(day) = self.days.remove(old) {
            self.days.insert(at.to_path_buf(), day);
        }
    }
}

/// Why the slider is off while dates are read.
pub(super) const DATES_LOADING: &str = "Date filter: reading capture dates";
/// Why the slider is off in a library whose store keeps no dates.
pub(super) const NO_DATES_KEPT: &str = "Date filter: this library keeps no capture dates";
/// Why the slider is off in a library with no dated photo.
pub(super) const NO_DATED_PHOTOS: &str = "Date filter: no photo in this library has a capture date";

/// Each photo with its capture day, `None` when it has no usable date.
pub(super) type CaptureDays = Vec<(PathBuf, Option<i64>)>;

/// Every photo's capture day from the store, `None` when the store keeps no
/// dates. Runs off the window's thread.
pub(super) fn read_capture_days(store: &dyn MetadataStore) -> Result<Option<CaptureDays>, String> {
    Ok(store.capture_days()?.map(|days| {
        days.into_iter()
            .map(|(p, d)| (p, d.as_deref().and_then(capture_day)))
            .collect()
    }))
}

impl Gallery {
    /// Read the capture days off the window's thread. Only the newest
    /// read's answer is kept.
    pub(super) fn read_dates(&mut self) -> Task<Message> {
        self.date.serial += 1;
        let serial = self.date.serial;
        let store = self.config.metadata.clone();
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_capture_days(store.as_ref()));
        });
        Task::perform(rx, move |r| match r {
            Ok(Ok(days)) => Message::Date(DateMsg::Loaded(serial, days)),
            Ok(Err(e)) => Message::Date(DateMsg::Failed(serial, e)),
            Err(_) => Message::Date(DateMsg::Failed(serial, "the read stopped".into())),
        })
    }

    /// Whether entry `i` passes the date filter.
    pub(super) fn date_admits(&self, i: usize) -> bool {
        match self.date.filter {
            None => true,
            Some(f) => f.admits(
                self.date
                    .days
                    .get(&self.config.entries[i].path)
                    .copied()
                    .flatten(),
            ),
        }
    }

    pub(super) fn date_update(&mut self, msg: DateMsg) -> Task<Message> {
        match msg {
            DateMsg::Failed(serial, e) => {
                // The last good days and range stay. The slider says why.
                if serial == self.date.serial {
                    self.date.off = Some(format!(
                        "Date filter: the capture dates could not be read: {e}"
                    ));
                }
                Task::none()
            }
            DateMsg::Loaded(serial, days) => {
                if serial != self.date.serial {
                    return Task::none();
                }
                let Some(days) = days else {
                    self.date = DateState {
                        off: Some(NO_DATES_KEPT.into()),
                        serial,
                        ..DateState::default()
                    };
                    self.refilter();
                    self.request_visible();
                    return Task::none();
                };
                let span = DateSpan::of(days.iter().map(|(_, d)| *d));
                self.date.days = days.into_iter().collect();
                self.date.span = span;
                self.date.off = span.is_none().then(|| NO_DATED_PHOTOS.to_owned());
                // A range outside the new span is held inside it.
                self.date.filter = match (self.date.filter, span) {
                    (Some(f), Some(s)) => Some(f.held_in(s)),
                    _ => None,
                };
                self.refilter();
                self.request_visible();
                Task::none()
            }
            DateMsg::From(day) => self.date_move(|f, s| f.with_from(day, s)),
            DateMsg::To(day) => self.date_move(|f, s| f.with_to(day, s)),
            DateMsg::Reset => {
                if self.date.filter.take().is_some() {
                    return self.filter_changed();
                }
                Task::none()
            }
        }
    }

    fn date_move(&mut self, f: impl FnOnce(DateFilter, DateSpan) -> DateFilter) -> Task<Message> {
        let Some(span) = self.date.span else {
            return Task::none();
        };
        let now = self.date.filter.unwrap_or(span.whole());
        self.date.filter = Some(f(now, span));
        self.filter_changed()
    }

    /// The status line while the filter is active: the range and the
    /// undated count. `None` with no filter.
    pub(super) fn date_banner(&self) -> Option<String> {
        let f = self.date.filter?;
        let undated = (0..self.config.entries.len())
            .filter(|&i| !self.trashed[i])
            .filter(|&i| {
                self.date
                    .days
                    .get(&self.config.entries[i].path)
                    .copied()
                    .flatten()
                    .is_none()
            })
            .count();
        Some(match undated_line(undated) {
            Some(line) => format!(
                "Dates {}. {line}, hidden while the date filter is on",
                f.label()
            ),
            None => format!("Dates {}", f.label()),
        })
    }

    /// The toolbar's two handles, or `None` when there is nothing to span.
    pub(super) fn date_slider(&self, width: f32) -> Option<(Element<'_, Message>, String)> {
        let span = self.date.span?;
        let f = self.date.filter.unwrap_or(span.whole());
        let (lo, hi) = (span.first as f64, span.last.max(span.first + 1) as f64);
        let handle = |value: i64, on: fn(i64) -> DateMsg| {
            slider(lo..=hi, value as f64, move |v| {
                Message::Date(on(v.round() as i64))
            })
            .step(1.0)
            .width(Length::Fixed(width / 2.0))
        };
        let m = self.m();
        let (label_text, label_color) = match self.date.filter {
            Some(f) => (f.label(), theme::tokens().ink),
            None => ("Date Range".to_owned(), theme::tokens().faint),
        };
        let body = column![
            row![handle(f.from, DateMsg::From), handle(f.to, DateMsg::To)].spacing(m.hairline),
            text(label_text)
                .size(m.text.small * 0.85)
                .color(label_color),
        ]
        .align_x(Alignment::Center);
        let tip = match self.date.filter {
            Some(f) => format!(
                "Filter photos by date range: {}. Double-click or Esc resets",
                f.label()
            ),
            None => format!(
                "Filter photos by date range ({} available)",
                f.label()
            ),
        };
        Some((
            mouse_area(body)
                .on_double_click(Message::Date(DateMsg::Reset))
                .into(),
            tip,
        ))
    }
}
