//! The walking skeleton gallery: a zoomable thumbnail grid over a list of
//! files, with a lightbox.
//!
//! Click selects, double-click or Enter opens the lightbox. Arrow keys move
//! the selection in the grid and step through photos in the lightbox. Escape
//! closes it. Thumbnails and full images are decoded by a [`Loader`] on
//! worker threads; this module only turns finished pixels into GPU handles.
//!
//! The lightbox edits exposure. Dragging the slider re-renders the preview
//! with [`grainfold_edit::apply`] on a worker thread, at most one render in
//! flight; releasing it records one undo journal entry and saves through the
//! [`EditStore`]. Undo (the button or Cmd/Ctrl+Z) pops that journal, which
//! the store persists, so it still works after a restart.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use grainfold_edit::{EditStack, Op, OpKind};
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::image::Handle;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{button, center, column, container, image, opaque, row, scrollable, slider, stack, text};
use iced::{window, Color, ContentFit, Element, Length, Size, Subscription, Task};

use crate::edit::{EditStep, EditStore};
use crate::grid::GridSpec;
use crate::loader::{Decoded, Loaded, Loader, Pipeline};
use crate::photo_grid::{CellSource, PhotoGrid, Press, Thumb, Tile, Visible};

const GRID_ID: &str = "gallery-grid";
const CELL_MIN: f32 = 64.0;
const CELL_MAX: f32 = 256.0;
const CELL_DEFAULT: f32 = 160.0;
const GAP: f32 = 8.0;
const CAPTION_H: f32 = 16.0;
/// Thumbnails are requested at the largest cell size so zooming never
/// refetches. A caching [`Loader`] should cache at exactly this edge.
pub const THUMB_EDGE: u32 = CELL_MAX as u32;
/// Lightbox images are decoded to fit a large display, not at full sensor size.
const FULL_EDGE: u32 = 2560;
/// Rows beyond the viewport, each side, that are prefetched and kept.
const PREFETCH_ROWS: usize = 3;
/// Decoded thumbnails held at once. Beyond this, the ones furthest from the
/// viewport are dropped and decoded again if the user scrolls back.
const THUMB_BUDGET: usize = 4000;

/// One photo the gallery shows.
#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub caption: String,
}

/// Everything the gallery needs to run.
#[derive(Clone)]
pub struct Config {
    pub title: String,
    pub entries: Vec<Entry>,
    pub loader: Arc<dyn Loader>,
    /// Where the lightbox reads, saves and exports edits.
    pub edits: Arc<dyn EditStore>,
    /// Decode threads for thumbnails.
    pub workers: usize,
    /// Scripted run for verification: wait for the first screen, open the
    /// lightbox on item 0, step once, then load every thumbnail, print
    /// `SMOKE` timing lines and exit.
    pub smoke: bool,
    /// Scripted edit run for verification: open the lightbox on item 0, run
    /// these steps in order, printing an `EDIT` line for each, and exit. An
    /// `open=<n>` step moves to item n instead.
    /// Empty for a normal run.
    pub edit_script: Vec<EditStep>,
}

/// Open the gallery window. Blocks until it is closed.
pub fn run(config: Config) -> iced::Result {
    let title = config.title.clone();
    iced::application(move || Gallery::new(config.clone()), Gallery::update, Gallery::view)
        .title(move |_: &Gallery| title.clone())
        .subscription(Gallery::subscription)
        .window_size(Size::new(1600.0, 1000.0))
        .run()
}

#[derive(Debug, Clone)]
enum Slot {
    Empty,
    Pending,
    Ready(Thumb),
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmokeStep {
    FirstScreen,
    Lightbox,
    Stepped,
    AllThumbs,
}

struct Lightbox {
    index: usize,
    /// Tags worker results, so a render or export for a lightbox since closed
    /// or reopened is dropped.
    serial: u64,
    /// The rendered preview, edits applied.
    image: Option<Result<Thumb, String>>,
    opened: Instant,
    /// The decoded photo before edits, kept to re-render the preview.
    base: Option<Arc<Decoded>>,
    /// The stored stack, or why it could not be read. Editing is off on an
    /// error, so a sidecar grainfold cannot parse is never written over.
    stack: Result<EditStack, String>,
    /// The slider, in stops. Differs from the stack only mid-drag.
    exposure: f32,
    rendering: bool,
    /// The slider moved while a render was in flight; render again after it.
    dirty: bool,
    exporting: bool,
    status: String,
    /// Mean RGB of the last rendered preview, reported by the edit script.
    mean: f64,
}

#[derive(Debug, Clone)]
enum Message {
    Visible(Visible),
    Zoom(f32),
    Press(Press),
    /// A frame is due while thumbnails are pending: drain finished ones.
    Frame,
    Full(u64, Arc<Result<Decoded, String>>),
    Key(keyboard::Event),
    Step(isize),
    Close,
    /// The exposure slider moved, in stops.
    Exposure(f32),
    /// The exposure slider was released: record and save the edit.
    CommitExposure,
    /// A preview render finished, with its mean RGB. `None` if the worker died.
    Rendered(u64, Option<Arc<(Decoded, f64)>>),
    Undo,
    Export,
    Exported(u64, Result<PathBuf, String>),
}

struct Gallery {
    config: Config,
    slots: Vec<Slot>,
    pipeline: Pipeline,
    /// Loader results, drained once per frame rather than one message per
    /// result: each message costs an `update` and a `view`, which bounded a
    /// warm-cache load at one thumbnail per 0.45 ms.
    results: mpsc::UnboundedReceiver<Loaded>,
    /// Slots marked `Pending` and not yet answered.
    pending: usize,
    cell: f32,
    visible: Visible,
    selected: Option<usize>,
    lightbox: Option<Lightbox>,
    started: Instant,
    ready: usize,
    failed: usize,
    smoke: Option<SmokeStep>,
    /// Remaining steps of a scripted edit run, if this is one.
    script: Option<VecDeque<EditStep>>,
    serial: u64,
}

impl Gallery {
    fn new(config: Config) -> (Gallery, Task<Message>) {
        let (tx, rx) = mpsc::unbounded();
        let paths: Arc<[PathBuf]> = config.entries.iter().map(|e| e.path.clone()).collect();
        let pipeline = Pipeline::new(paths, config.loader.clone(), THUMB_EDGE, config.workers, tx);
        let n = config.entries.len();
        let smoke = config.smoke.then_some(SmokeStep::FirstScreen);
        let script = (!config.edit_script.is_empty()).then(|| config.edit_script.iter().copied().collect());
        let mut g = Gallery {
            config,
            slots: vec![Slot::Empty; n],
            pipeline,
            results: rx,
            pending: 0,
            cell: CELL_DEFAULT,
            visible: Visible::default(),
            selected: None,
            lightbox: None,
            started: Instant::now(),
            ready: 0,
            failed: 0,
            smoke,
            script,
            serial: 0,
        };
        let task = match g.script.as_mut().map(|s| s.front().copied()) {
            Some(Some(EditStep::Open(i))) if i < n => {
                g.script.as_mut().map(VecDeque::pop_front);
                g.open(i)
            }
            Some(_) if n > 0 => g.open(0),
            _ => Task::none(),
        };
        (g, task)
    }

    fn spec(&self) -> GridSpec {
        spec(self.config.entries.len(), self.cell)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Visible(v) => {
                self.visible = v;
                self.request_visible();
                Task::none()
            }
            Message::Zoom(cell) => {
                let next = spec(self.config.entries.len(), cell);
                let y = self.spec().anchored_scroll(&next, self.visible.width, self.visible.top);
                self.cell = cell;
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
            }
            Message::Press(Press::Select(i)) => {
                self.selected = Some(i);
                Task::none()
            }
            Message::Press(Press::Open(i)) => self.open(i),
            Message::Frame => {
                let batch: Vec<Loaded> = std::iter::from_fn(|| self.results.try_recv().ok()).collect();
                if batch.is_empty() {
                    Task::none()
                } else {
                    self.on_loaded(batch)
                }
            }
            Message::Full(serial, r) => {
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                let i = lb.index;
                let ok = match Arc::unwrap_or_clone(r) {
                    Ok(d) => {
                        lb.base = Some(Arc::new(d));
                        true
                    }
                    Err(e) => {
                        lb.image = Some(Err(e));
                        false
                    }
                };
                if let Some(step) = self.smoke {
                    let ms = lb.opened.elapsed().as_secs_f64() * 1e3;
                    println!("SMOKE lightbox index={i} ok={ok} ms={ms:.1}");
                    return Task::batch([self.render(), self.smoke_next(step)]);
                }
                if !ok && self.script.is_some() {
                    println!("EDIT error=could-not-open-photo");
                    return iced::exit();
                }
                self.render()
            }
            Message::Key(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                let undo = matches!(&key, Key::Character(c) if c.as_str() == "z");
                if undo && modifiers.command() && self.lightbox.is_some() {
                    self.undo()
                } else {
                    self.on_key(&key)
                }
            }
            Message::Key(_) => Task::none(),
            Message::Step(d) => self.step(d),
            Message::Close => self.close(),
            Message::Exposure(stops) => {
                let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
                // Two decimals, so the sidecar stores 0.7 rather than 0.70000005.
                lb.exposure = (stops * 100.0).round() / 100.0;
                self.render()
            }
            Message::CommitExposure => {
                self.commit();
                Task::none()
            }
            Message::Rendered(serial, r) => {
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                lb.rendering = false;
                match r {
                    Some(r) => {
                        let (d, mean) = Arc::unwrap_or_clone(r);
                        lb.image = Some(Ok(to_thumb(d)));
                        lb.mean = mean;
                    }
                    None => lb.image = Some(Err("preview render thread died".into())),
                }
                if lb.dirty {
                    return self.render();
                }
                self.script_idle()
            }
            Message::Undo => self.undo(),
            Message::Export => self.export(),
            Message::Exported(serial, r) => {
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                lb.exporting = false;
                lb.status = match r {
                    Ok(p) => format!("Exported to {}", p.display()),
                    Err(e) => format!("Export failed: {e}"),
                };
                if self.script.is_some() {
                    println!("EDIT export status={:?}", lb.status);
                }
                self.script_idle()
            }
        }
    }

    /// Re-render the lightbox preview from the decoded base, the stored stack
    /// and the slider. At most one render runs; a slider move during it marks
    /// the preview dirty and the next render starts when this one lands.
    fn render(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
        let Some(base) = lb.base.clone() else { return Task::none() };
        if lb.rendering {
            lb.dirty = true;
            return Task::none();
        }
        lb.rendering = true;
        lb.dirty = false;
        let mut preview = lb.stack.clone().unwrap_or_default();
        if exposure_of(&preview) != lb.exposure {
            // The slider range is the op's bounds, so this cannot fail.
            let _ = preview.set(Op::Exposure(lb.exposure));
        }
        let serial = lb.serial;
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let (width, height, rgba) = grainfold_edit::apply(&preview, base.width, base.height, &base.rgba);
            let mean = mean_rgb(&rgba);
            let _ = tx.send(Arc::new((Decoded { width, height, rgba }, mean)));
        });
        Task::perform(rx, move |r| Message::Rendered(serial, r.ok()))
    }

    /// Record the slider as one undoable edit and save it, if it moved.
    fn commit(&mut self) {
        let Some(lb) = self.lightbox.as_mut() else { return };
        let Ok(stack) = lb.stack.as_mut() else { return };
        if exposure_of(stack) == lb.exposure {
            return;
        }
        let path = &self.config.entries[lb.index].path;
        lb.status = match stack.set(Op::Exposure(lb.exposure)) {
            Err(e) => format!("Could not apply exposure: {e}"),
            Ok(_) => match self.config.edits.save(path, stack) {
                Ok(()) => format!("Saved exposure {:+.2} EV", lb.exposure),
                Err(e) => format!("Could not save the edit: {e}"),
            },
        };
    }

    fn undo(&mut self) -> Task<Message> {
        // A drag not yet released is an edit too; record it so undo reverts it.
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
        let Ok(stack) = lb.stack.as_mut() else { return Task::none() };
        let path = &self.config.entries[lb.index].path;
        lb.status = match stack.undo() {
            Ok(None) => "Nothing to undo".into(),
            Err(e) => format!("Could not undo: {e}"),
            Ok(Some(a)) => match self.config.edits.save(path, stack) {
                Ok(()) => format!("Undid {}", a.op.kind().key()),
                Err(e) => format!("Undid {}, but could not save: {e}", a.op.kind().key()),
            },
        };
        lb.exposure = exposure_of(stack);
        self.render()
    }

    fn export(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
        let Ok(stack) = lb.stack.clone() else { return Task::none() };
        if lb.exporting {
            return Task::none();
        }
        lb.exporting = true;
        lb.status = "Exporting".into();
        let (serial, path, edits) = (lb.serial, self.config.entries[lb.index].path.clone(), self.config.edits.clone());
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(edits.export(&path, &stack));
        });
        Task::perform(rx, move |r| {
            Message::Exported(serial, r.unwrap_or_else(|_| Err("export thread died".into())))
        })
    }

    /// Run the next scripted edit step once nothing is in flight.
    fn script_idle(&mut self) -> Task<Message> {
        let busy = self.lightbox.as_ref().is_none_or(|lb| lb.rendering || lb.exporting || lb.image.is_none());
        if self.script.is_none() || busy {
            return Task::none();
        }
        let Some(step) = self.script.as_mut().and_then(VecDeque::pop_front) else {
            println!("EDIT done");
            return iced::exit();
        };
        match step {
            EditStep::Show => {
                if let Some(lb) = &self.lightbox {
                    let (ops, journal) = match &lb.stack {
                        Ok(s) => (format!("{:?}", s.ops()), s.journal().len()),
                        Err(e) => (format!("unreadable: {e}"), 0),
                    };
                    println!(
                        "EDIT show photo={} exposure={:+.2} ops={ops} journal={journal} preview_mean={:.2}",
                        self.config.entries[lb.index].caption,
                        lb.exposure,
                        lb.mean
                    );
                }
                self.script_idle()
            }
            EditStep::Exposure(stops) => {
                let t = self.update(Message::Exposure(stops));
                self.commit();
                self.print_status("exposure");
                t
            }
            EditStep::Undo => {
                let t = self.undo();
                self.print_status("undo");
                t
            }
            EditStep::Export => self.export(),
            EditStep::Open(i) if i < self.config.entries.len() => self.open(i),
            EditStep::Open(i) => {
                println!("EDIT error=no-item-{i}");
                iced::exit()
            }
        }
    }

    fn print_status(&self, step: &str) {
        if let Some(lb) = &self.lightbox {
            println!("EDIT {step} status={:?}", lb.status);
        }
    }

    fn on_key(&mut self, key: &Key) -> Task<Message> {
        let Key::Named(named) = key else { return Task::none() };
        let cols = self.spec().columns(self.visible.width) as isize;
        match (named, self.lightbox.is_some()) {
            (Named::Escape, true) => self.close(),
            (Named::ArrowLeft, _) => self.step(-1),
            (Named::ArrowRight | Named::Space, _) => self.step(1),
            (Named::ArrowUp, false) => self.step(-cols),
            (Named::ArrowDown, false) => self.step(cols),
            (Named::Enter, false) => self.selected.map_or_else(Task::none, |i| self.open(i)),
            _ => Task::none(),
        }
    }

    /// Move the selection, or the lightbox, by `delta` items.
    fn step(&mut self, delta: isize) -> Task<Message> {
        let n = self.config.entries.len();
        if n == 0 {
            return Task::none();
        }
        let from = self.lightbox.as_ref().map(|lb| lb.index).or(self.selected).unwrap_or(0);
        let to = (from as isize + delta).clamp(0, n as isize - 1) as usize;
        self.selected = Some(to);
        if self.lightbox.is_some() {
            return if to == from { Task::none() } else { self.open(to) };
        }
        let g = self.spec();
        let y = g.scroll_to_reveal(self.visible.width, to, self.visible.top, self.visible.height);
        if y == self.visible.top {
            Task::none()
        } else {
            operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
        }
    }

    fn open(&mut self, index: usize) -> Task<Message> {
        self.commit();
        self.selected = Some(index);
        self.serial += 1;
        let serial = self.serial;
        let path = self.config.entries[index].path.clone();
        let stack = self.config.edits.load(&path);
        let status = match &stack {
            Ok(_) => String::new(),
            Err(e) => format!("Editing is off for this photo: {e}"),
        };
        let exposure = stack.as_ref().map_or(0.0, exposure_of);
        self.lightbox = Some(Lightbox {
            index,
            serial,
            image: None,
            opened: Instant::now(),
            base: None,
            stack,
            exposure,
            rendering: false,
            dirty: false,
            exporting: false,
            status,
            mean: 0.0,
        });
        let (tx, rx) = oneshot::channel();
        let loader = self.config.loader.clone();
        std::thread::spawn(move || {
            let _ = tx.send(loader.load(&path, FULL_EDGE));
        });
        Task::perform(rx, move |r| {
            Message::Full(serial, Arc::new(r.unwrap_or_else(|_| Err("loader thread died".into()))))
        })
    }

    fn close(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.take() else { return Task::none() };
        let g = self.spec();
        let y = g.scroll_to_reveal(self.visible.width, lb.index, self.visible.top, self.visible.height);
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
    }

    /// Rows on screen plus prefetch, as an item range.
    fn wanted(&self) -> Range<usize> {
        let g = self.spec();
        let w = self.visible.width;
        let rows = g.visible_rows(w, self.visible.top, self.visible.height, PREFETCH_ROWS);
        let start = g.row_items(w, rows.start).start;
        let end = if rows.is_empty() { start } else { g.row_items(w, rows.end - 1).end };
        start..end
    }

    fn request_visible(&mut self) {
        if self.visible.width <= 0.0 {
            return;
        }
        let window = if self.smoke == Some(SmokeStep::AllThumbs) {
            0..self.slots.len()
        } else {
            self.wanted()
        };
        // Visible rows first, then prefetch rows, nearest the viewport first.
        let g = self.spec();
        let w = self.visible.width;
        let on_screen = g.visible_rows(w, self.visible.top, self.visible.height, 0);
        let first = g.row_items(w, on_screen.start).start;
        let mut order: Vec<usize> = window.clone().collect();
        order.sort_by_key(|&i| (i < first, i.abs_diff(first)));
        let todo: Vec<usize> =
            order.into_iter().filter(|&i| matches!(self.slots[i], Slot::Empty)).collect();
        for &i in &todo {
            self.slots[i] = Slot::Pending;
        }
        self.pending += todo.len();
        if !todo.is_empty() {
            self.pipeline.request(&todo, window);
        }
        self.evict();
    }

    /// Keep decoded thumbnails within budget by dropping the furthest ones.
    fn evict(&mut self) {
        if self.ready <= THUMB_BUDGET {
            return;
        }
        let keep = self.wanted();
        let centre = (keep.start + keep.end) / 2;
        let mut far: Vec<usize> = (0..self.slots.len())
            .filter(|i| !keep.contains(i) && matches!(self.slots[*i], Slot::Ready(_)))
            .collect();
        far.sort_by_key(|&i| std::cmp::Reverse(i.abs_diff(centre)));
        for i in far.into_iter().take(self.ready - THUMB_BUDGET) {
            self.slots[i] = Slot::Empty;
            self.ready -= 1;
        }
    }

    fn on_loaded(&mut self, batch: Vec<Loaded>) -> Task<Message> {
        self.pending = self.pending.saturating_sub(batch.len());
        for l in batch {
            match l {
                Loaded::Done(i, Ok(d)) => {
                    self.slots[i] = Slot::Ready(to_thumb(d));
                    self.ready += 1;
                }
                Loaded::Done(i, Err(e)) => {
                    eprintln!("thumbnail failed: {}: {e}", self.config.entries[i].path.display());
                    self.slots[i] = Slot::Failed;
                    self.failed += 1;
                }
                Loaded::Skipped(i) => self.slots[i] = Slot::Empty,
            }
        }
        match self.smoke {
            Some(SmokeStep::FirstScreen) => {
                let window = self.wanted();
                if !window.is_empty() && window.clone().all(|i| self.settled(i)) {
                    println!(
                        "SMOKE first_screen items={} ready={} failed={} ms={:.1}",
                        window.len(),
                        self.ready,
                        self.failed,
                        self.started.elapsed().as_secs_f64() * 1e3
                    );
                    return self.smoke_next(SmokeStep::FirstScreen);
                }
            }
            Some(SmokeStep::AllThumbs) if (0..self.slots.len()).all(|i| self.settled(i)) => {
                println!(
                    "SMOKE all_thumbs items={} ready={} failed={} ms={:.1} queued={}",
                    self.slots.len(),
                    self.ready,
                    self.failed,
                    self.started.elapsed().as_secs_f64() * 1e3,
                    self.pipeline.queued()
                );
                return iced::exit();
            }
            _ => {}
        }
        Task::none()
    }

    fn settled(&self, i: usize) -> bool {
        matches!(self.slots[i], Slot::Ready(_) | Slot::Failed)
    }

    fn smoke_next(&mut self, done: SmokeStep) -> Task<Message> {
        match done {
            SmokeStep::FirstScreen => {
                self.smoke = Some(SmokeStep::Lightbox);
                self.open(0)
            }
            SmokeStep::Lightbox => {
                self.smoke = Some(SmokeStep::Stepped);
                self.step(1)
            }
            SmokeStep::Stepped => {
                self.smoke = Some(SmokeStep::AllThumbs);
                let t = self.close();
                self.started = Instant::now();
                self.request_visible();
                t
            }
            SmokeStep::AllThumbs => Task::none(),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let g = self.spec();
        let status = format!(
            "{} photos, {} thumbnails ready, {} failed",
            self.config.entries.len(),
            self.ready,
            self.failed
        );
        let toolbar = container(
            row![
                text("Zoom"),
                slider(CELL_MIN..=CELL_MAX, self.cell, Message::Zoom).width(240),
                text(status),
            ]
            .spacing(12),
        )
        .padding(8);
        let grid = scrollable(
            PhotoGrid::new(g, self)
                .selected(self.selected)
                .on_press(Message::Press)
                .on_visible(Message::Visible),
        )
        .id(GRID_ID)
        .width(Length::Fill)
        .height(Length::Fill);
        let base: Element<'_, Message> = column![toolbar, grid].into();
        match &self.lightbox {
            None => base,
            Some(lb) => stack![base, opaque(self.lightbox_view(lb))].into(),
        }
    }

    fn lightbox_view(&self, lb: &Lightbox) -> Element<'_, Message> {
        let entry = &self.config.entries[lb.index];
        let body: Element<'_, Message> = match (&lb.image, &self.slots[lb.index]) {
            (Some(Ok(t)), _) | (None, Slot::Ready(t)) => {
                image(t.handle.clone()).content_fit(ContentFit::Contain).width(Length::Fill).height(Length::Fill).into()
            }
            (Some(Err(e)), _) => center(text(format!("Could not open this photo: {e}"))).into(),
            (None, _) => center(text("Loading")).into(),
        };
        let bar = row![
            button("Previous").on_press(Message::Step(-1)),
            button("Next").on_press(Message::Step(1)),
            button("Close").on_press(Message::Close),
            text(format!("{}  ({} of {})", entry.caption, lb.index + 1, self.config.entries.len())),
        ]
        .spacing(12);
        let editable = lb.stack.as_ref().ok();
        let mut tools = row![].spacing(12).align_y(iced::Alignment::Center);
        if let Some(stack) = editable {
            let b = OpKind::Exposure.bounds().expect("exposure is a scalar op");
            let can_undo = !stack.journal_is_empty() || exposure_of(stack) != lb.exposure;
            tools = tools
                .push(text("Exposure"))
                .push(
                    slider(b.min..=b.max, lb.exposure, Message::Exposure)
                        .step(0.05f32)
                        .on_release(Message::CommitExposure)
                        .width(240),
                )
                .push(text(format!("{:+.2} EV", lb.exposure)))
                .push(button("Undo").on_press_maybe(can_undo.then_some(Message::Undo)))
                .push(button("Export").on_press_maybe(
                    (!lb.exporting && lb.base.is_some()).then_some(Message::Export),
                ));
        }
        tools = tools.push(text(lb.status.clone()));
        container(column![container(bar).padding(8), container(tools).padding([0, 8]), body])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style::default().background(Color::from_rgb(0.05, 0.05, 0.05)))
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let keys = keyboard::listen().map(Message::Key);
        if self.pending == 0 {
            keys
        } else {
            Subscription::batch([keys, window::frames().map(|_| Message::Frame)])
        }
    }
}

impl CellSource for Gallery {
    fn cell(&self, index: usize) -> Tile {
        match &self.slots[index] {
            Slot::Ready(t) => Tile::Ready(t.clone()),
            Slot::Failed => Tile::Failed,
            Slot::Empty | Slot::Pending => Tile::Loading,
        }
    }

    fn caption(&self, index: usize) -> &str {
        &self.config.entries[index].caption
    }
}

fn spec(items: usize, cell: f32) -> GridSpec {
    GridSpec { item_count: items, cell, gap: GAP, caption: CAPTION_H }
}

/// The stack's exposure in stops, 0 when it has none.
fn exposure_of(stack: &EditStack) -> f32 {
    match stack.get(OpKind::Exposure) {
        Some(Op::Exposure(stops)) => stops,
        _ => 0.0,
    }
}

/// Mean of the R, G and B channels over an RGBA8 buffer, 0 when empty.
fn mean_rgb(rgba: &[u8]) -> f64 {
    let px = rgba.len() / 4;
    if px == 0 {
        return 0.0;
    }
    let sum: u64 = rgba.as_chunks::<4>().0.iter().map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum();
    sum as f64 / (px * 3) as f64
}

fn to_thumb(d: Decoded) -> Thumb {
    Thumb { handle: Handle::from_rgba(d.width, d.height, Bytes::from(d.rgba)), width: d.width, height: d.height }
}
