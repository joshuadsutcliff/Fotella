//! Picture > Batch Edit: one edit applied to every selected library photo, each
//! through its own sidecar.
//!
//! Each command reuses the value the single-photo command stores: the effect
//! tiles' preset ops, Auto Contrast / Auto Color / Lucky from the kept pixels,
//! Auto Red Eye from the full decode, and the Rotate buttons' `turn`. A photo
//! is one job on a worker thread, and the next job starts when its result
//! lands, so the window never waits on a decode and the status line counts
//! "n of m".
//!
//! Undo: each photo's change is one step in that photo's own journal. The
//! journal is per photo, so there is no single Undo for the whole batch; undo
//! a photo by selecting it alone and choosing Edit > Undo. Undo All Edits is
//! the exception: it drops the stack and its journal, as its confirmation says.
//!
//! Only version 1 records are edited here. A photo with a version 2 or 3
//! record (a RAW, say) is counted as skipped, not changed.

use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, opaque, row, text};
use iced::{Alignment, Element, Length, Task};

use super::{
    effect_preview, fresh_seed, learn_effects, turn, turns_of, Candidate, Gallery, Message,
    EFFECTS, FILTER_SWATCHES, FULL_EDGE, TINT_SWATCHES,
};
use crate::edit::EditStore;
use crate::loader::{Decoded, Loader};
use crate::theme;
use fotella_edit::{EditStack, FocalBw, GraduatedTint, Levels, NeutralBalance, Op, OpKind, RedEye};

/// Picasa's confirmation text for Undo All Edits.
pub const UNDO_ALL_QUESTION: &str =
    "This will remove all edits you have made to ALL of the selected pictures.";

/// One Batch Edit command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchCmd {
    RotateCw,
    RotateCcw,
    AutoContrast,
    AutoColor,
    Lucky,
    /// An effect tile by its name in `EFFECTS`.
    Effect(&'static str),
    AutoRedEye,
    UndoAll,
}

impl BatchCmd {
    /// The menu label, which the status line also uses.
    pub(crate) fn label(self) -> &'static str {
        match self {
            BatchCmd::RotateCw => "Rotate Clockwise",
            BatchCmd::RotateCcw => "Rotate Counter-Clockwise",
            BatchCmd::AutoContrast => "Auto Contrast",
            BatchCmd::AutoColor => "Auto Color",
            BatchCmd::Lucky => "I'm Feeling Lucky",
            BatchCmd::Effect(name) => name,
            BatchCmd::AutoRedEye => "Auto Red Eye",
            BatchCmd::UndoAll => "Undo All Edits",
        }
    }
}

/// What the Batch Edit flyout and its dialog send.
#[derive(Debug, Clone)]
pub(crate) enum BatchEditMsg {
    Run(BatchCmd),
    /// Undo All Edits asks first.
    Ask,
    Confirm,
    Cancel,
    /// One photo's job finished.
    Done(u64, StepResult),
}

/// What one photo's job did.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    Changed,
    /// The photo needed no change; why.
    Unchanged(String),
    /// The photo cannot take this edit; why.
    Skipped(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StepResult {
    pub index: usize,
    pub outcome: Outcome,
}

type Job = Box<dyn FnOnce() -> StepResult + Send>;

/// A running batch.
pub(super) struct BatchRun {
    serial: u64,
    cmd: BatchCmd,
    /// The entry indices, in order, and how many are done.
    members: Vec<usize>,
    done: usize,
    changed: usize,
    unchanged: usize,
    skipped: usize,
    failed: usize,
    /// The first reason a photo was skipped or failed.
    note: Option<String>,
}

/// Batch Edit state held by the gallery.
#[derive(Default)]
pub(super) struct BatchEditState {
    pub run: Option<BatchRun>,
    /// The Undo All Edits confirmation is open.
    pub ask: bool,
    serial: u64,
    /// A job waiting for the test harness to run it.
    held: Option<(u64, Job)>,
    /// Hold jobs instead of starting threads (the harness, which has no runtime).
    pub hold: bool,
}

impl std::fmt::Debug for BatchEditState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchEditState").finish_non_exhaustive()
    }
}

impl BatchEditState {
    /// Take the job the harness holds.
    pub(super) fn take_held(&mut self) -> Option<(u64, Job)> {
        self.held.take()
    }
}

fn effect_index(name: &str) -> Option<usize> {
    EFFECTS.iter().position(|(n, _)| *n == name)
}

/// The one-click op of effect tile `name` on `stack`, as a click on a fresh
/// Edit screen would build it.
fn effect_op(name: &str, stack: &EditStack, path: &Path) -> Option<Op> {
    let e = effect_index(name)?;
    let mut seed = fresh_seed(path);
    let mut tint = TINT_SWATCHES[0];
    let mut filter = FILTER_SWATCHES[0];
    let mut focal = FocalBw::DEFAULT;
    let mut grad_colour = GraduatedTint::DEFAULT.color();
    let mut grad = GraduatedTint::DEFAULT;
    learn_effects(
        &mut seed,
        &mut tint,
        &mut filter,
        &mut focal,
        &mut grad_colour,
        &mut grad,
        stack,
    );
    effect_preview(e, tint, filter, grad_colour, seed)
}

/// The kept pixels the single-photo commands analyse: the decode, subsampled
/// when `sampled`, with only the stack's rotate, flip and crop applied.
fn kept_frame(
    base: &Decoded,
    stack: &EditStack,
    source_id: u64,
    sampled: bool,
) -> (u32, u32, Vec<u8>) {
    let (w, h, small) = if sampled {
        fotella_edit::analysis_sample(base.width, base.height, &base.rgba)
    } else {
        (
            base.width,
            base.height,
            std::borrow::Cow::Borrowed(base.rgba.as_slice()),
        )
    };
    let geometry = EditStack::from_ops(
        stack
            .ops()
            .into_iter()
            .filter(|op| matches!(op.kind(), OpKind::Rotate | OpKind::Flip | OpKind::Crop)),
    )
    .unwrap_or_default();
    if geometry.is_empty() {
        return (w, h, small.into_owned());
    }
    fotella_edit::apply(&geometry, w, h, &small, source_id)
}

/// Save `candidate` over `path`, as `Lightbox::land` does.
fn save(edits: &dyn EditStore, path: &Path, candidate: &Candidate) -> Outcome {
    match candidate.save(edits, path) {
        Ok(()) => Outcome::Changed,
        Err(e) => Outcome::Failed(format!("could not save: {e}")),
    }
}

fn r4(v: f32) -> f32 {
    (v * 1e4).round() / 1e4
}

/// Run `cmd` on one photo.
fn run_one(cmd: BatchCmd, edits: &dyn EditStore, loader: &dyn Loader, path: &Path) -> Outcome {
    let stack = match edits.load_record(path) {
        Ok(fotella_edit::StackRecord::V1(s)) => s,
        Ok(r) => {
            return Outcome::Skipped(format!("render version {}", r.render_version().as_u32()))
        }
        Err(e) => return Outcome::Failed(format!("could not read edits: {e}")),
    };
    if let Some(r) = stack.history_refusal() {
        return Outcome::Skipped(format!("its undo journal could not be read ({r})"));
    }
    let version = if stack.parity() {
        fotella_edit::RenderVersion::V4
    } else {
        fotella_edit::RenderVersion::V1
    };
    let capable = |kind| fotella_edit::op_capable(version, kind);
    let decode = || loader.load(path, FULL_EDGE);
    let source_id = || fotella_edit::source_fingerprint(path).unwrap_or(0);
    match cmd {
        BatchCmd::RotateCw | BatchCmd::RotateCcw => {
            if !capable(OpKind::Rotate) {
                return Outcome::Skipped("rotate is off for its render version".into());
            }
            let step = if cmd == BatchCmd::RotateCw { 1 } else { 3 };
            let mut stack = stack;
            let (_, saved, failed) = turn(&mut stack, step, edits, path);
            match (saved, failed) {
                (true, _) => Outcome::Changed,
                (_, Some((_, e))) => Outcome::Failed(e),
                _ => Outcome::Failed("could not rotate".into()),
            }
        }
        BatchCmd::Effect(name) => {
            let Some(op) = effect_op(name, &stack, path) else {
                return Outcome::Failed(format!("{name} has no preset"));
            };
            if !capable(op.kind()) {
                return Outcome::Skipped(format!("{name} is off for its render version"));
            }
            let mut candidate = Candidate::V1(stack);
            let now = candidate.get(op.kind());
            if now.as_ref() == Some(&op) || (now.is_none() && op.is_identity()) {
                return Outcome::Unchanged(format!("already has {name}"));
            }
            if let Err(e) = candidate.set(op) {
                return Outcome::Failed(e);
            }
            save(edits, path, &candidate)
        }
        BatchCmd::AutoContrast | BatchCmd::AutoColor | BatchCmd::Lucky => {
            if (cmd != BatchCmd::AutoColor && !capable(OpKind::Levels))
                || (cmd != BatchCmd::AutoContrast && !capable(OpKind::NeutralBalance))
            {
                return Outcome::Skipped("it is off for its render version".into());
            }
            let base = match decode() {
                Ok(b) => b,
                Err(e) => return Outcome::Failed(format!("could not read the photo: {e}")),
            };
            let (_, _, px) = kept_frame(&base, &stack, source_id(), true);
            let parity = stack.parity();
            let scale = fotella_edit::analysis_scale(base.width, base.height, base.rgba.len());
            drop(base);
            let levels = (cmd != BatchCmd::AutoColor)
                .then(|| fotella_edit::auto_levels(&px))
                .flatten()
                .map(|l| Op::Levels(Levels::new(r4(l.black()), r4(l.white())).unwrap_or(l)));
            let balance = (cmd != BatchCmd::AutoContrast)
                .then(|| fotella_edit::auto_color_sampled(&px, parity, scale))
                .flatten()
                .map(|b| {
                    Op::NeutralBalance(NeutralBalance {
                        l: r4(b.l),
                        m: r4(b.m),
                        s: r4(b.s),
                    })
                });
            let ops: Vec<Op> = levels.into_iter().chain(balance).collect();
            if ops.is_empty() {
                return Outcome::Unchanged("nothing to correct".into());
            }
            let mut candidate = Candidate::V1(stack);
            match candidate.set_group(ops) {
                Err(e) => Outcome::Failed(e),
                Ok(false) => Outcome::Unchanged("already corrected".into()),
                Ok(true) => save(edits, path, &candidate),
            }
        }
        BatchCmd::AutoRedEye => {
            if !capable(OpKind::RedEye) {
                return Outcome::Skipped("red-eye is off for its render version".into());
            }
            let base = match decode() {
                Ok(b) => b,
                Err(e) => return Outcome::Failed(format!("could not read the photo: {e}")),
            };
            let (w, h, px) = kept_frame(&base, &stack, source_id(), false);
            drop(base);
            let found = fotella_edit::auto_redeye_for(&px, w, h);
            let current = match stack.get(OpKind::RedEye) {
                Some(Op::RedEye(r)) => r,
                _ => RedEye::EMPTY,
            };
            let mut merged = current;
            let mut added = 0;
            if let Some(Op::RedEye(f)) = found {
                for r in f.regions() {
                    let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
                    let covered = current.regions().iter().any(|c| {
                        cx >= c[0] && cx <= c[0] + c[2] && cy >= c[1] && cy <= c[1] + c[3]
                    });
                    if !covered && merged.push_region(*r).is_ok() {
                        added += 1;
                    }
                }
            }
            if added == 0 {
                return Outcome::Unchanged("no red eyes found".into());
            }
            let mut candidate = Candidate::V1(stack);
            if let Err(e) = candidate.set(Op::RedEye(merged)) {
                return Outcome::Failed(e);
            }
            save(edits, path, &candidate)
        }
        BatchCmd::UndoAll => {
            if stack.is_empty() {
                return Outcome::Unchanged("no edits".into());
            }
            let empty = EditStack::new().with_parity(stack.parity());
            match edits.save(path, &empty) {
                Ok(()) => Outcome::Changed,
                Err(e) => Outcome::Failed(format!("could not save: {e}")),
            }
        }
    }
}

impl Gallery {
    /// The photos a Batch Edit command acts on, or why it is off.
    pub(super) fn batch_edit_offer(&self) -> Result<Vec<usize>, &'static str> {
        if self.lightbox.is_some() {
            return Err("Go back to the library first");
        }
        if self.batch_edit.run.is_some() {
            return Err("A batch edit is already running");
        }
        let set = self.selected_set();
        if set.is_empty() {
            Err("Select the photos to edit first")
        } else {
            Ok(set)
        }
    }

    pub(super) fn batch_edit_update(&mut self, msg: BatchEditMsg) -> Task<Message> {
        match msg {
            BatchEditMsg::Ask => {
                self.menu = None;
                match self.batch_edit_offer() {
                    Ok(_) => self.batch_edit.ask = true,
                    Err(why) => self.status = why.into(),
                }
                Task::none()
            }
            BatchEditMsg::Cancel => {
                self.batch_edit.ask = false;
                Task::none()
            }
            BatchEditMsg::Confirm => {
                self.batch_edit.ask = false;
                self.batch_edit_begin(BatchCmd::UndoAll);
                self.batch_edit_dispatch()
            }
            BatchEditMsg::Run(cmd) => {
                self.menu = None;
                self.batch_edit_begin(cmd);
                self.batch_edit_dispatch()
            }
            BatchEditMsg::Done(serial, result) => {
                self.batch_edit_done(serial, result);
                self.batch_edit_dispatch()
            }
        }
    }

    /// Set the batch up over the selection. No job starts here.
    pub(super) fn batch_edit_begin(&mut self, cmd: BatchCmd) {
        let members = match self.batch_edit_offer() {
            Ok(m) => m,
            Err(why) => {
                self.status = why.into();
                return;
            }
        };
        self.commit();
        self.batch_edit.serial += 1;
        self.status = format!("{}: 0 of {}", cmd.label(), super::photos(members.len()));
        self.batch_edit.run = Some(BatchRun {
            serial: self.batch_edit.serial,
            cmd,
            members,
            done: 0,
            changed: 0,
            unchanged: 0,
            skipped: 0,
            failed: 0,
            note: None,
        });
    }

    /// The next photo's job, if the batch has one.
    fn batch_edit_next(&self) -> Option<(u64, Job)> {
        let run = self.batch_edit.run.as_ref()?;
        let index = *run.members.get(run.done)?;
        let path: PathBuf = self.config.entries[index].path.clone();
        let edits = self.config.edits.clone();
        let loader = self.config.loader.clone();
        let cmd = run.cmd;
        Some((
            run.serial,
            Box::new(move || StepResult {
                index,
                outcome: run_one(cmd, edits.as_ref(), loader.as_ref(), &path),
            }),
        ))
    }

    /// Start the next photo's job on its own thread, or hold it for the harness.
    fn batch_edit_dispatch(&mut self) -> Task<Message> {
        let Some((serial, job)) = self.batch_edit_next() else {
            return Task::none();
        };
        if self.batch_edit.hold {
            self.batch_edit.held = Some((serial, job));
            return Task::none();
        }
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
        Task::perform(rx, move |r| {
            Message::BatchEdit(BatchEditMsg::Done(
                serial,
                r.unwrap_or(StepResult {
                    index: usize::MAX,
                    outcome: Outcome::Failed("the worker stopped".into()),
                }),
            ))
        })
    }

    /// Take one photo's result in and update the progress text.
    pub(super) fn batch_edit_done(&mut self, serial: u64, result: StepResult) {
        let Some(run) = self.batch_edit.run.as_mut().filter(|r| r.serial == serial) else {
            return;
        };
        run.done += 1;
        let note = |run: &mut BatchRun, why: &str| {
            if run.note.is_none() {
                run.note = Some(why.to_owned());
            }
        };
        match &result.outcome {
            Outcome::Changed => run.changed += 1,
            Outcome::Unchanged(_) => run.unchanged += 1,
            Outcome::Skipped(why) => {
                run.skipped += 1;
                note(run, why);
            }
            Outcome::Failed(why) => {
                run.failed += 1;
                note(run, why);
            }
        }
        let (cmd, done, total) = (run.cmd, run.done, run.members.len());
        let finished = done >= total;
        if result.outcome == Outcome::Changed && result.index < self.config.entries.len() {
            self.batch_edit_refresh(result.index);
        }
        if !finished {
            self.status = format!("{}: {done} of {}", cmd.label(), super::photos(total));
            return;
        }
        let run = self.batch_edit.run.take().expect("the run is open");
        let mut line = format!(
            "{}: changed {} of {}",
            cmd.label(),
            run.changed,
            super::photos(total)
        );
        if run.unchanged > 0 {
            line.push_str(&format!(", {} needed no change", run.unchanged));
        }
        if run.skipped > 0 {
            line.push_str(&format!(", {} skipped", run.skipped));
        }
        if run.failed > 0 {
            line.push_str(&format!(", {} failed", run.failed));
        }
        if let Some(why) = run.note {
            line.push_str(&format!(" ({why})"));
        }
        self.status = line;
    }

    /// Photo `i` was changed on disk: refresh what the library caches of it.
    fn batch_edit_refresh(&mut self, i: usize) {
        let path = self.config.entries[i].path.clone();
        if let Ok(fotella_edit::StackRecord::V1(s)) = self.config.edits.load_record(&path) {
            self.turns[i] = turns_of(&s);
            self.turns_known[i] = true;
            if self.selected == Some(i) {
                self.picked = Some(Ok(s));
            }
        }
        self.refresh_thumb(i);
    }

    /// The Undo All Edits confirmation.
    pub(super) fn batch_undo_panel(&self) -> Element<'_, Message> {
        let m = self.m();
        let content = column![
            text("Undo All Edits").size(m.text.title + 4.0),
            text(UNDO_ALL_QUESTION).size(m.text.body),
            row![
                button(text("Undo All Edits").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::BatchEdit(BatchEditMsg::Confirm)),
                button(text("Cancel").size(m.text.body))
                    .style(theme::raised)
                    .on_press(Message::BatchEdit(BatchEditMsg::Cancel)),
            ]
            .spacing(m.pad)
            .align_y(Alignment::Center),
        ]
        .spacing(m.pad * 2.0);
        opaque(
            container(
                container(content)
                    .padding(m.gutter * 2.0)
                    .style(theme::popup)
                    .max_width(m.icon * 30.0),
            )
            .center(Length::Fill)
            .style(|_| container::Style::default().background(theme::tokens().scrim)),
        )
    }
}
