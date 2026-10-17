//! The library window, laid out as Picasa's: a menu bar, a toolbar, a body
//! of the folder list beside the thumbnail grid, and a bottom bar of the
//! photo tray and the output buttons. The bands are drawn in [`shell`].
//!
//! The grid is grouped under one header per folder. The app hands the photos
//! over already grouped, folder by folder, so a folder is a contiguous range
//! of entries; selecting a folder or typing in the search field narrows what
//! the grid shows to a sorted subset of entry indices, and the grid's
//! positions map back through it. Every per-photo state, and every scripted
//! `open=<n>`, uses the entry index.
//!
//! Click selects, double-click or Enter opens the lightbox (the photo viewer
//! below the menu bar; Stage B replaces it with the Edit screen). Arrow keys
//! move the selection in the grid and step through the shown photos in the
//! lightbox. Escape closes it.
//!
//! Most Picasa controls have no engine behind them yet. They are drawn
//! disabled, with the reason on hover, never enabled and inert. Thumbnails and full images are decoded by a [`Loader`] on
//! worker threads; this module only turns finished pixels into GPU handles.
//!
//! The lightbox edits exposure. Dragging the slider re-renders the preview
//! with [`grainfold_edit::apply`] on a worker thread, at most one render in
//! flight; releasing it records one undo journal entry and saves through the
//! [`EditStore`]. Undo (the button or Cmd/Ctrl+Z) pops that journal and Redo
//! (the button, Cmd/Ctrl+Shift+Z or Cmd/Ctrl+Y) replays it; the store
//! persists both, so they still work after a restart.
//!
//! Export metadata: the File menu's "Keep Metadata on Export" item, on by
//! default, decides whether exports carry the photo's EXIF and XMP. Each photo
//! can also be marked to strip (M in the grid, or the box in the lightbox);
//! a marked cell carries a STRIP badge. Export Album (File menu) writes every photo,
//! stripping the marked ones and keeping the rest, and reports each file.
//! Marks last for the session; they are not written to the sidecar.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use bytes::Bytes;
use grainfold_edit::{EditStack, Op, OpKind, Rotate};
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::image::Handle;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{button, center, checkbox, column, container, image, row, slider, text};
use iced::{event, mouse, window, Color, ContentFit, Element, Event, Length, Size, Subscription, Task};

use crate::edit::{export_album, AlbumResult, EditStep, EditStore, MetadataChoice, RotateDir};
use crate::grid::{GridSpec, Sections};
use crate::loader::{Decoded, Loaded, Loader, Pipeline};
use crate::photo_grid::{CellSource, Press, Thumb, Tile, Visible};

mod shell;

const GRID_ID: &str = "gallery-grid";
const CELL_MIN: f32 = 64.0;
const CELL_MAX: f32 = 256.0;
const CELL_DEFAULT: f32 = 160.0;
const GAP: f32 = 8.0;
const CAPTION_H: f32 = 16.0;
/// The folder header band above each folder's thumbnails.
const HEADER_H: f32 = 34.0;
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
/// The folder list's width, per the layout spec, and how far it resizes.
const PANEL_W: f32 = 220.0;
const PANEL_MIN: f32 = 160.0;
const PANEL_MAX: f32 = 480.0;

/// One photo the gallery shows.
#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub caption: String,
}

/// One folder of the library: a directory that contains photos. Its photos
/// are the entries in `range`, so the app must hand entries over grouped
/// folder by folder, in the order the folder list shows them.
#[derive(Debug, Clone)]
pub struct Folder {
    /// The directory's name on disk.
    pub name: String,
    pub path: PathBuf,
    /// The folder's date, shown in its header and used to sort the list.
    pub date: Option<SystemTime>,
    pub range: Range<usize>,
}

/// Everything the gallery needs to run.
#[derive(Clone)]
pub struct Config {
    pub title: String,
    pub entries: Vec<Entry>,
    /// The folders, in list order, covering `entries`. Empty means one
    /// folder holding everything.
    pub folders: Vec<Folder>,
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
        .window_size(Size::new(1760.0, 1100.0))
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

/// The menu bar's menus, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuId {
    File,
    Edit,
    View,
    Tools,
    Help,
}

/// What an export over several photos was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Batch {
    /// File > Export Album: every photo.
    Album,
    /// The bottom bar's Export: the photos in the tray.
    Tray,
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
    /// A press on a grid position, not an entry index.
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
    Redo,
    Export,
    Exported(u64, Result<PathBuf, String>),
    /// The "Keep metadata on export" item changed.
    KeepMetadata(bool),
    /// Set or clear one photo's strip mark.
    MarkStrip(usize, bool),
    ExportAlbum,
    AlbumDone(Batch, Vec<AlbumResult>),
    /// Open a menu, or close the open one.
    Menu(Option<MenuId>),
    /// A menu item: close the menu, then act.
    Pick(Box<Message>),
    Exit,
    FullScreen,
    About(bool),
    Search(String),
    /// Select a folder in the left panel, or every folder.
    PickFolder(Option<usize>),
    /// Clear the folder and the search: show every photo.
    ShowAll,
    /// Expand or collapse one of the left panel's collections.
    Collapse(usize),
    ResizeStart,
    ResizeTo(f32),
    ResizeEnd,
    Hold,
    ClearTray,
    ExportTray,
    Rotate(RotateDir),
    /// The stored rotation of every photo, read once at startup off the UI
    /// thread so the grid can draw rotated thumbnails.
    Rotations(Vec<Option<u8>>),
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
    /// Entry index.
    selected: Option<usize>,
    lightbox: Option<Lightbox>,
    started: Instant,
    ready: usize,
    failed: usize,
    smoke: Option<SmokeStep>,
    /// Remaining steps of a scripted edit run, if this is one.
    script: Option<VecDeque<EditStep>>,
    serial: u64,
    /// The "Keep metadata on export" item. Off strips every export.
    keep_metadata: bool,
    /// Per photo: strip its metadata on export even when keeping is on.
    strip: Vec<bool>,
    album_running: bool,
    album_status: String,
    /// The folders, never empty when there are photos.
    folders: Vec<Folder>,
    /// Entry index to folder index.
    folder_of: Vec<usize>,
    /// The folder selected in the left panel, if one is.
    folder: Option<usize>,
    search: String,
    /// What the grid shows: entry indices, ascending, so a position maps to an
    /// entry by indexing and back by binary search.
    shown: Vec<usize>,
    /// The grid's sections, as (folder, photos shown) pairs.
    sections: Vec<(usize, usize)>,
    /// Folders, Albums, People, Places: collapsed or not.
    collapsed: [bool; 4],
    panel_w: f32,
    resizing: bool,
    menu: Option<MenuId>,
    about: bool,
    fullscreen: bool,
    /// The photo tray's held photos, entry indices in the order held.
    held: Vec<usize>,
    /// Clockwise quarter turns stored for each photo, drawn on its thumbnail.
    turns: Vec<u8>,
    /// Photos whose rotation this session has read or changed, so the
    /// startup read cannot land late over a newer value.
    turns_known: Vec<bool>,
    /// The selected photo's stack, for the library's undo, redo and rotate.
    picked: Option<Result<EditStack, String>>,
    /// What the last library action did, shown in the status line.
    status: String,
}

impl Gallery {
    fn new(config: Config) -> (Gallery, Task<Message>) {
        let (tx, rx) = mpsc::unbounded();
        let paths: Arc<[PathBuf]> = config.entries.iter().map(|e| e.path.clone()).collect();
        let pipeline = Pipeline::new(paths.clone(), config.loader.clone(), THUMB_EDGE, config.workers, tx);
        let n = config.entries.len();
        let smoke = config.smoke.then_some(SmokeStep::FirstScreen);
        let script = (!config.edit_script.is_empty()).then(|| config.edit_script.iter().cloned().collect());
        let folders = folders_covering(&config.folders, n);
        let mut folder_of = vec![0; n];
        for (f, folder) in folders.iter().enumerate() {
            for i in folder.range.clone() {
                folder_of[i] = f;
            }
        }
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
            keep_metadata: true,
            strip: vec![false; n],
            album_running: false,
            album_status: String::new(),
            folders,
            folder_of,
            folder: None,
            search: String::new(),
            shown: Vec::new(),
            sections: Vec::new(),
            collapsed: [false; 4],
            panel_w: PANEL_W,
            resizing: false,
            menu: None,
            about: false,
            fullscreen: false,
            held: Vec::new(),
            turns: vec![0; n],
            turns_known: vec![false; n],
            picked: None,
            status: String::new(),
        };
        g.refilter();
        let edits = g.config.edits.clone();
        let (rtx, rrx) = oneshot::channel();
        std::thread::spawn(move || {
            let turns = paths.iter().map(|p| edits.load(p).ok().map(|s| turns_of(&s))).collect();
            let _ = rtx.send(turns);
        });
        let turns = Task::perform(rrx, |r| Message::Rotations(r.unwrap_or_default()));
        let task = match g.script.as_ref().map(|s| s.front().cloned()) {
            Some(Some(EditStep::Open(i))) if i < n => {
                g.script.as_mut().map(VecDeque::pop_front);
                g.open(i)
            }
            Some(_) if n > 0 => g.open(0),
            _ => Task::none(),
        };
        (g, Task::batch([turns, task]))
    }

    fn layout(&self) -> Sections {
        layout(&self.sections, self.cell)
    }

    /// The grid position showing entry `i`, if it is shown.
    fn pos_of(&self, i: usize) -> Option<usize> {
        self.shown.binary_search(&i).ok()
    }

    /// Recompute what the grid shows from the folder and the search field.
    fn refilter(&mut self) {
        let q = self.search.trim().to_lowercase();
        let range = self.folder.map_or(0..self.config.entries.len(), |f| self.folders[f].range.clone());
        self.shown = range
            .filter(|&i| {
                let e = &self.config.entries[i];
                q.is_empty() || e.caption.to_lowercase().contains(&q) || file_name(&e.path).to_lowercase().contains(&q)
            })
            .collect();
        self.sections.clear();
        for &i in &self.shown {
            let f = self.folder_of[i];
            match self.sections.last_mut() {
                Some((last, count)) if *last == f => *count += 1,
                _ => self.sections.push((f, 1)),
            }
        }
    }

    /// Apply a filter change and start the grid from the top.
    fn filter_changed(&mut self) -> Task<Message> {
        self.refilter();
        self.request_visible();
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y: 0.0 })
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Visible(v) => {
                self.visible = v;
                self.request_visible();
                Task::none()
            }
            Message::Zoom(cell) => {
                let next = layout(&self.sections, cell);
                let y = self.layout().anchored_scroll(&next, self.visible.width, self.visible.top);
                self.cell = cell;
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
            }
            Message::Press(Press::Select(p)) => {
                if let Some(&i) = self.shown.get(p) {
                    self.select(i);
                }
                Task::none()
            }
            Message::Press(Press::Open(p)) => match self.shown.get(p) {
                Some(&i) => self.open(i),
                None => Task::none(),
            },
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
                let ch = |s: &str| matches!(&key, Key::Character(c) if c.eq_ignore_ascii_case(s));
                let edit_key = modifiers.command();
                if edit_key && ch("z") && !modifiers.shift() {
                    self.undo()
                } else if edit_key && (ch("z") || ch("y")) {
                    self.redo()
                } else if ch("m") && !modifiers.command() && self.lightbox.is_none() {
                    if let Some(i) = self.selected {
                        self.strip[i] = !self.strip[i];
                    }
                    Task::none()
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
            Message::Redo => self.redo(),
            Message::Export => self.export(),
            Message::KeepMetadata(keep) => {
                self.keep_metadata = keep;
                Task::none()
            }
            Message::MarkStrip(i, on) => {
                self.strip[i] = on;
                Task::none()
            }
            Message::ExportAlbum => self.export_album(),
            Message::ExportTray => self.export_tray(),
            Message::AlbumDone(batch, results) => self.batch_done(batch, results),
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
            Message::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                Task::none()
            }
            Message::Pick(m) => {
                self.menu = None;
                self.update(*m)
            }
            Message::Exit => {
                self.commit();
                iced::exit()
            }
            Message::FullScreen => {
                self.fullscreen = !self.fullscreen;
                let mode = if self.fullscreen { window::Mode::Fullscreen } else { window::Mode::Windowed };
                window::latest().and_then(move |id| window::set_mode(id, mode))
            }
            Message::About(on) => {
                self.about = on;
                Task::none()
            }
            Message::Search(q) => {
                self.search = q;
                self.filter_changed()
            }
            Message::PickFolder(f) => {
                // Selecting the selected folder again shows every folder.
                self.folder = if f == self.folder { None } else { f };
                self.filter_changed()
            }
            Message::ShowAll => {
                (self.folder, self.search) = (None, String::new());
                self.filter_changed()
            }
            Message::Collapse(c) => {
                self.collapsed[c] = !self.collapsed[c];
                Task::none()
            }
            Message::ResizeStart => {
                self.resizing = true;
                Task::none()
            }
            Message::ResizeTo(x) => {
                if self.resizing {
                    self.panel_w = x.clamp(PANEL_MIN, PANEL_MAX);
                }
                Task::none()
            }
            Message::ResizeEnd => {
                self.resizing = false;
                Task::none()
            }
            Message::Hold => {
                self.hold();
                Task::none()
            }
            Message::ClearTray => {
                self.held.clear();
                Task::none()
            }
            Message::Rotate(dir) => self.rotate(dir),
            Message::Rotations(turns) => {
                for (i, t) in turns.into_iter().enumerate().take(self.turns.len()) {
                    if let (Some(t), false) = (t, self.turns_known[i]) {
                        self.turns[i] = t;
                    }
                }
                Task::none()
            }
        }
    }

    /// Select entry `i` in the grid and read its stack for the library's
    /// undo, redo and rotate.
    fn select(&mut self, i: usize) {
        self.selected = Some(i);
        let stack = self.config.edits.load(&self.config.entries[i].path);
        if let Ok(s) = &stack {
            self.learn_turns(i, s);
        }
        self.picked = Some(stack);
    }

    fn learn_turns(&mut self, i: usize, stack: &EditStack) {
        self.turns[i] = turns_of(stack);
        self.turns_known[i] = true;
    }

    /// Hold the selected photo in the tray.
    fn hold(&mut self) {
        if let Some(i) = self.selected.filter(|i| !self.held.contains(i)) {
            self.held.push(i);
        }
    }

    /// The tray: held photos, then the selection if it is not held.
    fn tray(&self) -> Vec<usize> {
        let mut t = self.held.clone();
        t.extend(self.selected.filter(|i| !self.held.contains(i)));
        t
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
        if self.lightbox.is_none() {
            return self.library_history(false);
        }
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
        let (i, t) = (lb.index, turns_of(stack));
        (self.turns[i], self.turns_known[i]) = (t, true);
        self.render()
    }

    fn redo(&mut self) -> Task<Message> {
        if self.lightbox.is_none() {
            return self.library_history(true);
        }
        let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
        let Ok(stack) = lb.stack.as_mut() else { return Task::none() };
        if exposure_of(stack) != lb.exposure {
            // An unreleased drag is a new edit, which would clear the redo
            // history; redo is offered only once it is released.
            lb.status = "Nothing to redo".into();
            return Task::none();
        }
        let path = &self.config.entries[lb.index].path;
        lb.status = match stack.redo() {
            Ok(None) => "Nothing to redo".into(),
            Err(e) => format!("Could not redo: {e}"),
            Ok(Some(a)) => match self.config.edits.save(path, stack) {
                Ok(()) => format!("Redid {}", a.op.kind().key()),
                Err(e) => format!("Redid {}, but could not save: {e}", a.op.kind().key()),
            },
        };
        lb.exposure = exposure_of(stack);
        let (i, t) = (lb.index, turns_of(stack));
        (self.turns[i], self.turns_known[i]) = (t, true);
        self.render()
    }

    /// Undo or redo on the photo selected in the library, through the same
    /// durable journal the lightbox uses.
    fn library_history(&mut self, redo: bool) -> Task<Message> {
        let Some(i) = self.selected else { return Task::none() };
        let Some(Ok(stack)) = self.picked.as_mut() else { return Task::none() };
        let (verb, r) = if redo { ("Redid", stack.redo()) } else { ("Undid", stack.undo()) };
        self.status = match r {
            Ok(None) => format!("Nothing to {}", if redo { "redo" } else { "undo" }),
            Err(e) => format!("Could not {}: {e}", if redo { "redo" } else { "undo" }),
            Ok(Some(a)) => match self.config.edits.save(&self.config.entries[i].path, stack) {
                Ok(()) => format!("{verb} {} on {}", a.op.kind().key(), self.config.entries[i].caption),
                Err(e) => format!("{verb} {}, but could not save: {e}", a.op.kind().key()),
            },
        };
        let t = turns_of(stack);
        (self.turns[i], self.turns_known[i]) = (t, true);
        Task::none()
    }

    /// Whether Undo and Redo have something to act on, and if not, why.
    fn history_state(&self) -> (Result<(), &'static str>, Result<(), &'static str>) {
        let none = "Select a photo first";
        let (undo, redo) = match (&self.lightbox, &self.picked) {
            (Some(lb), _) => match &lb.stack {
                Ok(s) => (
                    !s.journal_is_empty() || exposure_of(s) != lb.exposure,
                    !s.redo_is_empty() && exposure_of(s) == lb.exposure,
                ),
                Err(_) => return (Err("Editing is off for this photo"), Err("Editing is off for this photo")),
            },
            (None, Some(Ok(s))) if self.selected.is_some() => (!s.journal_is_empty(), !s.redo_is_empty()),
            (None, Some(Err(_))) => return (Err("Editing is off for this photo"), Err("Editing is off for this photo")),
            _ => return (Err(none), Err(none)),
        };
        (undo.then_some(()).ok_or("Nothing to undo"), redo.then_some(()).ok_or("Nothing to redo"))
    }

    /// Rotate the current photo a quarter turn: the open lightbox's, else the
    /// one selected in the library. Saved as a rotate op, undoable like any
    /// other edit.
    fn rotate(&mut self, dir: RotateDir) -> Task<Message> {
        let step = match dir {
            RotateDir::Left => 3,
            RotateDir::Right => 1,
        };
        if self.lightbox.is_some() {
            self.commit();
            let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
            let i = lb.index;
            let Ok(stack) = lb.stack.as_mut() else { return Task::none() };
            lb.status = turn(stack, step, self.config.edits.as_ref(), &self.config.entries[i].path);
            let t = turns_of(stack);
            (self.turns[i], self.turns_known[i]) = (t, true);
            return self.render();
        }
        let Some(i) = self.selected else { return Task::none() };
        let Some(Ok(stack)) = self.picked.as_mut() else { return Task::none() };
        self.status = turn(stack, step, self.config.edits.as_ref(), &self.config.entries[i].path);
        let t = turns_of(stack);
        (self.turns[i], self.turns_known[i]) = (t, true);
        Task::none()
    }

    /// How photo `i` is exported: stripped if keeping is off or it is marked.
    fn metadata_for(&self, i: usize) -> MetadataChoice {
        if !self.keep_metadata || self.strip[i] { MetadataChoice::Strip } else { MetadataChoice::Keep }
    }

    /// Export every photo in the folder on one worker thread, each with its
    /// own edits and metadata choice.
    fn export_album(&mut self) -> Task<Message> {
        let all: Vec<usize> = (0..self.config.entries.len()).collect();
        self.export_batch(Batch::Album, &all)
    }

    /// Export the photos in the tray, the same way as the album.
    fn export_tray(&mut self) -> Task<Message> {
        let tray = self.tray();
        self.export_batch(Batch::Tray, &tray)
    }

    fn export_batch(&mut self, batch: Batch, items: &[usize]) -> Task<Message> {
        if self.album_running || items.is_empty() {
            return Task::none();
        }
        // An unreleased drag on the open photo belongs in the export too.
        self.commit();
        let plan: Vec<(PathBuf, MetadataChoice)> =
            items.iter().map(|&i| (self.config.entries[i].path.clone(), self.metadata_for(i))).collect();
        self.album_running = true;
        self.album_status = match batch {
            Batch::Album => format!("Exporting album of {}", plan.len()),
            Batch::Tray => format!("Exporting {} from the tray", plan.len()),
        };
        let edits = self.config.edits.clone();
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(export_album(edits.as_ref(), &plan));
        });
        Task::perform(rx, move |r| {
            Message::AlbumDone(
                batch,
                r.unwrap_or_else(|_| {
                    vec![AlbumResult {
                        photo: PathBuf::from("album"),
                        metadata: MetadataChoice::Keep,
                        outcome: Err("album export thread died".into()),
                    }]
                }),
            )
        })
    }

    fn batch_done(&mut self, batch: Batch, results: Vec<AlbumResult>) -> Task<Message> {
        self.album_running = false;
        let failed: Vec<String> = results
            .iter()
            .filter_map(|r| r.outcome.as_ref().err().map(|e| format!("{}: {e}", file_name(&r.photo))))
            .collect();
        // Name where the files went, so the user can find them.
        let into = results
            .iter()
            .find_map(|r| r.outcome.as_ref().ok().and_then(|out| out.parent()))
            .map(|dir| format!(" to {}", dir.display()))
            .unwrap_or_default();
        self.album_status = format!(
            "{}: {} exported{into}, {} failed{}{}",
            match batch {
                Batch::Album => "Album",
                Batch::Tray => "Tray",
            },
            results.len() - failed.len(),
            failed.len(),
            if failed.is_empty() { "" } else { ". " },
            failed.join("; ")
        );
        // One line per photo either way; a scripted run tags them EDIT.
        let tag = match (batch, self.script.is_some()) {
            (Batch::Album, true) => "EDIT album",
            (Batch::Album, false) => "ALBUM",
            (Batch::Tray, true) => "EDIT tray",
            (Batch::Tray, false) => "TRAY",
        };
        for r in &results {
            let (photo, m) = (file_name(&r.photo), format!("{:?}", r.metadata).to_lowercase());
            match &r.outcome {
                Ok(out) => println!("{tag} photo={photo} metadata={m} ok={}", out.display()),
                Err(e) => println!("{tag} photo={photo} metadata={m} failed={e:?}"),
            }
        }
        println!("{tag} status={:?}", self.album_status);
        self.script_idle()
    }

    fn export(&mut self) -> Task<Message> {
        self.commit();
        let Some(i) = self.lightbox.as_ref().map(|lb| lb.index) else { return Task::none() };
        let metadata = self.metadata_for(i);
        let Some(lb) = self.lightbox.as_mut() else { return Task::none() };
        let Ok(stack) = lb.stack.clone() else { return Task::none() };
        if lb.exporting {
            return Task::none();
        }
        lb.exporting = true;
        lb.status = "Exporting".into();
        let (serial, path, edits) = (lb.serial, self.config.entries[i].path.clone(), self.config.edits.clone());
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(edits.export(&path, &stack, metadata));
        });
        Task::perform(rx, move |r| {
            Message::Exported(serial, r.unwrap_or_else(|_| Err("export thread died".into())))
        })
    }

    /// Run the next scripted edit step once nothing is in flight.
    fn script_idle(&mut self) -> Task<Message> {
        let busy = self.album_running
            || self.lightbox.as_ref().is_none_or(|lb| lb.rendering || lb.exporting || lb.image.is_none());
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
                    let (ops, journal, redo) = match &lb.stack {
                        Ok(s) => (format!("{:?}", s.ops()), s.journal().len(), s.redo_stack().len()),
                        Err(e) => (format!("unreadable: {e}"), 0, 0),
                    };
                    let marked: Vec<&str> = (0..self.strip.len())
                        .filter(|&i| self.strip[i])
                        .map(|i| self.config.entries[i].caption.as_str())
                        .collect();
                    println!(
                        "EDIT show photo={} exposure={:+.2} ops={ops} journal={journal} redo={redo} preview_mean={:.2} \
                         keep_metadata={} strip_marked={marked:?}",
                        self.config.entries[lb.index].caption,
                        lb.exposure,
                        lb.mean,
                        self.keep_metadata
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
            EditStep::Redo => {
                let t = self.redo();
                self.print_status("redo");
                t
            }
            EditStep::Export => self.export(),
            EditStep::Metadata(m) => {
                self.keep_metadata = m == MetadataChoice::Keep;
                println!("EDIT metadata keep_metadata={}", self.keep_metadata);
                self.script_idle()
            }
            EditStep::Mark(i) | EditStep::Unmark(i) if i < self.strip.len() => {
                self.strip[i] = matches!(step, EditStep::Mark(_));
                println!("EDIT mark photo={} strip={}", self.config.entries[i].caption, self.strip[i]);
                self.script_idle()
            }
            EditStep::Album => self.export_album(),
            EditStep::Open(i) if i < self.config.entries.len() => self.open(i),
            EditStep::Open(i) | EditStep::Mark(i) | EditStep::Unmark(i) => {
                println!("EDIT error=no-item-{i}");
                iced::exit()
            }
            EditStep::Folder(Some(f)) if f >= self.folders.len() => {
                println!("EDIT error=no-folder-{f}");
                iced::exit()
            }
            EditStep::Folder(f) => {
                self.folder = f;
                let t = self.filter_changed();
                let name = f.map_or("all", |f| self.folders[f].name.as_str());
                println!("EDIT folder name={name:?} shown={}", self.shown.len());
                Task::batch([t, self.script_idle()])
            }
            EditStep::Search(q) => {
                self.search = q;
                let t = self.filter_changed();
                println!("EDIT search query={:?} shown={}", self.search, self.shown.len());
                Task::batch([t, self.script_idle()])
            }
            EditStep::Rotate(dir) => {
                let t = self.rotate(dir);
                self.print_status("rotate");
                t
            }
            EditStep::Hold | EditStep::Clear => {
                if step == EditStep::Hold {
                    self.hold();
                } else {
                    self.held.clear();
                }
                println!("EDIT {} tray={:?}", if step == EditStep::Hold { "hold" } else { "clear" }, self.captions(&self.tray()));
                self.script_idle()
            }
            EditStep::Library => {
                self.print_library();
                self.script_idle()
            }
        }
    }

    fn captions(&self, items: &[usize]) -> Vec<&str> {
        items.iter().map(|&i| self.config.entries[i].caption.as_str()).collect()
    }

    /// The `library` script step: the left panel, the grid and the tray.
    fn print_library(&self) {
        let folders: Vec<String> =
            self.folders.iter().map(|f| format!("{}:{}:{}", f.name, f.range.len(), date_label(f.date))).collect();
        let sections: Vec<String> =
            self.sections.iter().map(|&(f, n)| format!("{}:{n}", self.folders[f].name)).collect();
        let current = self.lightbox.as_ref().map(|lb| lb.index).or(self.selected);
        println!(
            "EDIT library folders={folders:?} folder={:?} search={:?} shown={} sections={sections:?} tray={:?} \
             photo={} rotation={}",
            self.folder.map_or("all", |f| self.folders[f].name.as_str()),
            self.search,
            self.shown.len(),
            self.captions(&self.tray()),
            current.map_or("none", |i| self.config.entries[i].caption.as_str()),
            current.map_or(0, |i| self.turns[i]),
        );
    }

    fn print_status(&self, step: &str) {
        if let Some(lb) = &self.lightbox {
            println!("EDIT {step} status={:?}", lb.status);
        }
    }

    fn on_key(&mut self, key: &Key) -> Task<Message> {
        let Key::Named(named) = key else { return Task::none() };
        match (named, self.lightbox.is_some()) {
            (Named::Escape, true) => self.close(),
            (Named::Escape, false) => {
                (self.menu, self.about) = (None, false);
                Task::none()
            }
            (Named::ArrowLeft, _) => self.step(-1),
            (Named::ArrowRight | Named::Space, _) => self.step(1),
            (Named::ArrowUp, false) => self.vertical(false),
            (Named::ArrowDown, false) => self.vertical(true),
            (Named::Enter, false) => self.selected.map_or_else(Task::none, |i| self.open(i)),
            _ => Task::none(),
        }
    }

    /// Move the selection, or the lightbox, by `delta` through the shown
    /// photos. A current photo the filter hides starts from the first shown.
    fn step(&mut self, delta: isize) -> Task<Message> {
        let n = self.shown.len();
        if n == 0 {
            return Task::none();
        }
        let from_entry = self.lightbox.as_ref().map(|lb| lb.index).or(self.selected);
        let from = from_entry.and_then(|i| self.pos_of(i));
        let to = from.map_or(0, |p| (p as isize + delta).clamp(0, n as isize - 1) as usize);
        self.move_to(to, from_entry)
    }

    /// Move the grid selection one row up or down.
    fn vertical(&mut self, down: bool) -> Task<Message> {
        if self.shown.is_empty() {
            return Task::none();
        }
        let from = self.selected.and_then(|i| self.pos_of(i));
        let to = from.map_or(0, |p| self.layout().vertical(self.visible.width, p, down));
        self.move_to(to, self.selected)
    }

    fn move_to(&mut self, to: usize, from_entry: Option<usize>) -> Task<Message> {
        let entry = self.shown[to];
        if self.lightbox.is_some() {
            return if Some(entry) == from_entry { Task::none() } else { self.open(entry) };
        }
        self.select(entry);
        let y = self.layout().scroll_to_reveal(self.visible.width, to, self.visible.top, self.visible.height);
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
        if let Ok(s) = &stack {
            self.learn_turns(index, s);
        }
        self.picked = Some(stack.clone());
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
        // The library's stack for this photo is the lightbox's, edits and all.
        if let Ok(s) = &lb.stack {
            self.picked = Some(Ok(s.clone()));
        }
        let Some(p) = self.pos_of(lb.index) else { return Task::none() };
        let y = self.layout().scroll_to_reveal(self.visible.width, p, self.visible.top, self.visible.height);
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
    }

    /// Positions on screen plus prefetch.
    fn wanted(&self) -> Range<usize> {
        self.layout().visible_items(self.visible.width, self.visible.top, self.visible.height, PREFETCH_ROWS)
    }

    /// The entry range covering grid positions `p`, the loader's relevance
    /// window. With a filter on it can include hidden entries; they are never
    /// requested, so that costs nothing.
    fn covering(&self, p: Range<usize>) -> Range<usize> {
        if p.is_empty() { 0..0 } else { self.shown[p.start]..self.shown[p.end - 1] + 1 }
    }

    fn request_visible(&mut self) {
        if self.visible.width <= 0.0 {
            return;
        }
        let all = self.smoke == Some(SmokeStep::AllThumbs);
        let positions = if all { 0..self.shown.len() } else { self.wanted() };
        let window = if all { 0..self.slots.len() } else { self.covering(positions.clone()) };
        // Visible rows first, then prefetch rows, nearest the viewport first.
        let first = self.layout().visible_items(self.visible.width, self.visible.top, self.visible.height, 0).start;
        let mut order: Vec<usize> = positions.collect();
        order.sort_by_key(|&p| (p < first, p.abs_diff(first)));
        let todo: Vec<usize> =
            order.into_iter().map(|p| self.shown[p]).filter(|&i| matches!(self.slots[i], Slot::Empty)).collect();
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
        let keep = self.covering(self.wanted());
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
        self.smoke_progress()
    }

    /// Advance a smoke run whose current step has everything it waits for.
    fn smoke_progress(&mut self) -> Task<Message> {
        match self.smoke {
            Some(SmokeStep::FirstScreen) => {
                let window = self.wanted();
                if !window.is_empty() && window.clone().all(|p| self.settled(self.shown[p])) {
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
                // A folder small enough to load on the first screen has
                // nothing left to request, so no load will report the end.
                Task::batch([t, self.smoke_progress()])
            }
            SmokeStep::AllThumbs => Task::none(),
        }
    }

    /// The photo viewer the lightbox opens, unchanged for Stage B to replace.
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
            // An unreleased drag would clear the redo history when recorded.
            let can_redo = !stack.redo_is_empty() && exposure_of(stack) == lb.exposure;
            let i = lb.index;
            let metadata = match self.metadata_for(i) {
                MetadataChoice::Keep => "metadata kept",
                MetadataChoice::Strip => "metadata stripped",
            };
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
                .push(button("Redo").on_press_maybe(can_redo.then_some(Message::Redo)))
                .push(checkbox(self.strip[i]).label("Strip this photo's metadata").on_toggle(move |on| Message::MarkStrip(i, on)))
                .push(button(text(format!("Export ({metadata})"))).on_press_maybe(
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
        let mut subs = vec![keyboard::listen().map(Message::Key)];
        if self.pending > 0 {
            subs.push(window::frames().map(|_| Message::Frame));
        }
        if self.resizing {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::ResizeTo(position.x)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::ResizeEnd),
                _ => None,
            }));
        }
        Subscription::batch(subs)
    }
}

/// The grid's cells are positions in [`Gallery::shown`], not entry indices.
impl CellSource for Gallery {
    fn cell(&self, pos: usize) -> Tile {
        match &self.slots[self.shown[pos]] {
            Slot::Ready(t) => Tile::Ready(t.clone()),
            Slot::Failed => Tile::Failed,
            Slot::Empty | Slot::Pending => Tile::Loading,
        }
    }

    fn caption(&self, pos: usize) -> &str {
        &self.config.entries[self.shown[pos]].caption
    }

    fn marked(&self, pos: usize) -> bool {
        self.strip[self.shown[pos]] || !self.keep_metadata
    }

    fn quarter_turns(&self, pos: usize) -> u8 {
        self.turns[self.shown[pos]]
    }

    fn header(&self, section: usize) -> String {
        let Some(&(f, n)) = self.sections.get(section) else { return String::new() };
        let folder = &self.folders[f];
        let total = folder.range.len();
        let count = if n == total { photos(total) } else { format!("{n} of {}", photos(total)) };
        format!("{}      {}      {count}", folder.name, date_label(folder.date))
    }
}

/// The config's folders if they cover the entries, else one folder of all.
fn folders_covering(folders: &[Folder], n: usize) -> Vec<Folder> {
    let mut next = 0;
    let contiguous = folders.iter().all(|f| {
        let ok = f.range.start == next;
        next = f.range.end;
        ok
    });
    if contiguous && next == n && !folders.is_empty() {
        folders.to_vec()
    } else {
        vec![Folder { name: "Photos".into(), path: PathBuf::new(), date: None, range: 0..n }]
    }
}

fn photos(n: usize) -> String {
    if n == 1 { "1 photo".into() } else { format!("{n} photos") }
}

/// A date as Picasa writes it, "Oct 17, 2026", in UTC.
fn date_label(date: Option<SystemTime>) -> String {
    let Some(secs) = date.and_then(|d| d.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()) else {
        return "no date".into();
    };
    // Days since 1970-01-01 to a civil date (Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {day}, {year}", MONTHS[(month - 1) as usize])
}

/// Turn `stack` by `step` clockwise quarter turns and save it. The status line.
fn turn(stack: &mut EditStack, step: u8, edits: &dyn EditStore, path: &std::path::Path) -> String {
    let to = Rotate::from_quarter_turns(i64::from(turns_of(stack) + step));
    match stack.set(Op::Rotate(to)) {
        Err(e) => format!("Could not rotate: {e}"),
        Ok(_) => match edits.save(path, stack) {
            Ok(()) => format!("Rotated {} to {} degrees", file_name(path), u16::from(to.quarter_turns()) * 90),
            Err(e) => format!("Could not save the rotation: {e}"),
        },
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn spec(items: usize, cell: f32) -> GridSpec {
    GridSpec { item_count: items, cell, gap: GAP, caption: CAPTION_H }
}

fn layout(sections: &[(usize, usize)], cell: f32) -> Sections {
    Sections { spec: spec(0, cell), header: HEADER_H, lens: sections.iter().map(|&(_, n)| n).collect() }
}

/// The stack's exposure in stops, 0 when it has none.
fn exposure_of(stack: &EditStack) -> f32 {
    match stack.get(OpKind::Exposure) {
        Some(Op::Exposure(stops)) => stops,
        _ => 0.0,
    }
}

/// The stack's rotation in clockwise quarter turns.
fn turns_of(stack: &EditStack) -> u8 {
    match stack.get(OpKind::Rotate) {
        Some(Op::Rotate(r)) => r.quarter_turns(),
        _ => 0,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_as_picasa_writes_them() {
        let at = |s| Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s));
        assert_eq!(date_label(at(0)), "Jan 1, 1970");
        assert_eq!(date_label(at(1_792_195_200)), "Oct 17, 2026");
        assert_eq!(date_label(at(951_782_400)), "Feb 29, 2000");
        assert_eq!(date_label(None), "no date");
    }

    #[test]
    fn folders_that_do_not_cover_the_entries_fall_back_to_one() {
        let f = |range: Range<usize>| Folder { name: "f".into(), path: PathBuf::new(), date: None, range };
        assert_eq!(folders_covering(&[f(0..2), f(2..5)], 5).len(), 2);
        assert_eq!(folders_covering(&[f(0..2), f(3..5)], 5).len(), 1, "a gap");
        assert_eq!(folders_covering(&[f(0..2)], 5).len(), 1, "short");
        assert_eq!(folders_covering(&[], 3)[0].range, 0..3);
    }
}
