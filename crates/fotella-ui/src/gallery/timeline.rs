//! The timeline: the photos the library shows, grouped by capture month,
//! newest first, with the undated ones in their own bucket at the end. The
//! store derives each month; this file only groups what it is given, and
//! holds no pixels. It is rebuilt each time it opens, so a changed date shows.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use iced::keyboard::{key::Named, Key};
use iced::widget::{button, column, container, mouse_area, opaque, scrollable, text};
use iced::{Element, Length, Task};

use super::{Gallery, Message};
use crate::theme;

/// The label of the bucket of photos with no capture date.
pub(super) const UNDATED: &str = "No date";
/// Why the timeline is off when the store keeps no capture dates.
pub(super) const NO_DATES: &str = "The timeline needs a catalog index with capture dates";

/// One row of the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Bucket {
    /// `YYYY-MM`, or [`UNDATED`].
    pub(super) label: String,
    /// The first photo of the month in grid order, by entry.
    pub(super) first: usize,
    pub(super) count: usize,
}

/// Group `shown` (entries in grid order) by month. A photo the store did not
/// list has no known date and is undated, never guessed.
pub(super) fn buckets<'a>(
    shown: &[usize],
    path_of: impl Fn(usize) -> &'a Path,
    months: &HashMap<PathBuf, Option<String>>,
) -> Vec<Bucket> {
    let mut dated: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut undated: Option<(usize, usize)> = None;
    for &i in shown {
        let slot = match months.get(path_of(i)).and_then(|m| m.as_deref()) {
            Some(month) => dated.entry(month).or_insert((i, 0)),
            None => undated.get_or_insert((i, 0)),
        };
        slot.1 += 1;
    }
    let mut rows: Vec<Bucket> = dated
        .into_iter()
        .rev()
        .map(|(label, (first, count))| Bucket {
            label: label.to_owned(),
            first,
            count,
        })
        .collect();
    rows.extend(undated.map(|(first, count)| Bucket {
        label: UNDATED.to_owned(),
        first,
        count,
    }));
    rows
}

/// The open timeline and its keyboard row.
pub(super) struct Timeline {
    pub(super) rows: Vec<Bucket>,
    pub(super) cursor: usize,
}

impl Gallery {
    pub(super) fn timeline_open(&mut self) -> Task<Message> {
        (self.menu, self.menu_cursor) = (None, None);
        let months = match self.config.metadata.capture_months() {
            Ok(Some(months)) => months,
            Ok(None) => {
                self.say(NO_DATES.into());
                return Task::none();
            }
            Err(e) => {
                self.say(format!("Could not read capture dates: {e}"));
                return Task::none();
            }
        };
        let months: HashMap<PathBuf, Option<String>> = months.into_iter().collect();
        let entries = &self.config.entries;
        let rows = buckets(&self.shown, |i| entries[i].path.as_path(), &months);
        if rows.is_empty() {
            self.say("No photos are showing".into());
            return Task::none();
        }
        self.timeline = Some(Timeline { rows, cursor: 0 });
        Task::none()
    }

    /// Choose row `row`: back to the library with its first photo current and
    /// scrolled to.
    pub(super) fn timeline_pick(&mut self, row: usize) -> Task<Message> {
        let Some(first) = self
            .timeline
            .take()
            .and_then(|t| t.rows.get(row).map(|b| b.first))
        else {
            return Task::none();
        };
        match self.pos_of(first) {
            Some(p) => self.move_to(p, self.selected),
            None => Task::none(),
        }
    }

    pub(super) fn timeline_key(&mut self, key: &Key) -> Task<Message> {
        let Some(t) = self.timeline.as_mut() else {
            return Task::none();
        };
        match key {
            Key::Named(Named::Escape) => {
                self.timeline = None;
                Task::none()
            }
            Key::Named(Named::ArrowDown) => {
                t.cursor = (t.cursor + 1).min(t.rows.len() - 1);
                Task::none()
            }
            Key::Named(Named::ArrowUp) => {
                t.cursor = t.cursor.saturating_sub(1);
                Task::none()
            }
            Key::Named(Named::Enter) => {
                let row = t.cursor;
                self.timeline_pick(row)
            }
            _ => Task::none(),
        }
    }

    /// One button per month, in a scrollable: as many widgets as months.
    pub(super) fn timeline_layer<'a>(&'a self, t: &'a Timeline) -> Element<'a, Message> {
        let m = self.m();
        let rows = t.rows.iter().enumerate().map(|(k, b)| {
            let photos = if b.count == 1 {
                "1 photo".to_owned()
            } else {
                format!("{} photos", b.count)
            };
            let on = k == t.cursor;
            button(text(format!("{}    {photos}", b.label)).size(m.text.body))
                .width(Length::Fill)
                .padding([m.pad * 0.5, m.pad])
                .style(move |th, s| {
                    if on {
                        theme::tool_on(th, s)
                    } else {
                        theme::raised(th, s)
                    }
                })
                .on_press(Message::TimelinePick(k))
                .into()
        });
        let max_w = (self.window.width - m.gutter * 4.0).max(280.0);
        let panel_w = (m.text.body * 24.0).min(max_w);
        let panel = mouse_area(
            container(
                column![
                    text("Timeline").size(m.text.title),
                    scrollable(column(rows).spacing(m.pad * 0.25)).height(Length::Fill),
                ]
                .spacing(m.pad),
            )
            .padding(m.gutter * 2.0)
            .width(Length::Fixed(panel_w))
            .height(Length::Fill)
            .style(theme::popup),
        )
        .on_press(Message::Noop);
        opaque(
            mouse_area(
                container(panel)
                    .center(Length::Fill)
                    .padding(m.gutter * 2.0)
                    .style(|_| container::Style::default().background(theme::tokens().scrim)),
            )
            .on_press(Message::TimelineClose),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_go_newest_first_and_undated_last() {
        let paths: Vec<PathBuf> = (0..5).map(|i| PathBuf::from(format!("p{i}"))).collect();
        let months: HashMap<PathBuf, Option<String>> = [
            (paths[0].clone(), Some("2019-05".to_owned())),
            (paths[1].clone(), None),
            (paths[2].clone(), Some("2021-07".to_owned())),
            (paths[3].clone(), Some("2019-05".to_owned())),
        ]
        .into_iter()
        .collect();
        let rows = buckets(&[0, 1, 2, 3, 4], |i| paths[i].as_path(), &months);
        let got: Vec<_> = rows
            .iter()
            .map(|b| (b.label.as_str(), b.first, b.count))
            .collect();
        assert_eq!(
            got,
            [("2021-07", 2, 1), ("2019-05", 0, 2), (UNDATED, 1, 2)],
            "p4 is not listed, so it is undated"
        );
    }
}
