//! The walking skeleton gallery: a zoomable thumbnail grid over a list of
//! files, with a lightbox.
//!
//! Click selects, double-click or Enter opens the lightbox. Arrow keys move
//! the selection in the grid and step through photos in the lightbox. Escape
//! closes it. Thumbnails and full images are decoded by a [`Loader`] on
//! worker threads; this module only turns finished pixels into GPU handles.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::image::Handle;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{button, center, column, container, image, opaque, row, scrollable, slider, stack, text};
use iced::{window, Color, ContentFit, Element, Length, Size, Subscription, Task};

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
    /// Decode threads for thumbnails.
    pub workers: usize,
    /// Scripted run for verification: wait for the first screen, open the
    /// lightbox on item 0, step once, then load every thumbnail, print
    /// `SMOKE` timing lines and exit.
    pub smoke: bool,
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
    image: Option<Result<Thumb, String>>,
    opened: Instant,
}

#[derive(Debug, Clone)]
enum Message {
    Visible(Visible),
    Zoom(f32),
    Press(Press),
    /// A frame is due while thumbnails are pending: drain finished ones.
    Frame,
    Full(usize, Arc<Result<Decoded, String>>),
    Key(keyboard::Event),
    Step(isize),
    Close,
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
}

impl Gallery {
    fn new(config: Config) -> (Gallery, Task<Message>) {
        let (tx, rx) = mpsc::unbounded();
        let paths: Arc<[PathBuf]> = config.entries.iter().map(|e| e.path.clone()).collect();
        let pipeline = Pipeline::new(paths, config.loader.clone(), THUMB_EDGE, config.workers, tx);
        let n = config.entries.len();
        let smoke = config.smoke.then_some(SmokeStep::FirstScreen);
        let g = Gallery {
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
        };
        (g, Task::none())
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
            Message::Full(i, r) => {
                if let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.index == i) {
                    lb.image = Some(Arc::unwrap_or_clone(r).map(to_thumb));
                    if let Some(step) = self.smoke {
                        let ms = lb.opened.elapsed().as_secs_f64() * 1e3;
                        let ok = lb.image.as_ref().is_some_and(Result::is_ok);
                        println!("SMOKE lightbox index={i} ok={ok} ms={ms:.1}");
                        return self.smoke_next(step);
                    }
                }
                Task::none()
            }
            Message::Key(keyboard::Event::KeyPressed { key, .. }) => self.on_key(&key),
            Message::Key(_) => Task::none(),
            Message::Step(d) => self.step(d),
            Message::Close => self.close(),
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
        self.selected = Some(index);
        self.lightbox = Some(Lightbox { index, image: None, opened: Instant::now() });
        let (tx, rx) = oneshot::channel();
        let loader = self.config.loader.clone();
        let path = self.config.entries[index].path.clone();
        std::thread::spawn(move || {
            let _ = tx.send(loader.load(&path, FULL_EDGE));
        });
        Task::perform(rx, move |r| {
            Message::Full(index, Arc::new(r.unwrap_or_else(|_| Err("loader thread died".into()))))
        })
    }

    fn close(&mut self) -> Task<Message> {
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
        container(column![container(bar).padding(8), body])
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

fn to_thumb(d: Decoded) -> Thumb {
    Thumb { handle: Handle::from_rgba(d.width, d.height, Bytes::from(d.rgba)), width: d.width, height: d.height }
}
