//! Tools > Batch Rename and Edit > Revert Last Batch Rename (WI-25 points 2
//! to 4), the UI half.
//!
//! The dialog shows a pattern and a live table of old to new names for every
//! selected photo. The batch is checked as a whole before anything moves.
//! Apply runs each step through the store's single-photo rename
//! ([`crate::metadata::MetadataStore::rename_photo`], WI-22), in the order
//! [`super::batch_rename::steps`] gives, so a swap goes through temporary
//! names. A failure stops the batch, keeps the completed renames and reports
//! "renamed N of M". The revert runs the recorded batch backwards.
//!
//! The single batch intent that makes a killed batch recoverable as a unit is
//! the store's (the WI-25 backend in `fotella-app`), not this module's.

use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, opaque, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length, Task};

use super::batch_rename::{
    blocked, changes, plan, revert_refusal, revert_steps, steps, Member, PlanRow, RenamePattern,
};
use super::civil::CivilDate;
use super::rename::base_name;
use super::{file_name, Gallery, Message};
use crate::theme;

/// What the batch rename dialog and the revert do.
#[derive(Debug, Clone)]
pub(crate) enum BatchRenameMsg {
    /// Tools > Batch Rename... on the selection.
    Open,
    Text(String),
    Start(String),
    Step(String),
    Width(String),
    DateFormat(String),
    Apply,
    Cancel,
    /// Edit > Revert Last Batch Rename...: show the pre-check table.
    RevertAsk,
    RevertConfirm,
}

/// The open dialog: the batch members, the pattern and its preview.
#[derive(Debug, Clone)]
pub(super) struct BatchRenameDialog {
    /// The members' paths, in batch order.
    pub members: Vec<PathBuf>,
    pub pattern: RenamePattern,
    /// The counter fields as typed, so a half-typed number is not lost.
    pub start: String,
    pub step: String,
    pub width: String,
    pub rows: Vec<PlanRow>,
    /// The revert's pre-check: rows are old to new for the way back.
    pub revert: bool,
    pub error: Option<String>,
}

/// The mark in a temporary batch name, as `batch_rename::steps` writes it.
const TEMP_MARK: &str = ".fotella-batch-";

/// The last completed batch: (original path, renamed path) per member.
pub(super) type BatchRecord = Vec<(PathBuf, PathBuf)>;

impl Gallery {
    /// The members' capture days, from the date filter's read.
    fn batch_members(&self, paths: &[PathBuf]) -> Vec<Member> {
        paths
            .iter()
            .map(|p| Member {
                path: p.clone(),
                date: self
                    .date
                    .days
                    .get(p)
                    .copied()
                    .flatten()
                    .map(CivilDate::from_days),
            })
            .collect()
    }

    fn batch_replan(&mut self) {
        let Some(d) = self.batch_rename.as_ref() else {
            return;
        };
        if d.revert {
            return;
        }
        let members = self.batch_members(&d.members);
        let rows = plan(&d.pattern, &members, |p: &Path| p.exists());
        if let Some(d) = self.batch_rename.as_mut() {
            d.rows = rows;
        }
    }

    /// Edit > Revert Last Batch Rename: offered until the next rename or
    /// move of any member, with the count it restores.
    pub(super) fn revert_offer(&self) -> (String, Option<Message>, &'static str) {
        match &self.last_batch {
            Some(b) if self.lightbox.is_none() => (
                format!("Revert Last Batch Rename (restores {})", names(b.len())),
                Some(Message::BatchRename(BatchRenameMsg::RevertAsk)),
                "",
            ),
            Some(_) => (
                "Revert Last Batch Rename".into(),
                None,
                "Go back to the library first",
            ),
            None => (
                "Revert Last Batch Rename".into(),
                None,
                "No batch rename to revert",
            ),
        }
    }

    pub(super) fn batch_rename_update(&mut self, msg: BatchRenameMsg) -> Task<Message> {
        match msg {
            BatchRenameMsg::Open => {
                let members: Vec<PathBuf> = self
                    .targets()
                    .into_iter()
                    .map(|i| self.config.entries[i].path.clone())
                    .collect();
                if members.is_empty() || self.lightbox.is_some() {
                    self.say("Select the photos to rename in the library first".into());
                    return Task::none();
                }
                let pattern = RenamePattern::default();
                self.menu = None;
                self.batch_rename = Some(BatchRenameDialog {
                    members,
                    start: pattern.start.to_string(),
                    step: pattern.step.to_string(),
                    width: pattern.width.to_string(),
                    pattern,
                    rows: Vec::new(),
                    revert: false,
                    error: None,
                });
                self.batch_replan();
            }
            BatchRenameMsg::Text(t) => self.batch_field(|d| d.pattern.text = t),
            BatchRenameMsg::DateFormat(t) => self.batch_field(|d| d.pattern.date_format = t),
            BatchRenameMsg::Start(t) => self.batch_field(|d| {
                d.pattern.start = t.trim().parse().unwrap_or(d.pattern.start);
                d.start = t;
            }),
            BatchRenameMsg::Step(t) => self.batch_field(|d| {
                d.pattern.step = t.trim().parse().unwrap_or(d.pattern.step);
                d.step = t;
            }),
            BatchRenameMsg::Width(t) => self.batch_field(|d| {
                d.pattern.width = t
                    .trim()
                    .parse::<usize>()
                    .map_or(d.pattern.width, |w| w.min(12));
                d.width = t;
            }),
            BatchRenameMsg::Cancel => self.batch_rename = None,
            BatchRenameMsg::Apply => {
                let Some(d) = self.batch_rename.as_ref().filter(|d| !d.revert) else {
                    return Task::none();
                };
                if blocked(&d.rows) {
                    return Task::none();
                }
                let pairs: BatchRecord = d
                    .rows
                    .iter()
                    .filter(|r| file_name(&r.old) != r.new_name)
                    .map(|r| (r.old.clone(), r.old.with_file_name(&r.new_name)))
                    .collect();
                let run = steps(&d.rows, &batch_tag());
                self.batch_rename = None;
                let total = pairs.len();
                match self.run_renames(run) {
                    Ok(()) => {
                        self.set_status(format!("Renamed {total} of {total}"));
                        self.last_batch = (total > 0).then_some(pairs);
                    }
                    Err((done, why)) => {
                        self.set_status(format!("Renamed {done} of {total}: {why}"));
                        // A part-done batch is not offered for revert.
                        self.last_batch = None;
                    }
                }
                self.renamed_last = true;
                self.refilter();
                self.request_visible();
            }
            BatchRenameMsg::RevertAsk => {
                let Some(batch) = self.last_batch.clone() else {
                    return Task::none();
                };
                let error = self.revert_blocked(&batch);
                let rows = batch
                    .iter()
                    .map(|(old, new)| PlanRow {
                        old: new.clone(),
                        new_name: file_name(old),
                        problem: (!self.batch_member_current(new))
                            .then(|| "Renamed or moved since the batch".to_string()),
                    })
                    .collect();
                self.menu = None;
                self.batch_rename = Some(BatchRenameDialog {
                    members: batch.iter().map(|(_, n)| n.clone()).collect(),
                    pattern: RenamePattern::default(),
                    start: String::new(),
                    step: String::new(),
                    width: String::new(),
                    rows,
                    revert: true,
                    error,
                });
            }
            BatchRenameMsg::RevertConfirm => {
                let Some(batch) = self.last_batch.clone() else {
                    return Task::none();
                };
                if let Some(why) = self.revert_blocked(&batch) {
                    self.say(why);
                    return Task::none();
                }
                self.batch_rename = None;
                let total = batch.len();
                match self.run_renames(revert_steps(&batch, &batch_tag())) {
                    Ok(()) => self.set_status(format!("Renamed back {total} of {total}")),
                    Err((done, why)) => {
                        self.set_status(format!("Renamed back {done} of {total}: {why}"))
                    }
                }
                self.last_batch = None;
                self.refilter();
                self.request_visible();
            }
        }
        Task::none()
    }

    /// Why the revert must refuse: a member renamed or moved since the
    /// batch, or a name the revert needs that a file outside the batch now
    /// holds. Checked before anything moves.
    fn revert_blocked(&self, batch: &BatchRecord) -> Option<String> {
        revert_refusal(batch, |p| self.batch_member_current(p)).or_else(|| {
            let lower = |p: &Path| p.to_string_lossy().to_lowercase();
            let renamed: Vec<String> = batch.iter().map(|(_, n)| lower(n)).collect();
            batch
                .iter()
                .find(|(old, _)| old.exists() && !renamed.contains(&lower(old)))
                .map(|(old, _)| format!("{} is now held by another file", file_name(old)))
        })
    }

    fn batch_field(&mut self, f: impl FnOnce(&mut BatchRenameDialog)) {
        if let Some(d) = self.batch_rename.as_mut() {
            f(d);
        }
        self.batch_replan();
    }

    /// Whether a renamed path is still where the batch left it: the library
    /// lists it and the file is there.
    fn batch_member_current(&self, path: &Path) -> bool {
        self.config.entries.iter().any(|e| e.path == path) && path.exists()
    }

    /// Run each (from, to) step through the store's rename and re-key the
    /// entry. On the first failure stop, and say how many members finished.
    /// A member finishes when it reaches a name that is not a temporary one.
    /// A member left on a temporary name by the failure is renamed back to
    /// its name before the batch, so no photo keeps a temporary name unless
    /// that rename also fails, and the reason then names it.
    fn run_renames(&mut self, run: Vec<(PathBuf, PathBuf)>) -> Result<(), (usize, String)> {
        let mut done = 0;
        // Temporary path to the member's name before the batch.
        let mut parked: Vec<(PathBuf, PathBuf)> = Vec::new();
        for (from, to) in run {
            let base = base_name(&file_name(&to));
            let step = match self.config.entries.iter().position(|e| e.path == from) {
                None => Err(format!("{} is no longer in the library", file_name(&from))),
                Some(i) => self
                    .config
                    .metadata
                    .rename_photo(&from, &base)
                    .map(|at| self.renamed(i, at)),
            };
            if let Err(why) = step {
                return Err((done, self.unpark(parked, why)));
            }
            if base.contains(TEMP_MARK) {
                parked.push((to, from));
            } else {
                parked.retain(|(temp, _)| *temp != from);
                done += 1;
            }
        }
        Ok(())
    }

    /// Put each member still on a temporary name back to its name before the
    /// batch, and add what could not go back to `why`.
    fn unpark(&mut self, parked: Vec<(PathBuf, PathBuf)>, mut why: String) -> String {
        let mut stuck = Vec::new();
        for (temp, original) in parked {
            let back = self
                .config
                .entries
                .iter()
                .position(|e| e.path == temp)
                .ok_or_else(|| "it is no longer in the library".to_string())
                .and_then(|i| {
                    let at = self
                        .config
                        .metadata
                        .rename_photo(&temp, &base_name(&file_name(&original)))?;
                    self.renamed(i, at);
                    Ok(())
                });
            if back.is_err() {
                stuck.push(file_name(&temp));
            }
        }
        if !stuck.is_empty() {
            why.push_str(&format!(
                ". Still on a temporary name: {}",
                stuck.join(", ")
            ));
        }
        why
    }

    /// The dialog: pattern fields, the old to new table with the offending
    /// rows marked, and Apply only when nothing blocks.
    pub(super) fn batch_rename_panel<'a>(
        &'a self,
        d: &'a BatchRenameDialog,
    ) -> Element<'a, Message> {
        let m = self.m();
        let msg = Message::BatchRename;
        let title = if d.revert {
            format!("Revert Last Batch Rename: restores {}", names(d.rows.len()))
        } else {
            format!("Batch Rename {}", super::photos(d.members.len()))
        };
        let mut content = column![text(title).size(m.text.title + 4.0)].spacing(m.pad);
        if !d.revert {
            let field =
                |label: &'a str, value: &'a str, on: fn(String) -> BatchRenameMsg, w: f32| {
                    row![
                        text(label).size(m.text.small),
                        text_input("", value)
                            .on_input(move |t| Message::BatchRename(on(t)))
                            .size(m.text.small)
                            .width(Length::Fixed(w)),
                    ]
                    .spacing(m.pad)
                    .align_y(Alignment::Center)
                };
            content = content
                .push(
                    text("Pattern tokens: {name}, {counter}, {date}. Other text is kept.")
                        .size(m.text.small),
                )
                .push(
                    row![
                        field(
                            "Pattern",
                            &d.pattern.text,
                            BatchRenameMsg::Text,
                            m.icon * 10.0
                        ),
                        field("Start", &d.start, BatchRenameMsg::Start, m.icon * 2.5),
                        field("Step", &d.step, BatchRenameMsg::Step, m.icon * 2.5),
                        field("Digits", &d.width, BatchRenameMsg::Width, m.icon * 2.0),
                        field(
                            "Date format",
                            &d.pattern.date_format,
                            BatchRenameMsg::DateFormat,
                            m.icon * 5.0
                        ),
                    ]
                    .spacing(m.pad * 2.0),
                );
        }
        let mut table = column![].spacing(m.hairline);
        for r in &d.rows {
            let line = format!(
                "{}  \u{2192}  {}{}",
                file_name(&r.old),
                r.new_name,
                r.problem
                    .as_ref()
                    .map(|p| format!("   ({p})"))
                    .unwrap_or_default()
            );
            let t = text(line).size(m.text.small);
            table = table.push(if r.problem.is_some() {
                t.color(theme::tokens().warn)
            } else {
                t
            });
        }
        content = content.push(container(scrollable(table)).height(Length::Fixed(m.row_h * 10.0)));
        if let Some(e) = &d.error {
            content = content.push(
                text(e.clone())
                    .size(m.text.small)
                    .color(theme::tokens().warn),
            );
        }
        let ok = if d.revert {
            d.error.is_none()
        } else {
            !blocked(&d.rows) && changes(&d.rows) > 0
        };
        let (label, go) = if d.revert {
            ("Revert", BatchRenameMsg::RevertConfirm)
        } else {
            ("Apply", BatchRenameMsg::Apply)
        };
        content = content.push(
            row![
                button(text(label).size(m.text.body))
                    .style(theme::raised)
                    .on_press_maybe(ok.then(|| msg(go))),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .on_press(msg(BatchRenameMsg::Cancel)),
            ]
            .spacing(m.pad),
        );
        opaque(
            container(
                container(content)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup)
                    .max_width(m.icon * 40.0),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}

/// `1 name`, `N names`.
fn names(n: usize) -> String {
    if n == 1 {
        "1 name".into()
    } else {
        format!("{n} names")
    }
}

/// A tag for this run's temporary names, unique per run.
fn batch_tag() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("{:x}", t % 0xffff_ffff)
}
