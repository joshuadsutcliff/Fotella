//! The library window, laid out as Picasa 3.9's: a menu bar, a toolbar, a
//! body of the folder rail beside the thumbnail grid, and the bottom status
//! bar. Double-clicking a photo swaps the toolbar and the body for the Edit
//! screen; the menu bar and the status bar stay. The library bands are drawn
//! in [`shell`], the Edit screen in [`edit_screen`].
//!
//! The grid is grouped under one header per folder. The app hands the photos
//! over already grouped, folder by folder, so a folder is a contiguous range
//! of entries; selecting a folder or typing in the search field narrows what
//! the grid shows to a sorted subset of entry indices, and the grid's
//! positions map back through it. Every per-photo state, and every scripted
//! `open=<n>`, uses the entry index.
//!
//! Click selects, double-click or Enter opens the Edit screen on the photo
//! (its state is the [`Lightbox`]). Arrow keys move the selection in the grid
//! and step through the shown photos in the Edit screen. Escape, or Back to
//! Library, returns to the grid.
//!
//! Most Picasa controls have no engine behind them yet. They are drawn
//! disabled, with the reason on hover, never enabled and inert. Thumbnails and full images are decoded by a [`Loader`] on
//! worker threads; this module only turns finished pixels into GPU handles.
//!
//! The Edit screen's sliders (Fill Light on Basic Fixes and Tuning, Tuning's
//! Highlights, Shadows and Color Temperature, and the effects' amounts) each
//! drive one edit op. Dragging one re-renders the preview with
//! [`fotella_edit::apply`] on a worker thread, at most one render in
//! flight, from a proxy of the photo downscaled to the pixels the stage shows
//! it at; releasing it records one undo journal entry and saves through the
//! [`EditStore`]. A reset, the neutral colour picker, a Tint swatch and the
//! B&W and Warmify tiles each record one entry at once. Undo (the button or
//! Cmd/Ctrl+Z) pops that journal and Redo (the button, Cmd/Ctrl+Shift+Z or
//! Cmd/Ctrl+Y) replays it; the store persists both, so they still work after
//! a restart. Export renders the same stack at full resolution.
//!
//! Export metadata: the File menu's "Keep Metadata on Export" item, on by
//! default, decides whether exports carry the photo's EXIF and XMP. Each photo
//! can also be marked to strip (M in the grid, or the box in the lightbox);
//! a marked cell carries a STRIP badge. Export Album (File menu) writes every photo,
//! stripping the marked ones and keeping the rest, and reports each file.
//! Marks last for the session; they are not written to the sidecar.
//!
//! The settings panel (Cmd/Ctrl+comma, or Performance... in the gear menu)
//! holds the two presentation toggles and the performance settings. The
//! decode thread count and the thumbnail cache's memory budget apply at once:
//! the [`Pipeline`] resizes and the [`Loader`] reopens its cache. The backend
//! choice is saved, but every operation runs on the CPU; choosing GPU says so.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use bytes::Bytes;
use fotella_core::{ComputeBackend, PerformanceSettings};
use fotella_edit::{EditStack, FilmGrain, NeutralBalance, Op, OpKind, Rotate, Tint};
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::image::Handle;
use iced::widget::operation::{self, AbsoluteOffset};
use iced::{event, mouse, window, Event, Size, Subscription, Task};

use crate::edit::{
    export_album, AlbumResult, EditStep, EditStore, EditTab, MetadataChoice, PerfSet, RotateDir,
    WindowStep,
};
use crate::grid::{GridSpec, Sections};
use crate::icons::Glyph;
use crate::loader::{Decoded, Loaded, Loader, PhotoInfo, Pipeline};
use crate::metrics::{Metrics, DEFAULT_WINDOW};
use crate::photo_grid::{CellSource, HeaderAction, Press, SectionHeader, Thumb, Tile, Visible};
use crate::prefs::Presentation;

mod edit_screen;
mod settings_panel;
mod shell;

const GRID_ID: &str = "gallery-grid";
const CELL_MIN: f32 = 64.0;
const CELL_MAX: f32 = 256.0;
const CELL_DEFAULT: f32 = 160.0;
const GAP: f32 = 8.0;
/// Frames a scripted screenshot waits after a resize or before a shot, so
/// the grid has reported what it shows and asked for those thumbnails.
const SETTLE_FRAMES: u32 = 12;
/// Thumbnails are requested at the largest cell size so zooming never
/// refetches. A caching [`Loader`] should cache at exactly this edge.
pub const THUMB_EDGE: u32 = CELL_MAX as u32;
/// Lightbox images are decoded to fit a large display, not at full sensor size.
const FULL_EDGE: u32 = 2560;
/// The smallest long edge the preview proxy is built at, however small the
/// stage, so the neutral picker and the histogram have pixels to work with.
const PROXY_MIN_EDGE: u32 = 512;
/// The largest long edge a preview renders at while a slider is dragged.
/// Releasing the slider renders again at the stage's full size.
const DRAG_EDGE: u32 = 768;
/// Rows beyond the viewport, each side, that are prefetched and kept.
const PREFETCH_ROWS: usize = 3;
/// Decoded thumbnails held at once. Beyond this, the ones furthest from the
/// viewport are dropped and decoded again if the user scrolls back.
const THUMB_BUDGET: usize = 4000;
/// Histogram bins per channel in the Edit screen's histogram box.
pub(super) const HIST_BINS: usize = 64;
/// The long edge of the effect tile previews and the tool icons.
const PREVIEW_EDGE: u32 = 96;
/// Shown photos either side of the open one whose thumbnails the Edit
/// screen requests: the filmstrip's four, and a step ahead each way.
const STRIP_REACH: usize = 4;

/// What pressing an effect tile does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Effect {
    /// Applies this op at once, as one undoable edit.
    Apply(Op),
    /// Opens this op's controls under the tiles.
    Slider(OpKind),
    /// No engine: the tile is disabled, with this reason.
    Off(&'static str),
}

/// Picasa's twelve effects, in the order `edit-effects.png` shows them. B&W
/// and the Saturation effect share the saturation op, so either replaces the
/// other, as Warmify shares the white balance op.
const EFFECTS: [(&str, Effect); 12] = [
    ("Sharpen", Effect::Slider(OpKind::Sharpen)),
    ("Sepia", Effect::Slider(OpKind::Sepia)),
    ("B&W", Effect::Apply(Op::Saturation(0.0))),
    ("Warmify", Effect::Apply(Op::WhiteBalance(40.0))),
    ("Film Grain", Effect::Slider(OpKind::FilmGrain)),
    ("Tint", Effect::Slider(OpKind::Tint)),
    ("Saturation", Effect::Slider(OpKind::Saturation)),
    ("Soft Focus", Effect::Off("No soft focus engine yet")),
    ("Glow", Effect::Off("No glow engine yet")),
    (
        "Filtered B&W",
        Effect::Off("No filtered black and white engine yet"),
    ),
    (
        "Focal B&W",
        Effect::Off("No focal black and white engine yet"),
    ),
    (
        "Graduated Tint",
        Effect::Off("No graduated tint engine yet"),
    ),
];

/// The Tint effect's colour choices, Picasa's sepia brown first.
pub(super) const TINT_SWATCHES: [[u8; 3]; 7] = [
    [112, 66, 20],
    [190, 60, 50],
    [220, 160, 40],
    [70, 140, 70],
    [60, 110, 190],
    [120, 80, 160],
    [60, 60, 60],
];

/// The op an effect tile's preview renders over the current photo: the
/// effect at a strength that reads at tile size.
fn effect_preview(e: usize, tint: [u8; 3], seed: u64) -> Option<Op> {
    match EFFECTS[e].1 {
        Effect::Apply(op) => Some(op),
        Effect::Slider(OpKind::Sharpen) => Some(Op::Sharpen(2.0)),
        Effect::Slider(OpKind::Sepia) => Some(Op::Sepia(1.0)),
        Effect::Slider(OpKind::FilmGrain) => FilmGrain::new(1.0, seed).ok().map(Op::FilmGrain),
        Effect::Slider(OpKind::Tint) => Tint::new(tint, 0.8).ok().map(Op::Tint),
        Effect::Slider(OpKind::Saturation) => Some(Op::Saturation(1.6)),
        Effect::Slider(_) | Effect::Off(_) => None,
    }
}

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
    /// Where the presentation preferences (button labels, file-name
    /// captions) are read from and saved to. `None` keeps them for the
    /// session only.
    pub prefs_path: Option<PathBuf>,
    /// The performance settings the app started with, and where to save them.
    pub performance: Performance,
    /// The window size to open at, logical width and height; `None` for the
    /// default.
    pub window: Option<(f32, f32)>,
    /// Writes a scripted screenshot, RGBA at the given pixel size, as an
    /// image file. The app supplies it, keeping codecs out of this crate.
    pub snapshot: Option<Snapshot>,
}

/// The performance settings as loaded, for [`Config::performance`].
#[derive(Debug, Clone, Default)]
pub struct Performance {
    pub settings: PerformanceSettings,
    /// Where the panel saves changes. `None` keeps them for the session.
    pub path: Option<PathBuf>,
    /// Why the settings file could not be read, if it could not; the
    /// settings are then the defaults, and the panel and status line say so.
    pub load_error: Option<String>,
}

/// The settings panel's rows, top to bottom, which the keyboard moves through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelRow {
    Labels,
    Captions,
    Backend,
    Budget,
    Workers,
}

impl PanelRow {
    const ALL: [PanelRow; 5] = [
        PanelRow::Labels,
        PanelRow::Captions,
        PanelRow::Backend,
        PanelRow::Budget,
        PanelRow::Workers,
    ];
}

/// The panel's memory budget steps by powers of two within these bounds,
/// MiB; the `perf=budget:` verb may set any value above zero.
const BUDGET_MIN: u64 = 16;
const BUDGET_MAX: u64 = 16 * 1024;
const WORKERS_MAX: usize = 64;

/// The next power of two above or below `mb`, within the panel's bounds.
fn budget_step(mb: u64, up: bool) -> u64 {
    let next = if up {
        (mb + 1).next_power_of_two()
    } else if mb <= 1 {
        1
    } else {
        1 << (63 - (mb - 1).leading_zeros())
    };
    next.clamp(BUDGET_MIN, BUDGET_MAX)
}

fn backend_name(b: ComputeBackend) -> &'static str {
    match b {
        ComputeBackend::Auto => "Automatic",
        ComputeBackend::Cpu => "CPU",
        ComputeBackend::Gpu => "GPU",
    }
}

fn backend_key(b: ComputeBackend) -> &'static str {
    match b {
        ComputeBackend::Auto => "auto",
        ComputeBackend::Cpu => "cpu",
        ComputeBackend::Gpu => "gpu",
    }
}

/// See [`Config::snapshot`].
pub type Snapshot = fn(&std::path::Path, u32, u32, &[u8]) -> Result<(), String>;

/// Open the gallery window. Blocks until it is closed.
pub fn run(config: Config) -> iced::Result {
    let title = config.title.clone();
    let size = config
        .window
        .map_or(DEFAULT_WINDOW, |(w, h)| Size::new(w, h));
    iced::application(
        move || Gallery::new(config.clone()),
        Gallery::update,
        Gallery::view,
    )
    .title(move |_: &Gallery| title.clone())
    .theme(|_: &Gallery| crate::theme::picasa())
    .subscription(Gallery::subscription)
    .window_size(size)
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

/// The menu bar's menus, left to right, as Picasa 3.9 has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuId {
    File,
    Edit,
    View,
    Folder,
    Picture,
    Create,
    Tools,
    Help,
    /// The toolbar settings menu, dropped from the gear at the toolbar's
    /// right end rather than from the menu bar.
    Settings,
}

/// What an export over several photos was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Batch {
    /// File > Export Album: every photo.
    Album,
    /// The bottom bar's Export: the photos in the tray.
    Tray,
}

/// The Edit screen's state: the open photo, its edit stack and preview.
struct Lightbox {
    index: usize,
    /// The sidebar tab showing.
    tab: EditTab,
    /// Tags worker results, so a render or export for a lightbox since closed
    /// or reopened is dropped.
    serial: u64,
    /// The rendered preview, edits applied.
    image: Option<Result<Thumb, String>>,
    opened: Instant,
    /// The decoded photo before edits, at most [`FULL_EDGE`] on its long side.
    base: Option<Arc<Decoded>>,
    /// `base` downscaled to the pixels the stage shows it at, which every
    /// settled preview renders from, and to at most [`DRAG_EDGE`], which a
    /// drag renders from. Rebuilt when the stage needs a different size.
    proxies: Vec<Arc<Decoded>>,
    /// The stored stack, or why it could not be read. Editing is off on an
    /// error, so a sidecar fotella cannot parse is never written over.
    stack: Result<EditStack, String>,
    /// The slider being dragged and not yet released, as the op it would
    /// set. The preview shows it; the stack has it once it is released.
    drag: Option<Op>,
    /// The Film Grain seed: the stored one, or one rolled when the photo was
    /// opened, kept while the slider moves so the pattern does not reshuffle.
    grain_seed: u64,
    /// The source photo's stable identity, used to seed film grain so a preview
    /// and an export of the same photo grain identically.
    source_id: u64,
    /// The Tint effect's colour.
    tint: [u8; 3],
    /// The effect tile whose controls show under the tiles.
    effect: Option<usize>,
    /// The neutral colour picker is armed: the next click on the photo sets
    /// the neutral point.
    picking: bool,
    /// The pointer over the photo, as fractions of its shown size.
    hover: Option<(f32, f32)>,
    /// The colour the neutral picker last sampled.
    sampled: Option<[u8; 3]>,
    rendering: bool,
    /// The slider moved while a render was in flight; render again after it.
    dirty: bool,
    exporting: bool,
    status: String,
    /// Mean RGB of the last rendered preview, reported by the edit script.
    mean: f64,
    /// FNV-1a of the last rendered preview's pixels, reported by the edit
    /// script: it moves when any pixel does, which the mean may not.
    hash: u64,
    /// How long the last preview's edit render took, in milliseconds.
    render_ms: f64,
    /// The last rendered preview's histogram, R, G and B.
    histogram: Option<Box<Histogram>>,
    /// The preview shrunk for the tool icons, and the effect tiles that have
    /// an op to preview them, by index into [`EFFECTS`].
    small: Option<Thumb>,
    effects: Vec<(usize, Thumb)>,
}

type Histogram = [[u32; HIST_BINS]; 3];

/// What one preview render produced, on its worker thread.
#[derive(Debug)]
struct Render {
    image: Decoded,
    mean: f64,
    hash: u64,
    ms: f64,
    histogram: Box<Histogram>,
    small: Decoded,
    effects: Vec<(usize, Decoded)>,
    /// The proxy, if this render had to build a new one.
    proxy: Option<Arc<Decoded>>,
}

/// What the status bar shows about the current photo, read off the UI thread.
#[derive(Debug, Clone, Default)]
struct Facts {
    info: PhotoInfo,
    bytes: Option<u64>,
    modified: Option<SystemTime>,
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
    Close,
    /// A slider moved: the op it drives, and the value.
    Slide(OpKind, f32),
    /// The slider was released: record and save the edit.
    Commit,
    /// A slider's reset: set its op back to neutral, as one edit.
    Reset(OpKind),
    /// An effect tile was pressed, by index into [`EFFECTS`].
    Effect(usize),
    /// A Tint swatch was chosen.
    TintColour([u8; 3]),
    /// Arm or disarm the neutral colour picker.
    NeutralPick(bool),
    /// The pointer moved over the photo, as fractions of its shown size.
    Hover(f32, f32),
    /// The photo was clicked while the neutral picker was armed.
    StageClick,
    /// A preview render finished. `None` if the worker died.
    Rendered(u64, Option<Arc<Render>>),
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
    /// Open the Edit screen on this entry, from the filmstrip or a menu.
    Edit(usize),
    /// Show this tab in the Edit screen's sidebar.
    Tab(EditTab),
    /// The current photo's file facts arrived.
    Facts(usize, Arc<Facts>),
    /// Clear the selection.
    Deselect,
    Resized(Size),
    /// The display's scale factor, read at startup and after each resize.
    ScaleFactor(f32),
    /// The toolbar settings menu's two toggles, applied live and saved.
    Labels(bool),
    Captions(bool),
    /// Open the settings panel, or close it.
    Panel(bool),
    /// Move the panel's keyboard focus to this row.
    PanelFocus(PanelRow),
    /// A performance setting changed in the panel: apply it and save it.
    Perf(PerfSet),
    /// A scripted screenshot came back.
    Shot(PathBuf, Arc<window::Screenshot>),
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
    /// The rail's width once dragged; until then it follows the window.
    panel_w: Option<f32>,
    resizing: bool,
    window: Size,
    /// File facts for the current photo, by entry index.
    facts: Option<(usize, Arc<Facts>)>,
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
    /// Every size the bands draw with, from the window and the display.
    metrics: Metrics,
    /// Button labels and file-name captions.
    prefs: Presentation,
    /// The performance settings as last saved or set.
    perf: PerformanceSettings,
    /// This machine's defaults, shown beside each value.
    perf_default: PerformanceSettings,
    /// The settings panel's focused row, while the panel is open.
    panel: Option<PanelRow>,
    /// What the last performance change did, or why the file was unreadable.
    perf_note: String,
    /// A scripted `window=` step is waiting for the resize to land.
    await_resize: bool,
    /// Frames left before a scripted step may carry on; see [`SETTLE_FRAMES`].
    settle: u32,
    /// A scripted screenshot waiting for the screen to settle.
    shot: Option<PathBuf>,
    /// A grid position to scroll into view once the grid has a width.
    reveal: Option<usize>,
}

impl Gallery {
    fn new(config: Config) -> (Gallery, Task<Message>) {
        let (tx, rx) = mpsc::unbounded();
        let paths: Arc<[PathBuf]> = config.entries.iter().map(|e| e.path.clone()).collect();
        let pipeline = Pipeline::new(
            paths.clone(),
            config.loader.clone(),
            THUMB_EDGE,
            config.workers,
            tx,
        );
        let n = config.entries.len();
        let smoke = config.smoke.then_some(SmokeStep::FirstScreen);
        let script =
            (!config.edit_script.is_empty()).then(|| config.edit_script.iter().cloned().collect());
        let folders = folders_covering(&config.folders, n);
        let config_window = config
            .window
            .map_or(DEFAULT_WINDOW, |(w, h)| Size::new(w, h));
        let prefs = config
            .prefs_path
            .as_deref()
            .map(Presentation::load)
            .unwrap_or_default();
        let perf = config.performance.settings.clone();
        let perf_note = config
            .performance
            .load_error
            .as_ref()
            .map_or_else(String::new, |e| {
                format!("Settings file unreadable, using the defaults: {e}")
            });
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
            panel_w: None,
            resizing: false,
            window: config_window,
            facts: None,
            menu: None,
            about: false,
            fullscreen: false,
            held: Vec::new(),
            turns: vec![0; n],
            turns_known: vec![false; n],
            picked: None,
            metrics: Metrics::new(config_window, 1.0),
            prefs,
            perf,
            perf_default: PerformanceSettings::default(),
            panel: None,
            status: perf_note.clone(),
            perf_note,
            await_resize: false,
            settle: 0,
            shot: None,
            reveal: None,
        };
        g.refilter();
        let scale = window::latest()
            .and_then(window::scale_factor)
            .map(Message::ScaleFactor);
        let edits = g.config.edits.clone();
        let (rtx, rrx) = oneshot::channel();
        std::thread::spawn(move || {
            let turns = paths
                .iter()
                .map(|p| edits.load(p).ok().map(|s| turns_of(&s)))
                .collect();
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
        (g, Task::batch([turns, scale, task]))
    }

    fn layout(&self) -> Sections {
        self.layout_at(self.cell)
    }

    /// The grid's layout at cell size `cell`, with this window's header and,
    /// if captions are on, room for them.
    fn layout_at(&self, cell: f32) -> Sections {
        let caption = if self.prefs.captions {
            (self.metrics.text.small * 1.6).round()
        } else {
            0.0
        };
        layout(&self.sections, cell, self.metrics.header_h, caption)
    }

    /// Apply `change`, which may alter the grid's layout, keeping the row at
    /// the top of the viewport in place.
    fn relayout(&mut self, change: impl FnOnce(&mut Self)) -> Task<Message> {
        let before = self.layout();
        change(self);
        let y = before.anchored_scroll(&self.layout(), self.visible.width, self.visible.top);
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
    }

    /// Set the presentation preferences, save them, and say what happened.
    fn set_prefs(&mut self, p: Presentation) -> Task<Message> {
        let t = self.relayout(|g| g.prefs = p);
        let saved = match &self.config.prefs_path {
            None => "session only".to_owned(),
            Some(path) => match p.save(path) {
                Ok(()) => format!("saved to {}", path.display()),
                Err(e) => format!("could not save to {}: {e}", path.display()),
            },
        };
        if self.script.is_some() {
            println!(
                "EDIT prefs labels={} captions={} {saved}",
                on_off(p.labels),
                on_off(p.captions)
            );
        } else if saved.starts_with("could not") {
            self.status = format!("Preferences {saved}");
        }
        t
    }

    /// Apply one performance change now, where the operation allows it, save
    /// the settings, and return what happened in words.
    fn set_perf(&mut self, change: PerfSet) -> String {
        let mut next = self.perf.clone();
        let applied = match change {
            PerfSet::Backend(b) => {
                next.backend = b;
                let sel = next.backend_selection();
                match sel.fallback_reason {
                    Some(why) => format!(
                        "{} requested, but {why}. Everything still runs on the {}.",
                        backend_name(b),
                        backend_name(sel.active)
                    ),
                    None => format!(
                        "{}: every operation runs on the {}.",
                        backend_name(b),
                        backend_name(sel.active)
                    ),
                }
            }
            PerfSet::Budget(mb) => {
                next.memory_budget_mb = mb.unwrap_or(self.perf_default.memory_budget_mb).max(1);
                match self
                    .config
                    .loader
                    .set_memory_budget_mb(next.memory_budget_mb)
                {
                    Ok(()) => format!(
                        "Thumbnail cache budget now {} MiB, applied at once.",
                        next.memory_budget_mb
                    ),
                    Err(e) => format!(
                        "Budget saved as {} MiB but not applied: {e}.",
                        next.memory_budget_mb
                    ),
                }
            }
            PerfSet::Workers(n) => {
                next.worker_threads = n.unwrap_or(self.perf_default.worker_threads).max(1);
                self.pipeline.set_workers(next.worker_threads);
                let n = next.worker_threads;
                format!(
                    "{n} decode thread{}, applied at once.",
                    if n == 1 { "" } else { "s" }
                )
            }
        };
        self.perf = next;
        let saved = match &self.config.performance.path {
            None => " Kept for this session only.".to_owned(),
            Some(path) => match self.perf.save(path) {
                Ok(()) => String::new(),
                Err(e) => format!(" Could not save to {}: {e}.", path.display()),
            },
        };
        self.perf_note = format!("{applied}{saved}");
        self.perf_note.clone()
    }

    /// The panel's next value for `row` in direction `up`, as a change.
    fn nudge(&self, row: PanelRow, up: bool) -> Option<Message> {
        Some(match row {
            PanelRow::Labels => Message::Labels(!self.prefs.labels),
            PanelRow::Captions => Message::Captions(!self.prefs.captions),
            PanelRow::Backend => {
                const ORDER: [ComputeBackend; 3] = [
                    ComputeBackend::Auto,
                    ComputeBackend::Cpu,
                    ComputeBackend::Gpu,
                ];
                let at = ORDER
                    .iter()
                    .position(|&b| b == self.perf.backend)
                    .unwrap_or(0);
                let to = if up { (at + 1) % 3 } else { (at + 2) % 3 };
                Message::Perf(PerfSet::Backend(ORDER[to]))
            }
            PanelRow::Budget => Message::Perf(PerfSet::Budget(Some(budget_step(
                self.perf.memory_budget_mb,
                up,
            )))),
            PanelRow::Workers => {
                let n = self.perf.worker_threads;
                Message::Perf(PerfSet::Workers(Some(if up {
                    (n + 1).min(WORKERS_MAX)
                } else {
                    n.saturating_sub(1).max(1)
                })))
            }
        })
    }

    /// The settings panel's keys: Up and Down move between rows, Left and
    /// Right (or Space and Enter) change the focused one, D restores its
    /// default, and Escape closes the panel. Every other key is swallowed.
    fn panel_key(&mut self, row: PanelRow, key: &Key) -> Task<Message> {
        let at = PanelRow::ALL.iter().position(|&r| r == row).unwrap_or(0);
        let n = PanelRow::ALL.len();
        let change = match key {
            Key::Named(Named::Escape) => return self.update(Message::Panel(false)),
            Key::Named(Named::ArrowUp) => {
                return self.update(Message::PanelFocus(PanelRow::ALL[(at + n - 1) % n]))
            }
            Key::Named(Named::ArrowDown | Named::Tab) => {
                return self.update(Message::PanelFocus(PanelRow::ALL[(at + 1) % n]))
            }
            Key::Named(Named::ArrowRight | Named::Space | Named::Enter) => self.nudge(row, true),
            Key::Named(Named::ArrowLeft) => self.nudge(row, false),
            Key::Character(c) if c.eq_ignore_ascii_case("d") => match row {
                PanelRow::Labels => Some(Message::Labels(Presentation::default().labels)),
                PanelRow::Captions => Some(Message::Captions(Presentation::default().captions)),
                PanelRow::Backend => {
                    Some(Message::Perf(PerfSet::Backend(self.perf_default.backend)))
                }
                PanelRow::Budget => Some(Message::Perf(PerfSet::Budget(None))),
                PanelRow::Workers => Some(Message::Perf(PerfSet::Workers(None))),
            },
            _ => None,
        };
        change.map_or_else(Task::none, |m| self.update(m))
    }

    /// The `perf` verb's line: the saved settings, the defaults, what is
    /// actually running, and the thumbnail cache against its ceiling.
    fn print_perf(&self, step: &str) {
        let sel = self.perf.backend_selection();
        let (target, alive) = self.pipeline.workers();
        let cache = self.config.loader.cache_status();
        let c = cache.unwrap_or_default();
        println!(
            "EDIT {step} backend={} active={} fallback={:?} budget_mb={} default_budget_mb={} workers={} \
             default_workers={} running_workers={target} live_threads={alive} cache={} cache_budget_bytes={} \
             cache_disk_bytes={} cache_memory_bytes={} cache_entries={} cache_evictions={} cache_hits={} \
             cache_misses={} note={:?} file={}",
            backend_key(self.perf.backend),
            backend_key(sel.active),
            sel.fallback_reason.unwrap_or(""),
            self.perf.memory_budget_mb,
            self.perf_default.memory_budget_mb,
            self.perf.worker_threads,
            self.perf_default.worker_threads,
            if cache.is_some() { "yes" } else { "none" },
            c.budget_bytes.map_or("none".into(), |b| b.to_string()),
            c.live_bytes,
            c.resident_bytes,
            c.entries,
            c.evictions,
            c.hits,
            c.misses,
            self.perf_note,
            self.config.performance.path.as_ref().map_or("none".into(), |p| p.display().to_string()),
        );
    }

    /// The grid position showing entry `i`, if it is shown.
    fn pos_of(&self, i: usize) -> Option<usize> {
        self.shown.binary_search(&i).ok()
    }

    /// Recompute what the grid shows from the folder and the search field.
    fn refilter(&mut self) {
        let q = self.search.trim().to_lowercase();
        let range = self.folder.map_or(0..self.config.entries.len(), |f| {
            self.folders[f].range.clone()
        });
        self.shown = range
            .filter(|&i| {
                let e = &self.config.entries[i];
                q.is_empty()
                    || e.caption.to_lowercase().contains(&q)
                    || file_name(&e.path).to_lowercase().contains(&q)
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
                match self.reveal.take() {
                    Some(p) if v.width > 0.0 && p < self.shown.len() => {
                        let y = self.layout().scroll_to_reveal(v.width, p, v.top, v.height);
                        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
                    }
                    _ => Task::none(),
                }
            }
            Message::Zoom(cell) => {
                let next = self.layout_at(cell);
                let y = self
                    .layout()
                    .anchored_scroll(&next, self.visible.width, self.visible.top);
                self.cell = cell;
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
            }
            Message::Press(Press::Select(p)) => match self.shown.get(p) {
                Some(&i) => {
                    self.select(i);
                    self.read_facts(i)
                }
                None => Task::none(),
            },
            Message::Press(Press::Open(p)) => match self.shown.get(p) {
                Some(&i) => self.open(i),
                None => Task::none(),
            },
            Message::Frame => {
                let batch: Vec<Loaded> =
                    std::iter::from_fn(|| self.results.try_recv().ok()).collect();
                let loaded = if batch.is_empty() {
                    Task::none()
                } else {
                    self.on_loaded(batch)
                };
                if self.settle > 0 || self.shot.is_some() {
                    Task::batch([loaded, self.settle_frame()])
                } else {
                    loaded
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
                if edit_key && ch(",") {
                    self.update(Message::Panel(self.panel.is_none()))
                } else if let Some(row) = self.panel {
                    self.panel_key(row, &key)
                } else if edit_key && ch("z") && !modifiers.shift() {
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
            Message::Close => self.close(),
            Message::Slide(kind, v) => {
                if self.lightbox.as_ref().is_none_or(|lb| lb.stack.is_err()) {
                    return Task::none();
                }
                // Moving a second slider releases the first.
                if self
                    .lightbox
                    .as_ref()
                    .and_then(|lb| lb.drag)
                    .is_some_and(|d| d.kind() != kind)
                {
                    self.commit();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                // Two decimals, so the sidecar stores 0.7 rather than 0.70000005.
                lb.drag = op_for(lb, kind, (v * 100.0).round() / 100.0);
                self.render()
            }
            Message::Commit => {
                self.commit();
                // The drag rendered small; render the settled preview full size.
                self.render()
            }
            Message::Reset(kind) => {
                match self.lightbox.as_ref().and_then(|lb| neutral_op(lb, kind)) {
                    Some(op) => self.edit_now(op),
                    None => Task::none(),
                }
            }
            Message::Effect(e) => {
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                match EFFECTS.get(e).map(|&(_, effect)| effect) {
                    Some(Effect::Apply(op)) => {
                        lb.effect = Some(e);
                        self.edit_now(op)
                    }
                    Some(Effect::Slider(_)) => {
                        lb.effect = (lb.effect != Some(e)).then_some(e);
                        Task::none()
                    }
                    Some(Effect::Off(_)) | None => Task::none(),
                }
            }
            Message::TintColour(c) => {
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                lb.tint = c;
                // A tint in force takes the new colour as one edit; otherwise
                // the colour waits for the amount slider.
                let amount = value_of(lb, OpKind::Tint);
                match Tint::new(c, amount) {
                    Ok(t) if amount > 0.0 => self.edit_now(Op::Tint(t)),
                    _ => self.render(),
                }
            }
            Message::NeutralPick(on) => {
                if let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.stack.is_ok()) {
                    lb.picking = on;
                    lb.status = if on {
                        "Click a spot in the photo that should be grey or white".into()
                    } else {
                        String::new()
                    };
                }
                Task::none()
            }
            Message::Hover(x, y) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.hover = Some((x, y));
                }
                Task::none()
            }
            Message::StageClick => self.pick_neutral(),
            Message::Rendered(serial, r) => {
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                lb.rendering = false;
                match r.and_then(Arc::into_inner) {
                    Some(r) => {
                        if let Some(p) = r.proxy {
                            // The stage size and the drag size: two at most.
                            lb.proxies.insert(0, p);
                            lb.proxies.truncate(2);
                        }
                        lb.image = Some(Ok(to_thumb(r.image)));
                        lb.mean = r.mean;
                        lb.hash = r.hash;
                        lb.render_ms = r.ms;
                        lb.histogram = Some(r.histogram);
                        lb.small = Some(to_thumb(r.small));
                        lb.effects = r
                            .effects
                            .into_iter()
                            .map(|(e, d)| (e, to_thumb(d)))
                            .collect();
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
                let mode = if self.fullscreen {
                    window::Mode::Fullscreen
                } else {
                    window::Mode::Windowed
                };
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
                    self.panel_w = Some(x.clamp(self.metrics.rail_min, self.metrics.rail_max));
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
            Message::Edit(i) if i < self.config.entries.len() => self.open(i),
            Message::Edit(_) => Task::none(),
            Message::Tab(tab) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.tab = tab;
                }
                Task::none()
            }
            Message::Facts(i, f) => {
                if self.current() == Some(i) {
                    self.facts = Some((i, f));
                }
                Task::none()
            }
            Message::Deselect => {
                if self.lightbox.is_none() {
                    (self.selected, self.picked) = (None, None);
                }
                Task::none()
            }
            Message::Resized(size) => {
                self.window = size;
                self.metrics = Metrics::new(size, self.metrics.scale_factor);
                if let Some(w) = self.panel_w {
                    self.panel_w = Some(w.clamp(self.metrics.rail_min, self.metrics.rail_max));
                }
                // Full screen on macOS passes through an intermediate size, so
                // a resize while still settling restarts the wait and reports
                // again; the last line printed is the size the shot sees.
                if std::mem::take(&mut self.await_resize) || self.settle > 0 {
                    println!(
                        "EDIT window size={}x{} step={} body_px={} rail={} header={} strip={} tray={}",
                        size.width,
                        size.height,
                        self.metrics.step,
                        self.metrics.text.body,
                        self.rail_width(),
                        self.metrics.header_h,
                        self.metrics.strip_h,
                        self.metrics.tray_h
                    );
                    self.settle = SETTLE_FRAMES;
                }
                // A move to another display can change the scale factor.
                window::latest()
                    .and_then(window::scale_factor)
                    .map(Message::ScaleFactor)
            }
            Message::ScaleFactor(sf) => {
                if sf != self.metrics.scale_factor {
                    self.metrics = Metrics::new(self.window, sf);
                }
                Task::none()
            }
            Message::Labels(on) => self.set_prefs(Presentation {
                labels: on,
                ..self.prefs
            }),
            Message::Captions(on) => self.set_prefs(Presentation {
                captions: on,
                ..self.prefs
            }),
            Message::Panel(open) => {
                self.menu = None;
                self.panel = open.then_some(self.panel.unwrap_or(PanelRow::Labels));
                Task::none()
            }
            Message::PanelFocus(row) => {
                if self.panel.is_some() {
                    self.panel = Some(row);
                }
                Task::none()
            }
            Message::Perf(change) => {
                let note = self.set_perf(change);
                // The panel shows every outcome; a failed save also reaches
                // the status line, so it is seen once the panel closes.
                if note.contains("Could not save") || note.contains("not applied") {
                    self.status = note;
                }
                Task::none()
            }
            Message::Shot(path, shot) => {
                let (w, h) = (shot.size.width, shot.size.height);
                let r = match self.config.snapshot {
                    Some(save) => save(&path, w, h, &shot.rgba),
                    None => Err("this build has no screenshot writer".into()),
                };
                match r {
                    Ok(()) => println!(
                        "EDIT screenshot path={} pixels={w}x{h} scale={} window={}x{}",
                        path.display(),
                        shot.scale_factor,
                        self.window.width,
                        self.window.height
                    ),
                    Err(e) => println!("EDIT screenshot path={} failed={e:?}", path.display()),
                }
                self.script_idle()
            }
        }
    }

    /// A settling scripted step's frame: count down, then carry on, taking a
    /// waiting screenshot once no thumbnail is still pending.
    fn settle_frame(&mut self) -> Task<Message> {
        if self.settle > 0 {
            self.settle -= 1;
            if self.settle > 0 {
                return Task::none();
            }
            if self.shot.is_none() {
                return self.script_idle();
            }
        }
        if self.pending > 0 {
            return Task::none();
        }
        match self.shot.take() {
            Some(path) => window::latest()
                .and_then(window::screenshot)
                .map(move |s| Message::Shot(path.clone(), Arc::new(s))),
            None => Task::none(),
        }
    }

    /// The photo the status bar describes: the open one, else the selection.
    fn current(&self) -> Option<usize> {
        self.lightbox.as_ref().map(|lb| lb.index).or(self.selected)
    }

    /// The folder rail's width: dragged, or its share of the window.
    fn rail_width(&self) -> f32 {
        self.panel_w.unwrap_or(self.metrics.rail_w)
    }

    /// Read photo `i`'s pixel size, camera fields, file size and date off the
    /// UI thread, for the status bar and the camera box.
    fn read_facts(&mut self, i: usize) -> Task<Message> {
        if self.facts.as_ref().is_some_and(|(f, _)| *f == i) {
            return Task::none();
        }
        self.facts = None;
        let (loader, path) = (
            self.config.loader.clone(),
            self.config.entries[i].path.clone(),
        );
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let meta = std::fs::metadata(&path).ok();
            let _ = tx.send(Facts {
                info: loader.info(&path),
                bytes: meta.as_ref().map(std::fs::Metadata::len),
                modified: meta.and_then(|m| m.modified().ok()),
            });
        });
        Task::perform(rx, move |r| {
            Message::Facts(i, Arc::new(r.unwrap_or_default()))
        })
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

    /// The long edge, in pixels, the preview needs to fill the stage: the
    /// photo fitted to the stage's room, at the display's scale factor, in
    /// steps of 64 so a small resize does not rebuild the proxy. Never more
    /// than `base` itself.
    fn proxy_edge(&self, base: &Decoded) -> u32 {
        let (w, h) = self.stage_room();
        let (bw, bh) = (base.width.max(1) as f32, base.height.max(1) as f32);
        let fit = (w / bw).min(h / bh) * bw.max(bh) * self.metrics.scale_factor;
        let edge = ((fit / 64.0).ceil() * 64.0).max(PROXY_MIN_EDGE as f32) as u32;
        edge.min(base.width.max(base.height))
    }

    /// Re-render the lightbox preview from the proxy, the stored stack and
    /// the slider being dragged. At most one render runs; a slider move
    /// during it marks the preview dirty and the next render starts when
    /// this one lands.
    fn render(&mut self) -> Task<Message> {
        let Some(base) = self.lightbox.as_ref().and_then(|lb| lb.base.clone()) else {
            return Task::none();
        };
        let mut edge = self.proxy_edge(&base);
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if lb.rendering {
            lb.dirty = true;
            return Task::none();
        }
        lb.rendering = true;
        lb.dirty = false;
        let mut preview = lb.stack.clone().unwrap_or_default();
        if let Some(op) = lb.drag {
            // Every slider's range is its op's bounds, so this cannot fail.
            let _ = preview.set(op);
        }
        if lb.drag.is_some() {
            edge = edge.min(DRAG_EDGE);
        }
        let proxy = lb
            .proxies
            .iter()
            .find(|p| p.width.max(p.height) == edge)
            .cloned();
        let tiles: Vec<(usize, Op)> = (0..EFFECTS.len())
            .filter_map(|e| Some((e, effect_preview(e, lb.tint, lb.grain_seed)?)))
            .collect();
        let serial = lb.serial;
        let source_id = lb.source_id;
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let (proxy, built) = match proxy {
                Some(p) => (p, None),
                None => {
                    let p = Arc::new(downscale(&base, edge));
                    (p.clone(), Some(p))
                }
            };
            let t = Instant::now();
            let (width, height, rgba) = render_banded(&preview, &proxy, source_id);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            let image = Decoded {
                width,
                height,
                rgba,
            };
            let small = shrink(&image, PREVIEW_EDGE);
            let effects = tiles
                .into_iter()
                .filter_map(|(e, op)| {
                    let mut stack = EditStack::new();
                    stack.set(op).ok()?;
                    let (width, height, rgba) = fotella_edit::apply(
                        &stack,
                        small.width,
                        small.height,
                        &small.rgba,
                        source_id,
                    );
                    Some((
                        e,
                        Decoded {
                            width,
                            height,
                            rgba,
                        },
                    ))
                })
                .collect();
            let _ = tx.send(Arc::new(Render {
                mean: mean_rgb(&image.rgba),
                hash: fnv1a(&image.rgba),
                ms,
                histogram: histogram(&image.rgba),
                image,
                small,
                effects,
                proxy: built,
            }));
        });
        Task::perform(rx, move |r| Message::Rendered(serial, r.ok()))
    }

    /// Record the slider being dragged as one undoable edit and save it, if
    /// it changed anything.
    fn commit(&mut self) {
        let Some(lb) = self.lightbox.as_mut() else {
            return;
        };
        let Some(op) = lb.drag.take() else { return };
        let Ok(stack) = lb.stack.as_mut() else { return };
        let now = stack.get(op.kind());
        if now == Some(op) || (now.is_none() && op.is_identity()) {
            return;
        }
        let path = &self.config.entries[lb.index].path;
        lb.status = match stack.set(op) {
            Err(e) => format!("Could not apply {}: {e}", op.kind().key()),
            Ok(_) => match self.config.edits.save(path, stack) {
                Ok(()) => format!("Saved {}", describe(op)),
                Err(e) => format!("Could not save the edit: {e}"),
            },
        };
    }

    /// Make `op` one undoable edit at once, as a button does, and re-render.
    fn edit_now(&mut self, op: Op) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.stack.is_ok()) else {
            return Task::none();
        };
        lb.drag = Some(op);
        self.commit();
        self.render()
    }

    /// The neutral colour picker's click: sample the photo under the
    /// pointer as the tone ops before neutral balance leave it, and set the
    /// balance that makes that sample grey.
    fn pick_neutral(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let (Some((x, y)), true, Some(base), Ok(stack)) =
            (lb.hover, lb.picking, lb.base.clone(), &lb.stack)
        else {
            return Task::none();
        };
        lb.picking = false;
        let source_id = lb.source_id;
        let rgb = sample_under(stack, &base, x, y, source_id);
        let b = fotella_edit::neutral_balance_from_sample(rgb);
        // Four decimals keep the sidecar tidy and stay within the gains' bounds.
        let r = |g: f32| (g * 1e4).round() / 1e4;
        let balance = NeutralBalance {
            l: r(b.l),
            m: r(b.m),
            s: r(b.s),
        };
        lb.sampled = Some(rgb);
        let t = self.edit_now(Op::NeutralBalance(balance));
        if let Some(lb) = self.lightbox.as_mut() {
            let [r, g, b] = rgb;
            lb.status = format!("{}; sampled rgb({r}, {g}, {b})", lb.status);
        }
        t
    }

    fn undo(&mut self) -> Task<Message> {
        if self.lightbox.is_none() {
            return self.library_history(false);
        }
        // A drag not yet released is an edit too; record it so undo reverts it.
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Ok(stack) = lb.stack.as_mut() else {
            return Task::none();
        };
        let path = &self.config.entries[lb.index].path;
        lb.status = match stack.undo() {
            Ok(None) => "Nothing to undo".into(),
            Err(e) => format!("Could not undo: {e}"),
            Ok(Some(a)) => match self.config.edits.save(path, stack) {
                Ok(()) => format!("Undid {}", a.op.kind().key()),
                Err(e) => format!("Undid {}, but could not save: {e}", a.op.kind().key()),
            },
        };
        learn_effects(&mut lb.grain_seed, &mut lb.tint, stack);
        let (i, t) = (lb.index, turns_of(stack));
        (self.turns[i], self.turns_known[i]) = (t, true);
        self.render()
    }

    fn redo(&mut self) -> Task<Message> {
        if self.lightbox.is_none() {
            return self.library_history(true);
        }
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Ok(stack) = lb.stack.as_mut() else {
            return Task::none();
        };
        if lb.drag.is_some() {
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
        learn_effects(&mut lb.grain_seed, &mut lb.tint, stack);
        let (i, t) = (lb.index, turns_of(stack));
        (self.turns[i], self.turns_known[i]) = (t, true);
        self.render()
    }

    /// Undo or redo on the photo selected in the library, through the same
    /// durable journal the lightbox uses.
    fn library_history(&mut self, redo: bool) -> Task<Message> {
        let Some(i) = self.selected else {
            return Task::none();
        };
        let Some(Ok(stack)) = self.picked.as_mut() else {
            return Task::none();
        };
        let (verb, r) = if redo {
            ("Redid", stack.redo())
        } else {
            ("Undid", stack.undo())
        };
        self.status = match r {
            Ok(None) => format!("Nothing to {}", if redo { "redo" } else { "undo" }),
            Err(e) => format!("Could not {}: {e}", if redo { "redo" } else { "undo" }),
            Ok(Some(a)) => match self.config.edits.save(&self.config.entries[i].path, stack) {
                Ok(()) => format!(
                    "{verb} {} on {}",
                    a.op.kind().key(),
                    self.config.entries[i].caption
                ),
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
                    !s.journal_is_empty() || lb.drag.is_some(),
                    !s.redo_is_empty() && lb.drag.is_none(),
                ),
                Err(_) => {
                    return (
                        Err("Editing is off for this photo"),
                        Err("Editing is off for this photo"),
                    )
                }
            },
            (None, Some(Ok(s))) if self.selected.is_some() => {
                (!s.journal_is_empty(), !s.redo_is_empty())
            }
            (None, Some(Err(_))) => {
                return (
                    Err("Editing is off for this photo"),
                    Err("Editing is off for this photo"),
                )
            }
            _ => return (Err(none), Err(none)),
        };
        (
            undo.then_some(()).ok_or("Nothing to undo"),
            redo.then_some(()).ok_or("Nothing to redo"),
        )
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
            let Some(lb) = self.lightbox.as_mut() else {
                return Task::none();
            };
            let i = lb.index;
            let Ok(stack) = lb.stack.as_mut() else {
                return Task::none();
            };
            lb.status = turn(
                stack,
                step,
                self.config.edits.as_ref(),
                &self.config.entries[i].path,
            );
            let t = turns_of(stack);
            (self.turns[i], self.turns_known[i]) = (t, true);
            return self.render();
        }
        let Some(i) = self.selected else {
            return Task::none();
        };
        let Some(Ok(stack)) = self.picked.as_mut() else {
            return Task::none();
        };
        self.status = turn(
            stack,
            step,
            self.config.edits.as_ref(),
            &self.config.entries[i].path,
        );
        let t = turns_of(stack);
        (self.turns[i], self.turns_known[i]) = (t, true);
        Task::none()
    }

    /// How photo `i` is exported: stripped if keeping is off or it is marked.
    fn metadata_for(&self, i: usize) -> MetadataChoice {
        if !self.keep_metadata || self.strip[i] {
            MetadataChoice::Strip
        } else {
            MetadataChoice::Keep
        }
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
        let plan: Vec<(PathBuf, MetadataChoice)> = items
            .iter()
            .map(|&i| (self.config.entries[i].path.clone(), self.metadata_for(i)))
            .collect();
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
            .filter_map(|r| {
                r.outcome
                    .as_ref()
                    .err()
                    .map(|e| format!("{}: {e}", file_name(&r.photo)))
            })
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
            let (photo, m) = (
                file_name(&r.photo),
                format!("{:?}", r.metadata).to_lowercase(),
            );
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
        let Some(i) = self.lightbox.as_ref().map(|lb| lb.index) else {
            return Task::none();
        };
        let metadata = self.metadata_for(i);
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Ok(stack) = lb.stack.clone() else {
            return Task::none();
        };
        if lb.exporting {
            return Task::none();
        }
        lb.exporting = true;
        lb.status = "Exporting".into();
        let (serial, path, edits) = (
            lb.serial,
            self.config.entries[i].path.clone(),
            self.config.edits.clone(),
        );
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(edits.export(&path, &stack, metadata));
        });
        Task::perform(rx, move |r| {
            Message::Exported(
                serial,
                r.unwrap_or_else(|_| Err("export thread died".into())),
            )
        })
    }

    /// Run the next scripted edit step once nothing is in flight.
    fn script_idle(&mut self) -> Task<Message> {
        // Back to Library leaves no photo open, and the script carries on.
        let busy = self.album_running
            || self.await_resize
            || self.settle > 0
            || self.shot.is_some()
            || self
                .lightbox
                .as_ref()
                .is_some_and(|lb| lb.rendering || lb.exporting || lb.image.is_none());
        if self.script.is_none() || busy {
            return Task::none();
        }
        let Some(step) = self.script.as_mut().and_then(VecDeque::pop_front) else {
            println!("EDIT done");
            return iced::exit();
        };
        match step {
            EditStep::Show
            | EditStep::Exposure(_)
            | EditStep::Export
            | EditStep::Tab(_)
            | EditStep::Edit
            | EditStep::Set(..)
            | EditStep::Tint(..)
            | EditStep::Grain(..)
            | EditStep::Neutral(..)
            | EditStep::Reset(_)
            | EditStep::Effect(_)
            | EditStep::Drag(..)
                if self.lightbox.is_none() =>
            {
                println!("EDIT error=no-photo-open step={step:?}");
                self.script_idle()
            }
            EditStep::Show => {
                if let Some(lb) = &self.lightbox {
                    let (ops, journal, redo) = match &lb.stack {
                        Ok(s) => (
                            format!("{:?}", s.ops()),
                            s.journal().len(),
                            s.redo_stack().len(),
                        ),
                        Err(e) => (format!("unreadable: {e}"), 0, 0),
                    };
                    let marked: Vec<&str> = (0..self.strip.len())
                        .filter(|&i| self.strip[i])
                        .map(|i| self.config.entries[i].caption.as_str())
                        .collect();
                    let (pw, ph) = match &lb.image {
                        Some(Ok(t)) => (t.width, t.height),
                        _ => (0, 0),
                    };
                    println!(
                        "EDIT show screen=edit tab={} photo={} exposure={:+.2} ops={ops} journal={journal} redo={redo} \
                         preview_mean={:.2} keep_metadata={} strip_marked={marked:?} preview={pw}x{ph} \
                         render_ms={:.1} preview_hash={:016x}",
                        lb.tab.key(),
                        self.config.entries[lb.index].caption,
                        value_of(lb, OpKind::Exposure),
                        lb.mean,
                        self.keep_metadata,
                        lb.render_ms,
                        lb.hash
                    );
                }
                self.script_idle()
            }
            EditStep::Exposure(stops) => {
                let t = self.update(Message::Slide(OpKind::Exposure, stops));
                let c = self.update(Message::Commit);
                self.print_status("exposure");
                Task::batch([t, c])
            }
            EditStep::Set(kind, v) => {
                let t = self.update(Message::Slide(kind, v));
                let c = self.update(Message::Commit);
                self.print_status(kind.key());
                Task::batch([t, c, self.script_idle()])
            }
            EditStep::Tint(c, amount) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.tint = c;
                }
                let t = self.update(Message::Slide(OpKind::Tint, amount));
                let c = self.update(Message::Commit);
                self.print_status("tint");
                Task::batch([t, c, self.script_idle()])
            }
            EditStep::Grain(amount, seed) => {
                if let (Some(lb), Some(seed)) = (self.lightbox.as_mut(), seed) {
                    lb.grain_seed = seed;
                }
                let t = self.update(Message::Slide(OpKind::FilmGrain, amount));
                let c = self.update(Message::Commit);
                if let Some(lb) = &self.lightbox {
                    println!("EDIT filmgrain seed={}", lb.grain_seed);
                }
                self.print_status("filmgrain");
                Task::batch([t, c, self.script_idle()])
            }
            EditStep::Neutral(x, y) => {
                let _ = self.update(Message::NeutralPick(true));
                let _ = self.update(Message::Hover(x, y));
                let t = self.update(Message::StageClick);
                self.print_status("neutral");
                Task::batch([t, self.script_idle()])
            }
            EditStep::Drag(kind, v) => {
                let t = self.update(Message::Slide(kind, v));
                println!("EDIT drag op={} value={v}", kind.key());
                Task::batch([t, self.script_idle()])
            }
            EditStep::Reset(kind) => {
                let t = self.update(Message::Reset(kind));
                self.print_status("reset");
                Task::batch([t, self.script_idle()])
            }
            EditStep::Effect(e) => {
                let (name, effect) = EFFECTS[e];
                let t = self.update(Message::Effect(e));
                match effect {
                    Effect::Off(why) => println!("EDIT effect name={name:?} disabled={why:?}"),
                    _ => {
                        let lb = self.lightbox.as_ref();
                        println!(
                            "EDIT effect name={name:?} open={} status={:?}",
                            lb.is_some_and(|lb| lb.effect == Some(e)),
                            lb.map_or("", |lb| lb.status.as_str())
                        );
                    }
                }
                Task::batch([t, self.script_idle()])
            }
            EditStep::Undo => {
                let t = self.undo();
                self.print_status("undo");
                self.then_idle(t)
            }
            EditStep::Redo => {
                let t = self.redo();
                self.print_status("redo");
                self.then_idle(t)
            }
            EditStep::Export => self.export(),
            EditStep::Metadata(m) => {
                self.keep_metadata = m == MetadataChoice::Keep;
                println!("EDIT metadata keep_metadata={}", self.keep_metadata);
                self.script_idle()
            }
            EditStep::Mark(i) | EditStep::Unmark(i) if i < self.strip.len() => {
                self.strip[i] = matches!(step, EditStep::Mark(_));
                println!(
                    "EDIT mark photo={} strip={}",
                    self.config.entries[i].caption, self.strip[i]
                );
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
                println!(
                    "EDIT search query={:?} shown={}",
                    self.search,
                    self.shown.len()
                );
                Task::batch([t, self.script_idle()])
            }
            EditStep::Rotate(dir) => {
                let t = self.rotate(dir);
                self.print_status("rotate");
                self.then_idle(t)
            }
            EditStep::Hold | EditStep::Clear => {
                if step == EditStep::Hold {
                    self.hold();
                } else {
                    self.held.clear();
                }
                println!(
                    "EDIT {} tray={:?}",
                    if step == EditStep::Hold {
                        "hold"
                    } else {
                        "clear"
                    },
                    self.captions(&self.tray())
                );
                self.script_idle()
            }
            EditStep::Library => {
                self.print_library();
                self.script_idle()
            }
            EditStep::Tab(tab) => {
                let _ = self.update(Message::Tab(tab));
                println!("EDIT tab tab={}", tab.key());
                self.script_idle()
            }
            EditStep::Edit => {
                self.print_edit();
                self.script_idle()
            }
            EditStep::Back => {
                let t = self.close();
                println!(
                    "EDIT back screen=library selected={}",
                    self.selected
                        .map_or("none", |i| self.config.entries[i].caption.as_str())
                );
                Task::batch([t, self.script_idle()])
            }
            EditStep::Stay => {
                println!("EDIT stay");
                self.script = None;
                Task::none()
            }
            EditStep::Labels(on) => {
                let t = self.set_prefs(Presentation {
                    labels: on,
                    ..self.prefs
                });
                Task::batch([t, self.script_idle()])
            }
            EditStep::Captions(on) => {
                let t = self.set_prefs(Presentation {
                    captions: on,
                    ..self.prefs
                });
                Task::batch([t, self.script_idle()])
            }
            EditStep::Perf(change) => {
                if let Some(change) = change {
                    self.set_perf(change);
                }
                self.print_perf(if change.is_some() { "perf set" } else { "perf" });
                self.script_idle()
            }
            EditStep::Panel(open) => {
                let _ = self.update(Message::Panel(open));
                println!("EDIT panel open={}", self.panel.is_some());
                self.script_idle()
            }
            EditStep::Prefs => {
                let m = &self.metrics;
                println!(
                    "EDIT prefs labels={} captions={} grid_caption_px={} window={}x{} scale={} step={} \
                     type={}/{}/{}/{} menu={} toolbar={} rail={} header={} strip={} tray={} gutter={} icon={} \
                     file={}",
                    on_off(self.prefs.labels),
                    on_off(self.prefs.captions),
                    self.layout().spec.caption,
                    self.window.width,
                    self.window.height,
                    m.scale_factor,
                    m.step,
                    m.text.small,
                    m.text.body,
                    m.text.header,
                    m.text.title,
                    m.menu_h,
                    m.toolbar_h,
                    self.rail_width(),
                    m.header_h,
                    m.strip_h,
                    m.tray_h,
                    m.gutter,
                    m.icon,
                    self.config.prefs_path.as_ref().map_or("none".into(), |p| p.display().to_string())
                );
                self.script_idle()
            }
            EditStep::Window(want) => {
                let set = match want {
                    WindowStep::Full => {
                        self.fullscreen = !self.fullscreen;
                        let mode = if self.fullscreen {
                            window::Mode::Fullscreen
                        } else {
                            window::Mode::Windowed
                        };
                        window::latest().and_then(move |id| window::set_mode(id, mode))
                    }
                    WindowStep::Size(w, h) if Size::new(w, h) == self.window => {
                        // Already this size: no resize event will come.
                        self.await_resize = true;
                        return self.update(Message::Resized(self.window));
                    }
                    WindowStep::Size(w, h) => {
                        window::latest().and_then(move |id| window::resize(id, Size::new(w, h)))
                    }
                };
                self.await_resize = true;
                set
            }
            EditStep::Screenshot(path) => {
                self.shot = Some(path);
                self.settle = self.settle.max(SETTLE_FRAMES);
                Task::none()
            }
        }
    }

    /// A step's task, and with no photo open, the next step too: in the
    /// library nothing renders, so no render will run the script on.
    fn then_idle(&mut self, t: Task<Message>) -> Task<Message> {
        if self.lightbox.is_some() {
            t
        } else {
            Task::batch([t, self.script_idle()])
        }
    }

    /// The `edit` script step: the tab and every Edit screen control, enabled
    /// or disabled with its reason, from the table the screen draws from.
    fn print_edit(&self) {
        let Some(lb) = &self.lightbox else { return };
        let controls = self.edit_controls(lb);
        let enabled: Vec<&str> = controls
            .iter()
            .filter(|c| c.why.is_none())
            .map(|c| c.name)
            .collect();
        let disabled: Vec<String> = controls
            .iter()
            .filter_map(|c| c.why.map(|why| format!("{}: {why}", c.name)))
            .collect();
        println!(
            "EDIT edit screen=edit tab={} photo={} enabled={enabled:?} disabled={disabled:?}",
            lb.tab.key(),
            self.config.entries[lb.index].caption
        );
    }

    fn captions(&self, items: &[usize]) -> Vec<&str> {
        items
            .iter()
            .map(|&i| self.config.entries[i].caption.as_str())
            .collect()
    }

    /// The `library` script step: the left panel, the grid and the tray.
    fn print_library(&self) {
        let folders: Vec<String> = self
            .folders
            .iter()
            .map(|f| format!("{}:{}:{}", f.name, f.range.len(), date_label(f.date)))
            .collect();
        let sections: Vec<String> = self
            .sections
            .iter()
            .map(|&(f, n)| format!("{}:{n}", self.folders[f].name))
            .collect();
        let current = self.current();
        println!(
            "EDIT library screen={} folders={folders:?} folder={:?} search={:?} shown={} sections={sections:?} \
             tray={:?} photo={} rotation={}",
            self.lightbox.as_ref().map_or("library".to_owned(), |lb| format!("edit tab={}", lb.tab.key())),
            self.folder.map_or("all", |f| self.folders[f].name.as_str()),
            self.search,
            self.shown.len(),
            self.captions(&self.tray()),
            current.map_or("none", |i| self.config.entries[i].caption.as_str()),
            current.map_or(0, |i| self.turns[i]),
        );
    }

    fn print_status(&self, step: &str) {
        match &self.lightbox {
            Some(lb) => println!("EDIT {step} status={:?}", lb.status),
            None => println!("EDIT {step} screen=library status={:?}", self.status),
        }
    }

    fn on_key(&mut self, key: &Key) -> Task<Message> {
        let Key::Named(named) = key else {
            return Task::none();
        };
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
        let to = from.map_or(0, |p| {
            (p as isize + delta).clamp(0, n as isize - 1) as usize
        });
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
            return if Some(entry) == from_entry {
                Task::none()
            } else {
                self.open(entry)
            };
        }
        self.select(entry);
        let facts = self.read_facts(entry);
        let y = self.layout().scroll_to_reveal(
            self.visible.width,
            to,
            self.visible.top,
            self.visible.height,
        );
        if y == self.visible.top {
            facts
        } else {
            Task::batch([
                facts,
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y }),
            ])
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
        // Stepping to the next photo keeps the tab, as Picasa does, and the
        // effect showing and its tint colour.
        let (tab, effect, mut tint) = self
            .lightbox
            .as_ref()
            .map_or((EditTab::default(), None, TINT_SWATCHES[0]), |lb| {
                (lb.tab, lb.effect, lb.tint)
            });
        let mut grain_seed = fresh_seed(&path);
        if let Ok(s) = &stack {
            learn_effects(&mut grain_seed, &mut tint, s);
        }
        self.lightbox = Some(Lightbox {
            index,
            tab,
            serial,
            image: None,
            opened: Instant::now(),
            base: None,
            proxies: Vec::new(),
            stack,
            drag: None,
            grain_seed,
            source_id: fotella_edit::source_fingerprint(&path).unwrap_or(0),
            tint,
            effect,
            picking: false,
            hover: None,
            sampled: None,
            rendering: false,
            dirty: false,
            exporting: false,
            status,
            mean: 0.0,
            hash: 0,
            render_ms: 0.0,
            histogram: None,
            small: None,
            effects: Vec::new(),
        });
        let (tx, rx) = oneshot::channel();
        let loader = self.config.loader.clone();
        std::thread::spawn(move || {
            let _ = tx.send(loader.load(&path, FULL_EDGE));
        });
        let full = Task::perform(rx, move |r| {
            Message::Full(
                serial,
                Arc::new(r.unwrap_or_else(|_| Err("loader thread died".into()))),
            )
        });
        self.request_strip(index);
        Task::batch([full, self.read_facts(index)])
    }

    fn close(&mut self) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.take() else {
            return Task::none();
        };
        // The Edit screen narrowed the loader to its filmstrip; widen it back
        // to the grid, which may not scroll and so may not report itself.
        self.request_visible();
        // The library's stack for this photo is the lightbox's, edits and all.
        if let Ok(s) = &lb.stack {
            self.picked = Some(Ok(s.clone()));
        }
        let Some(p) = self.pos_of(lb.index) else {
            return Task::none();
        };
        if self.visible.width <= 0.0 {
            // The grid has never been laid out (a run that opened straight
            // into the Edit screen), so there is no width to scroll by yet:
            // reveal the photo once the grid reports one.
            self.reveal = Some(p);
            return Task::none();
        }
        let y = self.layout().scroll_to_reveal(
            self.visible.width,
            p,
            self.visible.top,
            self.visible.height,
        );
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
    }

    /// Positions on screen plus prefetch.
    fn wanted(&self) -> Range<usize> {
        self.layout().visible_items(
            self.visible.width,
            self.visible.top,
            self.visible.height,
            PREFETCH_ROWS,
        )
    }

    /// The entry range covering grid positions `p`, the loader's relevance
    /// window. With a filter on it can include hidden entries; they are never
    /// requested, so that costs nothing.
    fn covering(&self, p: Range<usize>) -> Range<usize> {
        if p.is_empty() {
            0..0
        } else {
            self.shown[p.start]..self.shown[p.end - 1] + 1
        }
    }

    fn request_visible(&mut self) {
        if self.visible.width <= 0.0 {
            return;
        }
        let all = self.smoke == Some(SmokeStep::AllThumbs);
        let positions = if all {
            0..self.shown.len()
        } else {
            self.wanted()
        };
        let window = if all {
            0..self.slots.len()
        } else {
            self.covering(positions.clone())
        };
        // Visible rows first, then prefetch rows, nearest the viewport first.
        let first = self
            .layout()
            .visible_items(self.visible.width, self.visible.top, self.visible.height, 0)
            .start;
        let mut order: Vec<usize> = positions.collect();
        order.sort_by_key(|&p| (p < first, p.abs_diff(first)));
        let todo: Vec<usize> = order
            .into_iter()
            .map(|p| self.shown[p])
            .filter(|&i| matches!(self.slots[i], Slot::Empty))
            .collect();
        for &i in &todo {
            self.slots[i] = Slot::Pending;
        }
        self.pending += todo.len();
        if !todo.is_empty() {
            self.pipeline.request(&todo, window);
        }
        self.evict();
    }

    /// Request the thumbnails the Edit screen's filmstrip and the tray show,
    /// which the grid, hidden behind the Edit screen, does not ask for.
    fn request_strip(&mut self, index: usize) {
        let Some(p) = self.pos_of(index) else { return };
        let around = p.saturating_sub(STRIP_REACH)..(p + STRIP_REACH + 1).min(self.shown.len());
        let todo: Vec<usize> = around
            .clone()
            .map(|q| self.shown[q])
            .filter(|&i| matches!(self.slots[i], Slot::Empty))
            .collect();
        if todo.is_empty() {
            return;
        }
        for &i in &todo {
            self.slots[i] = Slot::Pending;
        }
        self.pending += todo.len();
        self.pipeline.request(&todo, self.covering(around));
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
                    eprintln!(
                        "thumbnail failed: {}: {e}",
                        self.config.entries[i].path.display()
                    );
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

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            keyboard::listen().map(Message::Key),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
        ];
        if self.pending > 0 || self.settle > 0 || self.shot.is_some() {
            subs.push(window::frames().map(|_| Message::Frame));
        }
        if self.resizing {
            subs.push(event::listen_with(|e, _, _| match e {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::ResizeTo(position.x))
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::ResizeEnd)
                }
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

    /// Picasa's folder header: title, date, the folder's actions, the
    /// description prompt and Sync to Web. No action has an engine yet, so
    /// each carries the reason it is disabled.
    fn header(&self, section: usize) -> SectionHeader {
        let Some(&(f, n)) = self.sections.get(section) else {
            return SectionHeader::default();
        };
        let folder = &self.folders[f];
        let total = folder.range.len();
        let count = if n == total {
            photos(total)
        } else {
            format!("{n} of {}", photos(total))
        };
        let action = |label, glyph, why| HeaderAction { label, glyph, why };
        // Collage, Movie and Save have no icon in fotella's set, so they
        // stay as text rather than as a guessed picture. Share is text in
        // Picasa's own header, per `library-folder-header.png`.
        SectionHeader {
            title: folder.name.clone(),
            detail: format!("{}    {count}", date_label(folder.date)),
            actions: vec![
                action("Play", Some(Glyph::Play), "No slideshow yet"),
                action("Collage", None, "No collage engine yet"),
                action("Movie", None, "No movie maker yet"),
                action("Star", Some(Glyph::Star), "Stars have no model yet"),
                action(
                    "Save",
                    None,
                    "Edits save themselves to .picasa.ini as you make them",
                ),
                action("Share", None, shell::NO_WEB),
            ],
            prompt: "Add a description".into(),
            prompt_why: "Folder descriptions are not stored yet",
            right: Some(action("Sync to Web", None, shell::NO_WEB)),
        }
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
        vec![Folder {
            name: "Photos".into(),
            path: PathBuf::new(),
            date: None,
            range: 0..n,
        }]
    }
}

fn photos(n: usize) -> String {
    if n == 1 {
        "1 photo".into()
    } else {
        format!("{n} photos")
    }
}

/// A date as Picasa writes it, "Oct 17, 2026", in UTC.
fn date_label(date: Option<SystemTime>) -> String {
    let Some(secs) = date
        .and_then(|d| d.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
    else {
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
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {day}, {year}", MONTHS[(month - 1) as usize])
}

/// Turn `stack` by `step` clockwise quarter turns and save it. The status line.
fn turn(stack: &mut EditStack, step: u8, edits: &dyn EditStore, path: &std::path::Path) -> String {
    let to = Rotate::from_quarter_turns(i64::from(turns_of(stack) + step));
    match stack.set(Op::Rotate(to)) {
        Err(e) => format!("Could not rotate: {e}"),
        Ok(_) => match edits.save(path, stack) {
            Ok(()) => format!(
                "Rotated {} to {} degrees",
                file_name(path),
                u16::from(to.quarter_turns()) * 90
            ),
            Err(e) => format!("Could not save the rotation: {e}"),
        },
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// The grid's layout: `header` above each folder, `caption` under each
/// thumbnail, 0 when captions are off.
fn layout(sections: &[(usize, usize)], cell: f32, header: f32, caption: f32) -> Sections {
    Sections {
        spec: GridSpec {
            item_count: 0,
            cell,
            gap: GAP,
            caption,
        },
        header,
        lens: sections.iter().map(|&(_, n)| n).collect(),
    }
}

/// A slider op's value: the scalar, or the amount of a tint or film grain.
fn scalar_of(op: Op) -> Option<f32> {
    match op {
        Op::Straighten(v)
        | Op::Exposure(v)
        | Op::Contrast(v)
        | Op::WhiteBalance(v)
        | Op::Saturation(v)
        | Op::FillLight(v)
        | Op::Highlights(v)
        | Op::Shadows(v)
        | Op::ColorTemperature(v)
        | Op::Sharpen(v)
        | Op::Sepia(v) => Some(v),
        Op::Tint(t) => Some(t.amount()),
        Op::FilmGrain(g) => Some(g.amount()),
        Op::Rotate(_) | Op::Crop(_) | Op::NeutralBalance(_) => None,
    }
}

/// What a slider of `kind` shows: the value being dragged, else the stored
/// one, else the op's neutral.
fn value_of(lb: &Lightbox, kind: OpKind) -> f32 {
    lb.drag
        .filter(|d| d.kind() == kind)
        .or_else(|| lb.stack.as_ref().ok()?.get(kind))
        .and_then(scalar_of)
        .or_else(|| kind.identity())
        .unwrap_or(0.0)
}

/// The op a slider of `kind` sets at `v`, with the lightbox's tint colour
/// and grain seed; `None` for a kind no slider drives or a value outside
/// its bounds.
fn op_for(lb: &Lightbox, kind: OpKind, v: f32) -> Option<Op> {
    match kind {
        OpKind::Exposure => Op::Exposure(v),
        OpKind::WhiteBalance => Op::WhiteBalance(v),
        OpKind::Saturation => Op::Saturation(v),
        OpKind::FillLight => Op::FillLight(v),
        OpKind::Highlights => Op::Highlights(v),
        OpKind::Shadows => Op::Shadows(v),
        OpKind::ColorTemperature => Op::ColorTemperature(v),
        OpKind::Sharpen => Op::Sharpen(v),
        OpKind::Sepia => Op::Sepia(v),
        OpKind::Tint => Op::Tint(Tint::new(lb.tint, v).ok()?),
        OpKind::FilmGrain => Op::FilmGrain(FilmGrain::new(v, lb.grain_seed).ok()?),
        _ => return None,
    }
    .validate()
    .ok()
}

/// The op that puts `kind` back to neutral.
fn neutral_op(lb: &Lightbox, kind: OpKind) -> Option<Op> {
    match kind {
        OpKind::NeutralBalance => Some(Op::NeutralBalance(NeutralBalance::IDENTITY)),
        OpKind::Tint => Some(Op::Tint(Tint::identity(lb.tint))),
        OpKind::FilmGrain => Some(Op::FilmGrain(FilmGrain::identity(lb.grain_seed))),
        _ => op_for(lb, kind, kind.identity()?),
    }
}

/// The status line's words for an op just saved.
fn describe(op: Op) -> String {
    match op {
        Op::Exposure(stops) => format!("exposure {stops:+.2} EV"),
        _ => format!("{} {}", op.kind().key(), op.serialize_value()),
    }
}

/// Take the stored grain seed and tint colour from `stack`, where it has them.
fn learn_effects(seed: &mut u64, tint: &mut [u8; 3], stack: &EditStack) {
    if let Some(Op::FilmGrain(g)) = stack.get(OpKind::FilmGrain) {
        *seed = g.seed();
    }
    if let Some(Op::Tint(t)) = stack.get(OpKind::Tint) {
        *tint = t.color();
    }
}

/// A Film Grain seed for a photo opened now: rolled once per opening, from
/// the clock and the path, and kept until the grain is saved with it.
fn fresh_seed(path: &std::path::Path) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // SplitMix64's finaliser spreads the clock's low bits over the word.
    let mut z = fnv1a(path.as_os_str().as_encoded_bytes()) ^ nanos;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// FNV-1a over `bytes`.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The colour under the point `(x, y)` of the shown photo, each a fraction
/// of its shown size, as the stack's tone ops before neutral balance leave
/// it. `base` is the photo before edits. The point is mapped back through
/// the stack's crop and rotation; a straighten's few degrees are not
/// undone. The sample is a 5 by 5 pixel average, so one noisy pixel does
/// not set the balance.
fn sample_under(stack: &EditStack, base: &Decoded, x: f32, y: f32, source_id: u64) -> [u8; 3] {
    let (mut u, mut v) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    if let Some(Op::Crop(c)) = stack.get(OpKind::Crop) {
        (u, v) = (c.x + u * c.w, c.y + v * c.h);
    }
    (u, v) = match stack.get(OpKind::Rotate) {
        Some(Op::Rotate(Rotate::Cw90)) => (v, 1.0 - u),
        Some(Op::Rotate(Rotate::Cw180)) => (1.0 - u, 1.0 - v),
        Some(Op::Rotate(Rotate::Cw270)) => (1.0 - v, u),
        _ => (u, v),
    };
    let (w, h) = (base.width.max(1) as i64, base.height.max(1) as i64);
    let (cx, cy) = (
        ((u * w as f32) as i64).clamp(0, w - 1),
        ((v * h as f32) as i64).clamp(0, h - 1),
    );
    let (mut sum, mut n) = ([0u32; 3], 0u32);
    for py in (cy - 2).max(0)..=(cy + 2).min(h - 1) {
        for px in (cx - 2).max(0)..=(cx + 2).min(w - 1) {
            let i = ((py * w + px) * 4) as usize;
            if let Some(p) = base.rgba.get(i..i + 3) {
                for c in 0..3 {
                    sum[c] += u32::from(p[c]);
                }
                n += 1;
            }
        }
    }
    let rgba = sum.map(|s| (s / n.max(1)) as u8);
    // Every op before neutral balance in the pipeline, geometry aside, works
    // on each pixel alone, so one pixel through them is exact.
    let rank = |k: OpKind| OpKind::ALL.iter().position(|&a| a == k);
    let before = rank(OpKind::NeutralBalance);
    let tone = stack.ops().into_iter().filter(|op| {
        !matches!(
            op.kind(),
            OpKind::Rotate | OpKind::Crop | OpKind::Straighten
        ) && rank(op.kind()) < before
    });
    let pre = EditStack::from_ops(tone).unwrap_or_default();
    let (_, _, px) = fotella_edit::apply(&pre, 1, 1, &[rgba[0], rgba[1], rgba[2], 255], source_id);
    [px[0], px[1], px[2]]
}

/// [`fotella_edit::apply`], byte for byte, with the ops that work on each
/// pixel alone run over bands of rows on every core. Geometry, Sharpen (which
/// reads its neighbours) and Film Grain (which fingerprints the whole buffer
/// and numbers its pixels) run whole, in their places in the canonical order.
fn render_banded(stack: &EditStack, d: &Decoded, source_id: u64) -> (u32, u32, Vec<u8>) {
    let ops = stack.ops();
    let pick = |keep: &dyn Fn(OpKind) -> bool| {
        EditStack::from_ops(ops.iter().copied().filter(|op| keep(op.kind()))).unwrap_or_default()
    };
    let geometry = pick(&|k| matches!(k, OpKind::Rotate | OpKind::Crop | OpKind::Straighten));
    let (w, h, mut buf) = if geometry.is_empty() {
        (d.width, d.height, d.rgba.clone())
    } else {
        fotella_edit::apply(&geometry, d.width, d.height, &d.rgba, source_id)
    };
    let tone = pick(&|k| {
        !matches!(
            k,
            OpKind::Rotate
                | OpKind::Crop
                | OpKind::Straighten
                | OpKind::Sharpen
                | OpKind::Sepia
                | OpKind::Tint
                | OpKind::FilmGrain
        )
    });
    let finish = pick(&|k| matches!(k, OpKind::Sepia | OpKind::Tint));
    for (stage, banded) in [
        (tone, true),
        (pick(&|k| k == OpKind::Sharpen), false),
        (finish, true),
        (pick(&|k| k == OpKind::FilmGrain), false),
    ] {
        if stage.is_empty() {
            continue;
        }
        if !banded {
            buf = fotella_edit::apply(&stage, w, h, &buf, source_id).2;
            continue;
        }
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let rows = (h as usize).div_ceil(threads).max(1);
        std::thread::scope(|s| {
            for band in buf.chunks_mut(rows * w as usize * 4) {
                let stage = &stage;
                s.spawn(move || {
                    let bh = (band.len() / (w as usize * 4)) as u32;
                    let out = fotella_edit::apply(stage, w, bh, band, source_id).2;
                    band.copy_from_slice(&out);
                });
            }
        });
    }
    (w, h, buf)
}

/// `d` downscaled to at most `edge` on its long side by averaging each
/// output pixel's whole footprint, which does not alias as nearest
/// sampling does. Never upscales.
fn downscale(d: &Decoded, edge: u32) -> Decoded {
    let long = d.width.max(d.height).max(1);
    if edge >= long {
        return d.clone();
    }
    let w = ((u64::from(d.width) * u64::from(edge) / u64::from(long)) as u32).max(1);
    let h = ((u64::from(d.height) * u64::from(edge) / u64::from(long)) as u32).max(1);
    let (sw, sh) = (d.width as usize, d.height as usize);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let mut row = vec![0u32; sw * 4];
    for y in 0..h as usize {
        let (y0, y1) = (
            y * sh / h as usize,
            ((y + 1) * sh / h as usize).max(y * sh / h as usize + 1),
        );
        row.fill(0);
        for sy in y0..y1 {
            let line = &d.rgba[sy * sw * 4..(sy + 1) * sw * 4];
            for (acc, &b) in row.iter_mut().zip(line) {
                *acc += u32::from(b);
            }
        }
        for x in 0..w as usize {
            let (x0, x1) = (
                x * sw / w as usize,
                ((x + 1) * sw / w as usize).max(x * sw / w as usize + 1),
            );
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            for c in 0..4 {
                let s: u32 = (x0..x1).map(|sx| row[sx * 4 + c]).sum();
                rgba.push(((s + n / 2) / n) as u8);
            }
        }
    }
    Decoded {
        width: w,
        height: h,
        rgba,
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
    let sum: u64 = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum();
    sum as f64 / (px * 3) as f64
}

/// `d` shrunk by nearest sampling to at most `edge` on its long side.
fn shrink(d: &Decoded, edge: u32) -> Decoded {
    let s = (edge as f32 / d.width.max(d.height).max(1) as f32).min(1.0);
    let (w, h) = (
        ((d.width as f32 * s) as u32).max(1),
        ((d.height as f32 * s) as u32).max(1),
    );
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let sy = (y * d.height / h) as usize;
        for x in 0..w {
            let i = (sy * d.width as usize + (x * d.width / w) as usize) * 4;
            rgba.extend_from_slice(d.rgba.get(i..i + 4).unwrap_or(&[0, 0, 0, 255]));
        }
    }
    Decoded {
        width: w,
        height: h,
        rgba,
    }
}

/// Per-channel counts over an RGBA8 buffer, [`HIST_BINS`] bins each.
fn histogram(rgba: &[u8]) -> Box<Histogram> {
    let mut h = Box::new([[0u32; HIST_BINS]; 3]);
    for p in rgba.as_chunks::<4>().0 {
        for c in 0..3 {
            h[c][usize::from(p[c]) * HIST_BINS / 256] += 1;
        }
    }
    h
}

fn to_thumb(d: Decoded) -> Thumb {
    Thumb {
        handle: Handle::from_rgba(d.width, d.height, Bytes::from(d.rgba)),
        width: d.width,
        height: d.height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loader with a cache that only records the budget it is given.
    struct Budgeted(std::sync::Mutex<u64>);
    impl Loader for Budgeted {
        fn load(&self, _: &std::path::Path, _: u32) -> Result<Decoded, String> {
            Err("no pixels in this test".into())
        }
        fn cache_status(&self) -> Option<crate::loader::CacheStatus> {
            let mb = *self.0.lock().unwrap();
            Some(crate::loader::CacheStatus {
                budget_bytes: Some(mb << 20),
                ..Default::default()
            })
        }
        fn set_memory_budget_mb(&self, mb: u64) -> Result<(), String> {
            *self.0.lock().unwrap() = mb;
            Ok(())
        }
    }

    struct NoEdits;
    impl EditStore for NoEdits {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            Ok(EditStack::default())
        }
        fn save(&self, _: &std::path::Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(
            &self,
            _: &std::path::Path,
            _: &EditStack,
            _: MetadataChoice,
        ) -> Result<PathBuf, String> {
            Err("no export in this test".into())
        }
    }

    fn press(key: Key, command: bool) -> Message {
        Message::Key(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: if command {
                keyboard::Modifiers::COMMAND
            } else {
                keyboard::Modifiers::empty()
            },
            text: None,
            repeat: false,
        })
    }

    #[test]
    fn the_settings_panel_is_driven_by_the_keyboard_and_saves_both_files() {
        let dir = std::env::temp_dir().join(format!("gf-panel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (prefs_path, perf_path) = (dir.join("presentation.ini"), dir.join("performance.json"));
        let loader = Arc::new(Budgeted(std::sync::Mutex::new(64)));
        let start = PerformanceSettings {
            backend: ComputeBackend::Auto,
            memory_budget_mb: 64,
            worker_threads: 3,
        };
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries: Vec::new(),
            folders: Vec::new(),
            loader: loader.clone(),
            edits: Arc::new(NoEdits),
            workers: 3,
            smoke: false,
            edit_script: Vec::new(),
            prefs_path: Some(prefs_path.clone()),
            performance: Performance {
                settings: start,
                path: Some(perf_path.clone()),
                load_error: None,
            },
            window: None,
            snapshot: None,
        });
        let named = |n| Key::Named(n);
        let _ = g.update(press(Key::Character(",".into()), true));
        assert_eq!(g.panel, Some(PanelRow::Labels), "Cmd+comma opens the panel");

        // Labels on with Space, then down to captions and on with Right.
        let _ = g.update(press(named(Named::Space), false));
        let _ = g.update(press(named(Named::ArrowDown), false));
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(
            g.prefs,
            Presentation {
                labels: true,
                captions: true
            }
        );

        // Backend: Right from Auto is CPU, again is GPU, which stays on the CPU.
        let _ = g.update(press(named(Named::ArrowDown), false));
        let _ = g.update(press(named(Named::ArrowRight), false));
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(g.perf.backend, ComputeBackend::Gpu);
        assert_eq!(g.perf.backend_selection().active, ComputeBackend::Cpu);
        assert!(
            g.perf_note.contains(fotella_core::GPU_UNAVAILABLE_REASON),
            "{}",
            g.perf_note
        );

        // Budget: Right doubles it, and the loader's cache is told at once.
        let _ = g.update(press(named(Named::ArrowDown), false));
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(
            (g.perf.memory_budget_mb, *loader.0.lock().unwrap()),
            (128, 128)
        );

        // Workers: Left takes one away, live, in the running pipeline.
        let _ = g.update(press(named(Named::ArrowDown), false));
        let _ = g.update(press(named(Named::ArrowLeft), false));
        assert_eq!((g.perf.worker_threads, g.pipeline.workers().0), (2, 2));

        // Escape closes the panel and leaves the Edit screen and grid alone.
        let _ = g.update(press(named(Named::Escape), false));
        assert_eq!(g.panel, None);

        // Both files hold what the keyboard set, for the next launch.
        assert_eq!(
            Presentation::load(&prefs_path),
            Presentation {
                labels: true,
                captions: true
            }
        );
        assert_eq!(
            fotella_core::try_load(&perf_path).unwrap(),
            PerformanceSettings {
                backend: ComputeBackend::Gpu,
                memory_budget_mb: 128,
                worker_threads: 2
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_budget_steps_by_powers_of_two_within_bounds() {
        assert_eq!(budget_step(2048, true), 4096);
        assert_eq!(budget_step(2048, false), 1024);
        assert_eq!(budget_step(3000, true), 4096);
        assert_eq!(budget_step(3000, false), 2048);
        assert_eq!(budget_step(16, false), BUDGET_MIN);
        assert_eq!(budget_step(1, true), BUDGET_MIN);
        assert_eq!(budget_step(BUDGET_MAX, true), BUDGET_MAX);
    }

    #[test]
    fn dates_read_as_picasa_writes_them() {
        let at = |s| Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(s));
        assert_eq!(date_label(at(0)), "Jan 1, 1970");
        assert_eq!(date_label(at(1_792_195_200)), "Oct 17, 2026");
        assert_eq!(date_label(at(951_782_400)), "Feb 29, 2000");
        assert_eq!(date_label(None), "no date");
    }

    #[test]
    fn previews_shrink_to_the_edge_and_histograms_count_every_pixel() {
        let d = Decoded {
            width: 400,
            height: 200,
            rgba: [10u8, 128, 255, 255].repeat(400 * 200),
        };
        let s = shrink(&d, 96);
        assert_eq!((s.width, s.height), (96, 48));
        assert_eq!(s.rgba.len(), 96 * 48 * 4);
        assert_eq!(&s.rgba[..4], &[10, 128, 255, 255]);
        let tiny = shrink(
            &Decoded {
                width: 3,
                height: 2,
                rgba: vec![0; 24],
            },
            96,
        );
        assert_eq!((tiny.width, tiny.height), (3, 2), "never upscaled");
        let h = histogram(&d.rgba);
        assert_eq!(h[0][10 * HIST_BINS / 256], 80_000);
        assert_eq!(h[1][HIST_BINS / 2], 80_000);
        assert_eq!(h[2][HIST_BINS - 1], 80_000);
        assert_eq!(
            h.iter().map(|c| c.iter().sum::<u32>()).collect::<Vec<_>>(),
            [80_000; 3]
        );
    }

    #[test]
    fn every_effect_preview_is_an_op_the_engine_accepts() {
        for (e, (name, effect)) in EFFECTS.iter().enumerate() {
            let preview = effect_preview(e, TINT_SWATCHES[0], 7);
            match effect {
                Effect::Off(_) => assert_eq!(preview, None, "{name}"),
                Effect::Apply(op) => assert_eq!(preview, Some(*op), "{name}"),
                Effect::Slider(kind) => {
                    let op = preview.unwrap_or_else(|| panic!("{name} has no preview"));
                    assert_eq!(op.kind(), *kind, "{name}");
                    assert!(!op.is_identity(), "{name} previews as a no-op");
                }
            }
            if let Some(op) = preview {
                assert!(EditStack::new().set(op).is_ok(), "{name}");
            }
        }
        assert_eq!(EFFECTS.len(), 12);
        assert_eq!(crate::edit::EFFECT_KEYS.len(), EFFECTS.len());
    }

    /// Keeps the last saved stack in memory, as the sidecar would on disk.
    struct Memory(std::sync::Mutex<EditStack>);
    impl EditStore for Memory {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, _: &std::path::Path, s: &EditStack) -> Result<(), String> {
            *self.0.lock().unwrap() = s.clone();
            Ok(())
        }
        fn export(
            &self,
            _: &std::path::Path,
            _: &EditStack,
            _: MetadataChoice,
        ) -> Result<PathBuf, String> {
            Err("no export in this test".into())
        }
    }

    #[test]
    fn each_control_is_one_saved_edit_that_undo_and_redo_reverse() {
        let store = Arc::new(Memory(Default::default()));
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries: vec![Entry {
                path: "a.png".into(),
                caption: "a.png".into(),
            }],
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: store.clone(),
            workers: 1,
            smoke: false,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();
        let lb = |g: &Gallery| g.lightbox.as_ref().unwrap().drag;

        // A drag shows in the preview's op but is saved only on release.
        let _ = g.update(Message::Slide(OpKind::FillLight, 0.456));
        assert_eq!(lb(&g), Some(Op::FillLight(0.46)), "two decimals");
        assert!(saved().is_empty());
        let _ = g.update(Message::Commit);
        assert_eq!(saved().ops(), [Op::FillLight(0.46)]);

        // Moving another slider releases the first; a reset is one edit.
        let _ = g.update(Message::Slide(OpKind::Shadows, 0.3));
        let _ = g.update(Message::Slide(OpKind::Highlights, -0.2));
        let _ = g.update(Message::Reset(OpKind::FillLight));
        assert_eq!(saved().ops(), [Op::Highlights(-0.2), Op::Shadows(0.3)]);
        assert_eq!(saved().journal().len(), 4);

        // Film grain keeps one seed across the drag and into the sidecar.
        let seed = g.lightbox.as_ref().unwrap().grain_seed;
        let _ = g.update(Message::Slide(OpKind::FilmGrain, 0.2));
        let _ = g.update(Message::Slide(OpKind::FilmGrain, 0.7));
        let _ = g.update(Message::Commit);
        assert_eq!(
            saved().get(OpKind::FilmGrain),
            Some(Op::FilmGrain(FilmGrain::new(0.7, seed).unwrap()))
        );

        // A Tint swatch recolours a tint in force as one edit.
        let _ = g.update(Message::Slide(OpKind::Tint, 0.5));
        let _ = g.update(Message::TintColour(TINT_SWATCHES[4]));
        assert_eq!(
            saved().get(OpKind::Tint),
            Some(Op::Tint(Tint::new(TINT_SWATCHES[4], 0.5).unwrap()))
        );
        // B&W applies at once.
        let _ = g.update(Message::Effect(2));
        assert_eq!(saved().get(OpKind::Saturation), Some(Op::Saturation(0.0)));

        // Undo walks back exactly one edit at a time; redo walks forward.
        let before = saved();
        let _ = g.update(Message::Undo);
        assert_eq!(saved().get(OpKind::Saturation), None);
        let _ = g.update(Message::Undo);
        assert_eq!(
            saved().get(OpKind::Tint),
            Some(Op::Tint(Tint::new(TINT_SWATCHES[0], 0.5).unwrap()))
        );
        let _ = g.update(Message::Redo);
        let _ = g.update(Message::Redo);
        assert_eq!(saved().ops(), before.ops());

        // Reopened, the stored seed comes back rather than a new roll.
        let _ = g.update(Message::Close);
        let _ = g.open(0);
        assert_eq!(g.lightbox.as_ref().unwrap().grain_seed, seed);
        assert_eq!(value_of(g.lightbox.as_ref().unwrap(), OpKind::Shadows), 0.3);
    }

    #[test]
    fn the_banded_render_is_the_engines_render_byte_for_byte() {
        // An odd size, so the bands are uneven, with every kind of pixel.
        let (w, h) = (37u32, 23u32);
        let rgba: Vec<u8> = (0..w * h * 4)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let d = Decoded {
            width: w,
            height: h,
            rgba,
        };
        let every = [
            Op::Rotate(Rotate::Cw90),
            Op::Exposure(0.4),
            Op::Contrast(1.2),
            Op::FillLight(0.5),
            Op::Highlights(-0.4),
            Op::Shadows(0.3),
            Op::WhiteBalance(20.0),
            Op::ColorTemperature(0.5),
            Op::NeutralBalance(fotella_edit::neutral_balance_from_sample([200, 150, 100])),
            Op::Saturation(1.3),
            Op::Sharpen(1.5),
            Op::Sepia(0.4),
            Op::Tint(Tint::new([60, 110, 190], 0.5).unwrap()),
            Op::FilmGrain(FilmGrain::new(0.6, 99).unwrap()),
        ];
        // Each op alone, then all of them together.
        let stacks = every
            .iter()
            .map(|&op| EditStack::from_ops([op]).unwrap())
            .chain([EditStack::from_ops(every).unwrap(), EditStack::new()]);
        for stack in stacks {
            assert_eq!(
                render_banded(&stack, &d, 0),
                fotella_edit::apply(&stack, w, h, &d.rgba, 0),
                "{:?}",
                stack.ops()
            );
        }
    }

    #[test]
    fn the_downscale_averages_and_never_upscales() {
        // A 4x2 checkerboard of black and white averages to mid grey at 2x1.
        let px = |v: u8| [v, v, v, 255];
        let rgba = [
            px(0),
            px(255),
            px(0),
            px(255),
            px(255),
            px(0),
            px(255),
            px(0),
        ]
        .concat();
        let d = Decoded {
            width: 4,
            height: 2,
            rgba,
        };
        let s = downscale(&d, 2);
        assert_eq!((s.width, s.height), (2, 1));
        assert_eq!(&s.rgba[..4], &[128, 128, 128, 255]);
        assert_eq!(downscale(&d, 10).width, 4, "never upscaled");
    }

    #[test]
    fn the_neutral_sample_maps_back_through_rotation_and_earlier_tone_ops() {
        // Red on the left half of a 20x10 photo, blue on the right.
        let rgba: Vec<u8> = (0..200)
            .flat_map(|i| {
                if i % 20 < 10 {
                    [200, 20, 20, 255]
                } else {
                    [20, 20, 200, 255]
                }
            })
            .collect();
        let base = Decoded {
            width: 20,
            height: 10,
            rgba,
        };
        let mut stack = EditStack::new();
        assert_eq!(sample_under(&stack, &base, 0.1, 0.5, 0), [200, 20, 20]);
        assert_eq!(sample_under(&stack, &base, 0.9, 0.5, 0), [20, 20, 200]);
        // Turned a half turn, the shown left is the photo's right.
        stack.set(Op::Rotate(Rotate::Cw180)).unwrap();
        assert_eq!(sample_under(&stack, &base, 0.1, 0.5, 0), [20, 20, 200]);
        // A quarter turn clockwise puts the photo's left side at the top.
        stack.set(Op::Rotate(Rotate::Cw90)).unwrap();
        assert_eq!(sample_under(&stack, &base, 0.5, 0.1, 0), [200, 20, 20]);
        // Exposure comes before neutral balance, so the sample carries it;
        // a neutral balance already set does not.
        stack.set(Op::Exposure(1.0)).unwrap();
        stack
            .set(Op::NeutralBalance(
                fotella_edit::neutral_balance_from_sample([200, 20, 20]),
            ))
            .unwrap();
        let s = sample_under(&stack, &base, 0.5, 0.1, 0);
        assert!(s[0] > 200 && s[1] < 60, "brighter red, not balanced: {s:?}");
    }

    #[test]
    fn folders_that_do_not_cover_the_entries_fall_back_to_one() {
        let f = |range: Range<usize>| Folder {
            name: "f".into(),
            path: PathBuf::new(),
            date: None,
            range,
        };
        assert_eq!(folders_covering(&[f(0..2), f(2..5)], 5).len(), 2);
        assert_eq!(folders_covering(&[f(0..2), f(3..5)], 5).len(), 1, "a gap");
        assert_eq!(folders_covering(&[f(0..2)], 5).len(), 1, "short");
        assert_eq!(folders_covering(&[], 3)[0].range, 0..3);
    }
}
