//! The library window, laid out as the legacy app 3.9's: a menu bar, a toolbar, a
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
//! Most legacy app controls have no engine behind them yet. They are drawn
//! disabled, with the reason on hover, never enabled and inert. Thumbnails and full images are decoded by a [`Loader`] on
//! worker threads; this module only turns finished pixels into GPU handles.
//!
//! The Edit screen's sliders (Fill Light on Basic Fixes and Tuning, Tuning's
//! Highlights, Shadows and Color Temperature, and the effects' amounts) each
//! drive one edit op. Dragging one re-renders the preview with
//! [`fotella_edit::apply`] on a worker thread, at most one render in
//! flight, from a proxy of the photo downscaled to the pixels the stage shows
//! it at; releasing it records one undo journal entry and saves through the
//! [`EditStore`]. A reset, the neutral colour picker, a Tint or Filtered B&W
//! swatch and the B&W and Warmify tiles each record one entry at once. Undo (the button or
//! Cmd/Ctrl+Z) pops that journal and Redo (the button, Cmd/Ctrl+Shift+Z or
//! Cmd/Ctrl+Y) replays it; the store persists both, so they still work after
//! a restart. Export renders the same stack at full resolution.
//!
//! Export metadata: the File menu's "Keep Metadata on Export" item, on by
//! default, decides whether exports carry the photo's EXIF and XMP. Each photo
//! can also be marked to strip (M in the grid, or the box in the lightbox);
//! a marked cell carries a STRIP badge. Export Album (File menu) writes every photo,
//! stripping the marked ones and keeping the rest, and reports each file.
//! Marks are saved to the photo's sidecar, so they survive a restart.
//!
//! The settings panel (Cmd/Ctrl+comma, or Performance... in the gear menu)
//! holds the two presentation toggles and the performance settings. The
//! decode thread count and the thumbnail cache's memory budget apply at once:
//! the [`Pipeline`] resizes and the [`Loader`] reopens its cache. The backend
//! choice is saved, but every operation runs on the CPU. The GPU choice is
//! drawn disabled as not available in this build, and a saved GPU value
//! reads as Using CPU.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use fotella_core::{ComputeBackend, MotionChoice, PerformanceSettings, ThemeChoice};
use fotella_edit::{
    Band, CropRect, EditStack, FilmGrain, FilteredBw, FinalCropStack, Flip, FocalBw, Frame,
    FrameMap, Glow, GraduatedTint, Levels, NeutralBalance, Op, OpKind, Patch, RedEye, RetouchStack,
    Rotate, SoftFocus, TextAlign, TextBox, Tint, Vignette,
};
use iced::futures::channel::{mpsc, oneshot};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::image::Handle;
use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::{event, mouse, window, Event, Size, Subscription, Task};

use crate::edit::FlipDir;
use crate::edit::{
    durability_note, export_album, AlbumResult, EditStep, EditStore, EditTab, ExportedFile,
    MetadataChoice, PerfSet, RotateDir, WindowStep,
};
use fotella_core::durable::Durability;
use fotella_core::CaptionMode;

use crate::collage_view::{CollageDialog, CollageField};
use crate::grid::{GridSpec, Sections};
use crate::icons::Glyph;
use crate::loader::{Decoded, Loaded, Loader, PhotoInfo, Pipeline};
use crate::metadata::{MetaFilter, MetadataStore, PhotoMeta};
use crate::metrics::{Metrics, DEFAULT_WINDOW};
use crate::photo_grid::{CellSource, HeaderAction, Press, SectionHeader, Thumb, Tile, Visible};
use crate::prefs::Presentation;
use crate::print_view::{
    OutputJobId, OutputJobView, OutputOutcome, OutputSurface, PrintDialog, PrintField,
    SpoolAvailability,
};
use crate::theme;
#[doc(hidden)]
pub use batch::{preset_rect, CropPreset};
pub use compare::{CompareMode, PaneRole};
use fotella_print::layout::{PaperSize, PrintTemplate};
#[doc(hidden)]
pub use viewport::{ScaleMode, Viewport, RELATIVE_MAX, RELATIVE_MIN};

mod album_delete;
pub(crate) use album_delete::AlbumDeleteMsg;
mod albums;
mod batch;
mod batch_edit;
mod batch_rename;
mod batch_rename_view;
mod email;
mod export_dialog;
mod html_dialog;
pub(crate) use html_dialog::HtmlDialogMsg;
mod poster_dialog;
pub use batch_edit::UNDO_ALL_QUESTION;
pub(crate) use batch_edit::{BatchCmd, BatchEditMsg};
pub(crate) use batch_rename_view::BatchRenameMsg;
pub(crate) use export_dialog::ExportDialogMsg;
pub(crate) use poster_dialog::PosterDialogMsg;
mod civil;
mod clipboard;
mod commands;
mod compare;
mod date_filter;
mod date_view;
pub(crate) use date_view::DateMsg;
mod desk;
mod wallpaper;
pub use desk::TRASH_UNDO_JOURNAL;
mod edit_screen;
mod folder_tree;
mod import_panel;
pub(crate) use import_panel::ImportMsg;
mod import_plan;
pub use civil::CivilDate;
pub use import_plan::{
    import_destination, is_import_candidate, list_import_candidates, resolve_import_pattern,
    ImportCandidate, DEFAULT_IMPORT_PATTERN,
};
mod decoder_notice;
mod index_notice;
pub use index_notice::IndexNotice;
mod meta;
mod new_folder;
mod properties;
mod rename;
pub use new_folder::check_folder_name;
pub use rename::{
    base_name as rename_base, check_photo_name, fixed_extension as rename_extension, NAME_MAX_BYTES,
};
mod screenshot_ui;
mod settings_panel;
mod setup_wizard;
mod shell;
mod slideshow;
mod timeline;
mod tree_view;
mod update_ui;
pub(crate) use tree_view::TreeMsg;
mod viewer;
mod viewport;

const GRID_ID: &str = "gallery-grid";
/// The library toolbar's search field, so a shortcut can focus it.
const SEARCH_ID: &str = "gallery-search";
/// Why the library's Undo and Redo are off with several photos selected:
/// each photo keeps its own history.
const ONE_AT_A_TIME: &str = "Undo and Redo act on one photo at a time; select just one";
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

/// True when `FOTELLA_STAGE_LOG=1`: each landed render prints the size the
/// stage shows it at. Read once.
fn stage_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("FOTELLA_STAGE_LOG").is_ok_and(|v| v == "1"))
}

/// The logical size the stage shows a `frame` at in `room`. `edges` is the
/// long edge the frame was rendered at and the settled edge: a frame
/// rendered smaller than settled (a drag frame) is sized as the settled
/// frame would be, so the photo does not shrink while a slider is held.
/// The fit itself never scales above 1.0, so a settled frame sizes exactly
/// as it always has.
#[cfg(test)]
pub(crate) fn stage_fit(room: (f32, f32), frame: (u32, u32), edges: (u32, u32)) -> (f32, f32) {
    let (rendered, settled) = edges;
    let up = if rendered > 0 && rendered < settled {
        settled as f32 / rendered as f32
    } else {
        1.0
    };
    let (nw, nh) = (frame.0 as f32 * up, frame.1 as f32 * up);
    let s = (room.0 / (frame.0.max(1) as f32 * up))
        .min(room.1 / (frame.1.max(1) as f32 * up))
        .clamp(0.01, 1.0);
    (nw * s, nh * s)
}
/// The frame `stage_fit` sizes: `frame` as the settled render would have it,
/// as floats. A frame rendered smaller than settled (a drag frame) is scaled
/// up by the same factor `stage_fit` uses, so a viewport laid out over it
/// shows the same size.
pub(crate) fn settled_frame(frame: (u32, u32), edges: (u32, u32)) -> (f32, f32) {
    let (rendered, settled) = edges;
    let up = if rendered > 0 && rendered < settled {
        settled as f32 / rendered as f32
    } else {
        1.0
    };
    (frame.0 as f32 * up, frame.1 as f32 * up)
}

/// Rows beyond the viewport, each side, that are prefetched and kept.
const PREFETCH_ROWS: usize = 3;
/// Minimum and maximum self-managed byte budget for decoded thumbnails in `Gallery::slots`.
const SLOT_BUDGET_MIN: u64 = 32 * fotella_core::MIB;
const SLOT_BUDGET_MAX: u64 = 128 * fotella_core::MIB;
/// Nominal per-slot byte overhead (also used for `Pending` and `Failed` slots).
const SLOT_NOMINAL_BYTES: u64 = 16_384;
/// Histogram bins per channel in the Edit screen's histogram box.
pub(super) const HIST_BINS: usize = 64;
/// The long edge of the effect tile previews and the tool icons.
const PREVIEW_EDGE: u32 = 96;
/// Shown photos either side of the open one whose thumbnails the Edit
/// screen requests: the filmstrip's four, and a step ahead each way.
const STRIP_REACH: usize = 4;

/// What pressing an effect tile does.
#[derive(Debug, Clone, PartialEq)]
enum Effect {
    /// Applies this op at once, as one undoable edit.
    Apply(Op),
    /// Applies the tile's default preset (the op [`effect_preview`] renders)
    /// as one undoable edit, and opens this op's controls under the tiles to
    /// refine that same op.
    Slider(OpKind),
}

/// the legacy app's twelve effects, in the order `edit-effects.png` shows them. B&W
/// and the Saturation effect share the saturation op, so either replaces the
/// other, as Warmify shares the white balance op.
const EFFECTS: [(&str, Effect); 36] = [
    ("Sharpen", Effect::Slider(OpKind::Sharpen)),
    ("Sepia", Effect::Apply(Op::Sepia(1.0))),
    // TODO: B&W stays on gamma Saturation(0) so saved sidecars do not change;
    // move it onto the linear FilteredBw kernel in a deliberate, announced
    // migration once sidecars carry a version.
    ("B&W", Effect::Apply(Op::Saturation(0.0))),
    ("Warmify", Effect::Apply(Op::Warmify(1.0))),
    ("Film Grain", Effect::Slider(OpKind::FilmGrain)),
    ("Tint", Effect::Slider(OpKind::Tint)),
    ("Saturation", Effect::Slider(OpKind::Saturation)),
    ("Soft Focus", Effect::Slider(OpKind::SoftFocus)),
    ("Glow", Effect::Slider(OpKind::Glow)),
    ("Filtered B&W", Effect::Slider(OpKind::FilteredBw)),
    ("Focal B&W", Effect::Slider(OpKind::FocalBw)),
    ("Graduated Tint", Effect::Slider(OpKind::GraduatedTint)),
    // Picasa's tab 4: one click applies the default of its `Invert=1;` and
    // `QuantizePalette=1,8,80,0;` lines.
    ("Invert", Effect::Apply(Op::Invert(1.0))),
    (
        "Posterize",
        Effect::Apply(Op::Posterize(POSTERIZE_TILE_LEVELS)),
    ),
    // Tab 4 colour effects: `IR=1,0.000000;`, `HeatMap=1,0.000000,0.000000;`
    // and `TwoTone=1,0.000000,20.000000,0.000000,00004488,00ffff00;`. The
    // arguments are not decoded; each tile applies the effect in full.
    ("Infrared Film", Effect::Apply(Op::Infrared(1.0))),
    ("Heat Map", Effect::Apply(Op::HeatMap(1.0))),
    ("Duo-Tone", Effect::Apply(Op::DuoTone(1.0))),
    // Tab 4 looks: `Lomo=1,50.000000,0.000000;`, `Holga=1,70.000000,30.000000,
    // 0.000000;`, `HDR=1,20.000000,3.000000,0.000000;`, `Orton=1,25.000000,
    // 50.000000,0.000000;`, `Sixties=1,20.000000,00ffffff,1;` (the colour part
    // only; the rounded white border is not drawn) and `CrossProcess=1,0.000000;`.
    // The arguments are not decoded; each tile applies the look in full.
    ("Lomo-ish", Effect::Apply(Op::Lomo(1.0))),
    ("Holga-ish", Effect::Apply(Op::Holga(1.0))),
    ("HDR-ish", Effect::Apply(Op::Hdr(1.0))),
    ("Orton-ish", Effect::Apply(Op::Orton(1.0))),
    ("1960's", Effect::Apply(Op::Sixties(1.0))),
    ("Cross Process", Effect::Apply(Op::CrossProcess(1.0))),
    ("Cinemascope", Effect::Apply(Op::Cinemascope(1.0))),
    // Picasa's tab 5: `Vignette=1,35,1.4,0,00000000;` and
    // `Pixelate=1,20,9,0;`.
    ("Vignette", Effect::Apply(Op::Vignette(Vignette::DEFAULT))),
    (
        "Pixelate",
        Effect::Apply(Op::Pixelate(PIXELATE_TILE_FRACTION)),
    ),
    // Picasa's tab 5 frames: one click applies the default of each line (see
    // the `Frame` constants for what is decoded). Each keeps the photo's size.
    ("Border", Effect::Apply(Op::Border(Frame::BORDER))),
    ("Polaroid", Effect::Apply(Op::Polaroid(Frame::POLAROID))),
    (
        "Drop Shadow",
        Effect::Apply(Op::DropShadow(Frame::DROP_SHADOW)),
    ),
    (
        "Museum Matte",
        Effect::Apply(Op::MuseumMatte(Frame::MUSEUM_MATTE)),
    ),
    // Tab 5 stylise effects: `PencilSketch=1,2.000000,100.000000,0.000000;`,
    // `Neon=1,0.000000,00ff0000;` and `Comicize=1,20.000000,50.000000,50.000000;`.
    ("Pencil Sketch", Effect::Apply(Op::PencilSketch(1.0))),
    ("Neon", Effect::Apply(Op::Neon(1.0))),
    ("Comic Book", Effect::Apply(Op::ComicBook(1.0))),
    // Tab 5 looks: `Boost=1,50.000000;`, `Soften=1,50.000000,50.000000;` and
    // `FocalZoom=1,0.500000,0.500000,50.000000,50.000000,50.000000,0.000000;`
    // (centre fixed at 0.5, 0.5). The arguments are not decoded.
    ("Boost", Effect::Apply(Op::Boost(1.0))),
    ("Soften", Effect::Apply(Op::Soften(1.0))),
    ("Focal Zoom", Effect::Apply(Op::FocalZoom(1.0))),
];

/// Levels per channel the Posterize tile applies (the 8 of Picasa's default).
const POSTERIZE_TILE_LEVELS: u8 = 8;
/// Cell side, as a fraction of the longer side, the Pixelate tile applies.
const PIXELATE_TILE_FRACTION: f32 = 0.02;

/// The Effects tabs, the legacy app's first twelve under one label and then
/// Picasa's tabs 4 and 5: each tab's label and the tiles of [`EFFECTS`] it
/// shows, as a range. To add a tile, append it to [`EFFECTS`] (and its key to
/// `edit::EFFECT_KEYS`) and widen the range of the tab it belongs to; the
/// ranges must tile `0..EFFECTS.len()` in order, which a test holds.
const EFFECT_TABS: [(&str, std::ops::Range<usize>); 3] = [
    ("Classic", 0..12),
    ("Artistic", 12..24),
    ("Stylize", 24..36),
];

/// The tab of [`EFFECT_TABS`] that shows tile `e`.
fn effect_tab_of(e: usize) -> usize {
    EFFECT_TABS
        .iter()
        .position(|(_, tiles)| tiles.contains(&e))
        .unwrap_or(0)
}

/// The Tint effect's colour choices, the legacy app's sepia brown first.
/// WI-14b first step: what the status line adds after a RAW export that
/// keeps metadata. The export embeds the sRGB profile and carries no camera
/// EXIF, caption, keywords or capture date.
pub const RAW_EXIF_NOT_CARRIED: &str = ", colour profile kept, camera EXIF is not carried from RAW";

/// WI-15: the one status note when a version 1 photo moves to version 3
/// because an edit combined Straighten and Crop.
const PROMOTED_NOTE: &str = "This photo now uses the newer edit engine";

pub(super) const TINT_SWATCHES: [[u8; 3]; 7] = [
    [112, 66, 20],
    [190, 60, 50],
    [220, 160, 40],
    [70, 140, 70],
    [60, 110, 190],
    [120, 80, 160],
    [60, 60, 60],
];

/// The Text tool's fill and outline colours as opaque ARGB: white, black, then
/// a few colours.
pub(super) const TEXT_SWATCHES: [u32; 7] = [
    0xFFFF_FFFF,
    0xFF00_0000,
    0xFFDC_3228,
    0xFFE6_C828,
    0xFF3C_AA46,
    0xFF32_6EBE,
    0xFFE6_821E,
];

/// The Filtered B&W effect's optical filter colours, red first.
pub(super) const FILTER_SWATCHES: [[u8; 3]; 7] = [
    [220, 50, 40],
    [230, 130, 30],
    [230, 200, 40],
    [60, 170, 70],
    [50, 180, 200],
    [50, 90, 210],
    [150, 70, 190],
];

/// The op an effect tile's preview renders over the current photo: the
/// effect at a strength that reads at tile size.
fn effect_preview(
    e: usize,
    tint: [u8; 3],
    filter: [u8; 3],
    grad: [u8; 3],
    seed: u64,
) -> Option<Op> {
    match &EFFECTS[e].1 {
        Effect::Apply(op) => Some(op.clone()),
        Effect::Slider(OpKind::Sharpen) => Some(Op::Sharpen(2.0)),
        Effect::Slider(OpKind::FilmGrain) => FilmGrain::new(1.0, seed).ok().map(Op::FilmGrain),
        Effect::Slider(OpKind::Tint) => Tint::new(tint, 0.8).ok().map(Op::Tint),
        Effect::Slider(OpKind::FilteredBw) => FilteredBw::new(filter, 1.0).ok().map(Op::FilteredBw),
        Effect::Slider(OpKind::FocalBw) => FocalBw::DEFAULT.with_amount(1.0).ok().map(Op::FocalBw),
        Effect::Slider(OpKind::GraduatedTint) => {
            let d = GraduatedTint::DEFAULT;
            GraduatedTint::new(grad, 1.0, d.shade(), d.feather(), d.split())
                .ok()
                .map(Op::GraduatedTint)
        }
        Effect::Slider(OpKind::Saturation) => Some(Op::Saturation(1.6)),
        Effect::Slider(OpKind::SoftFocus) => {
            SoftFocus::DEFAULT.with_amount(1.0).ok().map(Op::SoftFocus)
        }
        // the legacy app's default Glow intensity.
        Effect::Slider(OpKind::Glow) => Glow::new(0.65, Glow::DEFAULT.radius()).ok().map(Op::Glow),
        Effect::Slider(_) => None,
    }
}

/// One effect tile's preview: `op` alone on a stack with the record's parity,
/// rendered over the given pixels. The same op, parity and kernels a click
/// commits to that record.
fn render_tile(
    op: &Op,
    parity: bool,
    width: u32,
    height: u32,
    rgba: &[u8],
    source_id: u64,
) -> Option<Decoded> {
    let mut stack = EditStack::new().with_parity(parity);
    stack.set(op.clone()).ok()?;
    let (width, height, rgba) = fotella_edit::apply(&stack, width, height, rgba, source_id);
    Some(Decoded {
        width,
        height,
        rgba,
        source: None,
    })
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

/// One photo's header size as read off the window's thread.
type Measured = (PathBuf, Option<(u32, u32)>);

/// Small Pictures off hides stills whose longer edge is under this many
/// pixels. fotella's own choice, not a value from the legacy app.
const SMALL_EDGE: u32 = 400;

/// How often the window polls the library while something is running.
const LIBRARY_POLL_EVERY: Duration = Duration::from_millis(150);
/// How often an idle window asks the library for the watcher's changes.
const LIBRARY_WATCH_EVERY: Duration = Duration::from_millis(500);
/// How often a running output job is read again.
const OUTPUT_POLL_EVERY: Duration = Duration::from_millis(100);
/// How often a running scan's rows are adopted into the grid.
const LIBRARY_ADOPT_EVERY: Duration = Duration::from_secs(1);
/// Debounce window for live Settings writes (flushed immediately on panel close / exit).
const SETTINGS_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
/// Unfocused idle duration before releasing offscreen thumbnail memory.
const IDLE_MEMORY_RELIEF_AFTER: Duration = Duration::from_secs(30);
/// Hold-to-confirm duration for irreversible source Erase.
const ERASE_HOLD_DURATION: Duration = Duration::from_millis(700);

/// One root status as the Folder Manager presents it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryRootStatus {
    Available,
    Absent,
    MarkerMissing,
    Unreadable,
    Relocated { from: PathBuf },
    Corrupt,
    VersionTooNew,
    Cloned,
}

impl LibraryRootStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Absent => "absent",
            Self::MarkerMissing => "marker missing",
            Self::Unreadable => "unreadable",
            Self::Relocated { .. } => "relocated",
            Self::Corrupt => "corrupt",
            Self::VersionTooNew => "version too new",
            Self::Cloned => "relocated clone, choose one path",
        }
    }
}

/// One persisted root and the parts of its latest scan that were skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryRootView {
    pub id: String,
    pub path: PathBuf,
    pub status: LibraryRootStatus,
    pub folders: Vec<PathBuf>,
    pub unreadable: Vec<PathBuf>,
    pub nested_roots: Vec<PathBuf>,
}

/// One attached camera source offered by Guided Import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSourceView {
    pub label: String,
    pub folders: Vec<PathBuf>,
    pub capability: String,
    pub supported: bool,
}

/// Guided Import's request for the checked photos of one source (WI-16
/// points 2 and 3). Each photo lands under `destination` joined to `pattern`
/// resolved for its capture day by [`resolve_import_pattern`], the same
/// function the panel's preview uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRequest {
    /// The source folder the photos were listed from.
    pub source: PathBuf,
    /// Exactly the checked photos, in the panel's order.
    pub photos: Vec<PathBuf>,
    pub destination: PathBuf,
    pub pattern: String,
    /// Offer erase once the import finishes with every photo cataloged.
    pub erase: bool,
}

/// Durable progress for one import shoot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportProgressView {
    pub shoot: String,
    pub completed: usize,
    pub total: usize,
    /// Each journal state held by an entry, with how many hold it.
    pub states: Vec<(String, usize)>,
    /// Requested, eligible, and something is left to erase.
    pub erase_offered: bool,
    /// Why a requested erase is not offered.
    pub erase_refusal: Option<String>,
    /// What the last erase pass refused or could not confirm.
    pub notices: Vec<String>,
}

/// A root's photo folders as tree rows: depth below the root and name, each
/// folder under its parents, with the parents that hold no photo of their own
/// included so the tree has no gaps.
pub fn folder_tree(root: &std::path::Path, folders: &[PathBuf]) -> Vec<(usize, String)> {
    // One builder for the Folder Manager and the rail's tree view (WI-23).
    let folders: Vec<(PathBuf, usize)> = folders.iter().map(|f| (f.clone(), 0)).collect();
    folder_tree::build_tree(&[root.to_path_buf()], &folders)
        .into_iter()
        .filter(|r| r.depth > 0)
        .map(|r| (r.depth, r.name))
        .collect()
}

/// The complete state the application seam projects into the window.
#[derive(Debug, Clone, Default)]
pub struct LibrarySnapshot {
    pub revision: u64,
    pub entries: Arc<Vec<Entry>>,
    pub folders: Arc<Vec<Folder>>,
    pub roots: Vec<LibraryRootView>,
    pub sources: Vec<ImportSourceView>,
    pub imports: Vec<ImportProgressView>,
    /// Why the import journal could not be read.
    pub journal_error: Option<String>,
    /// Sidecars the last scan could not project, one line each.
    pub refused_sidecars: Vec<String>,
    pub scanning: bool,
    pub importing: bool,
    /// The running job is an import that Cancel can stop (WI-16). An erase
    /// or a recovery also sets `importing` and is not cancellable.
    pub import_cancellable: bool,
    /// Something will still change this snapshot without a user action, so the
    /// window keeps polling. When false the window stops asking for frames.
    pub busy: bool,
    /// The running scan's latest report, for the Folder Manager.
    pub progress: String,
    /// The last milestone or refusal, for the status line.
    pub status: String,
    /// A persistent banner or choice about the library index.
    pub index_notice: Option<IndexNotice>,
    /// Startup lines shown in the same banner area, one each (for example a
    /// move a crash interrupted that recovery refused to finish).
    pub startup_notices: Vec<String>,
    /// The folder watcher is running for at least one root (WI-11). While it
    /// is, the window asks for a library tick on a timer even when nothing
    /// is busy, so a change made outside Fotella is picked up.
    pub watching: bool,
}

/// The watched folders as the library's roots file holds them, in file order.
/// The settings panel's Watched Folders list and the copy kept in the
/// settings file are both read from this, so they cannot differ from it.
pub fn watched_folder_paths(snapshot: &LibrarySnapshot) -> Vec<PathBuf> {
    snapshot.roots.iter().map(|r| r.path.clone()).collect()
}

/// One quarantined library index file, as the Settings panel lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantinedIndexFile {
    pub path: PathBuf,
    /// The file name, for the row.
    pub name: String,
    /// The day the file was set aside, YYYY-MM-DD.
    pub date: String,
}

/// Operations owned by the application. The UI names user intent and renders
/// the resulting snapshot; catalog and native-dialog types stay out of this
/// crate.
/// Which native dialog a library action needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    AddFolder,
    AddFile,
    RootFolder,
    PicasaDb3,
}

/// A native dialog in flight: the chosen path, or `None` when cancelled.
/// It owns everything it needs, so a task can await it on any executor.
pub type PickFuture = iced::futures::future::BoxFuture<'static, Option<PathBuf>>;

pub trait LibrarySurface: Send + Sync {
    /// The awaited native dialog for `kind`. Never block on it: a Task runs
    /// on an executor thread, and `block_on` there panics. `None` means this
    /// surface has no async dialog, and the sync `pick_*` method runs.
    fn pick_dialog(&self, _kind: PickKind) -> Option<PickFuture> {
        None
    }
    /// Add the file the dialog picked.
    fn add_picked_file(&self, _file: &std::path::Path) -> Result<(), String> {
        Err("This library cannot add a file".into())
    }
    /// Point root `id` at the folder the dialog picked.
    fn pick_root_at(&self, _id: &str, _folder: &std::path::Path) -> Result<(), String> {
        Err("This library cannot choose a root folder".into())
    }
    /// Optional event-driven wake hook invoked whenever watched folders or
    /// background state changes arrive, avoiding idle timer polling.
    fn set_wake_hook(&self, _wake: Arc<dyn Fn() + Send + Sync>) -> bool {
        false
    }
    fn snapshot(&self) -> LibrarySnapshot;
    fn start_scan(&self) -> Result<(), String>;
    /// Walk every root again now, whatever is owed. A File Types change asks
    /// for it. The default is [`LibrarySurface::start_scan`].
    fn rescan(&self) -> Result<(), String> {
        self.start_scan()
    }
    /// Read the roots, the rows and the journal again, because the disk may
    /// have changed under them.
    fn reread(&self);
    fn pick_add_folder(&self) -> Result<(), String>;
    /// Add `folder` as a library root without a dialog (the setup window's
    /// ticked folders). The default refuses, so a library that cannot do it
    /// says so.
    fn add_watched_folder(&self, _folder: &std::path::Path) -> Result<(), String> {
        Err("This library cannot add a folder from setup".into())
    }
    fn pick_add_file(&self) -> Result<(), String>;
    fn remove_root(&self, id: &str) -> Result<(), String>;
    fn pick_root(&self, id: &str) -> Result<(), String>;
    fn refresh_sources(&self) -> Result<(), String>;
    fn import_folder(&self, folder: &std::path::Path, erase: bool) -> Result<(), String>;
    fn erase_shoot(&self, shoot: &str) -> Result<(), String>;
    /// Move the library index aside and build a fresh one (the index notice's
    /// Rebuild action).
    fn rebuild_index(&self) -> Result<(), String> {
        Err("This library cannot rebuild its index".into())
    }
    /// Stop the running import at its next clean boundary (WI-16 change 4).
    /// The photo in flight finishes or is undone, cataloged photos stay, and
    /// erase never runs. The error says why there is nothing to cancel.
    fn cancel_import(&self) -> Result<(), String> {
        Err("This library cannot cancel an import".into())
    }
    /// Whether this library imports a chosen set of photos into a chosen
    /// destination through [`LibrarySurface::import_photos`]. When false the
    /// Guided Import panel keeps the whole-folder Import and says why the
    /// selection is off.
    fn supports_photo_import(&self) -> bool {
        false
    }
    /// The photos `folder` offers, for the panel's checkboxes (WI-16 point
    /// 2). The default lists the folder and marks nothing as a duplicate. A
    /// library with an index sets `duplicate` from the content hash.
    fn import_candidates(&self, folder: &std::path::Path) -> Result<Vec<ImportCandidate>, String> {
        list_import_candidates(folder)
    }
    /// The platform folder chooser for the import destination. `Ok(None)`
    /// when the user cancels.
    fn pick_import_destination(&self) -> Result<Option<PathBuf>, String> {
        Err("Type the destination folder. This library has no folder chooser".into())
    }
    /// Import exactly `request.photos` (WI-16 points 2 and 3).
    fn import_photos(&self, _request: &ImportRequest) -> Result<(), String> {
        Err(import_panel::PHOTO_IMPORT_OFF.into())
    }
    /// Quarantined index files past the retention window, oldest first. The
    /// Settings panel lists them. Nothing is removed by listing.
    fn quarantined_index_files(&self) -> Vec<QuarantinedIndexFile> {
        Vec::new()
    }
    /// Remove one quarantined index file the user picked. The error says why
    /// a path was refused.
    fn remove_quarantined_index_file(&self, _path: &std::path::Path) -> Result<(), String> {
        Err("This library keeps no quarantined index files".into())
    }
    /// File > Import Picasa Library... (WI-17): the `db3` folder the user
    /// picks. `Ok(None)` when the user cancels.
    fn pick_picasa_db3(&self) -> Result<Option<PathBuf>, String> {
        Err(PICASA_IMPORT_OFF.into())
    }
    /// What an import of `db3` would write. Writes nothing.
    fn picasa_preview(
        &self,
        _db3: &std::path::Path,
    ) -> Result<crate::metadata::PicasaImportReport, String> {
        Err(PICASA_IMPORT_OFF.into())
    }
    /// Import `db3`, and return what was written.
    fn picasa_apply(
        &self,
        _db3: &std::path::Path,
    ) -> Result<crate::metadata::PicasaImportReport, String> {
        Err(PICASA_IMPORT_OFF.into())
    }
    /// Undo the last Picasa import, and say what it did.
    fn picasa_undo(&self) -> Result<String, String> {
        Err(PICASA_IMPORT_OFF.into())
    }
    /// Whether a Picasa import is there to undo.
    fn picasa_undo_available(&self) -> bool {
        false
    }
    /// Where Undo Delete keeps its journal, `state_dir()/trash-undo.journal`
    /// (WI-18). `None` keeps undo in memory for the session.
    fn trash_journal_path(&self) -> Option<PathBuf> {
        None
    }
    /// Take and clear any pending `"FOCUS"` activation request written by a
    /// second instance launch.
    fn take_focus_request(&self) -> bool {
        false
    }
}

/// Why the Picasa import is off in a library that does not offer it.
pub const PICASA_IMPORT_OFF: &str = "Picasa import needs a persisted library";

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
    /// The folder the library was opened on, for the empty library's
    /// "Show the Folder" action. `None` when there is no such folder.
    pub root: Option<PathBuf>,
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
    /// The managed display path: the governor display frames lease from and
    /// the platform profile adapter. `None` shows the version 1 sRGB bytes as
    /// rendered and reports that no display adapter is configured.
    pub display: Option<crate::display::DisplayConfig>,
    /// Where the library reads and writes each photo's star, caption,
    /// keywords and hidden state, and asks which photos a filter admits.
    pub metadata: Arc<dyn MetadataStore>,
    /// The persisted library, background scan and guided import surface.
    pub library: Option<Arc<dyn LibrarySurface>>,
    /// The application's output jobs (PDF, collage, print). `None` keeps the
    /// Print and Picture Collage entries disabled, with the reason on hover.
    pub output: Option<Arc<dyn OutputSurface>>,
    /// A photo file to open alone in the chromeless viewer, instead of the
    /// library. The viewer reads that photo's folder and writes nothing.
    ///
    /// With a `library` as well, the library opens on the photo's folder,
    /// the photo is selected and scrolled into view once the library lists
    /// it, and the viewer opens over the library; Escape returns to it. A
    /// scripted or smoke run opens no viewer, and its script starts on this
    /// photo instead of item 0.
    pub viewer: Option<PathBuf>,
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

/// Category tabs in the Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    General,
    Library,
    ScreenshotsOutput,
    Advanced,
}

impl SettingsTab {
    const ALL: [SettingsTab; 4] = [
        SettingsTab::General,
        SettingsTab::Library,
        SettingsTab::ScreenshotsOutput,
        SettingsTab::Advanced,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "General & Appearance",
            SettingsTab::Library => "Library & Import",
            SettingsTab::ScreenshotsOutput => "Screenshots & Output",
            SettingsTab::Advanced => "Advanced",
        }
    }

    fn first_row(self) -> PanelRow {
        match self {
            SettingsTab::General => PanelRow::UiStyle,
            SettingsTab::Library => PanelRow::DetectDuplicates,
            SettingsTab::ScreenshotsOutput => PanelRow::Screenshots,
            SettingsTab::Advanced => PanelRow::Backend,
        }
    }
}

/// Settings cards that offer an individual "Reset to defaults" button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsCard {
    Appearance,
    Import,
    FileTypes,
    Output,
    Performance,
}

/// Keyboard focus stops cycled by Tab / Shift+Tab in the main shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellFocus {
    Import,
    AddToAlbum,
    FlatView,
    TreeView,
    StarFilter,
    DupesFilter,
    Inspector,
    ExportCta,
    EditTab(crate::edit::EditTab),
    RailFolder(usize),
}

/// How photos within each folder are ordered in the library grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PhotoSort {
    #[default]
    CaptureDate,
    FileName,
    FileSize,
}

impl PhotoSort {
    pub(crate) const ALL: [PhotoSort; 3] = [
        PhotoSort::CaptureDate,
        PhotoSort::FileName,
        PhotoSort::FileSize,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            PhotoSort::CaptureDate => "Capture Date",
            PhotoSort::FileName => "File Name",
            PhotoSort::FileSize => "File Size",
        }
    }
}

impl std::fmt::Display for PhotoSort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// The settings panel's rows, top to bottom, which the keyboard moves through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelRow {
    UiStyle,
    Labels,
    Captions,
    Theme,
    Motion,
    DetectDuplicates,
    WatchedFolders,
    /// Options > File Types: one toggle per optional type.
    FileType(fotella_core::FileKind),
    Screenshots,
    SlideshowLoop,
    EmailSize,
    Backend,
    Budget,
    Workers,
    Setup,
    Updates,
    Diagnostics,
    Close,
}

impl PanelRow {
    pub(super) fn tab(self) -> SettingsTab {
        match self {
            PanelRow::UiStyle
            | PanelRow::Labels
            | PanelRow::Captions
            | PanelRow::Theme
            | PanelRow::Motion => SettingsTab::General,
            PanelRow::DetectDuplicates | PanelRow::WatchedFolders | PanelRow::FileType(_) => {
                SettingsTab::Library
            }
            PanelRow::Screenshots | PanelRow::SlideshowLoop | PanelRow::EmailSize => {
                SettingsTab::ScreenshotsOutput
            }
            PanelRow::Backend
            | PanelRow::Budget
            | PanelRow::Workers
            | PanelRow::Setup
            | PanelRow::Updates
            | PanelRow::Diagnostics
            | PanelRow::Close => SettingsTab::Advanced,
        }
    }

    pub(super) fn search_text(self) -> &'static str {
        match self {
            PanelRow::UiStyle => {
                "appearance style classic picasa darkroom gallery modern ui layout"
            }
            PanelRow::Labels => "show button labels toolbar text icons",
            PanelRow::Captions => "show file names under thumbnails captions",
            PanelRow::Theme => {
                "theme color palette follow system classic light dark pro grey oled black"
            }
            PanelRow::Motion => "reduce motion animations transitions slideshow",
            PanelRow::DetectDuplicates => "detect duplicates while importing library",
            PanelRow::WatchedFolders => "watched folders library roots add folder remove",
            PanelRow::FileType(kind) => kind.label(),
            PanelRow::Screenshots => "screenshots hotkey save folder capture",
            PanelRow::SlideshowLoop => "slideshow loop wrap playback",
            PanelRow::EmailSize => "e-mail email size pixels export attach",
            PanelRow::Backend => "compute backend automatic cpu gpu performance",
            PanelRow::Budget => "memory budget mib thumbnail cache resident",
            PanelRow::Workers => "decode threads workers cpu cores",
            PanelRow::Setup => "setup wizard first run theme folders",
            PanelRow::Updates => "updates auto check launch",
            PanelRow::Diagnostics => "diagnostics paths settings file hotkey display",
            PanelRow::Close => "close settings panel",
        }
    }

    pub(super) const ALL: [PanelRow; 27] = [
        PanelRow::UiStyle,
        PanelRow::Labels,
        PanelRow::Captions,
        PanelRow::Theme,
        PanelRow::Motion,
        PanelRow::DetectDuplicates,
        PanelRow::WatchedFolders,
        PanelRow::FileType(fotella_core::FileKind::Bmp),
        PanelRow::FileType(fotella_core::FileKind::Gif),
        PanelRow::FileType(fotella_core::FileKind::Png),
        PanelRow::FileType(fotella_core::FileKind::Tga),
        PanelRow::FileType(fotella_core::FileKind::Tif),
        PanelRow::FileType(fotella_core::FileKind::Webp),
        PanelRow::FileType(fotella_core::FileKind::Psd),
        PanelRow::FileType(fotella_core::FileKind::Raw),
        PanelRow::FileType(fotella_core::FileKind::Movies),
        PanelRow::FileType(fotella_core::FileKind::Quicktime),
        PanelRow::Screenshots,
        PanelRow::SlideshowLoop,
        PanelRow::EmailSize,
        PanelRow::Backend,
        PanelRow::Budget,
        PanelRow::Workers,
        PanelRow::Setup,
        PanelRow::Updates,
        PanelRow::Diagnostics,
        PanelRow::Close,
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

/// The window icon, embedded from the 256 px hicolor form. Windows and X11
/// show it; Wayland ignores a client-set icon and uses the .desktop file's
/// icon by app id; macOS ignores it and uses the app bundle's .icns. A decode
/// failure runs the window with no icon.
fn window_icon() -> Option<window::Icon> {
    const PNG: &[u8] = include_bytes!("../../../assets/icon/hicolor/256x256/apps/fotella.png");
    match window::icon::from_file_data(PNG, None) {
        Ok(icon) => Some(icon),
        Err(e) => {
            eprintln!("fotella: window icon not decoded, running without one: {e}");
            None
        }
    }
}

/// The settings panel's scrolling body.
const PANEL_SCROLL_ID: &str = "settings-panel";

/// The Command chords a focused text field keeps for its own editing: select
/// all, copy, cut, paste, undo and redo.
const FIELD_CHORDS: [&str; 6] = ["a", "c", "v", "x", "z", "y"];

/// Whether a key press a focused text field captured is still the gallery's:
/// a Command shortcut (Cmd on macOS, Ctrl elsewhere) from the command table
/// that is not one of the field's own editing chords. Plain typing stays in
/// the field.
fn field_passes_through(key: &Key, modifiers: keyboard::Modifiers) -> bool {
    if !modifiers.command() || commands::find(key, modifiers).is_none() {
        return false;
    }
    !matches!(key, Key::Named(Named::Backspace | Named::Delete))
        && !matches!(key, Key::Character(c) if FIELD_CHORDS.iter().any(|f| c.eq_ignore_ascii_case(f)))
}

/// The keyboard events the gallery hears. Every event no widget took, as
/// `keyboard::listen` gave; and of those a focused text field took, the
/// modifier changes and the Command shortcuts `field_passes_through` admits,
/// so Cmd+4 starts a show from the search field.
fn key_message(event: Event, status: event::Status, _window: window::Id) -> Option<Message> {
    let Event::Keyboard(k) = event else {
        return None;
    };
    match status {
        event::Status::Ignored => Some(Message::Key(k)),
        event::Status::Captured => match &k {
            keyboard::Event::ModifiersChanged(_) => Some(Message::Key(k)),
            keyboard::Event::KeyReleased {
                key: Key::Character(c),
                ..
            } if c.as_str() == "\\" => Some(Message::Key(k)),
            keyboard::Event::KeyPressed { key, modifiers, .. }
                if field_passes_through(key, *modifiers) =>
            {
                Some(Message::Key(k))
            }
            _ => None,
        },
    }
}

/// Whether `new` is `old` with one character inserted that, with
/// `modifiers` held, is a Command shortcut the gallery takes: the character
/// a text field typed for a shortcut press, which is not text.
fn shortcut_insertion(old: &str, new: &str, modifiers: keyboard::Modifiers) -> bool {
    if !modifiers.command() || new.chars().count() != old.chars().count() + 1 {
        return false;
    }
    let at = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let Some(c) = new.chars().nth(at) else {
        return false;
    };
    let rest_matches = old.chars().skip(at).eq(new.chars().skip(at + 1));
    rest_matches && field_passes_through(&Key::Character(c.to_string().into()), modifiers)
}

/// True when the settings file at `path` says the first-run setup is not done
/// (`setup_version` below the current one, or no file yet). The startup gate
/// for the setup window and for the silent default root.
pub fn setup_due(path: &std::path::Path) -> bool {
    fotella_core::Settings::load(path).needs_first_run_setup()
}

/// Open the gallery window. Blocks until it is closed.
pub fn run(config: Config) -> iced::Result {
    let (size, at) = opening_frame(
        &config,
        session_of(&config).as_ref(),
        &crate::surface::displays(),
    );
    let app = iced::application(
        move || {
            let (mut g, boot) = Gallery::new(config.clone());
            // Debounce disk writes by 400 ms in the live windowed app (flushed on panel close / exit).
            g.debounce_saves = true;
            // The first-run gate: a launch whose settings say setup is not
            // done opens the setup window. A scripted run never waits on it.
            let scripted =
                config.smoke || !config.edit_script.is_empty() || config.viewer.is_some();
            if !scripted && config.performance.path.as_deref().is_some_and(setup_due) {
                g.open_setup_wizard();
            }
            // Only the real app turns the screenshot service on; a gallery a
            // test builds with `Gallery::new` registers and captures nothing.
            let shots = g.enable_screenshots();
            // The launch update check, for the real app only.
            let updates = if scripted {
                Task::none()
            } else {
                g.launch_update_check()
            };
            (g, Task::batch([boot, shots, updates]))
        },
        Gallery::update,
        Gallery::view_with_index_notice,
    )
    .title(Gallery::window_title)
    .theme(Gallery::theme)
    .subscription(Gallery::subscription)
    // `window` replaces the whole Settings struct, so size and close
    // behaviour live inside it; position is set after it below.
    .window(window::Settings {
        size,
        min_size: Some(Size::new(960.0, 600.0)),
        // A close request goes through Exit, which saves the session first.
        exit_on_close_request: false,
        icon: window_icon(),
        // Wayland matches the window to its .desktop file by this id, the
        // FOTELLA_APP_ID value in packaging/bundle-identity.env.
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "com.joshuasutcliff.fotella".to_owned(),
            ..Default::default()
        },
        ..Default::default()
    });
    match at {
        Some(p) => app.position(window::Position::Specific(p)).run(),
        None => app.run(),
    }
}

/// What the Edit screen's preview of one photo produced, without a window.
#[derive(Debug, Clone)]
pub struct HeadlessPreview {
    /// The photo as the loader returned it at the lightbox edge, which the
    /// render job rendered from.
    pub base: Arc<Decoded>,
    /// The record the Performance panel shows for the preview.
    pub nodes: fotella_core::backend::BackendRecord,
    /// The Performance panel's rows for that record.
    pub rows: Vec<String>,
    /// FNV-1a of the rendered stage pixels, before the display transform.
    pub hash: u64,
    /// The edited stage pixels the render job produced, sRGB, before the
    /// display transform.
    pub rendered: Decoded,
}

/// Open photo `index` on the Edit screen without a window: build the gallery
/// from `config`, open the lightbox as a double-click does, load the photo at
/// the lightbox edge through the configured loader (the call `open` makes on
/// its loader thread), and run the lightbox's own render job once. For tests
/// that drive the real preview path from another crate. The filmstrip and
/// camera-box reads `open` also starts are not issued.
pub fn preview_headless(config: Config, index: usize) -> Result<HeadlessPreview, String> {
    let (mut g, _) = Gallery::new(config);
    if index >= g.config.entries.len() {
        return Err(format!(
            "no photo {index} in a gallery of {}",
            g.config.entries.len()
        ));
    }
    let (_, path) = g.open_lightbox(index);
    let base = Arc::new(g.config.loader.load(&path, FULL_EDGE)?);
    g.lightbox.as_mut().ok_or("the lightbox did not open")?.base = Some(base.clone());
    g.keep_stage = true;
    let (serial, job) = g.render_job().ok_or("the lightbox started no render")?;
    let mut render = job();
    if let Err(e) = &render.shown {
        return Err(e.clone());
    }
    let rendered = render
        .stage
        .take()
        .ok_or("the render kept no stage image")?;
    let _ = g.update(Message::Rendered(serial, Some(Arc::new(render))));
    let hash = g.lightbox.as_ref().ok_or("the lightbox closed")?.hash;
    let preview = HeadlessPreview {
        base,
        nodes: g.render_nodes.clone(),
        rows: g.backend_rows(),
        hash,
        rendered,
    };
    // Closing returns the stage frame's display lease.
    let _ = g.close();
    Ok(preview)
}

/// A gallery driven without a window, for integration tests in other crates:
/// every method sends the message the user's action sends, and the tasks it
/// returns are dropped (no runtime runs them). Not part of the application.
#[doc(hidden)]
pub struct Harness {
    g: Gallery,
    /// The sRGB stage image of the last `flush_render`, before the display transform.
    stage: Option<Decoded>,
    /// The Before frame of the newest render that made one.
    before_stage: Option<Decoded>,
    /// A render job started and not finished, held by `start_render`.
    in_flight: Option<RenderJob>,
    /// The source pixels that render was made from.
    proxy: Option<Arc<Decoded>>,
}

/// A render job, with the lightbox serial it is for.
type RenderJob = (u64, Box<dyn FnOnce() -> Render + Send>);

/// The test harness's desk: its Trash is a plain directory, and restore is
/// the trait's default, the platform no-replace move.
struct BinDesk {
    bin: PathBuf,
}

impl desk::Desk for BinDesk {
    fn reveal(&self, _paths: &[PathBuf]) -> Result<(), String> {
        Ok(())
    }

    fn open(&self, _paths: &[PathBuf]) -> Result<(), String> {
        Ok(())
    }

    fn email(&self, _files: &[PathBuf]) -> Result<desk::MailHandoff, String> {
        Ok(desk::MailHandoff::Composed)
    }

    fn set_wallpaper(&self, _file: &std::path::Path) -> Result<(), String> {
        Ok(())
    }

    fn can_trash(&self) -> bool {
        true
    }

    fn trash(&self, path: &std::path::Path) -> Result<PathBuf, String> {
        let name = path.file_name().ok_or("the path names no file")?;
        let at = self.bin.join(name);
        std::fs::rename(path, &at).map_err(|e| e.to_string())?;
        Ok(at)
    }
}

/// Where the enqueue running off the UI thread leaves its answer.
type EnqueueSlot = Arc<std::sync::Mutex<Option<Result<OutputJobId, String>>>>;

/// Block until an enqueue in flight has answered, then deliver the message
/// `Task::perform` would. For runs with no iced runtime.
fn settle_enqueue(g: &mut Gallery) {
    while let Some(slot) = g.output_enqueue.clone() {
        if slot.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            let _ = g.update(Message::OutputEnqueueDone);
        } else {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[doc(hidden)]
impl Harness {
    /// A gallery over `config`, as the application builds it.
    pub fn new(config: Config) -> Harness {
        Harness {
            g: Gallery::new(config).0,
            stage: None,
            before_stage: None,
            in_flight: None,
            proxy: None,
        }
    }

    /// Open photo `index` on the Edit screen, as a double-click does.
    pub fn open(&mut self, index: usize) {
        if index < self.g.config.entries.len() {
            let _ = self.g.open(index);
        }
    }

    /// Drag the Exposure slider to `stops` and release it, which is the
    /// commit path a user's drag takes.
    pub fn set_exposure(&mut self, stops: f32) {
        let _ = self.g.update(Message::Slide(OpKind::Exposure, stops));
        let _ = self.g.update(Message::Commit);
    }

    /// Drag the Highlights slider to `amount` and release it.
    pub fn set_highlights(&mut self, amount: f32) {
        let _ = self.g.update(Message::Slide(OpKind::Highlights, amount));
        let _ = self.g.update(Message::Commit);
    }

    /// Drag the Fill Light slider to `amount` and release it.
    pub fn set_fill_light(&mut self, amount: f32) {
        let _ = self.g.update(Message::Slide(OpKind::FillLight, amount));
        let _ = self.g.update(Message::Commit);
    }

    /// Drag the Shadows slider to `amount` and release it.
    pub fn set_shadows(&mut self, amount: f32) {
        let _ = self.g.update(Message::Slide(OpKind::Shadows, amount));
        let _ = self.g.update(Message::Commit);
    }

    /// Drag the Color Temperature slider to `amount` and release it.
    pub fn set_color_temperature(&mut self, amount: f32) {
        let _ = self
            .g
            .update(Message::Slide(OpKind::ColorTemperature, amount));
        let _ = self.g.update(Message::Commit);
    }

    /// Pick the tint colour, then drag the Tint slider to `amount` and release it.
    pub fn set_tint(&mut self, colour: [u8; 3], amount: f32) {
        let _ = self.g.update(Message::TintColour(colour));
        let _ = self.g.update(Message::Slide(OpKind::Tint, amount));
        let _ = self.g.update(Message::Commit);
    }

    /// Store `balance` as the neutral balance through the ordinary edit route (what
    /// the colour picker and Auto Color do once they have their gains).
    pub fn set_neutral_balance(&mut self, balance: fotella_edit::NeutralBalance) {
        let _ = self.g.edit_now(Op::NeutralBalance(balance));
    }

    /// Press the Auto Color button.
    pub fn press_auto_color(&mut self) {
        let _ = self.g.update(Message::AutoColor);
    }

    /// Drag the Straighten slider to `degrees` and release it.
    pub fn set_straighten(&mut self, degrees: f32) {
        let _ = self.g.update(Message::Slide(OpKind::Straighten, degrees));
        let _ = self.g.update(Message::Commit);
    }

    /// Apply `rect` through the crop tool's ordinary commit route.
    pub fn apply_crop(&mut self, rect: CropRect) {
        let _ = self.g.update(Message::CropTool(true));
        if let Some(lb) = self.g.lightbox.as_mut() {
            lb.crop = Some(rect);
            lb.crop_grab = None;
        }
        let _ = self.g.update(Message::CropApply);
    }

    /// The Redeye panel's Auto button, or Picture > Auto Red Eye.
    pub fn auto_red_eye(&mut self) {
        let _ = self.g.update(Message::AutoRedEye);
    }

    /// Auto Contrast through the same message the control sends.
    pub fn auto_contrast(&mut self) {
        let _ = self.g.update(Message::AutoContrast);
    }

    /// Press `key` with Command (Ctrl off macOS) held, and Shift too when
    /// `shift` is set, through the key handler the window uses.
    pub fn press_shortcut(&mut self, key: &str, shift: bool) {
        let mods = if shift {
            keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::COMMAND
        };
        let key = Key::Character(key.into());
        let _ = self.g.update(Message::Key(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: mods,
            text: None,
            repeat: false,
        }));
    }

    /// Undo one edit through the same command the Edit menu sends.
    pub fn undo_edit(&mut self) {
        let _ = self.g.update(Message::Undo);
    }

    /// Redo one edit through the same command the Edit menu sends.
    pub fn redo_edit(&mut self) {
        let _ = self.g.update(Message::Redo);
    }

    /// Move the pointer over the stage to `(x, y)`, as the stage reports it.
    pub fn hover(&mut self, x: f32, y: f32) {
        let _ = self.g.update(Message::Hover(x, y));
    }

    /// Add one retouch patch with the Retouch tool as two clicks do: mark the
    /// blemish at `target`, then click the area to copy from at `source`. Both
    /// are fractions of the displayed frame. The photo is loaded first if it
    /// is not, as the stage would have done.
    pub fn click_retouch(&mut self, target: (f32, f32), source: (f32, f32)) {
        let _ = self.flush_render();
        let _ = self.g.update(Message::RetouchTool(true));
        let _ = self.g.update(Message::Hover(target.0, target.1));
        let _ = self.g.update(Message::RetouchPlace);
        let _ = self.g.update(Message::Hover(source.0, source.1));
        let _ = self.g.update(Message::RetouchPlace);
        let _ = self.g.update(Message::RetouchTool(false));
    }

    /// Open the text tool if needed, type `text` into it and submit it.
    pub fn type_text(&mut self, text: &str) {
        if !self.g.lightbox.as_ref().is_some_and(|lb| lb.text_tool) {
            let _ = self.g.update(Message::TextTool(true));
        }
        let _ = self.g.update(Message::TextInput(text.into()));
        let _ = self.g.update(Message::TextSubmit);
    }

    /// Press I'm Feeling Lucky.
    pub fn lucky(&mut self) {
        let _ = self.g.update(Message::Lucky);
    }

    /// Choose a palette in the settings panel.
    pub fn set_theme_choice(&mut self, choice: ThemeChoice) {
        let _ = self.g.update(Message::ThemeChoice(choice));
    }

    /// Choose the reduced-motion setting in the settings panel.
    pub fn set_motion_choice(&mut self, choice: MotionChoice) {
        let _ = self.g.update(Message::MotionChoice(choice));
    }

    /// The OS reports its appearance, as the subscription and the startup
    /// query deliver it.
    pub fn os_theme(&mut self, mode: theme::OsMode) {
        let _ = self.g.update(Message::OsTheme(mode));
    }

    /// The palette choice in force.
    pub fn theme_choice(&self) -> ThemeChoice {
        self.g.prefs.theme
    }

    /// The reduced-motion choice in force.
    pub fn motion_choice(&self) -> MotionChoice {
        self.g.prefs.reduced_motion
    }

    /// Why `theme.toml` was refused at startup, empty when it was not.
    pub fn theme_note(&self) -> &str {
        &self.g.theme_note
    }

    /// The name of the toolkit theme the application would ask for.
    pub fn iced_theme_name(&self) -> String {
        self.g.theme().to_string()
    }

    /// Press Reset All.
    pub fn reset_all(&mut self) {
        let _ = self.g.update(Message::ResetAll);
    }

    /// Edit > Copy All Effects.
    pub fn copy_adjustments(&mut self) {
        let _ = self.g.update(Message::CopyAdjustments);
    }

    /// Edit > Paste All Effects.
    pub fn paste_adjustments(&mut self) {
        let _ = self.g.update(Message::PasteAdjustments);
    }

    /// Edit > Copy Text.
    pub fn copy_text(&mut self) {
        let _ = self.g.update(Message::CopyText);
    }

    /// Edit > Paste Text.
    pub fn paste_text(&mut self) {
        let _ = self.g.update(Message::PasteText);
    }

    /// Press the mouse on the stage with the Text tool open.
    pub fn text_press(&mut self) {
        let _ = self.g.update(Message::TextPress);
    }

    /// Release the mouse, or leave the stage, with the Text tool open.
    pub fn text_release(&mut self) {
        let _ = self.g.update(Message::TextRelease);
    }

    /// The move and size handles' frame fractions, when they are showing.
    pub fn text_handles(&self) -> Option<((f32, f32), (f32, f32))> {
        self.g.lightbox.as_ref().and_then(batch::handles_of)
    }

    /// Press Apply in the crop panel.
    pub fn crop_apply(&mut self) {
        let _ = self.g.update(Message::CropApply);
    }

    /// Press a crop preset in the crop panel.
    pub fn crop_preset(&mut self, preset: CropPreset) {
        let _ = self.g.update(Message::CropPresetPick(preset));
    }

    /// The straighten grid's line positions, when the grid is showing.
    pub fn straighten_grid(&self) -> Option<Vec<f32>> {
        self.g
            .lightbox
            .as_ref()
            .filter(|lb| lb.straighten)
            .map(|_| batch::grid_lines())
    }

    /// An Edit screen control's reason for being off, `None` when it is on.
    /// Panics on a name the screen does not list.
    pub fn control_reason(&self, name: &str) -> Option<&'static str> {
        let lb = self.g.lightbox.as_ref().expect("a photo is open");
        self.g
            .edit_controls(lb)
            .into_iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no control named {name}"))
            .why
    }

    /// A menu item, from any menu on the bar: whether it is offered, and its
    /// reason if not.
    pub fn menu_item(&self, label: &str) -> Option<(bool, &'static str)> {
        self.find_menu_item(label)
            .map(|(on, why)| (on.is_some(), why))
    }

    /// Whether the Batch Edit flyout offers `label`, and why not.
    pub fn batch_item(&self, label: &str) -> Option<(bool, &'static str)> {
        self.g
            .menu_entries(MenuId::BatchEdit)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(name, on, why, _) if name == label => {
                    Some((on.is_some(), why))
                }
                _ => None,
            })
    }

    /// Choose `label` in the Batch Edit flyout and run the batch to its end,
    /// one photo's job at a time as the window would.
    pub fn batch_press(&mut self, label: &str) {
        let on = self
            .g
            .menu_entries(MenuId::BatchEdit)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(name, Some(m), _, _) if name == label => Some(m),
                _ => None,
            });
        if let Some(m) = on {
            self.g.batch_edit.hold = true;
            let _ = self.g.update(m);
            self.batch_settle();
        }
    }

    /// Answer the Undo All Edits confirmation.
    pub fn batch_confirm(&mut self, yes: bool) {
        self.g.batch_edit.hold = true;
        let msg = if yes {
            BatchEditMsg::Confirm
        } else {
            BatchEditMsg::Cancel
        };
        let _ = self.g.update(Message::BatchEdit(msg));
        self.batch_settle();
    }

    /// Whether the Undo All Edits confirmation is open.
    pub fn batch_confirm_open(&self) -> bool {
        self.g.batch_edit.ask
    }

    /// Run the held batch jobs until the batch is finished.
    fn batch_settle(&mut self) {
        while let Some((serial, job)) = self.g.batch_edit.take_held() {
            let _ = self
                .g
                .update(Message::BatchEdit(BatchEditMsg::Done(serial, job())));
        }
    }

    /// Choose a File or Edit menu item, sending the message it carries.
    pub fn menu_press(&mut self, label: &str) {
        if let Some((Some(message), _)) = self.find_menu_item(label) {
            let _ = self.g.update(message);
        }
        self.slideshow_settle();
    }

    fn find_menu_item(&self, label: &str) -> Option<(Option<Message>, &'static str)> {
        [
            MenuId::File,
            MenuId::Edit,
            MenuId::View,
            MenuId::Folder,
            MenuId::Picture,
            MenuId::BatchEdit,
            MenuId::Create,
            MenuId::Tools,
        ]
        .into_iter()
        .flat_map(|menu| self.g.menu_entries(menu))
        .find_map(|entry| match entry {
            // A toggle's label leads with its check mark, or the space kept
            // for one.
            shell::MenuEntry::Item(name, on, why, _)
                if name.trim_start_matches(['\u{2713}', ' ']) == label =>
            {
                Some((on, why))
            }
            _ => None,
        })
    }

    /// Point at `(x, y)` and place the pending text there.
    pub fn place_text(&mut self, x: f32, y: f32) {
        let _ = self.g.update(Message::Hover(x, y));
        let _ = self.g.update(Message::TextPlace);
    }

    /// Open the red-eye tool and drag a region from `from` to `to`.
    pub fn drag_red_eye(&mut self, from: (f32, f32), to: (f32, f32)) {
        let _ = self.g.update(Message::RedEyeTool(true));
        let _ = self.g.update(Message::Hover(from.0, from.1));
        let _ = self.g.update(Message::RedEyePress);
        let _ = self.g.update(Message::Hover(to.0, to.1));
        let _ = self.g.update(Message::RedEyeRelease);
    }

    /// Close the text and red-eye tools.
    pub fn close_tools(&mut self) {
        let _ = self.g.update(Message::TextTool(false));
        let _ = self.g.update(Message::RedEyeTool(false));
    }

    /// Whether the Rotate commands are offered right now.
    pub fn rotate_offered(&self) -> bool {
        self.g.rotate_offered()
    }

    /// The sRGB stage pixels of the last `flush_render`, before the display transform.
    pub fn stage_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        let s = self.stage.as_ref()?;
        Some((s.width, s.height, s.rgba.clone()))
    }

    /// Press a stage tool's control: `crop`, `straighten`, `red-eye`, `text`,
    /// `retouch` or `neutral`.
    #[doc(hidden)]
    pub fn open_stage_tool(&mut self, tool: &str) {
        let message = match tool {
            "crop" => Message::CropTool(true),
            "straighten" => Message::StraightenPanel(true),
            "red-eye" => Message::RedEyeTool(true),
            "text" => Message::TextTool(true),
            "retouch" => Message::RetouchTool(true),
            "neutral" => Message::NeutralPick(true),
            other => panic!("no stage tool is named {other}"),
        };
        let _ = self.g.update(message);
    }

    /// Press a stage tool's control again, closing it.
    #[doc(hidden)]
    pub fn close_stage_tool(&mut self, tool: &str) {
        let message = match tool {
            "crop" => Message::CropTool(false),
            "straighten" => Message::StraightenPanel(false),
            "red-eye" => Message::RedEyeTool(false),
            "text" => Message::TextTool(false),
            "retouch" => Message::RetouchTool(false),
            "neutral" => Message::NeutralPick(false),
            other => panic!("no stage tool is named {other}"),
        };
        let _ = self.g.update(message);
    }

    /// Press Cmd with a character key, through the keyboard listener.
    pub fn command_key(&mut self, c: &str) {
        let key = Key::Character(c.into());
        let _ = self.g.update(Message::Key(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::COMMAND,
            text: None,
            repeat: false,
        }));
        self.slideshow_settle();
    }

    /// Wait for the show's running loads, delivering them as frames would.
    pub fn slideshow_settle(&mut self) {
        let give_up = Instant::now() + Duration::from_secs(30);
        loop {
            self.g.slideshow_pump();
            let busy = self.g.slideshow.as_ref().is_some_and(|r| r.show.loading());
            if !busy || Instant::now() > give_up {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Advance the show by `dt`, the Frame handler's path with a chosen time,
    /// after any running load has landed, so a test does not race the disk.
    pub fn slideshow_tick(&mut self, dt: Duration) {
        self.slideshow_settle();
        self.g.slideshow_tick(dt);
    }

    /// One window frame, with its real elapsed time.
    pub fn frame(&mut self) {
        let _ = self.g.update(Message::Frame);
    }

    /// Press a character key, through the keyboard listener's message.
    pub fn key_char(&mut self, c: &str) {
        let key = Key::Character(c.into());
        let _ = self.g.update(Message::Key(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: Some(c.into()),
            repeat: false,
        }));
    }

    /// Set the slideshow's Loop, as the settings panel's toggle does.
    pub fn set_slideshow_loop(&mut self, on: bool) {
        let _ = self.g.update(Message::SlideshowLoop(on));
    }

    /// The slideshow's remembered Loop choice.
    pub fn slideshow_loop(&self) -> bool {
        self.g.slideshow_prefs.loop_show
    }

    pub fn slideshow_active(&self) -> bool {
        self.g.slideshow.is_some()
    }

    /// The photo the show is on.
    pub fn slideshow_path(&self) -> Option<PathBuf> {
        let run = self.g.slideshow.as_ref()?;
        Some(self.g.config.entries[run.order[run.show.at()]].path.clone())
    }

    /// Every photo the show plays, in order.
    pub fn slideshow_paths(&self) -> Vec<PathBuf> {
        self.g.slideshow.as_ref().map_or_else(Vec::new, |run| {
            run.order
                .iter()
                .map(|&i| self.g.config.entries[i].path.clone())
                .collect()
        })
    }

    pub fn slideshow_paused(&self) -> Option<bool> {
        Some(self.g.slideshow.as_ref()?.show.paused())
    }

    pub fn slideshow_dwell(&self) -> Option<Duration> {
        Some(self.g.slideshow.as_ref()?.show.dwell())
    }

    /// How far into the dwell the show is.
    pub fn slideshow_elapsed(&self) -> Option<Duration> {
        Some(self.g.slideshow.as_ref()?.show.elapsed())
    }

    /// Whether the subscription asks for frames for the show.
    pub fn slideshow_wants_frames(&self) -> bool {
        self.g.slideshow_wants_frames()
    }

    /// What is left of the crossfade; zero when settled or with no show.
    pub fn transition_remaining(&self) -> Duration {
        self.g
            .slideshow
            .as_ref()
            .map_or(Duration::ZERO, |r| r.show.transition_remaining())
    }

    /// The incoming slide's opacity as the layer draws it.
    pub fn slide_opacity(&self) -> f32 {
        self.g.slideshow.as_ref().map_or(1.0, |r| r.show.opacity())
    }

    /// The RGBA pixels of the slide showing.
    pub fn slideshow_pixels(&self) -> Option<Vec<u8>> {
        let run = self.g.slideshow.as_ref()?;
        match &run.show.showing()?.handle {
            Handle::Rgba { pixels, .. } => Some(pixels.to_vec()),
            _ => None,
        }
    }

    /// Press a folder header's Play, in grid section `section`.
    pub fn press_header_play(&mut self, section: usize) {
        let _ = self
            .g
            .update(Message::Press(Press::HeaderAction(section, 0)));
        self.slideshow_settle();
    }

    /// A folder header's Play: whether it is live, and its hover text.
    pub fn header_play_reason(&self, section: usize) -> (bool, &'static str) {
        let header = self.g.header(section);
        let play = &header.actions[0];
        (play.live, play.why)
    }

    /// The folder names the library rail shows, top to bottom.
    pub fn rail_rows(&self) -> Vec<String> {
        self.g.rail_row_names()
    }

    /// Choose `label` on folder `folder`'s right-click menu.
    pub fn folder_menu_press(&mut self, folder: usize, label: &str) {
        let target = ContextTarget::FolderHeader(folder);
        let found = self
            .g
            .menu_entries(MenuId::Context(target))
            .into_iter()
            .find_map(|entry| match entry {
                shell::MenuEntry::Item(name, on, _, _) if name == label => on,
                _ => None,
            });
        if let Some(message) = found {
            let _ = self.g.update(Message::Pick(Box::new(message)));
        }
        self.slideshow_settle();
    }

    /// Press the Edit screen's Play.
    pub fn press_edit_play(&mut self) {
        if let Some(message) = self.g.edit_play() {
            let _ = self.g.update(message);
        }
        self.slideshow_settle();
    }

    /// Whether a labelled command is in the shortcuts window.
    pub fn shortcut_listed(&self, label: &str) -> bool {
        commands::listed().iter().any(|(_, l, _)| *l == label)
    }

    /// The Single View control: whether it is on, and its reason if not.
    pub fn single_view_offer(&self) -> (bool, &'static str) {
        match self.g.single_view_offer() {
            (Some(_), _) => (true, ""),
            (None, why) => (false, why),
        }
    }

    /// Press the Single View control.
    pub fn press_single_view(&mut self) {
        if let Some(message) = self.g.single_view_offer().0 {
            let _ = self.g.update(message);
        }
    }

    /// The grid reports its size and scroll, as it does when it lays out.
    pub fn set_visible(&mut self, width: f32, top: f32, height: f32) {
        let _ = self
            .g
            .update(Message::Visible(Visible { width, top, height }));
    }

    /// The grid's scroll offset, as last reported.
    pub fn grid_top(&self) -> f32 {
        self.g.visible.top
    }

    /// The focused photo, by entry.
    pub fn selected_entry(&self) -> Option<usize> {
        self.g.selected
    }

    /// Shift-click grid position `position`.
    pub fn select_range_to(&mut self, position: usize) {
        self.g.select_range(position);
    }

    /// Type `text` in the search field.
    pub fn search(&mut self, text: &str) {
        let _ = self.g.update(Message::Search(text.into()));
    }

    /// Wait for the Small Pictures header reads to finish, taking them in.
    pub fn small_pictures_settle(&mut self) {
        let give_up = Instant::now() + Duration::from_secs(30);
        while self.g.measuring.is_some() && Instant::now() < give_up {
            self.g.measure_pump();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The caption text the grid draws under each photo it shows on screen,
    /// in grid order, for the viewport last reported with `set_visible`.
    pub fn grid_captions(&self) -> Vec<String> {
        let v = self.g.visible;
        self.g
            .layout()
            .visible_items(v.width, v.top, v.height, 0)
            .map(|p| CellSource::caption(&self.g, p))
            .collect()
    }

    /// The caption mode in force.
    pub fn caption_mode(&self) -> CaptionMode {
        self.g.prefs.caption_mode
    }

    /// The grid's row height (cell, caption row and gap) and the caption
    /// row's share of it.
    pub fn grid_row_height(&self) -> (f32, f32) {
        let spec = self.g.layout().spec;
        (spec.row_height(), spec.caption)
    }

    /// Whether Small Pictures is on.
    pub fn small_pictures_on(&self) -> bool {
        self.g.show_small
    }

    /// The entries the grid shows, in grid order.
    pub fn shown_entries(&self) -> Vec<usize> {
        self.g.shown.clone()
    }

    /// The open timeline's rows as (label, photo count).
    pub fn timeline_rows(&self) -> Option<Vec<(String, usize)>> {
        let t = self.g.timeline.as_ref()?;
        Some(t.rows.iter().map(|b| (b.label.clone(), b.count)).collect())
    }

    /// The open timeline's keyboard row.
    pub fn timeline_cursor(&self) -> Option<usize> {
        Some(self.g.timeline.as_ref()?.cursor)
    }

    /// Click timeline row `row`.
    pub fn timeline_pick(&mut self, row: usize) {
        let _ = self.g.update(Message::TimelinePick(row));
    }

    /// Wait for the viewer's load, taking it in as a frame does.
    pub fn viewer_settle(&mut self) {
        let give_up = Instant::now() + Duration::from_secs(30);
        while let Some(v) = self.g.viewer.as_mut() {
            v.pump();
            if !v.loading() || Instant::now() > give_up {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The viewer's photo, its siblings and whether it shows: `Ok(size)` when
    /// loaded, `Err(message)` when it cannot be shown. `None` with no viewer.
    #[allow(clippy::type_complexity)]
    pub fn viewer_state(
        &self,
    ) -> Option<(PathBuf, Vec<PathBuf>, Option<Result<(u32, u32), String>>)> {
        let v = self.g.viewer.as_ref()?;
        let shown = v.image.as_ref().map(|r| match r {
            Ok(t) => Ok((t.width, t.height)),
            Err(e) => Err(e.clone()),
        });
        Some((v.files[v.at].clone(), v.files.clone(), shown))
    }

    /// Whether Escape has asked the viewer's window to close.
    pub fn viewer_closing(&self) -> bool {
        self.g.viewer.as_ref().is_some_and(|v| v.closing)
    }

    /// Press Back to Library.
    #[doc(hidden)]
    pub fn back_to_library(&mut self) {
        let _ = self.g.update(Message::Close);
    }

    /// Press a compare control.
    #[doc(hidden)]
    pub fn set_compare(&mut self, mode: CompareMode) {
        let _ = self.g.update(Message::CompareTo(mode));
    }

    /// The mode the open photo's stage is in, `None` with the lightbox closed.
    #[doc(hidden)]
    pub fn compare_mode(&self) -> Option<CompareMode> {
        self.g.lightbox.as_ref().map(|lb| lb.compare)
    }

    /// Whether the compare controls are offered now.
    #[doc(hidden)]
    pub fn compare_offered(&self) -> bool {
        self.g
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.compare_offered())
    }

    /// Press the hold control.
    #[doc(hidden)]
    pub fn hold_press(&mut self) {
        let _ = self.g.update(Message::HoldBefore(true));
    }

    /// Release the hold control.
    #[doc(hidden)]
    pub fn hold_release(&mut self) {
        let _ = self.g.update(Message::HoldBefore(false));
    }

    /// The pointer leaves the hold control with the button down: the control's
    /// `on_exit` sends this message.
    #[doc(hidden)]
    pub fn hold_leave(&mut self) {
        let _ = self.g.update(Message::HoldBefore(false));
    }

    /// The window loses focus: the subscription's `Unfocused` sends this message.
    #[doc(hidden)]
    pub fn hold_focus_lost(&mut self) {
        let _ = self.g.update(Message::HoldBefore(false));
    }

    /// The Before frame the last `flush_render` made, before the display
    /// transform.
    #[doc(hidden)]
    pub fn before_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        let s = self.before_stage.as_ref()?;
        Some((s.width, s.height, s.rgba.clone()))
    }

    /// The pixels each pane shows, left to right, before the display
    /// transform. A pane whose Before frame has not landed shows nothing.
    #[doc(hidden)]
    pub fn pane_pixels(&self) -> Vec<Option<(u32, u32, Vec<u8>)>> {
        let Some(lb) = self.g.lightbox.as_ref() else {
            return Vec::new();
        };
        lb.pane_roles()
            .into_iter()
            .map(|role| match role {
                PaneRole::Before => lb.before.as_ref().and_then(|_| self.before_pixels()),
                PaneRole::After => self.stage_pixels(),
            })
            .collect()
    }

    /// Each pane's role and the texture rectangle its image draws, from the
    /// function the view draws with, over that pane's own frame.
    #[doc(hidden)]
    pub fn pane_views(&self) -> Vec<(PaneRole, Option<compare::TextureRect>)> {
        let Some(lb) = self.g.lightbox.as_ref() else {
            return Vec::new();
        };
        let Some(layout) = self.g.stage_layout() else {
            return Vec::new();
        };
        lb.pane_roles()
            .into_iter()
            .map(|role| {
                let crop = lb
                    .pane_thumb(role)
                    .and_then(|t| compare::texture_rect(&layout, (t.width, t.height)));
                (role, crop)
            })
            .collect()
    }

    /// The photo fraction under a point of a pane's room, which is what either
    /// pane's mouse area reports: the one layout both panes are drawn by.
    #[doc(hidden)]
    pub fn pane_fraction(&self, pt: (f32, f32)) -> Option<(f32, f32)> {
        self.g.stage_layout().map(|l| l.unproject(pt))
    }

    /// The executor runs that made the newest After and Before frames. A
    /// version 1 frame has none, since the byte kernels are not the executor.
    #[doc(hidden)]
    pub fn pane_runs(&self) -> (Option<u64>, Option<u64>) {
        (self.g.render_nodes.run, self.g.render_before)
    }

    /// Start the next render as the view would and hold its job unfinished,
    /// so a test can act while it is in flight. The job's result arrives by
    /// [`Harness::land_render`], in the message a finished render sends.
    #[doc(hidden)]
    pub fn start_render(&mut self) -> bool {
        if let Some(lb) = self.g.lightbox.as_mut() {
            lb.rendering = false;
        }
        match self.g.render_job() {
            Some(job) => {
                self.in_flight = Some(job);
                true
            }
            None => false,
        }
    }

    /// Finish the job [`Harness::start_render`] holds and send its result.
    #[doc(hidden)]
    pub fn land_render(&mut self) {
        if let Some((serial, job)) = self.in_flight.take() {
            let mut render = job();
            let held = render.stage.take();
            let before = render.before.as_mut().and_then(|b| b.stage.take());
            let _ = self
                .g
                .update(Message::Rendered(serial, Some(Arc::new(render))));
            if self
                .g
                .lightbox
                .as_ref()
                .is_some_and(|lb| lb.serial == serial)
            {
                self.stage = held;
                if before.is_some() {
                    self.before_stage = before;
                }
            }
        }
    }

    /// Whether a render asked for while one was in flight is waiting.
    #[doc(hidden)]
    pub fn render_dirty(&self) -> bool {
        self.g.lightbox.as_ref().is_some_and(|lb| lb.dirty)
    }

    /// The source pixels the last `flush_render` was made from.
    pub fn stage_proxy(&self) -> Option<(u32, u32, Vec<u8>)> {
        let p = self.proxy.as_ref()?;
        Some((p.width, p.height, p.rgba.clone()))
    }

    /// The source identity of the open photo.
    pub fn source_id(&self) -> Option<u64> {
        self.g.lightbox.as_ref().map(|lb| lb.source_id)
    }

    /// Effect tile `tile`'s preview over the given pixels, as the tile render
    /// job makes it for the open photo's current record.
    #[doc(hidden)]
    pub fn effect_tile_preview(
        &self,
        tile: usize,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Option<Vec<u8>> {
        let lb = self.g.lightbox.as_ref()?;
        let op = effect_preview(tile, lb.tint, lb.filter, lb.grad_colour, lb.grain_seed)?;
        let tile = render_tile(&op, lb.tile_parity(), width, height, rgba, lb.source_id)?;
        Some(tile.rgba)
    }

    /// Press effect tile `tile` (an index into the sixteen) as a click does.
    pub fn press_effect(&mut self, tile: usize) {
        let _ = self.g.update(Message::Effect(tile));
    }

    /// Drag the `kind` slider to `v` and release it.
    pub fn set_slider(&mut self, kind: OpKind, v: f32) {
        let _ = self.g.update(Message::Slide(kind, v));
        let _ = self.g.update(Message::Commit);
    }

    /// Reset one edit through the same control message as the UI.
    pub fn reset_edit(&mut self, kind: OpKind) {
        let _ = self.g.update(Message::Reset(kind));
    }

    /// Read the record most recently saved for the open photo.
    pub fn saved_record(&self) -> Result<fotella_edit::StackRecord, String> {
        let lb = self.g.lightbox.as_ref().ok_or("the lightbox is not open")?;
        self.g
            .config
            .edits
            .load_record(&self.g.config.entries[lb.index].path)
    }

    /// Close and reopen the current photo.
    pub fn reopen(&mut self) {
        let Some(index) = self.lightbox_index() else {
            return;
        };
        let _ = self.g.close();
        let _ = self.g.open(index);
    }

    /// Load the open photo and finish its stage and thumbnail work inline.
    /// A governed display is required because float previews lease from it.
    pub fn flush_render(&mut self) -> Result<(), String> {
        if self.g.display.is_none() {
            self.g.display = Some(crate::display::DisplayRuntime::new(
                crate::display::DisplayConfig {
                    governor: fotella_core::MemoryGovernor::new(64 << 20)
                        .map_err(|e| e.to_string())?,
                    source: Arc::new(fotella_image::display::Unsupported {
                        platform: "headless test display",
                        api: "none",
                    }),
                    gpu: Err("headless test display".into()),
                },
            ));
        }
        let (index, path, loaded) = self
            .g
            .lightbox
            .as_ref()
            .map(|lb| {
                (
                    lb.index,
                    self.g.config.entries[lb.index].path.clone(),
                    lb.base.is_some(),
                )
            })
            .ok_or("the lightbox is not open")?;
        if !loaded {
            let base = Arc::new(self.g.config.loader.load(&path, FULL_EDGE)?);
            self.g.lightbox.as_mut().ok_or("the lightbox closed")?.base = Some(base);
        }
        self.g.keep_stage = true;
        // `update` returns the task that would deliver a render, and the
        // harness drops it. So a render an earlier message started can never
        // land, and its `rendering` mark would refuse every later one. `Rendered`
        // can start the follow-up a dirty preview asked for, dropped the same way.
        loop {
            self.g
                .lightbox
                .as_mut()
                .ok_or("the lightbox closed")?
                .rendering = false;
            let (serial, job) = self
                .g
                .render_job()
                .ok_or("the lightbox started no render")?;
            let mut render = job();
            if let Err(error) = &render.shown {
                let error = error.clone();
                self.g
                    .lightbox
                    .as_mut()
                    .ok_or("the lightbox closed")?
                    .rendering = false;
                return Err(error);
            }
            self.stage = render.stage.take();
            if let Some(pixels) = render.before.as_mut().and_then(|b| b.stage.take()) {
                self.before_stage = Some(pixels);
            }
            let _ = self
                .g
                .update(Message::Rendered(serial, Some(Arc::new(render))));
            let lb = self.g.lightbox.as_ref().ok_or("the lightbox closed")?;
            self.proxy = self.g.render_source(lb).and_then(|base| {
                let edge = self.g.proxy_edge(&base);
                lb.proxies
                    .iter()
                    .find(|p| p.width.max(p.height) == edge)
                    .cloned()
            });
            if !lb.rendering {
                break;
            }
        }
        self.drain_thumbnails();
        let lb = self.g.lightbox.as_ref().ok_or("the lightbox closed")?;
        if lb.index != index || lb.base.is_none() || lb.image.is_none() {
            return Err("the stage render did not complete".into());
        }
        Ok(())
    }

    /// Take the thumbnails the workers finish. A worker holding a request is
    /// not counted by `queued`, so the queue running empty is not the end:
    /// this waits for a quiet spell, bounded so a stuck worker fails no test
    /// by hanging it.
    fn drain_thumbnails(&mut self) {
        const QUIET: Duration = Duration::from_millis(100);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut last = Instant::now();
        while Instant::now() < deadline {
            let loaded: Vec<Loaded> =
                std::iter::from_fn(|| self.g.results.try_recv().ok()).collect();
            if !loaded.is_empty() {
                last = Instant::now();
                let _ = self.g.on_loaded(loaded);
            } else if self.g.pipeline.queued() == 0 && last.elapsed() >= QUIET {
                return;
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Press a named key, through the keyboard listener's message.
    pub fn key(&mut self, named: Named) {
        let key = Key::Named(named);
        let _ = self.g.update(Message::Key(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }));
    }

    /// File > Exit, or Cmd+Q: the message the menu item carries.
    pub fn menu_exit(&mut self) {
        if let Some(m) = self.g.command(commands::Cmd::Quit).1 {
            let _ = self.g.update(Message::Pick(Box::new(m)));
        }
    }

    /// The window's close button: the message the close-request
    /// subscription produces.
    pub fn window_close(&mut self) {
        let _ = self.g.update(Message::Exit);
    }

    /// Route Delete through a desk whose Trash is the directory `bin`: a
    /// trashed photo is renamed into it, and restore is the desk's own
    /// no-replace move, so the real restore seam runs without the system
    /// Trash.
    pub fn trash_into(&mut self, bin: PathBuf) {
        self.g.desk = Arc::new(BinDesk { bin });
    }

    /// Delete photo `index`, as the Delete dialog's confirm does.
    pub fn trash(&mut self, index: usize) {
        let _ = self.g.update(Message::TrashAsk(vec![index]));
        let _ = self.g.update(Message::TrashConfirm(vec![index]));
    }

    /// Edit > Undo Delete. `Ok` when the last delete's batch was consumed
    /// whole; otherwise the status line the user sees.
    pub fn undo_restore(&mut self) -> Result<(), String> {
        let before = self.g.trash_undo.len();
        let _ = self.g.update(Message::UndoTrash);
        if self.g.trash_undo.len() < before {
            Ok(())
        } else {
            Err(self.g.status.clone())
        }
    }

    /// How many deletes Undo Delete can still put back.
    pub fn undo_len(&self) -> usize {
        self.g.trash_undo.len()
    }

    /// The Retry choice.
    pub fn retry(&mut self) {
        let _ = self.g.update(Message::RetrySave);
    }

    /// The Discard choice.
    pub fn discard(&mut self) {
        let _ = self.g.update(Message::DiscardUnsaved);
    }

    /// An edit the store refused is waiting for Retry or Discard.
    pub fn is_dirty(&self) -> bool {
        self.g.unsaved_open()
    }

    /// An exit that would have called `iced::exit()` was issued.
    pub fn exit_issued(&self) -> bool {
        self.g.exit_issued
    }

    /// The photo the lightbox shows, if it is open.
    pub fn lightbox_index(&self) -> Option<usize> {
        self.g.lightbox.as_ref().map(|lb| lb.index)
    }

    /// The Exposure of the live (last saved) stack, 0 when unset; `None`
    /// with no lightbox or no editable stack.
    pub fn saved_exposure_live(&self) -> Option<f32> {
        let lb = self.g.lightbox.as_ref()?;
        let op = match &lb.stack {
            Ok(s) => s.get(OpKind::Exposure),
            Err(_) => lb
                .float()
                .and_then(|f| f.get(OpKind::Exposure))
                .or_else(|| lb.v3().and_then(|f| f.get(OpKind::Exposure))),
        };
        Some(match op {
            Some(Op::Exposure(v)) => v,
            _ => 0.0,
        })
    }

    /// The Exposure the lightbox shows now: the unsaved edit while one is
    /// held, else the live stack's.
    pub fn exposure_shown(&self) -> Option<f32> {
        let lb = self.g.lightbox.as_ref()?;
        Some(match lb.shown_get(OpKind::Exposure) {
            Some(Op::Exposure(v)) => v,
            _ => 0.0,
        })
    }

    /// The open photo's saved record is render version 2 and the lightbox
    /// holds it as editable.
    pub fn record_is_v2_editable(&self) -> bool {
        self.g
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.stack.is_err() && lb.float().is_some() && lb.editable())
    }

    /// Drag the Straighten slider to `degrees` and hold it, unreleased.
    pub fn drag_straighten(&mut self, degrees: f32) {
        let _ = self.g.update(Message::Slide(OpKind::Straighten, degrees));
    }

    /// Open the crop tool, as its tile does.
    pub fn open_crop_tool(&mut self) {
        let _ = self.g.update(Message::CropTool(true));
    }

    /// The crop tool's working rectangle, while it is open.
    pub fn crop_rect(&self) -> Option<CropRect> {
        self.g.lightbox.as_ref().and_then(|lb| lb.crop)
    }

    /// The library's status line, which grid undo and redo write.
    pub fn library_status(&self) -> String {
        self.g.status.clone()
    }

    /// The path of entry `i`.
    pub fn entry_path(&self, i: usize) -> PathBuf {
        self.g.config.entries[i].path.clone()
    }

    /// The Move to New Folder dialog, while open: its refusal text, if any,
    /// and the folder it would create.
    pub fn new_folder_dialog(&self) -> Option<(Option<String>, PathBuf)> {
        self.g.new_folder_state()
    }

    /// Type `name` in the Move to New Folder dialog.
    pub fn new_folder_type(&mut self, name: &str) {
        let _ = self
            .g
            .update(Message::NewFolder(new_folder::NewFolderMsg::Name(
                name.into(),
            )));
    }

    /// Press the dialog's Move button.
    pub fn new_folder_commit(&mut self) {
        let _ = self
            .g
            .update(Message::NewFolder(new_folder::NewFolderMsg::Commit));
    }

    /// Select the photo at grid position `position`, as a click does.
    pub fn select(&mut self, position: usize) {
        let _ = self.g.update(Message::Press(Press::Select(position)));
    }

    /// Keep the selection in the photo tray, as the Hold action does.
    pub fn hold_selection(&mut self) {
        self.g.hold();
    }

    /// Open the collage workspace on the tray, set the output path and press
    /// Export, through the workspace's own messages.
    pub fn collage_export_to(&mut self, path: &std::path::Path) {
        let open = self.g.collage_offer().0.expect("the tray has photos");
        let _ = self.g.update(Message::Pick(Box::new(open)));
        let _ = self.g.update(Message::CollageField(CollageField::Path(
            path.display().to_string(),
        )));
        let _ = self.g.update(Message::CollageExport);
        self.settle_enqueue();
    }

    /// Open the print modal on the selection, set the path and press Save as
    /// PDF, through the modal's own messages. Discovery's answer is not awaited.
    pub fn print_save_pdf_to(&mut self, path: &std::path::Path) {
        let _ = self.g.update(Message::PrintOpen);
        let _ = self.g.update(Message::PrintField(PrintField::SavePath(
            path.display().to_string(),
        )));
        let _ = self.g.update(Message::PrintSavePdf);
        self.settle_enqueue();
    }

    /// Open the print modal on the selection and deliver one discovery answer
    /// from the output surface, as the modal's task does. What the modal's two
    /// actions then say.
    pub fn print_discovered(&mut self) -> Option<crate::print_view::PrintActions> {
        let _ = self.g.update(Message::PrintOpen);
        let serial = self.g.print.as_ref()?.serial;
        let answer = self.g.config.output.clone()?.discover();
        let _ = self.g.update(Message::PrintDiscovered(serial, answer));
        self.g.print.as_ref().map(PrintDialog::actions)
    }

    /// Press the modal's Print button, and wait for any enqueue it started.
    pub fn print_send(&mut self) {
        let _ = self.g.update(Message::PrintSend);
        self.settle_enqueue();
    }

    /// What the open print modal shows as its notice.
    pub fn print_notice(&self) -> Option<String> {
        self.g.print.as_ref().map(|d| d.notice.clone())
    }

    /// Press Check again on a job row. The check runs off the UI thread.
    pub fn output_check(&mut self, id: OutputJobId) {
        let _ = self.g.update(Message::OutputCheck(id));
    }

    /// Deliver the answer of a check, as the row's task does.
    pub fn output_checked(&mut self, id: OutputJobId, answer: Result<(), String>) {
        let _ = self.g.update(Message::OutputChecked(id, answer));
    }

    /// Press Print again... on a job row. It only opens the retry dialog.
    pub fn output_retry_ask(&mut self, id: OutputJobId) {
        let _ = self.g.update(Message::OutputRetryAsk(id));
    }

    /// Press Cancel in the retry dialog.
    pub fn output_retry_cancel(&mut self) {
        let _ = self.g.update(Message::OutputRetryCancel);
    }

    /// Press Print again in the retry dialog.
    pub fn output_retry_confirm(&mut self, id: OutputJobId) {
        let _ = self.g.update(Message::OutputRetryConfirm(id));
    }

    /// The jobs panel's notice.
    pub fn output_notice(&self) -> String {
        self.g.output_notice.clone()
    }

    /// Wait for the enqueue running off the UI thread and deliver its answer.
    pub fn settle_enqueue(&mut self) {
        settle_enqueue(&mut self.g);
    }

    /// Run one scripted step, as `--edit-script` does.
    pub fn script_step(&mut self, step: crate::edit::EditStep) {
        self.g
            .script
            .get_or_insert_with(VecDeque::new)
            .push_back(step);
        let _ = self.g.script_idle();
    }

    /// What the output panel shows after a fresh poll.
    pub fn output_jobs(&mut self) -> Vec<crate::print_view::OutputJobView> {
        let _ = self.g.poll_output();
        self.g.output_jobs.clone()
    }

    /// Rotate one quarter turn, through the toolbar's message.
    pub fn rotate(&mut self, dir: RotateDir) {
        let _ = self.g.update(Message::Rotate(dir));
    }

    /// Press every Edit screen tool in turn and name those that opened. Each
    /// press sends the message the tool's control sends.
    pub fn tools_that_open(&mut self) -> Vec<&'static str> {
        type Opened = fn(&Lightbox) -> bool;
        let tools: [(&'static str, Message, Opened); 6] = [
            ("crop", Message::CropTool(true), |lb| lb.crop.is_some()),
            ("straighten", Message::StraightenPanel(true), |lb| {
                lb.straighten
            }),
            ("red-eye", Message::RedEyeTool(true), |lb| lb.red_eye),
            ("text", Message::TextTool(true), |lb| lb.text_tool),
            ("retouch", Message::RetouchTool(true), |lb| lb.retouch_tool),
            ("neutral", Message::NeutralPick(true), |lb| lb.picking),
        ];
        let mut opened = Vec::new();
        for (name, message, is_open) in tools {
            let _ = self.g.update(message);
            if self.g.lightbox.as_ref().is_some_and(is_open) {
                opened.push(name);
            }
        }
        opened
    }

    /// The hash of the pixels on the stage after `flush_render`, for comparing
    /// two photos' renders.
    pub fn stage_hash(&self) -> Option<u64> {
        self.g
            .lightbox
            .as_ref()
            .filter(|lb| lb.image.as_ref().is_some_and(Result::is_ok))
            .map(|lb| lb.hash)
    }

    /// Whether the Edit menu offers (undo, redo) now.
    pub fn history_offered(&self) -> (bool, bool) {
        let (undo, redo) = self.g.history_state();
        (undo.is_ok(), redo.is_ok())
    }

    /// The open photo's saved record is render version 3 and is editable.
    pub fn record_is_v3_editable(&self) -> bool {
        self.g
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.v3().is_some() && lb.editable())
    }

    /// `flush_render` has loaded the source image into the lightbox.
    pub fn base_is_populated(&self) -> bool {
        self.g.lightbox.as_ref().is_some_and(|lb| lb.base.is_some())
    }

    /// A completed render has reached the lightbox stage.
    pub fn stage_rendered(&self) -> bool {
        self.g
            .lightbox
            .as_ref()
            .and_then(|lb| lb.image.as_ref())
            .is_some_and(Result::is_ok)
    }

    /// The names of the Edit screen's controls, as the screen draws them.
    pub fn edit_control_names(&self) -> Vec<&'static str> {
        self.g
            .lightbox
            .as_ref()
            .map(|lb| self.g.edit_controls(lb).iter().map(|c| c.name).collect())
            .unwrap_or_default()
    }

    /// Set the window's size through the message the window's resize event
    /// sends, so the stage's room is the same in every test.
    pub fn set_window(&mut self, width: f32, height: f32) {
        let _ = self.g.update(Message::Resized(Size::new(width, height)));
    }

    /// Set the window's scale factor through the message the window's
    /// scale-factor event sends.
    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        let _ = self.g.update(Message::ScaleFactor(scale_factor));
    }

    /// The room the stage gives the photo, logical width and height.
    pub fn stage_room(&self) -> (f32, f32) {
        self.g.stage_room()
    }

    /// The viewport of the open photo.
    pub fn viewport(&self) -> Option<Viewport> {
        self.g.lightbox.as_ref().map(|lb| lb.viewport)
    }

    /// The size the stage shows the frame at, in logical points, and where the
    /// frame's top left lies in the room, once a frame is on the stage.
    pub fn stage_layout(&self) -> Option<((f32, f32), (f32, f32))> {
        self.g.stage_layout().map(|l| (l.shown, l.origin))
    }

    /// Press a scale mode control: Fit, Fill or 1:1.
    pub fn set_mode(&mut self, mode: ScaleMode) {
        let _ = self.g.update(Message::ViewMode(mode));
    }

    /// Move the zoom slider to the relative scale `relative`.
    pub fn set_relative(&mut self, relative: f32) {
        let _ = self.g.update(Message::ViewRelative(relative));
    }

    /// The pointer moves to the box point `p` over the stage with no pointer
    /// tool armed, as the stage's mouse area reports it: measured from the
    /// top left of the box that wraps the visible frame.
    pub fn view_move_to(&mut self, p: (f32, f32)) {
        if let Some(layout) = self.g.stage_layout() {
            let r = layout.room_point(p);
            let _ = self.g.update(Message::ViewDrag(r.0, r.1));
        }
    }

    /// Press the mouse over the stage with no pointer tool armed.
    pub fn view_press(&mut self) {
        let _ = self.g.update(Message::ViewGrab(true));
    }

    /// Release the mouse over the stage with no pointer tool armed.
    pub fn view_release(&mut self) {
        let _ = self.g.update(Message::ViewGrab(false));
    }

    /// The box that wraps the visible frame in the room: its top left and
    /// size, the origin the stage's box points are measured from.
    pub fn stage_box(&self) -> Option<((f32, f32), (f32, f32))> {
        self.g.stage_layout().map(|l| l.visible())
    }

    /// Drag the photo by `(dx, dy)` logical points from the middle of the
    /// box: pointer over, press, move, release.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        let Some((_, size)) = self.stage_box() else {
            return;
        };
        let from = (size.0 / 2.0, size.1 / 2.0);
        self.view_move_to(from);
        self.view_press();
        self.view_move_to((from.0 + dx, from.1 + dy));
        self.view_release();
    }

    /// Turn the wheel `lines` over the box point `at`: the pointer moves
    /// there (the `ViewDrag` the stage's mouse area sends) and the wheel
    /// message follows.
    pub fn wheel_at(&mut self, at: (f32, f32), lines: f32) {
        self.view_move_to(at);
        let _ = self.g.update(Message::ViewWheel(lines));
    }

    /// Read the open photo's header facts inline, as the Edit screen's
    /// background read does when a photo opens.
    pub fn read_facts(&mut self) {
        let Some(index) = self.g.lightbox.as_ref().map(|lb| lb.index) else {
            return;
        };
        let path = self.g.config.entries[index].path.clone();
        let meta = std::fs::metadata(&path).ok();
        let facts = Facts {
            info: self.g.config.loader.info(&path),
            bytes: meta.as_ref().map(std::fs::Metadata::len),
            modified: meta.and_then(|m| m.modified().ok()),
        };
        let _ = self.g.update(Message::Facts(index, Arc::new(facts)));
    }

    /// Finish the source-size load a zoom asked for, inline, through the
    /// loader the lightbox uses. The harness drops the task a viewport message
    /// returns, so the load it started is left marked in flight: this runs it
    /// and delivers the answer. `true` when a load ran.
    pub fn load_detail(&mut self) -> bool {
        let Some((serial, index, edge)) = self.g.lightbox.as_ref().and_then(|lb| {
            (lb.detail == Detail::Loading).then(|| (lb.serial, lb.index, self.g.source_long(lb)))
        }) else {
            return false;
        };
        let path = self.g.config.entries[index].path.clone();
        let loaded = self.g.config.loader.load(&path, edge);
        let _ = self.g.update(Message::Detail(serial, Arc::new(loaded)));
        true
    }

    /// The long edge of the decoded photo the lightbox renders from: the
    /// source-size pixels while the zoom holds them, else the fit base.
    pub fn base_long_edge(&self) -> Option<u32> {
        let lb = self.g.lightbox.as_ref()?;
        let source = self.g.render_source(lb)?;
        Some(source.width.max(source.height))
    }

    /// The long edge of the photo's source pixels, as far as the Edit screen
    /// knows it: the header's size once read, else what the base holds.
    pub fn source_long_edge(&self) -> Option<u32> {
        let lb = self.g.lightbox.as_ref()?;
        Some(self.g.source_long(lb))
    }

    /// The long edge of the settled proxy the last render used.
    pub fn settled_edge(&self) -> Option<u32> {
        self.g
            .lightbox
            .as_ref()
            .filter(|lb| lb.image.is_some())
            .map(|lb| lb.image_edges.1)
    }

    /// Drag a crop from the box point `from` to `to` and apply it. The tool
    /// opens first if it is not open; the pointer is read through the same
    /// function the stage's mouse areas use, so a zoomed or panned view
    /// stores what the pointer is over. A press near a corner of the working
    /// rectangle moves that corner; the stage must show the frame the tool
    /// draws over (`flush_render` after opening it).
    pub fn drag_crop_at_stage(&mut self, from: (f32, f32), to: (f32, f32)) {
        if self.g.lightbox.as_ref().is_some_and(|lb| lb.crop.is_none()) {
            let _ = self.g.update(Message::CropTool(true));
        }
        self.hover_at_stage(from);
        let _ = self.g.update(Message::CropPress);
        self.hover_at_stage(to);
        let _ = self.g.update(Message::CropRelease);
        let _ = self.g.update(Message::CropApply);
    }

    /// Point at the box point `at` and place the pending text there, through
    /// the same hover function the stage uses.
    pub fn place_text_at_stage(&mut self, at: (f32, f32)) {
        self.hover_at_stage(at);
        self.click_text();
    }

    /// Click the stage with the text tool armed, wherever the pointer last
    /// was: the `TextPlace` the stage sends on a press.
    pub fn click_text(&mut self) {
        let _ = self.g.update(Message::TextPlace);
    }

    /// Open the red-eye tool and drag a region between two box points, the
    /// messages the stage sends: hover, press, hover, release.
    pub fn drag_red_eye_at_stage(&mut self, from: (f32, f32), to: (f32, f32)) {
        if !self.g.lightbox.as_ref().is_some_and(|lb| lb.red_eye) {
            let _ = self.g.update(Message::RedEyeTool(true));
        }
        self.hover_at_stage(from);
        let _ = self.g.update(Message::RedEyePress);
        self.hover_at_stage(to);
        let _ = self.g.update(Message::RedEyeRelease);
    }

    /// Arm the neutral picker and click the box point `at`, the messages the
    /// stage sends. The colour the picker sampled, if it ran.
    pub fn pick_neutral_at_stage(&mut self, at: (f32, f32)) -> Option<[u8; 3]> {
        let _ = self.g.update(Message::NeutralPick(true));
        self.hover_at_stage(at);
        let _ = self.g.update(Message::StageClick);
        self.g.lightbox.as_ref().and_then(|lb| lb.sampled)
    }

    /// Point at the box point `at` and report the frame fraction the pointer
    /// is over, as the stage's hover stored it.
    pub fn hover_fraction_at_stage(&mut self, at: (f32, f32)) -> Option<(f32, f32)> {
        self.hover_at_stage(at);
        self.g.lightbox.as_ref().and_then(|lb| lb.hover)
    }

    /// The hover the stage would send for the box point `at`.
    fn hover_at_stage(&mut self, at: (f32, f32)) {
        if let Some(layout) = self.g.stage_layout() {
            let _ = self
                .g
                .update(edit_screen::stage_hover(&layout, layout.room_point(at)));
        }
    }

    /// A render is in flight: a message started one, and `flush_render` has
    /// not delivered it.
    pub fn render_in_flight(&self) -> bool {
        self.g.lightbox.as_ref().is_some_and(|lb| lb.rendering)
    }

    /// The long edge a render started now would use for the stage.
    pub fn requested_edge(&self) -> Option<u32> {
        let lb = self.g.lightbox.as_ref()?;
        let source = self.g.render_source(lb)?;
        Some(self.g.proxy_edge(&source))
    }

    /// Whether the source-size pixels are held now.
    pub fn detail_held(&self) -> bool {
        self.g
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.detail_px.is_some())
    }

    /// The lightbox's status line.
    pub fn status(&self) -> String {
        self.g
            .lightbox
            .as_ref()
            .map(|lb| lb.status.clone())
            .unwrap_or_default()
    }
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

/// The menu bar's menus, left to right, as the legacy app 3.9 has them.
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
    /// The Picture menu's Batch Edit flyout.
    BatchEdit,
    /// A right-click menu, placed at the pointer, for what was clicked.
    Context(ContextTarget),
}

/// What a right-click menu is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextTarget {
    /// A thumbnail in the grid, by entry index.
    Thumb(usize),
    /// A folder's header band in the grid, by folder index.
    FolderHeader(usize),
    /// A folder's row in the left rail, by folder index.
    RailRow(usize),
}

impl MenuId {
    const ALL: [MenuId; 10] = [
        MenuId::File,
        MenuId::Edit,
        MenuId::View,
        MenuId::Folder,
        MenuId::Picture,
        MenuId::Create,
        MenuId::Tools,
        MenuId::Help,
        MenuId::Settings,
        MenuId::BatchEdit,
    ];

    /// The script's name for the menu.
    fn key(self) -> &'static str {
        match self {
            MenuId::File => "file",
            MenuId::Edit => "edit",
            MenuId::View => "view",
            MenuId::Folder => "folder",
            MenuId::Picture => "picture",
            MenuId::Create => "create",
            MenuId::Tools => "tools",
            MenuId::Help => "help",
            MenuId::Settings => "settings",
            MenuId::BatchEdit => "batch edit",
            MenuId::Context(_) => "context",
        }
    }

    /// A menu-bar title's menu: the pointer and Left and Right move between
    /// these, never to or from the gear's menu or a right-click menu.
    fn on_bar(self) -> bool {
        !matches!(
            self,
            MenuId::Settings | MenuId::BatchEdit | MenuId::Context(_)
        )
    }
}

/// What an export over several photos was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Batch {
    /// File > Export Album: every photo.
    Album,
    /// The bottom bar's Export: the photos in the tray.
    Tray,
}

/// An edit stack of either render version: the candidate a save is tried
/// with before it replaces the live stack.
#[derive(Debug, Clone)]
enum Candidate {
    V1(EditStack),
    V2(fotella_edit::FloatStack),
    V3(FinalCropStack),
}

impl Candidate {
    fn get(&self, kind: OpKind) -> Option<Op> {
        match self {
            Candidate::V1(s) => s.get(kind),
            Candidate::V2(s) => s.get(kind),
            Candidate::V3(s) => s.get(kind),
        }
    }

    fn set(&mut self, op: Op) -> Result<(), String> {
        match self {
            Candidate::V1(s) => s.set(op).map(|_| ()),
            Candidate::V2(s) => s.set(op).map(|_| ()),
            Candidate::V3(s) => s.set(op).map(|_| ()),
        }
        .map_err(|e| e.to_string())
    }

    /// Undo the latest edit, reporting all operation kinds in canonical order.
    fn undo(&mut self) -> Result<Option<Vec<OpKind>>, String> {
        match self {
            Candidate::V1(s) => s.undo().map(|a| a.map(|a| a.kinds())),
            Candidate::V2(s) => s.undo().map(|a| a.map(|a| a.kinds())),
            Candidate::V3(s) => s.undo().map(|a| a.map(|a| a.kinds())),
        }
        .map_err(|e| e.to_string())
    }

    fn redo(&mut self) -> Result<Option<Vec<OpKind>>, String> {
        match self {
            Candidate::V1(s) => s.redo().map(|a| a.map(|a| a.kinds())),
            Candidate::V2(s) => s.redo().map(|a| a.map(|a| a.kinds())),
            Candidate::V3(s) => s.redo().map(|a| a.map(|a| a.kinds())),
        }
        .map_err(|e| e.to_string())
    }

    /// Write the candidate through the store: a version 1 stack with `save`,
    /// a version 2 record with `save_record`.
    fn save(&self, edits: &dyn EditStore, photo: &std::path::Path) -> Result<(), String> {
        match self {
            Candidate::V1(s) => edits.save(photo, s),
            Candidate::V2(s) => edits.save_record(photo, &fotella_edit::StackRecord::V2(s.clone())),
            Candidate::V3(s) => edits.save_record(photo, &fotella_edit::StackRecord::V3(s.clone())),
        }
    }

    /// The operations in canonical order, for either render version.
    fn ops(&self) -> Vec<Op> {
        match self {
            Candidate::V1(s) => s.ops(),
            Candidate::V2(s) => s.ops(),
            Candidate::V3(s) => s.ops(),
        }
    }

    /// Set the ops as one undo step. False when no member changed anything,
    /// in which case the candidate is as it was and there is nothing to save.
    fn set_group<I: IntoIterator<Item = Op>>(&mut self, ops: I) -> Result<bool, String> {
        match self {
            Candidate::V1(s) => s.set_group(ops).map(|e| e.is_some()),
            Candidate::V2(s) => s.set_group(ops).map(|e| e.is_some()),
            Candidate::V3(s) => s.set_group(ops).map(|e| e.is_some()),
        }
        .map_err(|e| e.to_string())
    }
}

/// An edit the store refused to save. The live stack is still the last saved
/// one; this holds the change that would replace it. While it exists the
/// lightbox stays on its photo and takes no further edit: the user resolves
/// it with Retry (save the same candidate again) or Discard (drop it).
#[derive(Debug, Clone)]
struct Unsaved {
    candidate: Candidate,
    path: PathBuf,
    error: String,
}

/// The status line for a photo whose saved record is render version 2: the
/// sliders, undo and redo edit it; every other tool (the rotate buttons, crop,
/// straighten panel tools, neutral picker, red-eye, text, retouch, effect
/// tiles, tint and filter swatches and the shape controls) is off for it.
const V2_EDITING_NOTE: &str =
    "Version 2 record: sliders, undo and redo edit it; other tools are off";
/// The status line for an editable version 3 record.
const V3_EDITING_NOTE: &str = "Version 3 record: sliders, crop, Straighten, Text and Red-eye edit it; rotate, neutral, auto fixes, Retouch and effect shapes are off";

/// The status line when an edit or a way out is refused for an unsaved edit.
const UNSAVED_REFUSES: &str = "The last edit is not saved. Retry or Discard it first";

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
    /// The edges of the render `image` came from: the edge it was made at
    /// and the settled edge, so the stage shows a drag frame at the settled
    /// frame's size. `(0, 0)` until a render lands.
    image_edges: (u32, u32),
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
    /// The stored record when it is render version 2. Its preview runs
    /// through the instrumented executor, not the byte renderer. It is the
    /// live editable record: the sliders, undo and redo change it and save
    /// it through `save_record`; `stack` stays an error for it, so every
    /// version 1 only tool stays off.
    v2: Option<fotella_edit::StackRecord>,
    /// An edit the store refused to save; see [`Unsaved`].
    unsaved: Option<Unsaved>,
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
    /// The Filtered B&W effect's filter colour.
    filter: [u8; 3],
    /// The Focal B&W effect's shape: size, sharpness and centre; its amount is
    /// the slider's.
    focal: FocalBw,
    /// The Soft Focus effect's shape, as Focal B&W's; its amount is the slider's.
    soft: SoftFocus,
    /// The Glow effect's radius; its intensity is the slider's.
    glow: Glow,
    /// The Graduated Tint effect's colour, its own so no other op recolours.
    grad_colour: [u8; 3],
    /// The Graduated Tint effect's shade, feather and split; its amount is the
    /// slider's and its colour is `grad_colour`.
    grad: GraduatedTint,
    /// The effect tile whose controls show under the tiles.
    effect: Option<usize>,
    /// The Effects tab showing, an index into [`EFFECT_TABS`].
    effect_tab: usize,
    /// The neutral colour picker is armed: the next click on the photo sets
    /// the neutral point.
    picking: bool,
    /// The red-eye tool is armed: dragging on the photo adds a region.
    red_eye: bool,
    /// Where the red-eye drag began, as fractions of the shown photo.
    red_press: Option<(f32, f32)>,
    /// The crop tool is open: the rectangle being shaped, which only Apply
    /// stores. While it is open the stage shows the photo with its rotation
    /// alone (no crop, no straighten), so pointer fractions are crop space.
    crop: Option<CropRect>,
    /// The crop drag in progress, from a press to the release.
    crop_grab: Option<CropGrab>,
    /// The Straighten panel is open.
    straighten: bool,
    /// The Text tool is open: a click on the photo places the box.
    text_tool: bool,
    /// The text handle being dragged, from a press to the release.
    text_grab: Option<batch::TextGrab>,
    /// The Retouch tool is open: the first click on the photo marks the
    /// blemish, the second the clean area to copy from.
    retouch_tool: bool,
    /// The blemish already clicked, as fractions of the original frame.
    retouch_target: Option<[f32; 2]>,
    /// The heal the pointer would make, shown until the second click. Never
    /// stored, and kept out of `drag` so nothing commits it.
    retouch_preview: Option<RetouchStack>,
    /// The next patch's radius, feather and opacity.
    retouch_radius: f32,
    retouch_feather: f32,
    retouch_opacity: f32,
    /// The pointer over the photo, as fractions of its shown size.
    hover: Option<(f32, f32)>,
    /// Where the stage looks at the frame: scale mode, zoom and pan.
    viewport: Viewport,
    /// A pan drag in progress: the frame fraction held under the pointer.
    view_grab: Option<(f32, f32)>,
    /// What the stage compares. It survives navigation and ends with the lightbox.
    compare: CompareMode,
    /// The hold control is pressed, so the stage shows Before.
    hold: bool,
    /// The newest Before frame, with what it was derived from.
    before: Option<compare::BeforeFrame>,
    /// The source-size load for a zoomed view: asked for and not back yet, or
    /// answered (Ok or refused) so it is not asked for again until the view
    /// returns to the fit.
    detail: Detail,
    /// The source-size pixels while the viewport wants them, else `None`.
    detail_px: Option<DetailPixels>,
    /// The colour the neutral picker last sampled.
    sampled: Option<[u8; 3]>,
    /// An edit was saved while this photo was open, so its grid thumbnail is
    /// stale. Closing without one leaves the thumbnail alone.
    edited: bool,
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

impl Lightbox {
    /// The live version 2 record, when the photo has one.
    fn float(&self) -> Option<&fotella_edit::FloatStack> {
        match &self.v2 {
            Some(fotella_edit::StackRecord::V2(f)) => Some(f),
            _ => None,
        }
    }

    /// The live version 3 record, when the final-crop stack is held.
    fn v3(&self) -> Option<&FinalCropStack> {
        match &self.v2 {
            Some(fotella_edit::StackRecord::V3(f)) => Some(f),
            _ => None,
        }
    }

    fn history_refusal(&self) -> Option<&str> {
        match &self.v2 {
            Some(fotella_edit::StackRecord::V2(f)) => f.history_refusal(),
            Some(fotella_edit::StackRecord::V3(f)) => f.history_refusal(),
            _ => self
                .stack
                .as_ref()
                .ok()
                .and_then(EditStack::history_refusal),
        }
    }

    /// Whether scalar controls can edit this photo.
    fn editable(&self) -> bool {
        self.history_refusal().is_none()
            && (self.stack.is_ok() || self.float().is_some() || self.v3().is_some())
    }

    /// Whether the tools of section 8's on list may edit this photo: a version
    /// 1 stack or a version 3 record, with a readable history. Version 2 keeps
    /// its sliders only, so it is not here.
    fn final_frame_editable(&self) -> bool {
        self.history_refusal().is_none() && (self.stack.is_ok() || self.v3().is_some())
    }

    /// Whether a click on an effect tile lands in a parity record (version 4
    /// or 5), so the tile previews with the parity kernels.
    fn tile_parity(&self) -> bool {
        matches!(
            self.render_version(),
            fotella_edit::RenderVersion::V4
                | fotella_edit::RenderVersion::V5
                | fotella_edit::RenderVersion::V6
        )
    }

    /// The render version of the record the controls edit: version 1 while
    /// the live stack is a version 1 stack, else the held record's.
    fn render_version(&self) -> fotella_edit::RenderVersion {
        match (&self.stack, &self.v2) {
            (Ok(stack), _) if stack.parity() => fotella_edit::RenderVersion::V4,
            (Ok(_), _) | (Err(_), None) => fotella_edit::RenderVersion::V1,
            (Err(_), Some(record)) => record.render_version(),
        }
    }

    /// WI-14a: whether the control for `kind` may edit this photo. The engine
    /// answers per op for the active record (`fotella_edit::op_capable`), so a
    /// control is on exactly when the record can hold its value. The tools of
    /// section 8's on list stay off on version 2, which keeps its sliders.
    fn op_editable(&self, kind: OpKind) -> bool {
        self.final_frame_editable() && fotella_edit::op_capable(self.render_version(), kind)
    }

    /// The ops the control-learning functions and the analysis tools read: the
    /// version 1 stack, else the version 3 record's ops as a stack.
    fn control_stack(&self) -> Option<EditStack> {
        match &self.stack {
            Ok(s) => Some(s.clone()),
            Err(_) => self.v3_controls(),
        }
    }

    /// The shown version 3 record's ops, as a stack only the control-learning
    /// functions read. A version 3 record can hold no Retouch, so this builds.
    fn v3_controls(&self) -> Option<EditStack> {
        let f = match self.unsaved.as_ref().map(|u| &u.candidate) {
            Some(Candidate::V3(f)) => f,
            _ => self.v3()?,
        };
        // Version 5 keeps its parity flag: the geometry readers need it.
        let parity = matches!(
            f.render_version(),
            fotella_edit::RenderVersion::V5 | fotella_edit::RenderVersion::V6
        );
        EditStack::from_ops(f.ops())
            .ok()
            .map(|s| s.with_parity(parity))
    }

    /// The live stack as a candidate to change, version 1 first.
    fn live_candidate(&self) -> Option<Candidate> {
        if self.history_refusal().is_some() {
            return None;
        }
        match (&self.stack, self.float(), self.v3()) {
            (Ok(s), _, _) => Some(Candidate::V1(s.clone())),
            (Err(_), Some(f), _) => Some(Candidate::V2(f.clone())),
            (Err(_), _, Some(f)) => Some(Candidate::V3(f.clone())),
            _ => None,
        }
    }

    /// The version 1 stack the edit controls show: the unsaved candidate
    /// while there is one, else the live stack.
    fn shown_stack(&self) -> Option<&EditStack> {
        match self.unsaved.as_ref().map(|u| &u.candidate) {
            Some(Candidate::V1(s)) => Some(s),
            _ => self.stack.as_ref().ok(),
        }
    }

    /// The op of `kind` the controls show, for either render version.
    fn shown_get(&self, kind: OpKind) -> Option<Op> {
        match self.unsaved.as_ref().map(|u| &u.candidate) {
            Some(c) => c.get(kind),
            None => match &self.stack {
                Ok(s) => s.get(kind),
                Err(_) => self
                    .float()
                    .and_then(|f| f.get(kind))
                    .or_else(|| self.v3().and_then(|f| f.get(kind))),
            },
        }
    }

    /// Replace the live stack with a candidate that was saved.
    fn adopt(&mut self, candidate: Candidate) {
        match candidate {
            Candidate::V1(s) => self.stack = Ok(s),
            Candidate::V2(f) => self.v2 = Some(fotella_edit::StackRecord::V2(f)),
            Candidate::V3(f) => {
                self.v2 = Some(fotella_edit::StackRecord::V3(f));
                // WI-15: a version 1 photo promoted to version 3 has no
                // version 1 stack left to edit.
                if self.stack.is_ok() {
                    self.stack = Err(PROMOTED_NOTE.into());
                }
            }
        }
        self.edited = true;
        self.unsaved = None;
    }

    /// Try to save `candidate` for `path`. On success it replaces the live
    /// stack and `done` is the status. On failure the live stack is kept, the
    /// candidate is held as the unsaved edit, and the status names the error
    /// and the two ways out. True if it was saved.
    fn land(
        &mut self,
        edits: &dyn EditStore,
        path: PathBuf,
        candidate: Candidate,
        done: String,
        failed: &str,
    ) -> bool {
        match candidate.save(edits, &path) {
            Ok(()) => {
                self.adopt(candidate);
                self.status = done;
                true
            }
            Err(error) => {
                self.status = format!("Could not save {failed}: {error}. Retry or Discard it");
                self.unsaved = Some(Unsaved {
                    candidate,
                    path,
                    error,
                });
                false
            }
        }
    }

    /// Forget a blemish clicked but not yet matched, and its heal preview.
    /// True if a preview was on the stage, so it needs a new render.
    fn drop_retouch(&mut self) -> bool {
        self.retouch_target = None;
        self.retouch_tool = false;
        self.retouch_preview.take().is_some()
    }
}

type Histogram = [[u32; HIST_BINS]; 3];

/// What one preview render produced, on its worker thread.
#[derive(Debug)]
struct Render {
    /// The stage image, encoded for the display when a display path is
    /// configured, or why the hand-off refused it.
    shown: Result<Thumb, String>,
    mean: f64,
    hash: u64,
    ms: f64,
    histogram: Box<Histogram>,
    small: Decoded,
    effects: Vec<(usize, Decoded)>,
    /// The proxy, if this render had to build a new one.
    proxy: Option<Arc<Decoded>>,
    /// The nodes this render ran and the backend each ran on.
    nodes: fotella_core::backend::BackendRecord,
    /// A copy of the rendered sRGB stage image before the display transform,
    /// kept only for the headless preview.
    stage: Option<Decoded>,
    /// The Before frame this render made alongside the After one, when one
    /// was wanted and the one held is out of date. One job carries both, so
    /// both land under one serial or neither does.
    before: Option<compare::BeforeFrame>,
    /// The long edge this render was made at and the long edge a settled
    /// render would be made at; they differ while a slider is held.
    edges: (u32, u32),
}

/// What the status bar shows about the current photo, read off the UI thread.
#[derive(Debug, Clone, Default)]
struct Facts {
    info: PhotoInfo,
    bytes: Option<u64>,
    modified: Option<SystemTime>,
}

/// The status line while the source-size photo loads for a zoom.
const DETAIL_NOTE: &str = "Loading the photo at full size";

/// Where the source-size load of the lightbox's photo stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    /// Not asked for.
    Idle,
    /// A load is in flight.
    Loading,
    /// Answered, loaded or refused; the zoomed view uses the detail pixels if
    /// they were kept, else enlarges what `base` holds.
    Done,
}

/// The photo at its source size, held for a zoom that needs more pixels than
/// the fit `base` holds, with the governor lease for those bytes when the
/// application has a governor. `base` itself never changes, so what an edit
/// reads from it does not depend on a zoom visit.
struct DetailPixels {
    px: Arc<Decoded>,
    /// Returns the bytes to the governor when the detail pixels drop.
    _lease: Option<fotella_core::MemoryLease>,
}

/// One of the Focal B&W or Soft Focus shape sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocalField {
    Size,
    Sharpness,
    CentreX,
    CentreY,
}

/// One of the Text tool's sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextField {
    /// Font size, in points.
    Size,
    /// Rotation, in degrees clockwise.
    Rotation,
    /// Outline width, as a fraction of the font size.
    Outline,
}

/// One of the Retouch tool's sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetouchField {
    Radius,
    Feather,
    Opacity,
}

/// One of the Graduated Tint shape sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GradField {
    Shade,
    Feather,
    Split,
}

/// Which effect shape slider's Reset button was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShapeReset {
    Focal(FocalField),
    Soft(FocalField),
    GlowRadius,
    Grad(GradField),
}

/// How long an export completion toast stays visible before auto-dismissing.
const TOAST_LIFETIME: Duration = Duration::from_secs(12);

/// An export completion toast with an optional path to reveal in Finder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExportToast {
    pub message: String,
    pub reveal: Option<PathBuf>,
    pub shown_at: Instant,
}

#[derive(Debug, Clone)]
enum Message {
    /// The screenshot hotkey, capture and settings (`screenshot_ui.rs`).
    Screenshot(crate::screenshot::ScreenshotMsg),
    /// Help > Check for Updates..., the update dialog and the launch check.
    Update(crate::update::UpdateMsg),
    /// The first-run setup window (`setup_wizard.rs`).
    Setup(setup_wizard::SetupMsg),
    /// Open the setup window (startup while setup is not done; Preferences).
    /// Sent by the Preferences button "Run Setup Again...".
    OpenSetupWizard,
    /// Start a slideshow.
    SlideshowStart(slideshow::SlideSource),
    TimelineOpen,
    TimelinePick(usize),
    TimelineClose,
    /// View > Small Pictures, to the given state.
    SmallPictures(bool),
    /// I'm Feeling Lucky: Auto Contrast and Auto Color as one undo step.
    Lucky,
    /// Put every op the record holds back to neutral, as one undo step.
    ResetAll,
    CopyAdjustments,
    PasteAdjustments,
    CopyText,
    PasteText,
    /// A press on the stage with the Text tool open: a handle, else a placing.
    TextPress,
    /// The press ended, or the pointer left the stage.
    TextRelease,
    CropPresetPick(CropPreset),
    LibraryTick,
    FolderManager(bool),
    GuidedImport(bool),
    LibraryAddFolder,
    LibraryAddFile,
    LibraryRemoveRoot(String),
    LibraryPickRoot(String),
    LibraryOpDone(Result<(), String>),
    LibraryRefreshSources,
    LibraryImport(PathBuf, bool),
    /// The Guided Import panel's Cancel, while an import runs (WI-16).
    LibraryCancelImport,
    /// The Guided Import panel's per-photo half (WI-16).
    Import(ImportMsg),
    /// The rail's folder view, tree or flat (WI-23).
    Tree(TreeMsg),
    /// The toolbar date filter (WI-24).
    Date(DateMsg),
    /// Tools > Batch Rename and Edit > Revert Last Batch Rename (WI-25).
    BatchRename(BatchRenameMsg),
    /// File > Export Picture to Folder...: the dialog and its Export.
    ExportDialog(ExportDialogMsg),
    HtmlDialog(HtmlDialogMsg),
    HtmlExportDone(Result<crate::edit::HtmlExported, String>),
    PosterDialog(PosterDialogMsg),
    PosterDone(Result<Vec<PathBuf>, String>),
    /// Picture > Batch Edit.
    BatchEdit(BatchEditMsg),
    /// Delete Album... and its confirmation (WI-36).
    AlbumDelete(AlbumDeleteMsg),
    LibraryErase(String),
    /// File > Import Picasa Library...: pick a `db3` folder, then preview.
    PicasaImportPick,
    /// The Picasa db3 dialog and preview finished.
    PicasaImportPicked(Result<Option<crate::metadata::PicasaImportReport>, String>),
    /// Apply the previewed Picasa import.
    PicasaImportApply,
    /// Close the Picasa import panel.
    PicasaImportClose,
    /// File > Undo Picasa Import.
    PicasaImportUndo,
    /// The Rebuild action of the index notice.
    LibraryRebuildIndex,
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
    /// Reset one effect shape slider to its default.
    ResetShape(ShapeReset),
    /// Reset one Text panel slider to its default.
    ResetTextField(TextField),
    /// Reset one Retouch panel slider to its default.
    ResetRetouchField(RetouchField),
    /// An effect tile was pressed, by index into [`EFFECTS`].
    Effect(usize),
    /// An Effects tab was chosen, by index into [`EFFECT_TABS`].
    EffectTab(usize),
    /// A Tint swatch was chosen.
    TintColour([u8; 3]),
    /// A Filtered B&W swatch was chosen.
    FilterColour([u8; 3]),
    /// A Focal B&W shape slider moved: the field, and the value.
    FocalShape(FocalField, f32),
    /// A Soft Focus shape slider moved: the field, and the value.
    SoftShape(FocalField, f32),
    /// The Glow radius slider moved.
    GlowRadius(f32),
    /// A Graduated Tint swatch was chosen.
    GradColour([u8; 3]),
    /// A Graduated Tint shape slider moved: the field, and the value.
    GradShape(GradField, f32),
    /// Arm or disarm the neutral colour picker.
    NeutralPick(bool),
    /// The pointer moved over the photo, as fractions of its shown size.
    Hover(f32, f32),
    /// The viewport's scale mode changed (Fit, Fill or 1:1).
    ViewMode(ScaleMode),
    /// The viewport's relative scale changed (the zoom slider).
    ViewRelative(f32),
    /// The pointer moved over the photo while no pointer tool is armed, at
    /// this room point: it tracks the pointer for the wheel, and carries a
    /// pan drag when one is held.
    ViewDrag(f32, f32),
    /// A pan drag began (true) or ended (false) at the last tracked pointer.
    ViewGrab(bool),
    /// The wheel turned this many lines over the photo: zoom about the pointer.
    ViewWheel(f32),
    /// The photo at source size finished loading for the lightbox serial.
    Detail(u64, Arc<Result<Decoded, String>>),
    /// The photo was clicked while the neutral picker was armed.
    StageClick,
    /// Auto Contrast: analyse the kept pixels and store a levels stretch.
    AutoContrast,
    /// Auto Color: analyse the kept pixels and store a neutral balance.
    AutoColor,
    /// Auto Red Eye: detect red eyes and store them as one red-eye edit.
    AutoRedEye,
    /// Open (true) or cancel (false) the crop tool.
    CropTool(bool),
    /// The mouse went down on the photo while the crop tool was open.
    CropPress,
    /// The mouse came up on the photo while the crop tool was open.
    CropRelease,
    /// Store the crop rectangle as one edit and close the tool.
    CropApply,
    /// Put the crop tool's rectangle back to the whole photo.
    CropReset,
    /// Open or close the Straighten panel.
    StraightenPanel(bool),
    /// Open or close the Text tool.
    TextTool(bool),
    /// The text field changed: preview it, and store it on submit.
    TextInput(String),
    /// The text field was submitted: record and save the edit.
    TextSubmit,
    /// A Text slider moved: the field, and the value.
    TextSlide(TextField, f32),
    /// A font family was chosen.
    TextFamily(String),
    /// A Text fill colour (opaque ARGB) was chosen.
    TextFill(u32),
    /// A Text outline colour (opaque ARGB) was chosen.
    TextOutline(u32),
    /// The Bold toggle was pressed.
    TextBold(bool),
    /// A Text alignment button was pressed.
    TextAlignTo(TextAlign),
    /// The photo was clicked while the Text tool was open: place the box.
    TextPlace,
    /// Open or close the Retouch tool.
    RetouchTool(bool),
    /// The photo was clicked while the Retouch tool was open.
    RetouchPlace,
    /// A Retouch slider moved: the field, and the value, for the next patch.
    RetouchSlide(RetouchField, f32),
    /// Remove one committed patch, by index in application order.
    RetouchRemove(usize),
    /// Arm or disarm the red-eye drag tool.
    RedEyeTool(bool),
    /// The mouse went down on the photo while the red-eye tool was armed.
    RedEyePress,
    /// The mouse came up on the photo while the red-eye tool was armed.
    RedEyeRelease,
    /// A preview render finished. `None` if the worker died.
    Rendered(u64, Option<Arc<Render>>),
    /// A compare control: show one pane, Before beside After, or After twice.
    CompareTo(CompareMode),
    /// The hold control is pressed, or released: its release, the pointer
    /// leaving it, and the window losing focus all send `false`.
    HoldBefore(bool),
    Undo,
    Redo,
    Export,
    /// Kept for callers that know no durability; the export task now sends
    /// [`Message::ExportedReported`].
    #[cfg_attr(not(test), allow(dead_code))]
    Exported(u64, Result<PathBuf, String>, MetadataChoice),
    /// [`Message::Exported`] with the durability of the folder write.
    ExportedReported(u64, Result<ExportedFile, String>, MetadataChoice),
    /// File > Save a Copy: silently write `<stem>-001.jpg` with the edits baked in.
    SaveCopy,
    /// File > Save As: the platform's save dialog, then the baked photo.
    SaveAs,
    /// A Save a Copy or Save As finished: the status line to show.
    SavedFile(u64, Result<String, String>),
    /// The "Keep metadata on export" item changed.
    KeepMetadata(bool),
    /// Set or clear the strip mark on these photos.
    MarkStrip(Vec<usize>, bool),
    ExportAlbum,
    AlbumDone(Batch, Vec<AlbumResult>),
    /// Open a menu, or close the open one.
    Menu(Option<MenuId>),
    /// The pointer entered a menu-bar title: with another menu open, that
    /// title's menu opens in its place, as the legacy app 3.9's system menus do.
    MenuHover(MenuId),
    /// A scripted `wait=` has run its time.
    ScriptWake,
    /// File > Print...: open the print modal on the selection.
    PrintOpen,
    /// File > Print Contact Sheet...: the print modal on the contact sheet layout.
    PrintContactSheetOpen,
    PrintClose,
    PrintField(PrintField),
    PrintChoosePath,
    PrintPathPicked(Option<PathBuf>),
    /// Discovery answered for the modal with this serial.
    PrintDiscovered(u64, SpoolAvailability),
    PrintSavePdf,
    PrintSend,
    /// Create > Picture Collage...: open the workspace on the tray.
    CollageOpen,
    CollageClose,
    CollageField(CollageField),
    CollageChoosePath,
    CollagePathPicked(Option<PathBuf>),
    CollageExport,
    /// The enqueue running off the UI thread has an answer.
    OutputEnqueueDone,
    /// Read the output jobs again.
    OutputPoll,
    OutputPanel(bool),
    OutputCancel(OutputJobId),
    OutputCheck(OutputJobId),
    OutputChecked(OutputJobId, Result<(), String>),
    OutputRetryAsk(OutputJobId),
    OutputRetryCancel,
    /// The retry dialog's confirm button, the only way to a retry.
    OutputRetryConfirm(OutputJobId),
    /// The scripted `print-spool` step's discovery answered.
    ScriptSpool(PrintTemplate, PaperSize, SpoolAvailability),
    /// A menu item: close the menu, then act.
    Pick(Box<Message>),
    Exit,
    /// Save the unsaved edit again (the Retry choice).
    RetrySave,
    /// Drop the unsaved edit and keep the last saved stack (the Discard choice).
    DiscardUnsaved,
    FullScreen,
    About(bool),
    /// Open (true) or close (false) the Keyboard Shortcuts window.
    Shortcuts(bool),
    /// Open (true) the Properties panel on the focused photo, or close it.
    Properties(bool),
    /// Tools > Adjust Date and Time: the Properties panel with its date editor.
    AdjustDate,
    /// The Adjust Date field's text changed.
    DateDraft(String),
    /// Set the capture date from the Adjust Date field.
    SetDate,
    /// Revert the capture date to the one derived from the file.
    RevertDate,
    /// Put the keyboard focus in the library's search field.
    FocusSearch,
    Search(String),
    /// Select a folder in the left panel, or every folder.
    PickFolder(Option<usize>),
    /// Jump from the Inspector drawer to filter/select a folder in the library.
    JumpToFolder(usize),
    /// Change how displayed photos are sorted within each folder.
    PhotoSort(PhotoSort),
    /// Clear the search: show every photo.
    ShowAll,
    /// Select an album under the rail's Albums header, or none.
    PickAlbum(Option<String>),
    /// Open the Add to Album picker modal for selected/held photos.
    OpenAlbumPicker,
    /// Close the Add to Album picker modal.
    CloseAlbumPicker,
    /// Add the picker's target photos to the chosen album token.
    AddToAlbumPick(String),
    /// Open the New Album dialog.
    NewAlbum,
    /// Open the Album Title and Description dialog on the selected album.
    EditAlbum,
    /// The album dialog's title field changed.
    AlbumTitle(String),
    /// The album dialog's description field changed.
    AlbumDescription(String),
    /// The album dialog's OK.
    AlbumSave,
    /// The album dialog's Cancel.
    AlbumCancel,
    /// File > Move to New Folder...: the dialog and its buttons.
    NewFolder(new_folder::NewFolderMsg),
    /// Folder > Hide Folder or Unhide Folder: folder `.0` becomes hidden (`.1`) or shown.
    HideFolder(usize, bool),
    /// F2 or File > Rename...: open the rename field on the one target photo.
    RenameOpen,
    /// The rename field changed.
    RenameInput(String),
    /// Enter, the Rename button, or a click outside the field.
    RenameCommit,
    /// Esc or the Cancel button: close the field unwritten.
    RenameCancel,
    /// A press on the rename card itself, which is not a press outside it.
    RenameKeep,
    /// Add (`true`) or remove the selection for the selected album.
    AlbumMembership(bool),
    /// Expand or collapse one of the left panel's collections.
    Collapse(usize),
    ResizeStart,
    ResizeTo(f32),
    ResizeEnd,
    Hold,
    /// Toggle hold state for the open photo or selected photos.
    ToggleHold,
    ClearTray,
    /// Click a tray thumbnail to focus/jump to that photo.
    SelectTrayPhoto(usize),
    /// Click `x` on a held thumbnail to un-hold that single photo.
    Unhold(usize),
    ExportTray,
    Rotate(RotateDir),
    /// Mirror the open photo (Edit > Flip Horizontal / Flip Vertical).
    Flip(FlipDir),
    /// The stored rotation of every photo, read once at startup off the UI
    /// thread so the grid can draw rotated thumbnails.
    Rotations(Vec<(PathBuf, u8)>),
    /// Open the Edit screen on this entry, from the filmstrip or a menu.
    Edit(usize),
    /// Show this tab in the Edit screen's sidebar.
    Tab(EditTab),
    /// Show these photos selected in the file manager.
    Reveal(Vec<usize>),
    /// Show a folder in the file manager.
    RevealPath(PathBuf),
    /// Open these photos in the system's default application for each.
    OpenExternally(Vec<usize>),
    /// Ask to move these photos to the Trash, stating their count.
    TrashAsk(Vec<usize>),
    /// Move exactly these photos, the ones the dialog stated, to the Trash.
    TrashConfirm(Vec<usize>),
    /// Close the delete dialog without deleting.
    TrashCancel,
    /// Put the last deleted photos back from the Trash.
    UndoTrash,
    /// The current photo's file facts arrived.
    Facts(usize, Arc<Facts>),
    /// Clear the selection.
    Deselect,
    /// Star the selection, or the open photo; unstar it if every one is starred.
    ToggleStar,
    /// Hide the selection, or the open photo; unhide it if every one is hidden.
    ToggleHidden,
    /// View > Show Starred Only.
    StarredOnly(bool),
    /// The duplicate chip: show only the store's exact duplicates.
    DuplicatesOnly(bool),
    /// View > Show Hidden Photos.
    ShowHidden(bool),
    /// Edit > Select Starred: the starred photos among those shown.
    SelectStarred,
    /// The Edit screen's caption field changed.
    CaptionInput(String),
    /// The caption field was submitted: save the caption.
    CaptionSubmit,
    /// The Add keyword field changed.
    KeywordInput(String),
    /// The Add keyword field was submitted: add its keywords.
    KeywordAdd,
    /// Remove the open photo's keyword at this index.
    KeywordRemove(usize),
    /// Select every photo the grid shows.
    SelectAll,
    /// Edit > Invert Selection: select every shown photo not selected now.
    InvertSelection,
    /// Edit > Cut: hold the targets in the app's clipboard to move on Paste.
    Cut,
    /// Edit > Copy: hold the targets in the app's clipboard to copy on Paste.
    CopyPhotos,
    /// Edit > Paste: move or copy the clipboard's photos into the focused
    /// photo's folder.
    Paste,
    /// A right press on a folder's row in the left rail.
    RailContext(usize),
    /// The left rail scrolled to this offset.
    RailScrolled(f32),
    Resized(Size),
    /// The display's scale factor, read at startup and after each resize.
    ScaleFactor(f32),
    /// The toolbar settings menu's two toggles, applied live and saved.
    Labels(bool),
    Captions(bool),
    /// View > Thumbnail Caption: choose what the grid writes under a thumbnail.
    CaptionMode(CaptionMode),
    /// File > E-mail for these photos: prepare resized copies and open the
    /// mail client.
    Email(Vec<usize>),
    /// The E-mail job finished: how many files, at what long edge (`None`
    /// for Original), and what the desk did; or why it failed.
    EmailDone(Result<(usize, Option<u32>, desk::MailHandoff), String>),
    /// The settings panel's E-mail size: a long edge, 0 for Original.
    EmailSize(u32),
    /// Create > Set as Desktop for the photo at this index.
    SetDesktop(usize),
    /// Set as Desktop finished: the rendered file, or why it failed.
    SetDesktopDone(Result<PathBuf, String>),
    /// The slideshow's Loop, from the settings panel or the L key: applied to
    /// a running show and saved.
    SlideshowLoop(bool),
    /// Options > File Types: one type on or off. Applied to the running scanner
    /// and watcher, saved, and followed by a library rescan.
    FileType(fotella_core::FileKind, bool),
    /// Options > General > Detect duplicates while importing, applied to the
    /// next import and saved.
    DetectDuplicates(bool),
    /// View > Use Color Management, flipped, applied live and saved. It
    /// changes the display path only on a proven surface.
    ToggleColorManagement,
    /// The settings panel's palette choice, applied live and saved.
    ThemeChoice(ThemeChoice),
    /// The settings panel's motion choice, applied live and saved.
    MotionChoice(MotionChoice),
    /// What the OS reports for its appearance, at startup and on each change.
    OsTheme(theme::OsMode),
    /// Open the settings panel, or close it.
    Panel(bool),
    /// Open the settings panel with the keyboard on this row. File > File
    /// Types... opens it on the first File Types checkbox.
    PanelAt(PanelRow),
    /// Settings: remove the quarantined index file the user picked.
    QuarantineRemove(PathBuf),
    /// Move the panel's keyboard focus to this row.
    PanelFocus(PanelRow),
    /// Switch the Settings modal's left-rail category tab.
    SettingsTab(SettingsTab),
    /// Toggle the Diagnostics disclosure inside Settings > Advanced.
    ToggleDiagnostics,
    /// Clear all active filters (star, duplicates, date range, small, tree, search, album).
    ClearFilters,
    /// A performance setting changed in the panel: apply it and save it.
    Perf(PerfSet),
    /// A scripted screenshot came back.
    Shot(PathBuf, Arc<window::Screenshot>),
    /// The live window's surface declaration, or why it could not be read.
    Surface(Result<crate::surface::SurfaceDeclaration, String>),
    /// The window moved; its top left in logical points.
    Moved(iced::Point),
    /// Help > Show the Error Log.
    ErrorLog,
    /// Reveal the completed export's file or folder in Finder.
    ToastReveal,
    /// Dismiss the active export completion toast.
    ToastDismiss,
    /// The window lost focus; hold-before ends and minimized state is checked.
    Unfocused,
    /// The window regained focus (Main/Key state).
    Focused,
    /// Result of `window::is_minimized` after an unfocus or zero-size resize.
    MinimizedCheck(Option<bool>),
    /// Unfocused idle timeout fired: release offscreen thumbnail memory.
    IdleMemoryRelief,
    /// Debounced settings save timer elapsed: flush dirty settings atomically.
    FlushSettings,
    /// Absorbs clicks inside modal dialog cards so they do not dismiss on inner click.
    Noop,
    /// Live UI appearance style toggle (`ClassicPicasa` vs `DarkroomGallery`).
    UiStyle(fotella_core::UiStyle),
    /// Search filter text inside the Settings panel.
    SettingsSearch(String),
    /// Reset a single Settings card back to its defaults.
    ResetSettingsCard(SettingsCard),
    /// Toggle the collapsible folder sidebar (View -> Toggle Sidebar / Modern toolbar).
    ToggleSidebar,
    /// Press-and-hold started on irreversible Erase button.
    EraseHoldStart(String),
    /// Pointer released or left before hold-to-confirm completed.
    EraseHoldCancel,
    /// Native macOS `NSMenu` bar action.
    NativeMenu(fotella_platform::macos_menu::NativeMenuAction),
}

struct Gallery {
    config: Config,
    /// Missing-decoder kinds seen this session; each shows one banner.
    decoder_notices: Vec<decoder_notice::DecoderKind>,
    library_snapshot: Option<LibrarySnapshot>,
    library_revision: u64,
    library_poll_at: Instant,
    /// The snapshot's rows differ from the grid's and have not been adopted.
    library_stale: bool,
    library_adopted_at: Instant,
    /// A scripted or smoke run, held until the first scan has landed so its
    /// steps count over the whole library. The real startup, with its order
    /// made deterministic.
    held_run: Option<(Option<SmokeStep>, Option<VecDeque<EditStep>>)>,
    folder_manager: bool,
    guided_import: bool,
    /// The Guided Import panel's open source, destination and pattern.
    import: import_panel::ImportState,
    /// The rail's folder view: tree or flat, and the tree's expansion.
    tree: tree_view::TreeState,
    /// The toolbar date filter: each photo's capture day and the range.
    date: date_view::DateState,
    /// The Picasa import panel: the report, and whether it is applied.
    pub(crate) picasa_import: Option<(crate::metadata::PicasaImportReport, bool)>,
    /// Whether the render job keeps a copy of its stage image. Only
    /// `preview_headless` sets it.
    keep_stage: bool,
    /// The executor run that made the newest Before frame, for the test harness.
    render_before: Option<u64>,
    slots: Vec<Slot>,
    slot_bytes: u64,
    slot_budget_bytes: u64,
    slot_ticks: Vec<u64>,
    slot_clock: u64,
    pipeline: Pipeline,
    /// Loader results, drained once per frame rather than one message per
    /// result: each message costs an `update` and a `view`, which bounded a
    /// warm-cache load at one thumbnail per 0.45 ms.
    results: mpsc::UnboundedReceiver<Loaded>,
    /// Slots marked `Pending` and not yet answered.
    pending: usize,
    cell: f32,
    visible: Visible,
    /// The focused photo, by entry index: the one the status bar describes,
    /// the arrows move from and Enter opens.
    selected: Option<usize>,
    /// A Shift-click range or Select All, entry indices ascending. It is the
    /// selection only while it holds `selected`; see [`Gallery::selected_set`].
    selection: Vec<usize>,
    /// Where a Shift-click range starts: the last photo clicked without
    /// Shift.
    anchor: Option<usize>,
    /// The keyboard modifiers held now, so a click can read Shift.
    modifiers: keyboard::Modifiers,
    /// Where an open right-click menu is placed, in window coordinates.
    context_at: iced::Point,
    /// The left rail's scroll offset, to place a rail row's menu by it.
    rail_scroll: f32,
    lightbox: Option<Lightbox>,
    /// The slideshow, while one runs over the screen it started from.
    slideshow: Option<slideshow::SlideRun>,
    /// The timeline, while it is open.
    timeline: Option<timeline::Timeline>,
    /// Why the timeline is off for good: the store keeps no capture dates.
    timeline_off: Option<&'static str>,
    /// The single-file viewer, when the app was launched on a file.
    viewer: Option<viewer::Viewer>,
    /// View > Small Pictures: on shows stills of any size.
    show_small: bool,
    /// Each measured photo's pixel size from its header, `None` when it could
    /// not be read. Keyed by path, so it survives a library adoption.
    sizes: std::collections::HashMap<PathBuf, Option<(u32, u32)>>,
    /// Sizes being read off the window's thread, while a read runs.
    measuring: Option<std::sync::mpsc::Receiver<Measured>>,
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
    /// The folder selected in the left panel, if one is. The legacy app scrolls the
    /// grid to it; it never narrows what the grid shows.
    folder: Option<usize>,
    search: String,
    /// The album selected under the rail's Albums header, by token.
    album: Option<String>,
    /// The albums as the store last listed them.
    albums: Vec<crate::metadata::AlbumInfo>,
    /// The store's answer to the search text and album, while one is set
    /// and the store has an index; `None` matches locally.
    found: Option<std::collections::HashSet<PathBuf>>,
    /// The New Album or Album Title and Description dialog, while open.
    album_dialog: Option<albums::AlbumDialog>,
    /// The Add to Album picker modal, holding the target entry indices.
    album_picker: Option<Vec<usize>>,
    /// The rename field, while open (WI-22).
    rename: Option<rename::RenameField>,
    /// The Move to New Folder dialog, while open.
    new_folder: Option<new_folder::NewFolderDialog>,
    /// The paths of the folders flagged hidden. `None` when the store keeps no folder flags.
    hidden_folders: Option<std::collections::BTreeSet<PathBuf>>,
    /// The Batch Rename dialog, or the revert's pre-check (WI-25).
    batch_rename: Option<batch_rename_view::BatchRenameDialog>,
    /// The Export to Folder dialog, while open.
    export_dialog: Option<export_dialog::ExportDialog>,
    html_dialog: Option<html_dialog::HtmlDialog>,
    poster_dialog: Option<poster_dialog::PosterDialog>,
    /// The Export dialog's remembered choices: loaded with the session,
    /// updated at each export and carried into every session save.
    export_prefs: fotella_core::ExportPrefs,
    /// The E-mail command's remembered size and "do not ask again".
    email_prefs: fotella_core::EmailPrefs,
    slideshow_prefs: fotella_core::SlideshowPrefs,
    file_types: fotella_core::FileTypes,
    import_prefs: fotella_core::ImportPrefs,
    /// The watched-folder list last copied from the roots file into the
    /// settings file (`None` before the first snapshot). See
    /// `mirror_watched_folders`.
    watched_mirror: Option<Vec<PathBuf>>,
    /// Picture > Batch Edit: the running batch and the Undo All confirmation.
    batch_edit: batch_edit::BatchEditState,
    /// The last completed batch rename, for Revert Last Batch Rename.
    last_batch: Option<batch_rename_view::BatchRecord>,
    /// The album whose deletion waits for the user's confirmation (WI-36).
    album_delete: Option<String>,
    /// The last library action was a rename, so Undo says why it has nothing.
    renamed_last: bool,
    /// Per photo: its display rank, the order the grid shows it in. It
    /// starts as the entry index and moves only within the photo's folder.
    rank: Vec<usize>,
    /// What the grid shows: entry indices in rank order, so a position maps
    /// to an entry by indexing and back by binary search on the rank.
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
    /// The open menu's keyboard highlight: an index into its entries, always
    /// an enabled item when set.
    menu_cursor: Option<usize>,
    /// A scripted `wait=` is running: the script holds until it ends.
    script_wait: bool,
    /// The token of the album a scripted `album-title` made last.
    script_album: Option<String>,
    /// The print modal, while open.
    print: Option<PrintDialog>,
    /// The collage workspace, while open.
    collage: Option<CollageDialog>,
    /// The output jobs as `jobs()` last answered.
    output_jobs: Vec<OutputJobView>,
    output_panel: bool,
    /// Jobs with a `check_unknown` running off the UI thread.
    output_checking: Vec<OutputJobId>,
    /// The answer of the enqueue running off the UI thread. `Some` while one
    /// runs, so a second press cannot queue the job twice.
    output_enqueue: Option<EnqueueSlot>,
    /// The `Unknown` job whose retry dialog is open.
    output_retry: Option<OutputJobId>,
    output_notice: String,
    output_poll_at: Instant,
    /// Jobs seen as restored-unknown at launch have opened the panel once.
    output_restored_shown: bool,
    /// A scripted `output-wait` is watching this job, last seen in this state.
    output_wait: Option<(OutputJobId, &'static str)>,
    print_serial: u64,
    about: bool,
    /// The Properties panel, open on the photo it describes.
    props: Option<properties::Props>,
    /// The Keyboard Shortcuts window is open.
    shortcuts: bool,
    fullscreen: bool,
    /// The photo tray's held photos, entry indices in the order held.
    held: Vec<usize>,
    /// The file manager, default applications and system Trash.
    desk: Arc<dyn desk::Desk>,
    /// Per photo: moved to the system Trash this session, so not shown.
    trashed: Vec<bool>,
    /// The photos a Delete from Disk asks about, as stated in its dialog.
    confirm_trash: Option<Vec<usize>>,
    /// Each delete that moved photos, oldest first, keyed by path, so a
    /// library reload or a restart keeps it (WI-18).
    trash_undo: Vec<Vec<desk::TrashRecord>>,
    /// The journal `trash_undo` is read from at start and written through.
    /// `None` keeps undo in memory for the session.
    trash_journal: Option<desk::TrashJournal>,
    /// Edit > Cut or Copy's photos, held in the app (not the OS clipboard).
    clipboard: Option<clipboard::Clipboard>,
    /// Copied adjustments and text, which survive moving between photos.
    held_edits: batch::HeldEdits,
    /// The store's exact-duplicate photos, the union of its groups; `None`
    /// when the store keeps no index, which leaves the chip disabled.
    dupes: Option<std::collections::HashSet<PathBuf>>,
    /// The Filters column's duplicate chip: show only `dupes`.
    dupes_only: bool,
    /// Cached set of conflicted photo paths across the library, refreshed once
    /// per scan completion or metadata change so `refilter` never touches disk.
    conflict_paths: std::collections::HashSet<PathBuf>,
    /// Error from the last conflict refresh, if any.
    conflict_error: Option<String>,
    /// The persistent conflict line beside the album status, empty when no
    /// shown photo is in conflict.
    conflict_status: String,
    /// Clockwise quarter turns stored for each photo, drawn on its thumbnail.
    turns: Vec<u8>,
    /// Photos whose rotation this session has read or changed, so the
    /// startup read cannot land late over a newer value.
    turns_known: Vec<bool>,
    /// The selected photo's stack, for the library's undo, redo and rotate.
    picked: Option<Result<EditStack, String>>,
    /// What the last library action did, shown in the status line.
    status: String,
    /// Each photo's star, caption, keywords and hidden state, by entry
    /// index, once read from the metadata store. `None` is not read yet.
    meta: Vec<Option<PhotoMeta>>,
    /// The library's star and hidden filter.
    meta_filter: MetaFilter,
    /// Per photo: admitted by `meta_filter` as last asked. The grid shows
    /// only admitted photos.
    admitted: Vec<bool>,
    /// The Edit screen photo whose caption and keywords are being edited.
    meta_open: Option<usize>,
    /// The caption field's text, saved on Enter or on leaving the photo.
    caption_draft: String,
    /// The Add keyword field's text.
    keyword_draft: String,
    /// Every size the bands draw with, from the window and the display.
    metrics: Metrics,
    /// Button labels and file-name captions.
    prefs: Presentation,
    /// The OS's appearance as last reported; [`theme::resolve`] reads it.
    os_mode: theme::OsMode,
    /// The performance settings as last saved or set.
    perf: PerformanceSettings,
    /// This machine's defaults, shown beside each value.
    perf_default: PerformanceSettings,
    /// The settings panel's focused row, while the panel is open.
    panel: Option<PanelRow>,
    /// The Settings panel's active category tab.
    settings_tab: SettingsTab,
    /// Whether the Diagnostics paths disclosure in Settings > Advanced is expanded.
    diagnostics_open: bool,
    /// Active photo sort order within each folder.
    photo_sort: PhotoSort,
    /// Quarantined index files past retention, read when Settings opens.
    quarantine: Vec<QuarantinedIndexFile>,
    /// The outcome of the last removal, or why it was refused.
    quarantine_note: String,
    /// What the last performance change did, or why the file was unreadable.
    perf_note: String,
    /// Why `theme.toml` was refused at startup, empty otherwise.
    theme_note: String,
    /// A scripted `window=` step is waiting for the resize to land.
    await_resize: bool,
    /// Frames left before a scripted step may carry on; see [`SETTLE_FRAMES`].
    settle: u32,
    /// A scripted screenshot waiting for the screen to settle.
    shot: Option<PathBuf>,
    /// A grid position to scroll into view once the grid has a width.
    reveal: Option<usize>,
    /// The installed font families, loaded when the Text tool first opens.
    fonts: Option<Vec<String>>,
    /// The managed display state, when the app configured one.
    display: Option<crate::display::DisplayRuntime>,
    /// The nodes the last lightbox render ran, as its render thread recorded
    /// them: the backend report's preview rows.
    render_nodes: fotella_core::backend::BackendRecord,
    /// The window's top left while windowed, once known: restored or moved.
    at: Option<iced::Point>,
    /// The window's last windowed size; a full-screen size is never kept.
    windowed: Size,
    /// The file the panic hook writes, from the hook's own path function.
    panic_log: Option<PathBuf>,
    /// Exit was asked for (window close, menu, Cmd+Q) while an unsaved edit
    /// stood; it completes once Retry saves or Discard drops that edit.
    exit_requested: bool,
    /// Set where `iced::exit()` is returned for a user exit, so a test can
    /// see the decision without a running window.
    exit_issued: bool,
    /// A photo to select, and scroll into view, once the library lists it:
    /// the launch's photo, or the one the viewer over a library closed on.
    /// Taken once it is found.
    initial_photo: Option<PathBuf>,
    /// The screenshot hotkey, capture and settings; off unless the real app
    /// turned it on with [`Gallery::enable_screenshots`].
    shots: crate::screenshot::ScreenshotState,
    /// The first-run setup window while it is open.
    setup: Option<setup_wizard::SetupWizard>,
    /// The in-app update check and its dialog; its state file sits beside
    /// the settings file.
    updates: crate::update::UpdateController,
    /// Active export completion toast with optional reveal path.
    toast: Option<ExportToast>,
    /// Output jobs queued in this session (eligible for completion toasts).
    session_output_jobs: std::collections::HashSet<OutputJobId>,
    /// Output jobs whose completion toast was already displayed.
    toasted_output_jobs: std::collections::HashSet<OutputJobId>,
    /// Live search query inside the Settings modal.
    settings_search: String,
    /// Whether the folder sidebar is expanded.
    sidebar_open: bool,
    /// Whether the main window is currently focused (Main/Key vs. Inactive).
    window_focused: bool,
    /// Whether the main window is minimized (suspends frames/poll/watch ticks).
    minimized: bool,
    /// Timestamp when the window lost focus (drives unfocused idle memory relief).
    unfocused_since: Option<Instant>,
    /// True once idle memory relief has run for the current unfocused span.
    idle_relieved: bool,
    /// When true (live windowed app), Settings writes debounce by 400 ms and flush on close/exit.
    debounce_saves: bool,
    /// Pending presentation save timestamp for 400 ms debounce.
    prefs_dirty_at: Option<Instant>,
    /// Pending performance save timestamp for 400 ms debounce.
    perf_dirty_at: Option<Instant>,
    /// Active hold-to-confirm press on irreversible Erase (`(shoot, started_at)`).
    erase_hold: Option<(String, Instant)>,
    /// Keyboard focus target in the main shell (`Tab` / `Shift+Tab`).
    shell_focus: Option<ShellFocus>,
    /// True when the configured library supports event-driven watch waking.
    library_wake_registered: bool,
}

/// The session a launch restores: none for a scripted or smoke run, which
/// must not depend on, or overwrite, what the user last left.
fn session_of(config: &Config) -> Option<crate::prefs::Session> {
    if config.smoke || !config.edit_script.is_empty() {
        return None;
    }
    config.prefs_path.as_deref().map(crate::prefs::load_session)
}

/// The size and top left the window opens at: `--window` first, then the
/// restored frame made safe for `displays`, then the default.
fn opening_frame(
    config: &Config,
    session: Option<&crate::prefs::Session>,
    displays: &[crate::prefs::Display],
) -> (Size, Option<iced::Point>) {
    if let Some((w, h)) = config.window {
        return (Size::new(w, h), None);
    }
    match session
        .and_then(|s| s.window)
        .and_then(|f| crate::prefs::place_window(f, displays))
    {
        Some(((w, h), at)) => (Size::new(w, h), at.map(|(x, y)| iced::Point::new(x, y))),
        None => (DEFAULT_WINDOW, None),
    }
}

impl Gallery {
    /// The toolkit theme for the current choice and OS appearance.
    fn theme(&self) -> iced::Theme {
        theme::iced_theme(theme::resolve(self.prefs.theme, self.os_mode))
    }

    fn new(config: Config) -> (Gallery, Task<Message>) {
        Gallery::new_on(config, &crate::surface::displays())
    }

    /// [`Gallery::new`] on the given displays, which place the restored
    /// window; a test supplies them instead of asking the host.
    fn new_on(config: Config, displays: &[crate::prefs::Display]) -> (Gallery, Task<Message>) {
        let (tx, rx) = mpsc::unbounded();
        let paths: Arc<[PathBuf]> = config.entries.iter().map(|e| e.path.clone()).collect();
        let pipeline = Pipeline::new(
            paths.clone(),
            config.loader.clone(),
            Some(config.edits.clone()),
            THUMB_EDGE,
            config.workers,
            config.display.as_ref().map(|d| d.governor.clone()),
            tx,
        );
        let n = config.entries.len();
        let smoke = config.smoke.then_some(SmokeStep::FirstScreen);
        let script =
            (!config.edit_script.is_empty()).then(|| config.edit_script.iter().cloned().collect());
        let folders = folders_covering(&config.folders, n);
        let session = session_of(&config);
        let (config_window, at) = opening_frame(&config, session.as_ref(), displays);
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
        let display = config.display.clone().map(|c| {
            let mut d = crate::display::DisplayRuntime::new(c);
            d.set_request(perf.backend);
            // The saved View > Use Color Management choice, kept across
            // restarts. It acts once the live surface is proven.
            d.set_color_management(prefs.color_management);
            d
        });
        config.edits.set_backend(perf.backend);
        let slot_budget_bytes = config
            .display
            .as_ref()
            .map(|d| slot_budget_for_governor(&d.governor))
            .unwrap_or(SLOT_BUDGET_MAX);
        let mut g = Gallery {
            decoder_notices: Vec::new(),
            library_snapshot: config.library.as_ref().map(|library| library.snapshot()),
            library_revision: 0,
            library_poll_at: Instant::now(),
            library_stale: false,
            library_adopted_at: Instant::now(),
            held_run: None,
            folder_manager: false,
            guided_import: false,
            import: import_panel::ImportState::restored(
                session
                    .as_ref()
                    .and_then(|s| s.import_destination.as_deref()),
                session.as_ref().and_then(|s| s.import_pattern.as_deref()),
            ),
            picasa_import: None,
            date: date_view::DateState {
                off: Some(date_view::DATES_LOADING.into()),
                ..Default::default()
            },
            tree: session
                .as_ref()
                .map_or_else(Default::default, |s| tree_view::TreeState {
                    view: s.folder_view,
                    ..tree_view::TreeState::restored(s.folder_view_tree, &s.expanded_folders)
                }),
            config,
            keep_stage: false,
            render_before: None,
            slots: vec![Slot::Empty; n],
            slot_bytes: 0,
            slot_budget_bytes,
            slot_ticks: vec![0; n],
            slot_clock: 0,
            pipeline,
            results: rx,
            pending: 0,
            cell: CELL_DEFAULT,
            visible: Visible::default(),
            selected: None,
            selection: Vec::new(),
            anchor: None,
            modifiers: keyboard::Modifiers::empty(),
            context_at: iced::Point::ORIGIN,
            rail_scroll: 0.0,
            lightbox: None,
            slideshow: None,
            timeline: None,
            timeline_off: None,
            viewer: None,
            show_small: true,
            sizes: std::collections::HashMap::new(),
            measuring: None,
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
            album: None,
            albums: Vec::new(),
            found: None,
            album_dialog: None,
            album_picker: None,
            rename: None,
            new_folder: None,
            hidden_folders: None,
            batch_rename: None,
            export_dialog: None,
            html_dialog: None,
            poster_dialog: None,
            export_prefs: session
                .as_ref()
                .map(|s| s.export.clone())
                .unwrap_or_default(),
            email_prefs: session
                .as_ref()
                .map(|s| s.email.clone())
                .unwrap_or_default(),
            slideshow_prefs: session.as_ref().map(|s| s.slideshow).unwrap_or_default(),
            file_types: session.as_ref().map(|s| s.file_types).unwrap_or_default(),
            import_prefs: session.as_ref().map(|s| s.import).unwrap_or_default(),
            watched_mirror: None,
            batch_edit: batch_edit::BatchEditState::default(),
            last_batch: None,
            album_delete: None,
            renamed_last: false,
            rank: (0..n).collect(),
            shown: Vec::new(),
            sections: Vec::new(),
            collapsed: [false; 4],
            panel_w: None,
            resizing: false,
            window: config_window,
            facts: None,
            menu: None,
            menu_cursor: None,
            script_wait: false,
            script_album: None,
            print: None,
            collage: None,
            output_jobs: Vec::new(),
            output_panel: false,
            output_checking: Vec::new(),
            output_enqueue: None,
            output_retry: None,
            output_notice: String::new(),
            output_poll_at: Instant::now(),
            output_restored_shown: false,
            output_wait: None,
            print_serial: 0,
            about: false,
            props: None,
            shortcuts: false,
            fullscreen: false,
            held: Vec::new(),
            desk: Arc::new(desk::SystemDesk),
            trashed: vec![false; n],
            confirm_trash: None,
            trash_undo: Vec::new(),
            trash_journal: None,
            clipboard: None,
            held_edits: batch::HeldEdits::default(),
            dupes: None,
            dupes_only: false,
            conflict_paths: std::collections::HashSet::new(),
            conflict_error: None,
            conflict_status: String::new(),
            turns: vec![0; n],
            turns_known: vec![false; n],
            picked: None,
            metrics: Metrics::new(config_window, 1.0),
            prefs,
            os_mode: theme::OsMode::None,
            perf,
            perf_default: PerformanceSettings::default(),
            panel: None,
            settings_tab: SettingsTab::default(),
            diagnostics_open: false,
            photo_sort: PhotoSort::default(),
            quarantine: Vec::new(),
            quarantine_note: String::new(),
            status: perf_note.clone(),
            meta: vec![None; n],
            meta_filter: MetaFilter::default(),
            admitted: vec![true; n],
            meta_open: None,
            caption_draft: String::new(),
            keyword_draft: String::new(),
            perf_note,
            theme_note: String::new(),
            await_resize: false,
            settle: 0,
            shot: None,
            reveal: None,
            fonts: None,
            display,
            render_nodes: Default::default(),
            at,
            windowed: config_window,
            panic_log: fotella_core::panic_log::log_path(fotella_core::panic_log::APP),
            exit_requested: false,
            exit_issued: false,
            initial_photo: None,
            shots: Default::default(),
            setup: None,
            updates: crate::update::UpdateController::new(None),
            toast: None,
            session_output_jobs: std::collections::HashSet::new(),
            toasted_output_jobs: std::collections::HashSet::new(),
            settings_search: String::new(),
            sidebar_open: true,
            window_focused: true,
            minimized: false,
            unfocused_since: None,
            idle_relieved: false,
            debounce_saves: false,
            prefs_dirty_at: None,
            perf_dirty_at: None,
            erase_hold: None,
            shell_focus: None,
            library_wake_registered: false,
        };
        g.updates = crate::update::UpdateController::new(
            g.config
                .performance
                .path
                .as_deref()
                .map(crate::update::UpdateController::state_path_beside),
        );
        // Read once, as the app starts: the overlay must be in before the
        // first preset is applied.
        g.refresh_folder_meta();
        if let Some(note) = g.config.prefs_path.as_deref().and_then(theme::load_beside) {
            if g.status.is_empty() {
                g.status = note.clone();
            }
            g.theme_note = note;
        }
        theme::apply_saved(g.prefs.theme, g.prefs.reduced_motion);
        theme::set_ui_style(g.prefs.ui_style);
        theme::set_window_focused(true);
        if let Some(lib) = g.config.library.as_ref() {
            if lib.set_wake_hook(Arc::new(notify_library_wake)) {
                g.library_wake_registered = true;
            }
        }
        if let Some(file) = g.config.viewer.clone() {
            if g.config.library.is_none() {
                // The viewer alone is the whole window: no session, no
                // library, no store, nothing written.
                g.viewer = Some(viewer::Viewer::open(&file, g.pipeline.slide_loader()));
                let os_theme = iced::system::theme().map(Message::OsTheme);
                return (g, os_theme);
            }
            // With a library the viewer opens over it, and Escape returns to
            // the library. A scripted or smoke run drives the library, so it
            // opens no viewer. Either way the photo is selected.
            g.initial_photo = Some(file.clone());
            if g.config.smoke || !g.config.edit_script.is_empty() {
                println!(
                    "EDIT viewer skipped=scripted-run photo={}",
                    file_name(&file)
                );
            } else {
                g.viewer = Some(viewer::Viewer::open(&file, g.pipeline.slide_loader()));
            }
        }
        // Asked once: a store that keeps no dates never will this session.
        if let Ok(None) = g.config.metadata.capture_months() {
            g.timeline_off = Some(timeline::NO_DATES);
        }
        if let Some(path) = g
            .config
            .library
            .as_ref()
            .and_then(|l| l.trash_journal_path())
        {
            g.attach_trash_journal(&path);
        }
        g.load_duplicates();
        g.load_folder_flags();
        g.refresh_conflicts();
        let _ = g.apply_meta_filter();
        g.refilter();
        g.load_albums();
        let restored = match session {
            Some(s) => g.restore(&s),
            None => Task::none(),
        };
        // After the restore, so the named photo wins over the saved one.
        let initial = g.select_initial_photo();
        let scale = window::latest()
            .and_then(window::scale_factor)
            .map(Message::ScaleFactor);
        let turns = Task::batch([g.read_rotations(paths.to_vec()), g.read_dates()]);
        let library = if g.config.library.is_some() {
            Task::done(Message::LibraryTick)
        } else {
            Task::none()
        };
        let output = if g.config.output.is_some() {
            Task::done(Message::OutputPoll)
        } else {
            Task::none()
        };
        let task = if g.config.library.is_some() && (g.smoke.is_some() || g.script.is_some()) {
            g.held_run = Some((g.smoke.take(), g.script.take()));
            Task::none()
        } else {
            g.start_script()
        };
        // Read what the live surface declares before deciding the display
        // path is managed; until then the display is an sRGB fallback.
        let surface = g.probe_surface();
        // Pair the UTF-16 halves of a non-BMP character typed through VK_PACKET
        // (remote desktop, emoji picker): winit alone drops it. Also install
        // the native macOS NSMenu after winit's applicationDidFinishLaunching:.
        let pairing = window::latest()
            .and_then(|id| {
                window::run(id, |w| {
                    crate::surrogate_input::install(w);
                    fotella_platform::macos_menu::install_macos_menu();
                })
            })
            .discard();
        let os_theme = iced::system::theme().map(Message::OsTheme);
        (
            g,
            Task::batch([
                turns, scale, surface, pairing, task, restored, initial, library, output, os_theme,
            ]),
        )
    }

    /// A scripted run's first step, once the entries it counts over are known.
    fn start_script(&mut self) -> Task<Message> {
        let n = self.config.entries.len();
        match self.script.as_ref().map(|s| s.front().cloned()) {
            Some(Some(EditStep::Open(i))) if i < n => {
                self.script.as_mut().map(VecDeque::pop_front);
                self.open(i)
            }
            // The photo the launch named, once selected, else item 0.
            Some(_) if n > 0 => self.open(self.selected.filter(|&i| i < n).unwrap_or(0)),
            // An empty library has no photo to open, so nothing would ever
            // call the script on: run its steps now, on the library screen.
            Some(_) => self.script_idle(),
            None => Task::none(),
        }
    }

    /// Select the photo the launch named, and scroll it into view, once the
    /// library lists it. Runs until it finds it; then never again.
    fn select_initial_photo(&mut self) -> Task<Message> {
        let Some(path) = self.initial_photo.as_ref() else {
            return Task::none();
        };
        let Some(i) = self.config.entries.iter().position(|e| &e.path == path) else {
            return Task::none();
        };
        self.initial_photo = None;
        self.select(i);
        // The status bar's facts, as a click on the photo reads them.
        let facts = self.read_facts(i);
        let Some(p) = self.pos_of(i) else {
            return facts;
        };
        if self.visible.width <= 0.0 {
            // The grid has not been laid out yet: reveal the photo once it
            // reports a width.
            self.reveal = Some(p);
            return facts;
        }
        let y = self.layout().scroll_to_reveal(
            self.visible.width,
            p,
            self.visible.top,
            self.visible.height,
        );
        Task::batch([
            facts,
            operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y }),
        ])
    }

    /// Read each photo's stored rotation off the window's thread.
    fn read_rotations(&self, paths: Vec<PathBuf>) -> Task<Message> {
        let edits = self.config.edits.clone();
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let turns = paths
                .into_iter()
                .filter_map(|p| edits.load(&p).ok().map(|s| turns_of(&s)).map(|t| (p, t)))
                .collect();
            let _ = tx.send(turns);
        });
        Task::perform(rx, |r| Message::Rotations(r.unwrap_or_default()))
    }

    /// Whether something open on screen is holding entry indices the user is
    /// working in. A new projection waits rather than closing it under them.
    fn library_adoption_blocked(&self) -> bool {
        self.lightbox.is_some()
            || self.props.is_some()
            || self.confirm_trash.is_some()
            || self.album_dialog.is_some()
            || self.rename.is_some()
            || self.new_folder.is_some()
            || self.meta_open.is_some()
            || self.print.is_some()
            || self.collage.is_some()
            || self.slideshow.is_some()
    }

    /// Adopt a new projection from the background library scan. The rows are
    /// the identity source and every entry-indexed field is rebuilt together;
    /// what the user sees is carried across by path, so a photo that survives
    /// keeps its thumbnail, rotation, metadata, selection and tray place.
    fn replace_library(
        &mut self,
        entries: Vec<Entry>,
        supplied_folders: Vec<Folder>,
    ) -> Task<Message> {
        let paths: Vec<PathBuf> = entries.iter().map(|entry| entry.path.clone()).collect();
        self.pipeline.replace_paths(paths);
        while self.results.try_recv().is_ok() {}
        let at: std::collections::HashMap<&std::path::Path, usize> = entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (entry.path.as_path(), i))
            .collect();
        let n = entries.len();
        let moved = |old: usize| {
            self.config
                .entries
                .get(old)
                .and_then(|entry| at.get(entry.path.as_path()).copied())
        };
        let (selected, anchor) = (self.selected.and_then(moved), self.anchor.and_then(moved));
        let selection: Vec<usize> = self.selection.iter().filter_map(|&i| moved(i)).collect();
        let held: Vec<usize> = self.held.iter().filter_map(|&i| moved(i)).collect();
        let folder_path = self
            .folder
            .and_then(|f| self.folders.get(f))
            .map(|folder| folder.path.clone());
        let (mut slots, mut strip) = (vec![Slot::Empty; n], vec![false; n]);
        let mut slot_ticks = vec![0u64; n];
        let (mut turns, mut turns_known) = (vec![0; n], vec![false; n]);
        let mut trashed = vec![false; n];
        let mut meta = vec![None; n];
        let mut known = vec![false; n];
        for (old, entry) in self.config.entries.iter().enumerate() {
            let Some(&new) = at.get(entry.path.as_path()) else {
                continue;
            };
            known[new] = true;
            // A loading slot belonged to the pipeline just replaced.
            if matches!(self.slots[old], Slot::Ready(_) | Slot::Failed) {
                slots[new] = self.slots[old].clone();
                slot_ticks[new] = self.slot_ticks.get(old).copied().unwrap_or(0);
            }
            strip[new] = self.strip[old];
            turns[new] = self.turns[old];
            turns_known[new] = self.turns_known[old];
            trashed[new] = self.trashed[old];
            meta[new] = self.meta[old].take();
        }
        let unread: Vec<PathBuf> = entries
            .iter()
            .enumerate()
            .filter(|(i, _)| !known[*i])
            .map(|(_, entry)| entry.path.clone())
            .collect();
        self.ready = slots.iter().filter(|s| matches!(s, Slot::Ready(_))).count();
        self.failed = slots.iter().filter(|s| matches!(s, Slot::Failed)).count();
        self.slot_bytes = slots.iter().map(slot_byte_cost).sum();
        self.slots = slots;
        self.slot_ticks = slot_ticks;
        self.strip = strip;
        self.turns = turns;
        self.turns_known = turns_known;
        self.trashed = trashed;
        self.meta = meta;
        self.selected = selected;
        self.anchor = anchor;
        self.selection = selection;
        self.held = held;
        self.config.entries = entries;
        self.config.folders = supplied_folders;
        self.folders = folders_covering(&self.config.folders, n);
        self.folder_of = vec![0; n];
        for (folder_index, folder) in self.folders.iter().enumerate() {
            for entry in folder.range.clone() {
                self.folder_of[entry] = folder_index;
            }
        }
        self.folder = folder_path.and_then(|path| self.folders.iter().position(|f| f.path == path));
        self.refresh_folder_meta();
        self.pending = 0;
        self.rank = (0..n).collect();
        self.admitted = vec![true; n];
        self.facts = None;
        self.picked = None;
        self.reveal = None;
        // Undo Delete is keyed by path, so it survives the new projection. A
        // stale row for a photo still in the Trash stays hidden.
        self.mark_pending_trashed();
        self.load_duplicates();
        self.load_folder_flags();
        if !self.library_snapshot.as_ref().is_some_and(|s| s.busy) {
            self.refresh_conflicts();
        }
        self.tree_reconcile();
        let _ = self.apply_meta_filter();
        self.refilter();
        self.request_visible();
        // WI-24: while a scan runs, the dates are read once it ends.
        let dates = if self.library_snapshot.as_ref().is_some_and(|s| s.busy) {
            self.date.needs_read = true;
            Task::none()
        } else {
            self.date.needs_read = false;
            self.read_dates()
        };
        Task::batch([self.read_rotations(unread), dates])
    }

    /// One poll of the library: start what is owed, adopt what arrived, and
    /// release a held scripted run once the first scan has landed.
    fn library_tick(&mut self) -> Task<Message> {
        let Some(surface) = self.config.library.clone() else {
            return Task::none();
        };
        if let Err(error) = surface.start_scan() {
            self.status = error;
        }
        let snapshot = surface.snapshot();
        if snapshot.revision != self.library_revision {
            self.library_revision = snapshot.revision;
            self.library_stale = self
                .config
                .entries
                .iter()
                .map(|entry| &entry.path)
                .ne(snapshot.entries.iter().map(|entry| &entry.path));
            let last = self.library_snapshot.as_ref().map(|s| s.status.as_str());
            if !snapshot.status.is_empty() && last != Some(snapshot.status.as_str()) {
                self.say(snapshot.status.clone());
            }
            self.library_snapshot = Some(snapshot.clone());
            self.mirror_watched_folders();
        }
        let mut tasks = Vec::new();
        if surface.take_focus_request() {
            tasks.push(self.drain_activation_requests());
        }
        // Rebuilding the grid costs a pipeline, so a running scan is adopted
        // about once a second and the last of it at once.
        let due = !snapshot.busy || self.library_adopted_at.elapsed() >= LIBRARY_ADOPT_EVERY;
        if self.library_stale && due && !self.library_adoption_blocked() {
            self.library_stale = false;
            self.library_adopted_at = Instant::now();
            tasks.push(self.replace_library(
                snapshot.entries.as_ref().clone(),
                snapshot.folders.as_ref().clone(),
            ));
        }
        if !snapshot.busy && self.date.needs_read && !self.library_stale {
            self.date.needs_read = false;
            self.refresh_conflicts();
            tasks.push(self.read_dates());
        }
        // Before a held script starts, so it opens the named photo.
        tasks.push(self.select_initial_photo());
        if !snapshot.busy && !self.library_stale {
            if let Some((smoke, script)) = self.held_run.take() {
                self.smoke = smoke;
                self.script = script;
                tasks.push(self.start_script());
                tasks.push(self.smoke_progress());
            }
        }
        Task::batch(tasks)
    }

    /// Bring the primary window to the foreground when a second instance
    /// hands off a `"FOCUS"` or path activation request.
    fn drain_activation_requests(&mut self) -> Task<Message> {
        let mode = if self.fullscreen {
            window::Mode::Fullscreen
        } else {
            window::Mode::Windowed
        };
        window::latest()
            .and_then(move |id| Task::batch([window::set_mode(id, mode), window::gain_focus(id)]))
    }

    /// Run one library operation. A refusal goes to the status line; on success
    /// the controller's own status says what happened, including nothing at
    /// all for a cancelled picker.
    /// Read the quarantine list again from the library.
    fn refresh_quarantine(&mut self) {
        self.quarantine = self
            .config
            .library
            .as_ref()
            .map(|surface| surface.quarantined_index_files())
            .unwrap_or_default();
    }

    fn library_op(
        &mut self,
        op: impl FnOnce(&dyn LibrarySurface) -> Result<(), String>,
    ) -> Task<Message> {
        let Some(surface) = self.config.library.clone() else {
            self.status = "No library is open".into();
            return Task::none();
        };
        if let Err(error) = op(surface.as_ref()) {
            self.say(error);
        }
        self.library_tick()
    }

    /// Await the surface's native dialog, then apply the pick. A cancel is
    /// `Ok(())`; every error reaches `LibraryOpDone`. A surface with no async
    /// dialog runs `fallback` (its sync `pick_*` method).
    fn library_pick_async(
        &mut self,
        kind: PickKind,
        apply: impl FnOnce(&dyn LibrarySurface, PathBuf) -> Result<(), String> + Send + 'static,
        fallback: impl FnOnce(&dyn LibrarySurface) -> Result<(), String> + Send + 'static,
    ) -> Task<Message> {
        let Some(surface) = self.config.library.clone() else {
            self.status = "No library is open".into();
            return Task::none();
        };
        Task::perform(
            async move {
                match surface.pick_dialog(kind) {
                    Some(dialog) => match dialog.await {
                        Some(path) => apply(surface.as_ref(), path),
                        None => Ok(()),
                    },
                    None => fallback(surface.as_ref()),
                }
            },
            Message::LibraryOpDone,
        )
    }

    /// Whether the window asks for a library tick on a timer (WI-11): a
    /// folder is watched and the frame tick is not already polling.
    fn library_watch_ticking(&self) -> bool {
        !self.library_polling()
            && self
                .library_snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.watching)
    }

    /// Whether the window has to keep polling the library.
    fn library_polling(&self) -> bool {
        self.config.library.is_some()
            && (self.library_stale
                || self.held_run.is_some()
                || self.library_snapshot.as_ref().is_none_or(|s| s.busy))
    }

    /// Apply a saved session to a freshly built gallery: the thumbnail
    /// size, the selected folder, full screen and the Edit screen's photo.
    /// A folder or photo that has moved or been deleted is not restored;
    /// the library opens whole, and the status line says why only when a
    /// saved folder is gone.
    fn restore(&mut self, s: &crate::prefs::Session) -> Task<Message> {
        let mut tasks = Vec::new();
        if let Some(c) = s.thumbnail_size.filter(|c| c.is_finite()) {
            self.cell = c.clamp(CELL_MIN, CELL_MAX);
        }
        if let Some(saved) = &s.folder {
            let found = self
                .folders
                .iter()
                .position(|f| &f.path == saved && !f.path.as_os_str().is_empty() && f.path.is_dir())
                .filter(|&f| self.folder_library_count(f) > 0);
            match found {
                Some(f) => {
                    self.folder = Some(f);
                    tasks.push(self.scroll_to_folder());
                }
                None => {
                    self.status = format!(
                        "The last folder, {}, is no longer in this library; showing every folder",
                        saved.display()
                    )
                }
            }
        }
        if s.fullscreen {
            self.fullscreen = true;
            tasks.push(
                window::latest().and_then(|id| window::set_mode(id, window::Mode::Fullscreen)),
            );
        }
        if s.view == fotella_core::SessionView::Edit {
            // Only a photo the grid shows, so no hidden photo is focused.
            let shown = s.photo.as_ref().and_then(|p| {
                self.shown
                    .iter()
                    .copied()
                    .find(|&i| &self.config.entries[i].path == p && p.is_file())
            });
            if let Some(i) = shown {
                tasks.push(self.open(i));
            }
        }
        Task::batch(tasks)
    }

    /// The `pointer` verb's line; see [`EditStep::Pointer`]. Window points
    /// are logical, from the window's content top left. The grid's top is
    /// the one the rail's menus are placed by: below the menu bar, the
    /// toolbar and their hairlines.
    fn print_pointer(&self) {
        println!("{}", self.pointer_line());
    }

    /// The window point at the centre of the empty state's action button:
    /// its column is centred in the grid area under the search banner, the
    /// message, the spacing, then the button.
    fn empty_action_at(&self) -> (f32, f32) {
        let m = &self.metrics;
        let line = m.text.body * 1.3;
        // The "Showing ..." banner a search puts above the grid: a row of
        // body text and a button padded `pad * 0.25`, padded `pad * 0.5`.
        let banner = if self.search.trim().is_empty() {
            0.0
        } else {
            line + m.pad * 1.5
        };
        let top = m.menu_h + m.toolbar_h + 2.0 * m.hairline + banner;
        // The grid area starts a gutter before the first thumbnail column.
        let left = self.content_x() - m.gutter;
        let bottom = self.window.height - m.strip_h - m.tray_h;
        (
            left + (self.window.width - left) / 2.0,
            top + (bottom - top) / 2.0 + (line + m.pad * 2.0) / 2.0,
        )
    }

    /// The grid's content width: as the grid last reported it, or before
    /// its first report (the library just shown), as the body lays it out:
    /// the window less the rail, the divider and a gutter each side.
    fn grid_width(&self) -> f32 {
        if self.visible.width > 0.0 {
            self.visible.width
        } else {
            (self.window.width - self.content_x() - self.metrics.gutter).max(0.0)
        }
    }

    fn pointer_line(&self) -> String {
        let m = &self.metrics;
        let top = m.menu_h + m.toolbar_h + 2.0 * m.hairline;
        let layout = self.layout();
        let width = self.grid_width();
        let left = self.content_x();
        let half = self.cell / 2.0;
        let at = |pos: usize| {
            let (x, y) = layout.cell_origin(width, pos);
            format!(
                "{:.1}:{:.1}",
                left + x + half,
                top + y - self.visible.top + half
            )
        };
        let thumbs: Vec<String> = (0..self.shown.len().min(4)).map(at).collect();
        let header = layout.section_top(width, 0).map_or("none".into(), |y| {
            format!(
                "{:.1}:{:.1}",
                left + 2.5 * self.cell,
                top + y - self.visible.top + m.header_h / 2.0
            )
        });
        let focus_y = self
            .selected
            .and_then(|i| self.pos_of(i))
            .map_or("none".into(), |p| {
                let (_, y) = layout.cell_origin(width, p);
                format!("{:.1}:{:.1}", y, y + self.cell)
            });
        let (target, ctx) = match self.menu {
            Some(MenuId::Context(t)) => (
                match t {
                    ContextTarget::Thumb(i) => format!("thumb:{}", self.pos_of(i).unwrap_or(i)),
                    ContextTarget::FolderHeader(f) => format!("header:{f}"),
                    ContextTarget::RailRow(f) => format!("rail:{f}"),
                },
                format!("{:.1}x{:.1}", self.context_at.x, self.context_at.y),
            ),
            _ => ("none".into(), "0x0".into()),
        };
        let selection: Vec<String> = self.selected_set().iter().map(usize::to_string).collect();
        let empty = self
            .empty_state()
            .map_or("none".into(), |(_, action, _, _)| action.replace(' ', "_"));
        let (ex, ey) = self.empty_action_at();
        format!(
            "EDIT pointer menu={} target={target} ctx={ctx} focus={} selection={} shown={} scroll_top={:.1} \
             view_h={:.1} focus_y={focus_y} search={} empty={empty} window={}x{} cell={} header_h={} \
             thumbs={} header0={header} rail0={:.1}:{:.1} empty_at={ex:.1}:{ey:.1}",
            self.menu.map_or("none", MenuId::key),
            self.selected.and_then(|i| self.pos_of(i)).map_or("none".into(), |p| p.to_string()),
            if selection.is_empty() { "none".into() } else { selection.join(";") },
            self.shown.len(),
            self.visible.top,
            self.visible.height,
            self.search.trim().replace(' ', "_"),
            self.window.width,
            self.window.height,
            self.cell,
            m.header_h,
            thumbs.join(";"),
            self.rail_width() / 2.0,
            top + m.row_h * 1.5 - self.rail_scroll,
        )
    }

    /// What the next launch restores, from the state now.
    fn session(&self) -> crate::prefs::Session {
        let open = self.lightbox.as_ref().and_then(|_| self.current());
        crate::prefs::Session {
            window: self.at.map(|p| fotella_core::WindowFrame {
                x: p.x,
                y: p.y,
                width: self.windowed.width,
                height: self.windowed.height,
            }),
            fullscreen: self.fullscreen,
            folder: self
                .folder
                .map(|f| self.folders[f].path.clone())
                .filter(|p| !p.as_os_str().is_empty()),
            view: if open.is_some() {
                fotella_core::SessionView::Edit
            } else {
                fotella_core::SessionView::Library
            },
            photo: open.map(|i| self.config.entries[i].path.clone()),
            thumbnail_size: Some(self.cell),
            import_destination: self.import.remembered.0.clone(),
            import_pattern: self.import.remembered.1.clone(),
            folder_view_tree: self.tree.on,
            expanded_folders: self.tree.expanded.iter().cloned().collect(),
            folder_view: self.tree.view,
            export: self.export_prefs.clone(),
            email: self.email_prefs.clone(),
            slideshow: self.slideshow_prefs,
            file_types: self.file_types,
            import: self.import_prefs,
        }
    }

    /// Save [`Gallery::session`] beside the preferences, unless this is a
    /// scripted run or the preferences are kept for the session only. A
    /// failed save is printed, as the app is closing.
    fn save_session(&self) {
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        if let Some(path) = &self.config.prefs_path {
            if let Err(e) = crate::prefs::save_session(path, &self.session()) {
                eprintln!("session: could not save to {}: {e}", path.display());
            }
        }
    }

    /// Help > Show the Error Log: live only when the panic log holds a
    /// record, and then it reveals the file and states the last record.
    pub(super) fn error_log_entry(&self) -> (Option<Message>, &'static str) {
        let Some(path) = &self.panic_log else {
            return (
                None,
                "There is no log location: no home directory was found",
            );
        };
        match fotella_core::panic_log::last_record(path) {
            Ok(Some(_)) => (Some(Message::ErrorLog), ""),
            Ok(None) => (
                None,
                "No error has been recorded; the log is written when one happens",
            ),
            Err(_) => (None, "The error log cannot be read"),
        }
    }

    /// Reveal the panic log and state its last record in the status line.
    fn show_error_log(&mut self) {
        let Some(path) = self.panic_log.clone() else {
            return;
        };
        self.status = match fotella_core::panic_log::last_record(&path) {
            Ok(Some(r)) => {
                let shown = self.desk.reveal(std::slice::from_ref(&path));
                let said = r.text.lines().take(2).collect::<Vec<_>>().join(" ");
                let of = if r.records == 1 {
                    String::new()
                } else {
                    format!(" (last of {})", r.records)
                };
                match shown {
                    Ok(()) => format!("Last recorded error{of}: {said}"),
                    Err(e) => format!(
                        "Last recorded error{of}: {said}. Could not reveal {}: {e}",
                        path.display()
                    ),
                }
            }
            Ok(None) => "No error has been recorded".to_owned(),
            Err(e) => format!("Could not read {}: {e}", path.display()),
        };
    }

    fn layout(&self) -> Sections {
        self.layout_at(self.cell)
    }

    /// The grid's layout at cell size `cell`, with this window's header and,
    /// if captions are on, room for them.
    fn layout_at(&self, cell: f32) -> Sections {
        let caption = if self.prefs.caption_mode != CaptionMode::None {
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

    /// Thumbnail cache byte budget for Guided Import, aligned with
    /// `MemoryGovernor::thumbnail_share_bytes()`.
    pub(super) fn import_thumb_budget_bytes(&self) -> u64 {
        if let Some(d) = self.config.display.as_ref() {
            d.governor.thumbnail_share_bytes().max(SLOT_BUDGET_MIN)
        } else {
            self.slot_budget_bytes.max(SLOT_BUDGET_MIN)
        }
    }

    /// Progress (`0.0..=1.0`) of an active hold-to-confirm press on `shoot`.
    pub(super) fn erase_hold_progress(&self, shoot: &str) -> Option<f32> {
        let (active, started) = self.erase_hold.as_ref()?;
        if active != shoot {
            return None;
        }
        Some((started.elapsed().as_secs_f32() / ERASE_HOLD_DURATION.as_secs_f32()).clamp(0.0, 1.0))
    }

    /// Flush any debounced presentation or performance edits atomically to disk.
    fn flush_settings(&mut self) {
        if self.prefs_dirty_at.take().is_some() {
            if let Some(path) = &self.config.prefs_path {
                if let Err(e) = self.prefs.save(path) {
                    self.status = format!("Preferences could not save to {}: {e}", path.display());
                }
            }
        }
        if self.perf_dirty_at.take().is_some() {
            if let Some(path) = &self.config.performance.path {
                if let Err(e) = fotella_core::Settings::save_performance(path, &self.perf) {
                    self.perf_note = format!("Could not save to {}: {e}.", path.display());
                }
            }
        }
    }

    /// Set the presentation preferences, save (or debounce in live mode), and say what happened.
    fn set_prefs(&mut self, p: Presentation) -> Task<Message> {
        let t = self.relayout(|g| g.prefs = p);
        let saved = match &self.config.prefs_path {
            None => "session only".to_owned(),
            Some(_) if self.debounce_saves => {
                self.prefs_dirty_at = Some(Instant::now());
                "queued".to_owned()
            }
            Some(path) => match p.save(path) {
                Ok(()) => format!("saved to {}", path.display()),
                Err(e) => format!("could not save to {}: {e}", path.display()),
            },
        };
        if self.script.is_some() {
            println!(
                "EDIT prefs labels={} captions={} {saved}",
                on_off(p.labels),
                on_off(p.caption_mode != CaptionMode::None)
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
                self.config.edits.set_backend(b);
                if let Some(d) = self.display.as_mut() {
                    d.set_request(b);
                }
                let sel = next.backend_selection();
                format!(
                    "{} requested. {} The backend report lists each render node as CPU.",
                    backend_name(b),
                    sel.status_line()
                )
            }
            PerfSet::Budget(mb) => {
                next.memory_budget_mb = mb.unwrap_or(self.perf_default.memory_budget_mb).max(1);
                let result = self
                    .config
                    .loader
                    .set_memory_budget_mb(next.memory_budget_mb);
                if let Some(d) = self.config.display.as_ref() {
                    self.slot_budget_bytes = slot_budget_for_governor(&d.governor);
                } else if result.is_ok() {
                    let budget_bytes = next.memory_budget_mb.saturating_mul(fotella_core::MIB);
                    self.slot_budget_bytes = (budget_bytes / fotella_core::THUMBNAIL_SHARE_DIVISOR)
                        .clamp(SLOT_BUDGET_MIN, SLOT_BUDGET_MAX);
                }
                self.evict();
                match result {
                    Ok(()) => format!(
                        "Pixel-pipeline budget now {} MiB; thumbnails receive {} MiB, applied at once.",
                        next.memory_budget_mb,
                        next.memory_budget_mb / fotella_core::THUMBNAIL_SHARE_DIVISOR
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
            Some(_) if self.debounce_saves => {
                self.perf_dirty_at = Some(Instant::now());
                String::new()
            }
            // The file the presentation preferences share: keep them.
            Some(path) => match fotella_core::Settings::save_performance(path, &self.perf) {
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
            PanelRow::UiStyle => {
                let next = match self.prefs.ui_style {
                    fotella_core::UiStyle::ClassicPicasa => fotella_core::UiStyle::DarkroomGallery,
                    fotella_core::UiStyle::DarkroomGallery => fotella_core::UiStyle::ClassicPicasa,
                };
                Message::UiStyle(next)
            }
            PanelRow::Labels => Message::Labels(!self.prefs.labels),
            PanelRow::Captions => {
                Message::Captions(self.prefs.caption_mode != CaptionMode::Filename)
            }
            PanelRow::Theme => {
                const ORDER: [ThemeChoice; 5] = [
                    ThemeChoice::Auto,
                    ThemeChoice::ClassicLight,
                    ThemeChoice::Dark,
                    ThemeChoice::Pro,
                    ThemeChoice::Oled,
                ];
                let at = ORDER
                    .iter()
                    .position(|&c| c == self.prefs.theme)
                    .unwrap_or(0);
                let to = if up { (at + 1) % 5 } else { (at + 4) % 5 };
                Message::ThemeChoice(ORDER[to])
            }
            PanelRow::Motion => {
                const ORDER: [MotionChoice; 3] =
                    [MotionChoice::Auto, MotionChoice::On, MotionChoice::Off];
                let at = ORDER
                    .iter()
                    .position(|&c| c == self.prefs.reduced_motion)
                    .unwrap_or(0);
                let to = if up { (at + 1) % 3 } else { (at + 2) % 3 };
                Message::MotionChoice(ORDER[to])
            }
            PanelRow::Backend => {
                // GPU is not available in this build, so the keys move
                // between the two real choices only.
                const ORDER: [ComputeBackend; 2] = [ComputeBackend::Auto, ComputeBackend::Cpu];
                let at = ORDER
                    .iter()
                    .position(|&b| b == self.perf.backend)
                    .unwrap_or(0);
                // Two choices: either direction flips to the other one.
                Message::Perf(PerfSet::Backend(ORDER[(at + 1) % 2]))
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
            PanelRow::EmailSize => {
                let sizes = fotella_core::EmailPrefs::SIZES;
                let at = sizes
                    .iter()
                    .position(|&s| s == self.email_prefs.size)
                    .unwrap_or(1);
                let n = sizes.len();
                Message::EmailSize(sizes[if up { (at + 1) % n } else { (at + n - 1) % n }])
            }
            PanelRow::SlideshowLoop => Message::SlideshowLoop(!self.slideshow_prefs.loop_show),
            PanelRow::DetectDuplicates => {
                Message::DetectDuplicates(!self.import_prefs.detect_duplicates)
            }
            PanelRow::FileType(kind) => Message::FileType(kind, !self.file_types.get(kind)),
            PanelRow::WatchedFolders => {
                return self
                    .config
                    .library
                    .as_ref()
                    .map(|_| Message::LibraryAddFolder);
            }
            PanelRow::Screenshots => {
                if !crate::screenshot::SUPPORTED {
                    return None;
                }
                Message::Screenshot(crate::screenshot::ScreenshotMsg::Enabled(
                    !self.shots.settings.hotkey_enabled,
                ))
            }
            PanelRow::Setup => Message::OpenSetupWizard,
            PanelRow::Updates => Message::Update(crate::update::UpdateMsg::AutoCheck(
                !self.updates.state.auto_check,
            )),
            PanelRow::Diagnostics => Message::ToggleDiagnostics,
            PanelRow::Close => Message::Panel(false),
        })
    }

    /// Move the keyboard to row `to` and bring it into view, by its place among
    /// the rows of its tab, since the active tab's body scrolls. A mouse press
    /// does not scroll: the row it hit is already showing.
    fn panel_step(&mut self, to: usize) -> Task<Message> {
        let row = PanelRow::ALL[to];
        let tab = row.tab();
        let tab_rows: Vec<PanelRow> = PanelRow::ALL
            .iter()
            .copied()
            .filter(|r| r.tab() == tab)
            .collect();
        let tab_pos = tab_rows.iter().position(|&r| r == row).unwrap_or(0);
        let y = if tab_rows.len() <= 1 {
            0.0
        } else {
            tab_pos as f32 / (tab_rows.len() - 1) as f32
        };
        let focus = self.update(Message::PanelFocus(row));
        Task::batch([
            focus,
            operation::snap_to(PANEL_SCROLL_ID, RelativeOffset { x: 0.0, y }),
        ])
    }

    /// The settings panel's keys: Up/Down and Tab/Shift+Tab move between rows,
    /// Left and Right (or Space and Enter) change the focused one, D restores
    /// its default, and Escape closes the panel.
    fn panel_key(&mut self, row: PanelRow, key: &Key, shift: bool) -> Task<Message> {
        let query = self.settings_search.trim().to_ascii_lowercase();
        let rows: Vec<PanelRow> = if query.is_empty() {
            PanelRow::ALL.to_vec()
        } else {
            let matched: Vec<PanelRow> = PanelRow::ALL
                .iter()
                .copied()
                .filter(|r| r.search_text().to_ascii_lowercase().contains(&query))
                .collect();
            if matched.is_empty() {
                vec![PanelRow::Close]
            } else {
                matched
            }
        };
        let at = rows.iter().position(|&r| r == row).unwrap_or(0);
        let n = rows.len();
        let step_to = |g: &mut Self, idx: usize| {
            let next_row = rows[idx];
            let global_idx = PanelRow::ALL
                .iter()
                .position(|&r| r == next_row)
                .unwrap_or(0);
            g.panel_step(global_idx)
        };
        let change = match key {
            Key::Named(Named::Escape) => return self.update(Message::Panel(false)),
            Key::Named(Named::ArrowUp) => return step_to(self, (at + n - 1) % n),
            Key::Named(Named::Tab) if shift || self.modifiers.shift() => {
                return step_to(self, (at + n - 1) % n);
            }
            Key::Named(Named::ArrowDown | Named::Tab) => return step_to(self, (at + 1) % n),
            Key::Named(Named::ArrowRight | Named::Space | Named::Enter) => self.nudge(row, true),
            Key::Named(Named::ArrowLeft) => self.nudge(row, false),
            Key::Character(c) if c.eq_ignore_ascii_case("d") => match row {
                PanelRow::UiStyle => Some(Message::UiStyle(Presentation::default().ui_style)),
                PanelRow::Labels => Some(Message::Labels(Presentation::default().labels)),
                PanelRow::Captions => {
                    Some(Message::CaptionMode(Presentation::default().caption_mode))
                }
                PanelRow::Theme => Some(Message::ThemeChoice(Presentation::default().theme)),
                PanelRow::Motion => Some(Message::MotionChoice(
                    Presentation::default().reduced_motion,
                )),
                PanelRow::Backend => {
                    Some(Message::Perf(PerfSet::Backend(self.perf_default.backend)))
                }
                PanelRow::Budget => Some(Message::Perf(PerfSet::Budget(None))),
                PanelRow::Workers => Some(Message::Perf(PerfSet::Workers(None))),
                PanelRow::EmailSize => {
                    Some(Message::EmailSize(fotella_core::EmailPrefs::default().size))
                }
                PanelRow::SlideshowLoop => Some(Message::SlideshowLoop(
                    fotella_core::SlideshowPrefs::default().loop_show,
                )),
                PanelRow::DetectDuplicates => Some(Message::DetectDuplicates(
                    fotella_core::ImportPrefs::default().detect_duplicates,
                )),
                PanelRow::FileType(kind) => Some(Message::FileType(
                    kind,
                    fotella_core::FileTypes::default().get(kind),
                )),
                PanelRow::WatchedFolders
                | PanelRow::Screenshots
                | PanelRow::Setup
                | PanelRow::Updates
                | PanelRow::Diagnostics
                | PanelRow::Close => None,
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
        for row in self.backend_rows() {
            println!("EDIT {step} node {row}");
        }
        for row in self.display_rows() {
            println!("EDIT {step} display {row}");
        }
    }

    /// Read the live window's surface declaration. iced configures the
    /// swapchain on its first present, so a read at startup can see the
    /// layer's defaults; it is read again after each lightbox render, and
    /// the path changes only when the verdict does.
    fn probe_surface(&self) -> Task<Message> {
        if self.display.is_none() {
            return Task::none();
        }
        window::latest()
            .and_then(|id| window::run(id, |w| crate::surface::probe(w)))
            .map(Message::Surface)
    }

    /// The display path's backend rows, for the panel and the `perf` verb.
    pub(super) fn display_rows(&self) -> Vec<String> {
        self.display
            .as_ref()
            .map_or_else(crate::display::unconfigured_rows, |d| d.rows())
    }

    /// The backend report: one row per node of the last preview render and
    /// of the last export, each as its executor recorded it, then the GPU
    /// memory those nodes used and the thumbnail pipeline's backend.
    pub(super) fn backend_rows(&self) -> Vec<String> {
        let mut rows = Vec::new();
        if self.render_nodes.nodes.is_empty() {
            rows.push("Preview: no render yet in this session".to_string());
        } else {
            if let Some(run) = self.render_nodes.run {
                rows.push(format!(
                    "Preview run {run}: rows below as the version 2 executor recorded them"
                ));
            }
            rows.extend(self.render_nodes.rows());
        }
        let export = self.config.edits.last_backend_record();
        match &export {
            Some(r) => rows.extend(r.rows()),
            None => rows.push("Export: none yet in this session".to_string()),
        }
        let mut gpu = self.render_nodes.gpu_memory();
        if let Some(e) = export.as_ref().map(|r| r.gpu_memory()) {
            gpu.requested_bytes += e.requested_bytes;
            gpu.padding_estimate_bytes += e.padding_estimate_bytes;
        }
        rows.push(format!(
            "GPU memory: {} bytes of buffers requested (exact) and {} bytes of driver padding and pipeline \
             and bind group allowance, leased together (device memory only; covers every reading taken on \
             Apple M4, Metal, wgpu 27.0.1; an estimate on any other device)",
            gpu.requested_bytes, gpu.padding_estimate_bytes
        ));
        let sel = self.perf.backend_selection();
        rows.push(match sel.fallback_reason {
            Some(why) => format!("Thumbnails: CPU (fallback: {why})"),
            None => "Thumbnails: CPU".to_string(),
        });
        rows
    }

    /// The library's photos: every entry not moved to the Trash, ascending.
    /// Every count of the library, and Export Album, reads this, so none
    /// counts a photo the grid can no longer show.
    fn library_photos(&self) -> Vec<usize> {
        (0..self.config.entries.len())
            .filter(|&i| !self.trashed[i])
            .collect()
    }

    /// The library's count as the user reads it: the untrashed photos, or,
    /// with a filter narrowing the grid, `n of total` as a folder header
    /// states it. The title and the unselected status line both read this.
    fn library_count_line(&self) -> String {
        let total = self.library_count(0..self.config.entries.len());
        self.count_of(self.shown.len(), total)
    }

    /// Whether a search is narrowing the grid.
    fn searching(&self) -> bool {
        !self.search.trim().is_empty()
    }

    /// Whether any filter predicate is active on the grid.
    pub(super) fn any_filter_active(&self) -> bool {
        self.searching()
            || self.album.is_some()
            || self.meta_filter.starred_only
            || self.dupes_only
            || self.date.filter.is_some()
            || !self.show_small
            || (self.tree.on && self.tree.node.is_some())
    }

    /// Active filter chips shown above the grid: `(label, clear_message, tooltip)`.
    pub(super) fn active_filter_chips(&self) -> Vec<(String, Message, String)> {
        let mut chips = Vec::new();
        if self.meta_filter.starred_only {
            chips.push((
                "Starred".to_owned(),
                Message::StarredOnly(false),
                "Clear starred filter".to_owned(),
            ));
        }
        if self.dupes_only {
            chips.push((
                "Duplicates".to_owned(),
                Message::DuplicatesOnly(false),
                "Clear duplicates filter".to_owned(),
            ));
        }
        if let Some(f) = self.date.filter {
            chips.push((
                format!("Date Range: {}", f.label()),
                Message::Date(DateMsg::Reset),
                self.date_banner()
                    .unwrap_or_else(|| "Clear date range filter".to_owned()),
            ));
        }
        if let Some(token) = &self.album {
            chips.push((
                format!("Album: {}", self.album_title(token)),
                Message::PickAlbum(None),
                "Clear album filter".to_owned(),
            ));
        }
        if self.tree.on {
            if let Some(node) = &self.tree.node {
                let name = node
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| node.display().to_string());
                chips.push((
                    format!("Folder: {name}"),
                    Message::Tree(TreeMsg::Clear),
                    format!("Clear folder filter ({})", node.display()),
                ));
            }
        }
        if !self.show_small {
            chips.push((
                "Hide Small".to_owned(),
                Message::SmallPictures(true),
                "Show small pictures again".to_owned(),
            ));
        }
        if self.searching() {
            chips.push((
                format!("Search: \"{}\"", self.search.trim()),
                Message::Search(String::new()),
                self.search_banner()
                    .unwrap_or_else(|| "Clear search query".to_owned()),
            ));
        }
        chips
    }

    /// A shown count against its total: `n of total photos` whenever any
    /// filter is active (or hidden photos reduce the shown count), plain
    /// `N photos` otherwise.
    fn count_of(&self, n: usize, total: usize) -> String {
        if self.any_filter_active() || n < total {
            format!("{n} of {}", photos(total))
        } else {
            photos(n)
        }
    }

    /// The search banner's text, or `None` with no search active.
    fn search_banner(&self) -> Option<String> {
        if !self.searching() {
            return None;
        }
        Some(format!(
            "Showing matching \"{}\": {}",
            self.search.trim(),
            self.library_count_line()
        ))
    }

    /// The window title: the app's title and the library count, recounted
    /// on every delete, undo and search rather than fixed at launch.
    fn window_title(&self) -> String {
        if self.config.title.is_empty() {
            return String::new();
        }
        format!("{} ({})", self.config.title, self.library_count_line())
    }

    /// How many of the entries in `range` are library photos.
    fn library_count(&self, range: Range<usize>) -> usize {
        range.filter(|&i| !self.trashed[i]).count()
    }

    /// The grid position showing entry `i`, if it is shown.
    fn pos_of(&self, i: usize) -> Option<usize> {
        let rank = &self.rank;
        self.shown.binary_search_by_key(&rank[i], |&j| rank[j]).ok()
    }

    /// Recompute what the grid shows from the search field. Every folder
    /// stays in the grid; selecting one scrolls to it instead.
    fn refilter(&mut self) {
        let q = self.search.trim().to_lowercase();
        let mut shown: Vec<usize> = (0..self.config.entries.len())
            .filter(|&i| {
                let e = &self.config.entries[i];
                !self.trashed[i]
                    && self.admitted[i]
                    && self.tree_admits(i)
                    && self.folder_listed(self.folder_of[i])
                    && self.date_admits(i)
                    && (self.show_small || !self.too_small(&e.path))
                    && (!self.dupes_only
                        || self.dupes.as_ref().is_some_and(|d| d.contains(&e.path)))
                    && match &self.found {
                        // The store's one answer covers caption, keywords,
                        // file name and album title.
                        Some(set) => set.contains(&e.path),
                        None => {
                            q.is_empty()
                                || e.caption.to_lowercase().contains(&q)
                                || file_name(&e.path).to_lowercase().contains(&q)
                        }
                    }
            })
            .collect();
        let rank = &self.rank;
        shown.sort_by_key(|&i| rank[i]);
        self.shown = shown;
        // A photo the search hides leaves the range or Select All set, so
        // nothing unseen is held, marked or exported with it.
        let (shown, rank) = (&self.shown, &self.rank);
        self.selection
            .retain(|&i| shown.binary_search_by_key(&rank[i], |&j| rank[j]).is_ok());
        // The one selection rule: the selection is always shown. A focus the
        // search hides moves to the first shown photo left in the selection,
        // or, with none left, nothing is selected. Every path that reads the
        // selection (tray, Hold, Mark Strip, Edit View, Enter, the status
        // line) reads this state, so none can reach a hidden photo.
        if self.lightbox.is_none() {
            if let Some(f) = self.selected.filter(|&i| self.pos_of(i).is_none()) {
                match self.selection.first().copied() {
                    Some(next) => self.focus(next),
                    None => (self.selected, self.picked) = (None, None),
                }
                if self.anchor == Some(f) {
                    self.anchor = self.selected;
                }
            }
        }
        self.check_conflicts();
        self.sections.clear();
        for &i in &self.shown {
            let f = self.folder_of[i];
            match self.sections.last_mut() {
                Some((last, count)) if *last == f => *count += 1,
                _ => self.sections.push((f, 1)),
            }
        }
    }

    /// The scroll offset that puts folder `f`'s header at the top of the
    /// grid, held within the grid's scroll range. `None` when a search hides
    /// every photo in it.
    fn folder_scroll_y(&self, f: usize) -> Option<f32> {
        let section = self.sections.iter().position(|&(s, _)| s == f)?;
        // Before the grid first reports its size, the canvas beside the rail.
        let width = if self.visible.width > 0.0 {
            self.visible.width
        } else {
            self.metrics.canvas_w(self.rail_width()) - 2.0 * self.metrics.gutter
        };
        let layout = self.layout();
        let top = layout.section_top(width, section)?;
        let room = (layout.content_height(width) - self.visible.height).max(0.0);
        Some(top.min(room))
    }

    /// A still whose longer edge is under [`SMALL_EDGE`], by its header. A
    /// photo not measured, or not measurable, is not small.
    fn too_small(&self, path: &std::path::Path) -> bool {
        matches!(self.sizes.get(path), Some(Some((w, h))) if (*w).max(*h) < SMALL_EDGE)
    }

    /// Turn Small Pictures on or off. Off starts reading the headers of the
    /// photos not yet measured, on one thread off the window's; the grid
    /// drops each small one as its size arrives.
    fn small_pictures(&mut self, on: bool) {
        self.show_small = on;
        if !on {
            self.measure_missing();
        }
        self.refilter();
        self.request_visible();
    }

    /// Start reading the headers of the photos not yet measured, on one
    /// thread off the window's, unless a read is already running.
    fn measure_missing(&mut self) {
        if self.measuring.is_some()
            || self
                .config
                .entries
                .iter()
                .all(|e| self.sizes.contains_key(&e.path))
        {
            return;
        }
        let todo: Vec<PathBuf> = self
            .config
            .entries
            .iter()
            .map(|e| e.path.clone())
            .filter(|p| !self.sizes.contains_key(p))
            .collect();
        if todo.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let loader = self.config.loader.clone();
        std::thread::spawn(move || {
            for p in todo {
                let size = loader.info(&p).dimensions;
                if tx.send((p, size)).is_err() {
                    return;
                }
            }
        });
        self.measuring = Some(rx);
    }

    /// Get what the caption mode shows ready: the sizes for Resolution, and
    /// the stored caption and keywords of the photos on screen for Caption
    /// and Tags (each read once; a read fails to the default and says so).
    fn fill_caption_inputs(&mut self) {
        match self.prefs.caption_mode {
            CaptionMode::Resolution => self.measure_missing(),
            CaptionMode::Caption | CaptionMode::Tags if self.visible.width > 0.0 => {
                let on_screen = self.layout().visible_items(
                    self.visible.width,
                    self.visible.top,
                    self.visible.height,
                    0,
                );
                for p in on_screen {
                    if let Some(&i) = self.shown.get(p) {
                        self.ensure_meta(i);
                    }
                }
            }
            _ => {}
        }
    }

    /// Take in the header sizes read so far.
    fn measure_pump(&mut self) {
        let Some(rx) = self.measuring.as_ref() else {
            return;
        };
        let mut got = false;
        loop {
            match rx.try_recv() {
                Ok((p, size)) => {
                    self.sizes.insert(p, size);
                    got = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.measuring = None;
                    break;
                }
            }
        }
        if got && !self.show_small {
            self.refilter();
            self.request_visible();
        }
    }

    /// Scroll the grid to the selected folder, as the legacy app does.
    fn scroll_to_folder(&mut self) -> Task<Message> {
        match self.folder.and_then(|f| self.folder_scroll_y(f)) {
            Some(y) => {
                self.visible.top = y;
                self.request_visible();
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
            }
            None => Task::none(),
        }
    }

    /// Apply a filter change and start the grid from the top.
    fn filter_changed(&mut self) -> Task<Message> {
        // A refused search keeps the grid as it was.
        if !self.ask_search() {
            return Task::none();
        }
        self.refilter();
        self.request_visible();
        operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y: 0.0 })
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::LibraryTick => self.library_tick(),
            Message::FolderManager(open) => {
                self.folder_manager = open;
                if open {
                    if let Some(surface) = &self.config.library {
                        surface.reread();
                    }
                    return self.library_tick();
                }
                Task::none()
            }
            Message::GuidedImport(open) => {
                self.guided_import = open;
                self.import.source = None;
                self.import.erase_ask = None;
                if open {
                    return self.update(Message::LibraryRefreshSources);
                }
                Task::none()
            }
            Message::PicasaImportPick => {
                let Some(surface) = self.config.library.clone() else {
                    self.say(PICASA_IMPORT_OFF.into());
                    return Task::none();
                };
                Task::perform(
                    async move {
                        let db3 = match surface.pick_dialog(PickKind::PicasaDb3) {
                            Some(dialog) => Ok(dialog.await),
                            None => surface.pick_picasa_db3(),
                        };
                        db3.and_then(|db3| db3.map(|d| surface.picasa_preview(&d)).transpose())
                    },
                    Message::PicasaImportPicked,
                )
            }
            Message::PicasaImportPicked(res) => {
                match res {
                    Ok(Some(report)) => self.picasa_import = Some((report, false)),
                    Ok(None) => {}
                    Err(error) => self.say(error),
                }
                Task::none()
            }
            Message::PicasaImportApply => {
                let (Some(surface), Some((report, false))) =
                    (self.config.library.clone(), self.picasa_import.clone())
                else {
                    return Task::none();
                };
                match surface.picasa_apply(&report.db3) {
                    Ok(done) => {
                        self.status = format!(
                            "Picasa import: {} fields and memberships written",
                            done.writes()
                        );
                        self.picasa_import = Some((done, true));
                    }
                    Err(error) => self.say(error),
                }
                self.library_tick()
            }
            Message::PicasaImportClose => {
                self.picasa_import = None;
                Task::none()
            }
            Message::PicasaImportUndo => {
                let Some(surface) = self.config.library.clone() else {
                    return Task::none();
                };
                match surface.picasa_undo() {
                    Ok(said) => self.status = said,
                    Err(error) => self.say(error),
                }
                self.library_tick()
            }
            Message::LibraryAddFolder => self.library_pick_async(
                PickKind::AddFolder,
                |surface, path| surface.add_watched_folder(&path),
                |surface| surface.pick_add_folder(),
            ),
            Message::LibraryAddFile => self.library_pick_async(
                PickKind::AddFile,
                |surface, path| surface.add_picked_file(&path),
                |surface| surface.pick_add_file(),
            ),
            Message::LibraryRemoveRoot(id) => self.library_op(|surface| surface.remove_root(&id)),
            Message::LibraryPickRoot(id) => {
                let (apply_id, fallback_id) = (id.clone(), id);
                self.library_pick_async(
                    PickKind::RootFolder,
                    move |surface, path| surface.pick_root_at(&apply_id, &path),
                    move |surface| surface.pick_root(&fallback_id),
                )
            }
            Message::LibraryOpDone(res) => {
                if let Err(error) = res {
                    self.say(error);
                }
                self.library_tick()
            }
            Message::LibraryRefreshSources => self.library_op(|surface| surface.refresh_sources()),
            Message::LibraryImport(folder, erase) => {
                self.library_op(|surface| surface.import_folder(&folder, erase))
            }
            Message::LibraryCancelImport => self.library_op(|surface| surface.cancel_import()),
            Message::Import(msg) => self.import_update(msg),
            Message::Tree(msg) => self.tree_update(msg),
            Message::Date(msg) => self.date_update(msg),
            Message::BatchRename(msg) => self.batch_rename_update(msg),
            Message::ExportDialog(msg) => self.export_dialog_update(msg),
            Message::HtmlDialog(msg) => self.html_dialog_update(msg),
            Message::HtmlExportDone(result) => {
                self.html_export_done(result);
                Task::none()
            }
            Message::PosterDialog(msg) => self.poster_dialog_update(msg),
            Message::PosterDone(result) => {
                self.poster_done(result);
                Task::none()
            }
            Message::BatchEdit(msg) => self.batch_edit_update(msg),
            Message::AlbumDelete(msg) => self.album_delete_update(msg),
            // Reached only from the erase confirmation (WI-16 point 5).
            Message::LibraryErase(shoot) => {
                self.import.erase_ask = None;
                self.library_op(|surface| surface.erase_shoot(&shoot))
            }
            Message::LibraryRebuildIndex => self.library_op(|surface| surface.rebuild_index()),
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
                    if self.modifiers.shift() {
                        self.select_range(p);
                    } else {
                        self.select(i);
                    }
                    self.read_facts(i)
                }
                None => Task::none(),
            },
            Message::Press(Press::Context(p, at)) => match self.shown.get(p) {
                Some(&i) => {
                    // A right-click on a selected photo keeps the selection
                    // and focuses it; on any other photo it selects that one.
                    if self.selected_set().contains(&i) {
                        self.focus(i);
                    } else {
                        self.select(i);
                    }
                    self.open_context(ContextTarget::Thumb(i), at);
                    self.read_facts(i)
                }
                None => Task::none(),
            },
            Message::Press(Press::HeaderContext(section, at)) => {
                if let Some(&(f, _)) = self.sections.get(section) {
                    self.open_context(ContextTarget::FolderHeader(f), at);
                }
                Task::none()
            }
            Message::Press(Press::HeaderAction(section, action)) => {
                match self.sections.get(section) {
                    // Play is the one header action with an engine.
                    Some(&(f, _))
                        if self
                            .header(section)
                            .actions
                            .get(action)
                            .is_some_and(|a| a.live) =>
                    {
                        self.slideshow_start(slideshow::SlideSource::Folder(f))
                    }
                    _ => Task::none(),
                }
            }
            Message::SlideshowStart(source) => self.slideshow_start(source),
            Message::TimelineOpen => self.timeline_open(),
            Message::TimelinePick(row) => self.timeline_pick(row),
            Message::TimelineClose => {
                self.timeline = None;
                Task::none()
            }
            Message::SmallPictures(on) => {
                self.small_pictures(on);
                Task::none()
            }
            Message::Press(Press::Open(p)) => match self.shown.get(p) {
                Some(&i) => self.open(i),
                None => Task::none(),
            },
            Message::Frame => {
                self.slideshow_frame();
                if let Some((shoot, started)) = self.erase_hold.clone() {
                    if started.elapsed() >= ERASE_HOLD_DURATION {
                        self.erase_hold = None;
                        self.import.erase_ask = None;
                        return self.update(Message::LibraryErase(shoot));
                    }
                }
                if let Some(v) = self.viewer.as_mut() {
                    v.pump();
                }
                self.measure_pump();
                if self
                    .toast
                    .as_ref()
                    .is_some_and(|t| t.shown_at.elapsed() >= TOAST_LIFETIME)
                {
                    self.toast = None;
                }
                let output = if self.output_polling()
                    && self.output_poll_at.elapsed() >= OUTPUT_POLL_EVERY
                {
                    self.poll_output()
                } else {
                    Task::none()
                };
                let library = if self.library_polling()
                    && self.library_poll_at.elapsed() >= LIBRARY_POLL_EVERY
                {
                    self.library_poll_at = Instant::now();
                    self.library_tick()
                } else {
                    Task::none()
                };
                let batch: Vec<Loaded> =
                    std::iter::from_fn(|| self.results.try_recv().ok()).collect();
                let loaded = if batch.is_empty() {
                    Task::none()
                } else {
                    self.on_loaded(batch)
                };
                if self.settle > 0 || self.shot.is_some() {
                    Task::batch([output, library, loaded, self.settle_frame()])
                } else {
                    Task::batch([output, library, loaded])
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
                        decoder_notice::note(&mut self.decoder_notices, &e);
                        lb.image = Some(Err(decoder_notice::shown_error(&e)));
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
            Message::Key(keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                repeat,
                ..
            }) => {
                // A hotkey field that is recording takes the key first.
                if let Some(task) = self.record_hotkey_key(&physical_key, modifiers) {
                    return task;
                }
                // Shortcuts dispatch from the command table and run what
                // their menu item runs; a disabled one does nothing. The
                // table's screen keys (Enter) and the navigation keys go to
                // on_key, which consults an open menu first. A focused text
                // field takes its keys before this listener sees them.
                let hit = commands::find(&key, modifiers);
                let quit = hit.is_some_and(|c| c.id == commands::Cmd::Quit);
                if self.viewer.is_some() {
                    return self.viewer_key(&key, quit);
                }
                if self.slideshow.is_some() {
                    return self.slideshow_key(&key, quit);
                }
                if self.timeline.is_some() && !quit {
                    return self.timeline_key(&key);
                }
                let run = |g: &mut Self, id| match g.command(id).1 {
                    Some(msg) => g.update(Message::Pick(Box::new(msg))),
                    None => Task::none(),
                };
                if let Some(row) = self.panel {
                    match hit {
                        Some(c) if c.id == commands::Cmd::Performance => run(self, c.id),
                        _ => self.panel_key(row, &key, modifiers.shift()),
                    }
                } else if self.output_retry.is_some()
                    || self.print.is_some()
                    || self.collage.is_some()
                    || self.output_panel
                {
                    // The output dialogs are modal, the retry question over
                    // the rest: Escape closes the top one, no other key acts
                    // behind them.
                    if key == Key::Named(Named::Escape) {
                        if self.output_retry.is_some() {
                            self.output_retry = None;
                        } else if self.print.is_some() {
                            self.print = None;
                        } else if self.collage.is_some() {
                            self.collage = None;
                        } else {
                            self.output_panel = false;
                        }
                    }
                    Task::none()
                } else if self.confirm_trash.is_some() {
                    // The delete dialog is modal: Escape cancels it, and no
                    // other key acts behind it.
                    if key == Key::Named(Named::Escape) {
                        self.confirm_trash = None;
                    }
                    Task::none()
                } else if self.new_folder.is_some() {
                    // The Move to New Folder dialog is modal: Escape closes it
                    // unwritten. Enter is the field's own.
                    if key == Key::Named(Named::Escape) {
                        self.new_folder = None;
                    }
                    Task::none()
                } else if self.rename.is_some() {
                    // The rename field is modal: Escape closes it unwritten and
                    // no library key acts behind it. Enter is the field's own.
                    if key == Key::Named(Named::Escape) {
                        self.rename = None;
                    }
                    Task::none()
                } else if self.album_dialog.is_some() && self.menu.is_none() {
                    // The album dialog is modal: Escape closes it unwritten.
                    if key == Key::Named(Named::Escape) {
                        self.album_dialog = None;
                    }
                    Task::none()
                } else if self.album_picker.is_some() && self.menu.is_none() {
                    if key == Key::Named(Named::Escape) {
                        self.album_picker = None;
                    }
                    Task::none()
                } else if self.shortcuts && self.menu.is_none() {
                    // The shortcuts window is modal: Escape closes it.
                    if key == Key::Named(Named::Escape) {
                        self.shortcuts = false;
                    }
                    Task::none()
                } else if !quit
                    && ((self.batch_rename.is_some()
                        || self.export_dialog.is_some()
                        || self.html_dialog.is_some()
                        || self.poster_dialog.is_some()
                        || self.album_delete.is_some()
                        || self.batch_edit.ask)
                        || (self.unsaved_open()
                            && self.menu.is_none()
                            && matches!(
                                key,
                                Key::Named(Named::Enter | Named::Delete | Named::Backspace)
                            )))
                {
                    self.on_key(&key)
                } else {
                    if matches!(key, Key::Character(ref c) if c.as_str() == "\\")
                        && !repeat
                        && !modifiers.command()
                        && !modifiers.alt()
                        && !modifiers.control()
                        && self.lightbox.is_some()
                        && self.menu.is_none()
                        && !self.modal_open()
                    {
                        return self.hold_before(true);
                    }
                    match hit {
                        Some(c)
                            if !c.screen
                                && (modifiers.command()
                                    || (self.menu.is_none() && !self.modal_open())) =>
                        {
                            run(self, c.id)
                        }
                        _ => self.on_key(&key),
                    }
                }
            }
            Message::Key(keyboard::Event::KeyReleased { key, .. }) => {
                if matches!(key, Key::Character(ref c) if c.as_str() == "\\")
                    && self.lightbox.as_ref().is_some_and(|lb| lb.hold)
                {
                    return self.hold_before(false);
                }
                Task::none()
            }
            Message::Key(keyboard::Event::ModifiersChanged(m)) => {
                self.modifiers = m;
                Task::none()
            }
            Message::Close => self.close(),
            Message::Slide(kind, v) => {
                if self.lightbox.as_ref().is_none_or(|lb| !lb.editable()) {
                    return Task::none();
                }
                // Further edits are refused while one is unsaved.
                if self.blocked_by_unsaved() {
                    return Task::none();
                }
                // Moving a second slider releases the first.
                if self
                    .lightbox
                    .as_ref()
                    .and_then(|lb| lb.drag.as_ref())
                    .is_some_and(|d| d.kind() != kind)
                {
                    self.commit();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                // Two decimals, so the sidecar stores 0.7 rather than 0.70000005;
                // Straighten's degrees take one.
                let scale = if kind == OpKind::Straighten {
                    10.0
                } else {
                    100.0
                };
                lb.drag = op_for(lb, kind, (v * scale).round() / scale);
                self.render()
            }
            Message::FocalShape(field, v) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::FocalBw))
                {
                    return Task::none();
                }
                // Moving a second slider releases the first.
                if self
                    .lightbox
                    .as_ref()
                    .and_then(|lb| lb.drag.as_ref())
                    .is_some_and(|d| d.kind() != OpKind::FocalBw)
                {
                    self.commit();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let v = (v * 100.0).round() / 100.0;
                let [cx, cy] = lb.focal.centre();
                let (mut size, mut sharpness, mut cx, mut cy) =
                    (lb.focal.size(), lb.focal.sharpness(), cx, cy);
                match field {
                    FocalField::Size => size = v,
                    FocalField::Sharpness => sharpness = v,
                    FocalField::CentreX => cx = v,
                    FocalField::CentreY => cy = v,
                }
                let Ok(shape) = FocalBw::new(0.0, size, sharpness, cx, cy) else {
                    return Task::none();
                };
                lb.focal = shape;
                // The shape reshapes a focal effect in force as the same drag;
                // with none, it waits for the amount slider.
                let amount = value_of(lb, OpKind::FocalBw);
                if amount > 0.0 {
                    lb.drag = op_for(lb, OpKind::FocalBw, amount);
                }
                self.render()
            }
            Message::SoftShape(field, v) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::SoftFocus))
                {
                    return Task::none();
                }
                // Moving a second slider releases the first.
                if self
                    .lightbox
                    .as_ref()
                    .and_then(|lb| lb.drag.as_ref())
                    .is_some_and(|d| d.kind() != OpKind::SoftFocus)
                {
                    self.commit();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let v = (v * 100.0).round() / 100.0;
                let [cx, cy] = lb.soft.centre();
                let (mut size, mut sharpness, mut cx, mut cy) =
                    (lb.soft.size(), lb.soft.sharpness(), cx, cy);
                match field {
                    FocalField::Size => size = v,
                    FocalField::Sharpness => sharpness = v,
                    FocalField::CentreX => cx = v,
                    FocalField::CentreY => cy = v,
                }
                let Ok(shape) = SoftFocus::new(0.0, size, sharpness, cx, cy) else {
                    return Task::none();
                };
                lb.soft = shape;
                // The shape reshapes a soft focus in force as the same drag;
                // with none, it waits for the amount slider.
                let amount = value_of(lb, OpKind::SoftFocus);
                if amount > 0.0 {
                    lb.drag = op_for(lb, OpKind::SoftFocus, amount);
                }
                self.render()
            }
            Message::GlowRadius(v) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::Glow))
                {
                    return Task::none();
                }
                // Moving a second slider releases the first.
                if self
                    .lightbox
                    .as_ref()
                    .and_then(|lb| lb.drag.as_ref())
                    .is_some_and(|d| d.kind() != OpKind::Glow)
                {
                    self.commit();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let Ok(shape) = Glow::new(0.0, (v * 100.0).round() / 100.0) else {
                    return Task::none();
                };
                lb.glow = shape;
                // The radius reshapes a glow in force as the same drag; with
                // none, it waits for the intensity slider.
                let intensity = value_of(lb, OpKind::Glow);
                if intensity > 0.0 {
                    lb.drag = op_for(lb, OpKind::Glow, intensity);
                }
                self.render()
            }
            Message::GradShape(field, v) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::GraduatedTint))
                {
                    return Task::none();
                }
                // Moving a second slider releases the first.
                if self
                    .lightbox
                    .as_ref()
                    .and_then(|lb| lb.drag.as_ref())
                    .is_some_and(|d| d.kind() != OpKind::GraduatedTint)
                {
                    self.commit();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let v = (v * 100.0).round() / 100.0;
                let (mut shade, mut feather, mut split) =
                    (lb.grad.shade(), lb.grad.feather(), lb.grad.split());
                match field {
                    GradField::Shade => shade = v,
                    GradField::Feather => feather = v,
                    GradField::Split => split = v,
                }
                let Ok(shape) = GraduatedTint::new(lb.grad_colour, 0.0, shade, feather, split)
                else {
                    return Task::none();
                };
                lb.grad = shape;
                // The shape reshapes a graduated tint in force as the same
                // drag; with none, it waits for the amount slider.
                let amount = value_of(lb, OpKind::GraduatedTint);
                if amount > 0.0 {
                    lb.drag = op_for(lb, OpKind::GraduatedTint, amount);
                }
                self.render()
            }
            Message::Commit => {
                self.commit();
                // The drag rendered small; render the settled preview full size.
                self.render()
            }
            Message::Reset(kind) => {
                match self.lightbox.as_ref().and_then(|lb| neutral_op(lb, kind)) {
                    Some(op) => self.edit_any_record(op),
                    None => Task::none(),
                }
            }
            Message::ResetShape(which) => self.reset_shape(which),
            Message::ResetTextField(field) => self.reset_text_field(field),
            Message::ResetRetouchField(field) => self.reset_retouch_field(field),
            Message::EffectTab(t) => {
                if let Some(lb) = self.lightbox.as_mut().filter(|_| t < EFFECT_TABS.len()) {
                    lb.effect_tab = t;
                }
                Task::none()
            }
            Message::Effect(e) => {
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                lb.effect_tab = effect_tab_of(e);
                match EFFECTS.get(e).map(|(_, effect)| effect.clone()) {
                    Some(Effect::Apply(op)) => {
                        lb.effect = Some(e);
                        self.edit_now(op)
                    }
                    // A second press on the open tile closes it and pushes
                    // nothing. A press on a closed tile commits the tile's
                    // default preset as one edit; the slider then refines
                    // that op, since it reads the committed value.
                    Some(Effect::Slider(_)) if lb.effect == Some(e) => {
                        lb.effect = None;
                        Task::none()
                    }
                    Some(Effect::Slider(_)) => {
                        lb.effect = Some(e);
                        let preset =
                            effect_preview(e, lb.tint, lb.filter, lb.grad_colour, lb.grain_seed);
                        match preset {
                            Some(op) => self.edit_now(op),
                            None => Task::none(),
                        }
                    }
                    None => Task::none(),
                }
            }
            Message::TintColour(c) => {
                let Some(lb) = self
                    .lightbox
                    .as_mut()
                    .filter(|lb| lb.op_editable(OpKind::Tint))
                else {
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
            Message::FilterColour(c) => {
                let Some(lb) = self
                    .lightbox
                    .as_mut()
                    .filter(|lb| lb.op_editable(OpKind::FilteredBw))
                else {
                    return Task::none();
                };
                lb.filter = c;
                // A filter in force takes the new colour as one edit; otherwise
                // the colour waits for the amount slider.
                let amount = value_of(lb, OpKind::FilteredBw);
                match FilteredBw::new(c, amount) {
                    Ok(f) if amount > 0.0 => self.edit_now(Op::FilteredBw(f)),
                    _ => self.render(),
                }
            }
            Message::GradColour(c) => {
                let Some(lb) = self
                    .lightbox
                    .as_mut()
                    .filter(|lb| lb.op_editable(OpKind::GraduatedTint))
                else {
                    return Task::none();
                };
                lb.grad_colour = c;
                // A graduated tint in force takes the new colour as one edit,
                // keeping its shape; otherwise the colour waits for the amount
                // slider.
                let amount = value_of(lb, OpKind::GraduatedTint);
                match GraduatedTint::new(
                    c,
                    amount,
                    lb.grad.shade(),
                    lb.grad.feather(),
                    lb.grad.split(),
                ) {
                    Ok(g) if amount > 0.0 => self.edit_now(Op::GraduatedTint(g)),
                    _ => self.render(),
                }
            }
            Message::NeutralPick(on) => {
                let mut was_cropping = false;
                if let Some(lb) = self
                    .lightbox
                    .as_mut()
                    .filter(|lb| lb.op_editable(OpKind::NeutralBalance))
                {
                    was_cropping = on && lb.crop.take().is_some();
                    was_cropping |= on && lb.drop_retouch();
                    was_cropping |= on && lb.leave_compare();
                    lb.crop_grab = None;
                    lb.picking = on;
                    lb.red_eye = false;
                    lb.red_press = None;
                    lb.text_tool = false;
                    lb.status = if on {
                        "Click a spot in the photo that should be grey or white".into()
                    } else {
                        String::new()
                    };
                }
                if was_cropping {
                    self.render()
                } else {
                    Task::none()
                }
            }
            Message::Hover(x, y) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.hover = Some((x, y));
                    if let (Some(_), Some(grab)) = (lb.crop, lb.crop_grab) {
                        lb.crop = Some(grab.rect((x, y)));
                    }
                    if lb.text_grab.is_some() {
                        return self.text_grab_moved((x, y));
                    }
                }
                self.retouch_hover()
            }
            Message::ViewMode(mode) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.viewport.set_mode(mode);
                }
                self.view_changed()
            }
            Message::ViewRelative(relative) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.viewport.set_relative(relative);
                }
                self.view_changed()
            }
            Message::ViewDrag(x, y) => {
                if let Some(layout) = self.stage_layout() {
                    if let Some(lb) = self.lightbox.as_mut() {
                        match lb.view_grab {
                            Some(held) => {
                                let at = layout.project(held);
                                lb.viewport.pan_by((x - at.0, y - at.1), &layout);
                                lb.hover = Some(held);
                            }
                            None => lb.hover = Some(layout.unproject((x, y))),
                        }
                    }
                }
                Task::none()
            }
            Message::ViewGrab(on) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.view_grab = lb.hover.filter(|_| on);
                }
                Task::none()
            }
            Message::ViewWheel(lines) => {
                let Some(layout) = self.stage_layout() else {
                    return Task::none();
                };
                let hover = self.lightbox.as_ref().and_then(|lb| lb.hover);
                let at = hover.map_or((layout.room.0 / 2.0, layout.room.1 / 2.0), |h| {
                    layout.project(h)
                });
                let task = self.zoom_at(at, viewport::WHEEL_STEP.powf(lines));
                // The pointer has not moved but the frame under it has: the
                // zoom (and a clamped centre) changed which fraction lies
                // under it, so the next tool click must read the new one.
                if hover.is_some() {
                    if let Some(now) = self.stage_layout() {
                        if let Some(lb) = self.lightbox.as_mut() {
                            lb.hover = Some(now.unproject(at));
                        }
                    }
                }
                task
            }
            Message::Detail(serial, r) => {
                // A load that lands after the view went back to the fit is not
                // wanted: nothing is kept, and a later zoom asks again.
                let wanted = self.lightbox.as_ref().is_some_and(|lb| lb.serial == serial)
                    && self.detail_wanted();
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                lb.detail = Detail::Done;
                // The note is the status only while nothing replaced it.
                let ours = lb.status.is_empty() || lb.status.starts_with(DETAIL_NOTE);
                let had_note = lb.status.starts_with(DETAIL_NOTE);
                match Arc::unwrap_or_clone(r) {
                    Ok(_) if !wanted => {
                        lb.detail = Detail::Idle;
                        if had_note {
                            lb.status = String::new();
                        }
                        Task::none()
                    }
                    Ok(d) => {
                        // The pixels are held against the application's
                        // governor; refused, they are not kept at all.
                        let lease = match self.display.as_ref().map(|d| d.governor()) {
                            Some(g) => g
                                .try_acquire(
                                    fotella_core::MemoryKind::CpuPixels,
                                    d.rgba.len() as u64,
                                )
                                .map(Some),
                            None => Ok(None),
                        };
                        match lease {
                            Ok(lease) => {
                                lb.detail_px = Some(DetailPixels {
                                    px: Arc::new(d),
                                    _lease: lease,
                                });
                                lb.proxies.clear();
                                if had_note {
                                    lb.status = String::new();
                                }
                                self.render()
                            }
                            Err(e) => {
                                if ours {
                                    lb.status = format!(
                                        "Could not hold the photo at full size ({e}); the zoom shows enlarged preview pixels"
                                    );
                                }
                                Task::none()
                            }
                        }
                    }
                    Err(e) => {
                        if ours {
                            lb.status = format!(
                                "Could not load the photo at full size ({e}); the zoom shows enlarged preview pixels"
                            );
                        }
                        Task::none()
                    }
                }
            }
            Message::StageClick => self.pick_neutral(),
            Message::AutoContrast => self.auto_contrast(),
            Message::Lucky => self.lucky(),
            Message::ResetAll => self.reset_all(),
            Message::CopyAdjustments => self.copy_adjustments(),
            Message::PasteAdjustments => self.paste_adjustments(),
            Message::CopyText => self.copy_text(),
            Message::PasteText => self.paste_text(),
            Message::TextPress => self.text_press(),
            Message::TextRelease => self.text_release(),
            Message::CropPresetPick(preset) => self.crop_preset(preset),
            Message::AutoColor => self.auto_colour(),
            Message::AutoRedEye => self.auto_red_eye(),
            Message::RedEyeTool(on) => {
                let mut was_cropping = false;
                if let Some(lb) = self
                    .lightbox
                    .as_mut()
                    .filter(|lb| lb.final_frame_editable())
                {
                    was_cropping = on && lb.crop.take().is_some();
                    was_cropping |= on && lb.drop_retouch();
                    was_cropping |= on && lb.leave_compare();
                    lb.crop_grab = None;
                    lb.red_eye = on;
                    lb.red_press = None;
                    lb.picking = false;
                    lb.text_tool = false;
                    lb.status = if on {
                        "Drag a box around each red eye".into()
                    } else {
                        String::new()
                    };
                }
                if was_cropping {
                    self.render()
                } else {
                    Task::none()
                }
            }
            Message::CropTool(on) => self.crop_tool(on),
            Message::CropPress => {
                if let Some(lb) = self.lightbox.as_mut() {
                    // A press always replaces any stale grab.
                    lb.crop_grab = match (lb.crop, lb.hover) {
                        (Some(r), Some(p)) => Some(CropGrab::press(r, p)),
                        _ => None,
                    };
                }
                Task::none()
            }
            Message::CropRelease => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.crop_grab = None;
                }
                Task::none()
            }
            Message::CropApply => self.crop_apply(),
            Message::CropReset => {
                if let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.crop.is_some()) {
                    lb.crop = Some(CropRect::FULL);
                    lb.crop_grab = None;
                }
                Task::none()
            }
            Message::StraightenPanel(on) => {
                self.commit();
                let mut was_cropping = false;
                if let Some(lb) = self
                    .lightbox
                    .as_mut()
                    .filter(|lb| lb.final_frame_editable())
                {
                    was_cropping = on && lb.crop.take().is_some();
                    was_cropping |= on && lb.drop_retouch();
                    was_cropping |= on && lb.leave_compare();
                    lb.crop_grab = None;
                    lb.straighten = on;
                    if on {
                        lb.picking = false;
                        lb.red_eye = false;
                        lb.red_press = None;
                        lb.text_tool = false;
                    }
                }
                if was_cropping {
                    self.render()
                } else {
                    Task::none()
                }
            }
            Message::TextTool(on) => self.open_text(on),
            Message::RetouchTool(on) => self.open_retouch(on),
            Message::RetouchPlace => self.retouch_place(),
            Message::RetouchSlide(field, v) => {
                if let Some(lb) = self.lightbox.as_mut() {
                    let v = (v * 1000.0).round() / 1000.0;
                    match field {
                        RetouchField::Radius => lb.retouch_radius = v,
                        RetouchField::Feather => lb.retouch_feather = v,
                        RetouchField::Opacity => lb.retouch_opacity = v,
                    }
                }
                // A heal being previewed follows the slider.
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.retouch_preview = None;
                }
                self.retouch_hover()
            }
            Message::RetouchRemove(i) => {
                let list = self.lightbox.as_ref().and_then(retouch_list);
                match list {
                    Some(list) if i < list.len() => self.edit_now(Op::Retouch(list.without(i))),
                    _ => Task::none(),
                }
            }
            Message::TextInput(s) => self.text_change(false, |t| t.with_text(&s)),
            Message::TextSubmit => {
                self.commit();
                self.render()
            }
            Message::TextSlide(field, v) => self.text_change(false, |t| match field {
                TextField::Size => t.with_size(v.round()),
                TextField::Rotation => t.with_rotation(v.round().to_radians()),
                TextField::Outline => t.with_outline_width((v * 100.0).round() / 100.0),
            }),
            Message::TextFamily(f) => self.text_change(true, |t| t.with_family(&f)),
            Message::TextFill(c) => self.text_change(true, |t| t.with_fill(c)),
            Message::TextOutline(c) => self.text_change(true, |t| t.with_outline(c)),
            Message::TextBold(on) => {
                self.text_change(true, |t| t.with_weight(if on { 700 } else { 400 }))
            }
            Message::TextAlignTo(a) => self.text_change(true, |t| t.with_align(a)),
            Message::TextPlace => {
                let Some((x, y)) = self
                    .lightbox
                    .as_ref()
                    .filter(|lb| lb.text_tool)
                    .and_then(|lb| lb.hover)
                else {
                    return Task::none();
                };
                self.text_change(true, |t| t.with_position(x, y))
            }
            Message::RedEyePress => {
                if let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.red_eye) {
                    lb.red_press = lb.hover;
                }
                Task::none()
            }
            Message::RedEyeRelease => self.add_red_eye_region(),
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
                        self.render_nodes = r.nodes;
                        // A frame the hand-off refuses is not shown: the
                        // stage shows the refusal, the small preview and an
                        // effect tile are left out, and each is reported.
                        let mut refused = Vec::new();
                        lb.image_edges = r.edges;
                        lb.image = Some(r.shown.map_err(|e| {
                            refused.push(format!("stage: {e}"));
                            format!("display frame refused: {e}")
                        }));
                        let handoff = self.display.as_ref().map(|d| d.handoff());
                        let shown = |d: Decoded| match &handoff {
                            Some(h) => h.thumb(d),
                            None => Ok(to_thumb(d)),
                        };
                        if let Some(before) = r.before {
                            self.render_before = before.run;
                            lb.before = Some(before);
                        }
                        lb.mean = r.mean;
                        lb.hash = r.hash;
                        lb.render_ms = r.ms;
                        lb.histogram = Some(r.histogram);
                        lb.small = match shown(r.small) {
                            Ok(t) => Some(t),
                            Err(e) => {
                                refused.push(format!("small preview: {e}"));
                                None
                            }
                        };
                        lb.effects = r
                            .effects
                            .into_iter()
                            .filter_map(|(i, d)| match shown(d) {
                                Ok(t) => Some((i, t)),
                                Err(e) => {
                                    refused.push(format!("effect tile {}: {e}", EFFECTS[i].0));
                                    None
                                }
                            })
                            .collect();
                        if let Some(d) = self.display.as_mut() {
                            d.refused = refused;
                        }
                    }
                    None => lb.image = Some(Err("preview render thread died".into())),
                }
                if stage_log() {
                    if let Some(line) = self.stage_line() {
                        eprintln!("{line}");
                    }
                }
                let surface = self.probe_surface();
                if self.lightbox.as_ref().is_some_and(|lb| lb.dirty) {
                    return Task::batch([surface, self.render()]);
                }
                Task::batch([surface, self.script_idle()])
            }
            Message::CompareTo(mode) => self.compare_to(mode),
            Message::HoldBefore(on) => self.hold_before(on),
            Message::Undo => self.undo(),
            Message::Redo => self.redo(),
            Message::Export => self.export(),
            Message::SaveCopy => self.save_file(false),
            Message::SaveAs => self.save_file(true),
            Message::SavedFile(serial, r) => {
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                lb.exporting = false;
                lb.status = match r {
                    Ok(done) => done,
                    Err(e) => format!("Save failed: {e}"),
                };
                Task::none()
            }
            Message::KeepMetadata(keep) => {
                self.keep_metadata = keep;
                Task::none()
            }
            Message::MarkStrip(items, on) => {
                for i in items {
                    self.strip[i] = on;
                }
                Task::none()
            }
            Message::ExportAlbum => self.export_album(),
            Message::ExportTray => self.export_tray(),
            Message::AlbumDone(batch, results) => self.batch_done(batch, results),
            Message::Exported(serial, r, metadata) => self.update(Message::ExportedReported(
                serial,
                r.map(ExportedFile::confirmed),
                metadata,
            )),
            Message::ExportedReported(serial, r, metadata) => {
                let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.serial == serial) else {
                    return Task::none();
                };
                lb.exporting = false;
                let raw = is_raw_photo(&self.config.entries[lb.index].path);
                let toast = r.as_ref().ok().map(|f| {
                    (
                        format!("Exported {}", file_name(&f.path)),
                        Some(f.path.clone()),
                    )
                });
                lb.status = match r {
                    Ok(f) => format!(
                        "Exported to {}{}{}",
                        f.path.display(),
                        export_note(raw, metadata),
                        durability_note(&f.durability)
                    ),
                    Err(e) => format!("Export failed: {e}"),
                };
                if self.script.is_some() {
                    println!("EDIT export status={:?}", lb.status);
                }
                if let Some((msg, path)) = toast {
                    self.show_toast(msg, path);
                }
                self.script_idle()
            }
            Message::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                self.menu_cursor = None;
                Task::none()
            }
            Message::MenuHover(id) => {
                // Only a menu-bar menu already open moves with the pointer;
                // the toolbar gear's menu, and the gear as a target, do not.
                if let Some(open) = self.menu {
                    if open != id && open.on_bar() && id.on_bar() {
                        self.menu = Some(id);
                        self.menu_cursor = None;
                    }
                }
                Task::none()
            }
            Message::ScriptWake => {
                self.script_wait = false;
                self.script_idle()
            }
            Message::PrintOpen => self.print_open(),
            Message::PrintContactSheetOpen => {
                let task = self.print_open();
                if let Some(d) = self.print.as_mut() {
                    d.form.template =
                        crate::print_view::TEMPLATES[crate::print_view::TEMPLATES.len() - 1];
                }
                task
            }
            Message::PrintClose => {
                self.print = None;
                Task::none()
            }
            Message::PrintField(f) => {
                if let Some(d) = self.print.as_mut() {
                    d.form.set(f);
                    d.notice.clear();
                }
                Task::none()
            }
            Message::PrintChoosePath => {
                let current = self
                    .print
                    .as_ref()
                    .map(|d| PathBuf::from(d.form.save_path.trim()))
                    .filter(|p| !p.as_os_str().is_empty());
                Task::perform(
                    setup_wizard::pick_save_pdf("Save Print as PDF", current, "fotella-print.pdf"),
                    Message::PrintPathPicked,
                )
            }
            Message::PrintPathPicked(Some(p)) => {
                if let Some(d) = self.print.as_mut() {
                    d.form.save_path = p.display().to_string();
                    d.notice.clear();
                }
                Task::none()
            }
            Message::PrintPathPicked(None) => Task::none(),
            Message::PrintDiscovered(serial, availability) => {
                if let Some(d) = self.print.as_mut().filter(|d| d.serial == serial) {
                    d.found(availability);
                }
                Task::none()
            }
            Message::PrintSavePdf => self.print_enqueue(false),
            Message::PrintSend => self.print_enqueue(true),
            Message::CollageOpen => {
                self.collage_open();
                Task::none()
            }
            Message::CollageClose => {
                self.collage = None;
                Task::none()
            }
            Message::CollageField(f) => {
                if let Some(d) = self.collage.as_mut() {
                    d.form.set(f);
                    if d.can_export() {
                        d.notice.clear();
                    }
                }
                Task::none()
            }
            Message::CollageChoosePath => {
                let current = self
                    .collage
                    .as_ref()
                    .map(|d| PathBuf::from(d.form.path.trim()))
                    .filter(|p| !p.as_os_str().is_empty());
                Task::perform(
                    setup_wizard::pick_save_pdf("Save Collage PDF", current, "fotella-collage.pdf"),
                    Message::CollagePathPicked,
                )
            }
            Message::CollagePathPicked(Some(p)) => {
                if let Some(d) = self.collage.as_mut() {
                    d.form.path = p.display().to_string();
                    if d.can_export() {
                        d.notice.clear();
                    }
                }
                Task::none()
            }
            Message::CollagePathPicked(None) => Task::none(),
            Message::CollageExport => self.collage_export(),
            Message::OutputEnqueueDone => self.output_enqueue_done(),
            Message::OutputPoll => self.poll_output(),
            Message::OutputPanel(open) => {
                self.output_panel = open;
                if !open {
                    self.output_retry = None;
                    self.output_notice.clear();
                }
                self.poll_output()
            }
            Message::OutputCancel(id) => self.output_cancel(id),
            Message::OutputCheck(id) => self.output_check(id),
            Message::OutputChecked(id, r) => {
                self.output_checking.retain(|&c| c != id);
                self.output_notice = match r {
                    Ok(()) => String::new(),
                    Err(e) => format!("Check failed: {e}"),
                };
                self.poll_output()
            }
            Message::OutputRetryAsk(id) => {
                if self.output_jobs.iter().any(|v| {
                    v.id == id
                        && crate::print_view::job_actions(v)
                            .contains(&crate::print_view::JobAction::PrintAgain)
                }) {
                    self.output_retry = Some(id);
                }
                Task::none()
            }
            Message::OutputRetryCancel => {
                self.output_retry = None;
                Task::none()
            }
            Message::OutputRetryConfirm(id) => self.output_retry_confirmed(id),
            Message::ScriptSpool(template, paper, availability) => {
                self.script_spool(template, paper, availability)
            }
            Message::Pick(m) => {
                self.menu = None;
                self.menu_cursor = None;
                self.update(*m)
            }
            Message::Exit => self.request_exit(),
            Message::RetrySave => self.retry_unsaved(),
            Message::DiscardUnsaved => self.discard_unsaved(),
            Message::ErrorLog => {
                self.show_error_log();
                Task::none()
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
            Message::Screenshot(msg) => self.screenshot_update(msg),
            Message::Update(msg) => self.update_msg(msg),
            Message::Setup(msg) => self.setup_update(msg),
            Message::OpenSetupWizard => {
                self.open_setup_wizard();
                Task::none()
            }
            Message::About(on) => {
                self.about = on;
                Task::none()
            }
            Message::Shortcuts(on) => {
                self.shortcuts = on;
                Task::none()
            }
            Message::Properties(true) => self.open_properties(false),
            Message::Properties(false) => {
                self.close_properties();
                Task::none()
            }
            Message::AdjustDate => self.open_properties(true),
            Message::DateDraft(t) => {
                if let Some(p) = self.props.as_mut() {
                    p.date_draft = t;
                }
                Task::none()
            }
            Message::SetDate => {
                self.set_date();
                Task::none()
            }
            Message::RevertDate => {
                self.revert_date();
                Task::none()
            }
            Message::FocusSearch => operation::focus(SEARCH_ID),
            Message::ToggleStar => {
                let task = self.toggle_star();
                self.sync_properties();
                task
            }
            Message::ToggleHidden => {
                let task = self.toggle_hidden();
                self.sync_properties();
                task
            }
            Message::StarredOnly(on) => {
                self.meta_filter.starred_only = on;
                self.apply_meta_filter()
            }
            Message::ShowHidden(on) => {
                self.meta_filter.show_hidden = on;
                self.apply_meta_filter()
            }
            Message::DuplicatesOnly(on) => self.duplicates_only(on),
            Message::SelectStarred => {
                self.select_starred();
                Task::none()
            }
            Message::CaptionInput(t) => {
                self.caption_draft = t;
                Task::none()
            }
            Message::CaptionSubmit => {
                self.save_caption();
                self.sync_properties();
                Task::none()
            }
            Message::KeywordInput(t) => {
                self.keyword_draft = t;
                Task::none()
            }
            Message::KeywordAdd => {
                self.add_keywords();
                self.sync_properties();
                Task::none()
            }
            Message::KeywordRemove(k) => {
                self.remove_keyword(k);
                self.sync_properties();
                Task::none()
            }
            Message::Search(q) => {
                // A command shortcut pressed in the field reaches the
                // gallery through `key_message`; its character is not text.
                if shortcut_insertion(&self.search, &q, self.modifiers) {
                    return Task::none();
                }
                self.search = q;
                self.filter_changed()
            }
            Message::PickFolder(f) => {
                // Selecting the selected folder again clears the selection.
                self.folder = if f == self.folder { None } else { f };
                self.scroll_to_folder()
            }
            Message::JumpToFolder(f) => {
                if f >= self.folders.len() {
                    return Task::none();
                }
                let keep = self.current();
                if self.lightbox.is_some() {
                    let _ = self.close();
                    if self.lightbox.is_some() {
                        return Task::none();
                    }
                }
                let path = self.folders[f].path.clone();
                let task = if self.tree.on {
                    self.tree_update(TreeMsg::Pick(path))
                } else {
                    self.folder = Some(f);
                    self.scroll_to_folder()
                };
                if let Some(idx) = keep.filter(|&i| self.pos_of(i).is_some()) {
                    self.select(idx);
                }
                self.sync_properties();
                task
            }
            Message::PhotoSort(sort) => {
                self.photo_sort = sort;
                self.apply_photo_sort(true);
                Task::none()
            }
            Message::ShowAll => {
                // Only a search or an album narrows the grid; the selected
                // folder stays.
                self.search.clear();
                self.album = None;
                self.filter_changed()
            }
            Message::ClearFilters => {
                let any_primary = self.meta_filter.starred_only
                    || self.dupes_only
                    || self.date.filter.is_some()
                    || !self.show_small
                    || (self.tree.on && self.tree.node.is_some())
                    || self.search_active();
                if !any_primary && !self.meta_filter.show_hidden {
                    self.meta_filter.show_hidden = true;
                }
                self.meta_filter.starred_only = false;
                self.dupes_only = false;
                self.date.filter = None;
                self.show_small = true;
                self.tree.node = None;
                self.search.clear();
                self.album = None;
                self.found = None;
                let task = self.apply_meta_filter();
                self.refilter();
                task
            }
            Message::PickAlbum(t) => self.pick_album(t),
            Message::OpenAlbumPicker => {
                let targets = self.targets();
                if targets.is_empty() {
                    self.set_status("Select or hold a photo first".into());
                } else {
                    self.menu = None;
                    self.album_picker = Some(targets);
                }
                Task::none()
            }
            Message::CloseAlbumPicker => {
                self.album_picker = None;
                Task::none()
            }
            Message::AddToAlbumPick(token) => {
                let targets = self.album_picker.take().unwrap_or_else(|| self.targets());
                self.apply_album_membership(&token, &targets, true);
                Task::none()
            }
            Message::NewAlbum => self.new_album(),
            Message::EditAlbum => self.edit_album(),
            Message::AlbumTitle(t) => {
                if let Some(d) = self.album_dialog.as_mut() {
                    d.title = t;
                }
                Task::none()
            }
            Message::AlbumDescription(t) => {
                if let Some(d) = self.album_dialog.as_mut() {
                    d.description = t;
                }
                Task::none()
            }
            Message::AlbumSave => {
                self.save_album();
                Task::none()
            }
            Message::AlbumCancel => {
                self.album_dialog = None;
                self.album_picker = None;
                Task::none()
            }
            Message::NewFolder(msg) => self.new_folder_msg(msg),
            Message::HideFolder(f, hide) => self.set_folder_hidden(f, hide),
            Message::RenameOpen => self.start_rename(),
            Message::RenameInput(t) => {
                if let Some(f) = self.rename.as_mut() {
                    f.base = t;
                    f.error = None;
                }
                Task::none()
            }
            Message::RenameCommit => self.commit_rename(),
            Message::RenameCancel => {
                self.rename = None;
                Task::none()
            }
            Message::RenameKeep => Task::none(),
            Message::AlbumMembership(add) => {
                self.album_membership(add);
                Task::none()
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
            Message::ToggleHold => {
                self.toggle_hold();
                Task::none()
            }
            Message::ClearTray => {
                self.held.clear();
                Task::none()
            }
            Message::SelectTrayPhoto(i) => {
                if i >= self.config.entries.len() || self.trashed[i] {
                    return Task::none();
                }
                if self.lightbox.is_some() {
                    return self.open(i);
                }
                let Some(p) = self.pos_of(i) else {
                    self.set_status("That photo is hidden by active filters".into());
                    return Task::none();
                };
                self.select(i);
                let facts = self.read_facts(i);
                let scroll = if self.visible.width <= 0.0 {
                    self.reveal = Some(p);
                    Task::none()
                } else {
                    let y = self.layout().scroll_to_reveal(
                        self.visible.width,
                        p,
                        self.visible.top,
                        self.visible.height,
                    );
                    operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y })
                };
                Task::batch([facts, scroll])
            }
            Message::Unhold(i) => {
                self.held.retain(|&h| h != i);
                Task::none()
            }
            Message::Rotate(dir) => self.rotate(dir),
            Message::Flip(dir) => self.flip(dir),
            Message::Rotations(turns) => {
                let at: std::collections::HashMap<&std::path::Path, usize> = self
                    .config
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(i, entry)| (entry.path.as_path(), i))
                    .collect();
                for (path, t) in turns {
                    if let Some(&i) = at.get(path.as_path()) {
                        if !self.turns_known[i] {
                            self.turns[i] = t;
                        }
                    }
                }
                Task::none()
            }
            Message::Edit(i) if i < self.config.entries.len() => self.open(i),
            Message::Edit(_) => Task::none(),
            Message::Reveal(items) => {
                let paths = self.paths_of(&items);
                let r = self.desk.reveal(&paths);
                self.say(launch_note("Revealed", "reveal", &self.names(&items), r));
                Task::none()
            }
            Message::RevealPath(p) => {
                let name = p.display().to_string();
                let r = self.desk.reveal(std::slice::from_ref(&p));
                self.say(launch_note("Revealed", "reveal", &name, r));
                Task::none()
            }
            Message::OpenExternally(items) => {
                let paths = self.paths_of(&items);
                let r = self.desk.open(&paths);
                self.say(launch_note("Opened", "open", &self.names(&items), r));
                Task::none()
            }
            Message::Email(items) => self.email_start(&items),
            Message::EmailDone(result) => {
                self.email_done(result);
                Task::none()
            }
            Message::EmailSize(size) => {
                self.remember_email_choices(fotella_core::EmailPrefs {
                    size,
                    ..self.email_prefs.clone()
                });
                Task::none()
            }
            Message::SetDesktop(i) => self.desktop_start(i),
            Message::SetDesktopDone(result) => {
                self.desktop_done(result);
                Task::none()
            }
            Message::SlideshowLoop(on) => {
                self.remember_slideshow_loop(on);
                Task::none()
            }
            Message::FileType(kind, on) => {
                self.remember_file_type(kind, on);
                Task::none()
            }
            Message::DetectDuplicates(on) => {
                self.remember_detect_duplicates(on);
                Task::none()
            }
            Message::TrashAsk(items) => {
                if self.lightbox.is_none() && !items.is_empty() {
                    self.confirm_trash = Some(items);
                }
                Task::none()
            }
            Message::TrashCancel => {
                self.confirm_trash = None;
                Task::none()
            }
            Message::TrashConfirm(items) => {
                // Only the set the dialog stated: a stray message for any
                // other set deletes nothing.
                if self.confirm_trash.take().as_ref() != Some(&items) {
                    return Task::none();
                }
                self.trash(&items);
                Task::none()
            }
            Message::UndoTrash => {
                self.untrash();
                Task::none()
            }
            Message::Tab(tab) => {
                if tab != EditTab::BasicFixes {
                    // The Text tool lives on Basic Fixes; leaving it stores the text.
                    self.commit();
                    if let Some(lb) = self.lightbox.as_mut() {
                        lb.text_tool = false;
                    }
                }
                let mut was_cropping = false;
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.tab = tab;
                    // The crop tool lives on Basic Fixes; leaving it cancels.
                    was_cropping = tab != EditTab::BasicFixes && lb.crop.take().is_some();
                    lb.crop_grab = None;
                }
                if was_cropping {
                    self.render()
                } else {
                    Task::none()
                }
            }
            Message::Facts(i, f) => {
                if self.current() == Some(i) {
                    self.facts = Some((i, f));
                    self.sync_properties();
                }
                Task::none()
            }
            Message::Deselect => {
                if self.lightbox.is_none() {
                    (self.selected, self.picked) = (None, None);
                    self.selection.clear();
                    self.anchor = None;
                    self.sync_properties();
                }
                Task::none()
            }
            Message::SelectAll => self.select_all(),
            Message::InvertSelection => self.invert_selection(),
            Message::Cut => {
                self.clip(clipboard::ClipMode::Cut);
                Task::none()
            }
            Message::CopyPhotos => {
                self.clip(clipboard::ClipMode::Copy);
                Task::none()
            }
            Message::Paste => self.paste(),
            Message::RailContext(f) => {
                // iced gives no pointer position here: the menu opens beside
                // the row, at the rail's right edge.
                let m = &self.metrics;
                let top = m.menu_h + m.toolbar_h + 2.0 * m.hairline;
                let y = top + m.row_h * (f as f32 + 1.0) - self.rail_scroll;
                let at = iced::Point::new(self.rail_width(), y.max(top));
                self.open_context(ContextTarget::RailRow(f), at);
                Task::none()
            }
            Message::RailScrolled(y) => {
                self.rail_scroll = y;
                Task::none()
            }
            Message::Resized(size) => {
                if size.width > 0.0 && size.height > 0.0 {
                    self.minimized = false;
                }
                self.window = size;
                if !self.fullscreen {
                    self.windowed = size;
                }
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
                let scale = window::latest()
                    .and_then(window::scale_factor)
                    .map(Message::ScaleFactor);
                let min_check = if size.width <= 0.0 || size.height <= 0.0 {
                    window::latest()
                        .and_then(window::is_minimized)
                        .map(Message::MinimizedCheck)
                } else {
                    Task::none()
                };
                if let Some(index) = self.lightbox.as_ref().map(|lb| lb.index) {
                    self.request_strip(index);
                }
                Task::batch([self.view_resized(), scale, min_check])
            }
            Message::ScaleFactor(sf) => {
                if sf != self.metrics.scale_factor {
                    self.metrics = Metrics::new(self.window, sf);
                    return self.view_resized();
                }
                Task::none()
            }
            Message::Labels(on) => self.set_prefs(Presentation {
                labels: on,
                ..self.prefs
            }),
            Message::Captions(on) => self.set_prefs(Presentation {
                caption_mode: filename_mode(on),
                ..self.prefs
            }),
            Message::CaptionMode(mode) => {
                let t = self.set_prefs(Presentation {
                    caption_mode: mode,
                    ..self.prefs
                });
                self.fill_caption_inputs();
                t
            }
            Message::ToggleColorManagement => {
                let on = !self.prefs.color_management;
                let saved = self.set_prefs(Presentation {
                    color_management: on,
                    ..self.prefs
                });
                let changed = self
                    .display
                    .as_mut()
                    .is_some_and(|d| d.set_color_management(on));
                if let Some(d) = self.display.as_ref() {
                    if self.script.is_some() {
                        println!("EDIT color_management={}", on_off(on));
                        for row in d.rows() {
                            println!("EDIT display {row}");
                        }
                    }
                }
                if changed && self.lightbox.is_some() {
                    return Task::batch([saved, self.render()]);
                }
                saved
            }
            Message::ThemeChoice(choice) => {
                theme::set_active(theme::resolve(choice, self.os_mode));
                self.set_prefs(Presentation {
                    theme: choice,
                    ..self.prefs
                })
            }
            Message::MotionChoice(choice) => {
                theme::set_motion(choice);
                self.set_prefs(Presentation {
                    reduced_motion: choice,
                    ..self.prefs
                })
            }
            Message::OsTheme(mode) => {
                self.os_mode = mode;
                // An explicit choice ignores the OS, so only Auto acts on it.
                if self.prefs.theme == ThemeChoice::Auto {
                    theme::set_active(theme::resolve(ThemeChoice::Auto, mode));
                }
                Task::none()
            }
            Message::Panel(open) => {
                self.menu = None;
                if !open {
                    self.flush_settings();
                    self.settings_search.clear();
                }
                let focus = self.panel.unwrap_or(PanelRow::UiStyle);
                self.panel = open.then_some(focus);
                if open {
                    self.settings_tab = focus.tab();
                    self.quarantine_note.clear();
                    self.refresh_quarantine();
                }
                Task::none()
            }
            Message::PanelAt(row) => {
                let _ = self.update(Message::Panel(true));
                self.panel = Some(row);
                self.settings_tab = row.tab();
                Task::none()
            }
            Message::SettingsTab(tab) => {
                self.settings_tab = tab;
                if self.panel.is_some_and(|r| r.tab() != tab) {
                    self.panel = Some(tab.first_row());
                }
                operation::snap_to(PANEL_SCROLL_ID, RelativeOffset { x: 0.0, y: 0.0 })
            }
            Message::ToggleDiagnostics => {
                self.diagnostics_open = !self.diagnostics_open;
                Task::none()
            }
            Message::QuarantineRemove(path) => {
                self.quarantine_note = match self.config.library.clone() {
                    Some(surface) => match surface.remove_quarantined_index_file(&path) {
                        Ok(()) => format!(
                            "Removed {}.",
                            path.file_name()
                                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                        ),
                        Err(error) => format!("Could not remove: {error}"),
                    },
                    None => "Could not remove: no library is open".into(),
                };
                self.refresh_quarantine();
                Task::none()
            }
            Message::PanelFocus(row) => {
                if self.panel.is_some() {
                    self.panel = Some(row);
                    self.settings_tab = row.tab();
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
            Message::Surface(surface) => {
                let Some(d) = self.display.as_mut() else {
                    return Task::none();
                };
                if d.surface() == Some(&surface) {
                    return Task::none();
                }
                match &surface {
                    Ok(s) => println!("EDIT surface {}", s.line()),
                    Err(e) => println!("EDIT surface unreadable={e:?}"),
                }
                let changed = d.set_surface(surface);
                for line in d.capability_lines() {
                    println!("{line}");
                }
                for row in d.rows() {
                    println!("EDIT display {row}");
                }
                if changed && self.lightbox.is_some() {
                    return self.render();
                }
                Task::none()
            }
            Message::Moved(at) => {
                if !self.fullscreen {
                    self.at = Some(at);
                }
                let (x, y) = (
                    f64::from(at.x + self.window.width / 2.0),
                    f64::from(at.y + self.window.height / 2.0),
                );
                let Some(d) = self.display.as_mut() else {
                    return Task::none();
                };
                if !d.window_moved(x, y) {
                    return Task::none();
                }
                println!(
                    "EDIT display moved centre={x:.0},{y:.0} resolutions={}",
                    d.resolutions()
                );
                for line in d.capability_lines() {
                    println!("{line}");
                }
                for row in d.rows() {
                    println!("EDIT display {row}");
                }
                if self.lightbox.is_some() {
                    return self.render();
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
            Message::ToastReveal => {
                if let Some(path) = self.toast.take().and_then(|t| t.reveal) {
                    let name = path.display().to_string();
                    let r = self.desk.reveal(std::slice::from_ref(&path));
                    self.say(launch_note("Revealed", "reveal", &name, r));
                }
                Task::none()
            }
            Message::ToastDismiss => {
                self.toast = None;
                Task::none()
            }
            Message::Unfocused => {
                self.window_focused = false;
                self.unfocused_since = Some(Instant::now());
                self.idle_relieved = false;
                self.erase_hold = None;
                theme::set_window_focused(false);
                let hold = self.hold_before(false);
                let min_check = window::latest()
                    .and_then(window::is_minimized)
                    .map(Message::MinimizedCheck);
                Task::batch([hold, min_check])
            }
            Message::Focused => {
                self.window_focused = true;
                self.minimized = false;
                self.unfocused_since = None;
                self.idle_relieved = false;
                theme::set_window_focused(true);
                if self.library_snapshot.as_ref().is_some_and(|s| s.watching) {
                    self.library_tick()
                } else {
                    Task::none()
                }
            }
            Message::MinimizedCheck(Some(true)) => {
                self.minimized = true;
                self.relieve_minimized_pressure();
                Task::none()
            }
            Message::MinimizedCheck(_) => Task::none(),
            Message::IdleMemoryRelief => {
                if !self.window_focused && !self.idle_relieved {
                    self.idle_relieved = true;
                    self.relieve_minimized_pressure();
                }
                Task::none()
            }
            Message::FlushSettings => {
                let latest = self.prefs_dirty_at.max(self.perf_dirty_at);
                if let Some(at) = latest {
                    let elapsed = at.elapsed();
                    if elapsed < SETTINGS_SAVE_DEBOUNCE {
                        let wait = SETTINGS_SAVE_DEBOUNCE - elapsed;
                        return Task::perform(
                            async move {
                                std::thread::sleep(wait);
                            },
                            |()| Message::FlushSettings,
                        );
                    }
                }
                self.flush_settings();
                Task::none()
            }
            Message::Noop => Task::none(),
            Message::UiStyle(style) => {
                theme::set_ui_style(style);
                self.set_prefs(Presentation {
                    ui_style: style,
                    ..self.prefs
                })
            }
            Message::SettingsSearch(query) => {
                self.settings_search = query;
                Task::none()
            }
            Message::ResetSettingsCard(card) => self.reset_settings_card(card),
            Message::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                self.view_resized()
            }
            Message::EraseHoldStart(shoot) => {
                self.erase_hold = Some((shoot, Instant::now()));
                Task::none()
            }
            Message::EraseHoldCancel => {
                self.erase_hold = None;
                Task::none()
            }
            Message::NativeMenu(action) => self.handle_native_menu(action),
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

    /// The sizes the debug overlay prints, in the order scripts parse them.
    fn metrics_line(&self) -> String {
        let m = &self.metrics;
        format!(
            "menu={} toolbar={} rail={} header={} strip={} tray={} gutter={} icon={}",
            m.menu_h,
            m.toolbar_h,
            self.rail_width(),
            m.header_h,
            m.strip_h,
            m.tray_h,
            m.gutter,
            m.icon
        )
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

    /// Select entry `i` alone in the grid, and start any Shift-click range
    /// from it.
    fn select(&mut self, i: usize) {
        self.selection.clear();
        self.anchor = Some(i);
        self.focus(i);
    }

    /// Make entry `i` the focused photo, leaving the rest of the selection,
    /// and read its stack for the library's undo, redo and rotate.
    fn focus(&mut self, i: usize) {
        self.selected = Some(i);
        self.renamed_last = false;
        self.ensure_meta(i);
        let stack = self.config.edits.load(&self.config.entries[i].path);
        if let Ok(s) = &stack {
            self.learn_turns(i, s);
        }
        self.picked = Some(stack);
        self.sync_properties();
    }

    /// Shift-click on grid position `to`: select every shown photo from the
    /// anchor to it, inclusive, and focus it. With no anchor shown, it is a
    /// plain click.
    fn select_range(&mut self, to: usize) {
        let entry = self.shown[to];
        let Some(from) = self.anchor.or(self.selected).and_then(|a| self.pos_of(a)) else {
            self.select(entry);
            return;
        };
        let (lo, hi) = (from.min(to), from.max(to));
        self.selection = self.shown[lo..=hi].to_vec();
        self.selection.sort_unstable();
        self.focus(entry);
    }

    /// Edit > Select All: every photo the grid shows, which a search narrows.
    /// The focused photo stays focused if it is shown, else the first is.
    fn select_all(&mut self) -> Task<Message> {
        let Some(&first) = self.shown.first() else {
            return Task::none();
        };
        if self.lightbox.is_some() {
            return Task::none();
        }
        let focus = self
            .selected
            .filter(|&i| self.pos_of(i).is_some())
            .unwrap_or(first);
        self.selection = self.shown.clone();
        self.selection.sort_unstable();
        self.anchor = self.anchor.or(Some(focus));
        self.focus(focus);
        self.read_facts(focus)
    }

    /// The selected photos, entry indices ascending: the range or Select All
    /// set while it holds the focused photo, else the focused photo alone.
    fn selected_set(&self) -> Vec<usize> {
        match self.selected {
            Some(i) if self.selection.binary_search(&i).is_ok() => self.selection.clone(),
            Some(i) => vec![i],
            None => Vec::new(),
        }
    }

    /// More than one photo is selected.
    fn several(&self) -> bool {
        self.selection.len() > 1
            && self
                .selected
                .is_some_and(|i| self.selection.binary_search(&i).is_ok())
    }

    /// What a photo command acts on: the open photo, else the selection.
    fn targets(&self) -> Vec<usize> {
        match &self.lightbox {
            Some(lb) => vec![lb.index],
            None => self.selected_set(),
        }
    }

    /// Open the right-click menu for `target` at `at`, in window
    /// coordinates, in place of any open menu.
    fn open_context(&mut self, target: ContextTarget, at: iced::Point) {
        self.menu = Some(MenuId::Context(target));
        self.menu_cursor = None;
        self.context_at = at;
    }

    /// Forget photo `i`'s thumbnail so it is rendered again with its current
    /// edit stack. A thumbnail still in flight is left to land: it reads the
    /// stack when it renders.
    fn drop_thumb(&mut self, i: usize) {
        self.pipeline.forget_rendered(i);
        if matches!(self.slots[i], Slot::Ready(_)) {
            self.ready -= 1;
        }
        if matches!(self.slots[i], Slot::Ready(_) | Slot::Failed) {
            self.set_slot(i, Slot::Empty);
            if let Some(tick) = self.slot_ticks.get_mut(i) {
                *tick = 0;
            }
        }
    }

    /// [`Self::drop_thumb`] and ask for it again, in whichever screen shows it.
    fn refresh_thumb(&mut self, i: usize) {
        self.drop_thumb(i);
        if self.lightbox.is_some() {
            self.request_strip(i);
        } else {
            self.request_visible();
        }
    }

    fn learn_turns(&mut self, i: usize, stack: &EditStack) {
        self.turns[i] = turns_of(stack);
        self.turns_known[i] = true;
    }

    /// The files of these entries.
    fn paths_of(&self, items: &[usize]) -> Vec<PathBuf> {
        items
            .iter()
            .map(|&i| self.config.entries[i].path.clone())
            .collect()
    }

    /// These entries' file names, joined for a status line.
    fn names(&self, items: &[usize]) -> String {
        let names: Vec<String> = items
            .iter()
            .map(|&i| file_name(&self.config.entries[i].path))
            .collect();
        names.join(", ")
    }

    /// Print `s` in the status line of the screen showing.
    fn say(&mut self, s: String) {
        match self.lightbox.as_mut() {
            Some(lb) => lb.status = s,
            None => self.status = s,
        }
    }

    /// Move `items` to the system Trash, one by one. Each one moved leaves
    /// the grid and the tray; the status line names any that did not move,
    /// and Edit > Undo Delete puts the moved ones back.
    fn trash(&mut self, items: &[usize]) {
        let (mut moved, mut gone, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        for &i in items {
            let path = self.config.entries[i].path.clone();
            let (size, mtime) = desk::record_before_trash(&path);
            match self.desk.trash(&path) {
                Ok(at) => {
                    self.trashed[i] = true;
                    gone.push(i);
                    moved.push(desk::TrashRecord {
                        original: path,
                        trashed: at,
                        deleted_at: desk::now_secs(),
                        size,
                        mtime,
                    });
                }
                Err(e) => failed.push(format!("{} ({e})", file_name(&path))),
            }
        }
        self.held.retain(|i| !gone.contains(i));
        self.status = if failed.is_empty() {
            format!(
                "Moved {} to the Trash; Edit > Undo Delete puts them back",
                photos(gone.len())
            )
        } else {
            format!(
                "Moved {} of {} to the Trash ({}); could not move {}",
                gone.len(),
                items.len(),
                if gone.is_empty() {
                    "none".to_owned()
                } else {
                    self.names(&gone)
                },
                failed.join(", ")
            )
        };
        if !moved.is_empty() {
            if let Some(journal) = self.trash_journal.as_mut() {
                if let Err(e) = journal.trashed(&moved) {
                    self.status = format!(
                        "{}. Undo Delete may not survive a restart: {e}",
                        self.status
                    );
                }
            }
            self.trash_undo.push(moved);
        }
        self.refilter();
        self.request_visible();
    }

    /// Open the trash undo journal at `path`: its pending deletes become
    /// Undo Delete's stack, and a library row whose photo is still in the
    /// Trash stays hidden. A journal that does not open leaves undo in
    /// memory and says why.
    pub(crate) fn attach_trash_journal(&mut self, path: &std::path::Path) {
        match desk::TrashJournal::open(path) {
            Ok((journal, pending, note)) => {
                self.trash_journal = Some(journal);
                self.trash_undo = pending;
                if let Some(note) = note {
                    self.say(note);
                }
                self.mark_pending_trashed();
            }
            Err(e) => self.say(format!("Undo Delete is kept for this session only: {e}")),
        }
    }

    /// Hide each row whose photo an undoable delete moved and that is not
    /// back on disk.
    fn mark_pending_trashed(&mut self) {
        let gone: std::collections::HashSet<&std::path::Path> = self
            .trash_undo
            .iter()
            .flatten()
            .filter(|r| !r.original.exists())
            .map(|r| r.original.as_path())
            .collect();
        if gone.is_empty() {
            return;
        }
        for (i, entry) in self.config.entries.iter().enumerate() {
            if gone.contains(entry.path.as_path()) {
                self.trashed[i] = true;
            }
        }
    }

    /// Put the last delete's photos back at their own paths, never over a
    /// file there. One that cannot go back stays in the Trash and in the
    /// undo, named. One no longer in the Trash leaves the undo, named. A
    /// photo the grid no longer lists comes back through a library rescan.
    fn untrash(&mut self) {
        let Some(batch) = self.trash_undo.pop() else {
            return;
        };
        let (mut back, mut left, mut failed) = (0, Vec::new(), Vec::new());
        let mut rescan = false;
        for rec in batch {
            let name = file_name(&rec.original);
            // Only a definite NotFound forgets the record. Any other error,
            // a permission refusal included, keeps it and names it.
            match std::fs::symlink_metadata(&rec.trashed) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    failed.push(format!("{name} (no longer in the Trash)"));
                    self.settle(&rec);
                    continue;
                }
                Err(e) => {
                    failed.push(format!("{name} (the Trash could not be read: {e})"));
                    left.push(rec);
                    continue;
                }
            }
            match std::fs::symlink_metadata(&rec.original) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(_) => {
                    failed.push(format!(
                        "{name} (a file is already at {}; both are left as they are)",
                        rec.original.display()
                    ));
                    left.push(rec);
                    continue;
                }
                Err(e) => {
                    failed.push(format!("{name} (its folder could not be read: {e})"));
                    left.push(rec);
                    continue;
                }
            }
            match self.desk.restore(&rec.trashed, &rec.original) {
                Ok(()) => {
                    back += 1;
                    match self
                        .config
                        .entries
                        .iter()
                        .position(|e| e.path == rec.original)
                    {
                        Some(i) => {
                            self.trashed[i] = false;
                            self.drop_thumb(i);
                        }
                        None => rescan = true,
                    }
                    self.settle(&rec);
                }
                Err(e) => {
                    failed.push(format!("{name} ({e})"));
                    left.push(rec);
                }
            }
        }
        self.status = if failed.is_empty() {
            format!("Put {} back from the Trash", photos(back))
        } else {
            format!(
                "Put {} back; not put back: {}",
                photos(back),
                failed.join(", ")
            )
        };
        if !left.is_empty() {
            self.trash_undo.push(left);
        }
        if rescan {
            if let Some(surface) = self.config.library.clone() {
                if let Err(e) = surface.start_scan() {
                    self.say(format!("{}. The library did not rescan: {e}", self.status));
                }
            }
        }
        self.refilter();
        self.request_visible();
    }

    /// Write that `rec` is back or gone to the journal, if there is one.
    fn settle(&mut self, rec: &desk::TrashRecord) {
        if let Some(journal) = self.trash_journal.as_mut() {
            if let Err(e) = journal.settled(rec) {
                self.status = format!("{}. {e}", self.status);
            }
        }
    }

    /// Hold every selected photo in the tray that is not held already.
    fn hold(&mut self) {
        for i in self.selected_set() {
            if !self.held.contains(&i) {
                self.held.push(i);
            }
        }
    }

    /// Toggle hold state for the open photo or selected photos. If all target
    /// photos are already held, unhold them; otherwise hold the missing ones.
    fn toggle_hold(&mut self) {
        let targets = self.targets();
        if targets.is_empty() {
            return;
        }
        let all_held = targets.iter().all(|i| self.held.contains(i));
        if all_held {
            self.held.retain(|i| !targets.contains(i));
        } else {
            for i in targets {
                if !self.held.contains(&i) {
                    self.held.push(i);
                }
            }
        }
    }

    /// Whether any modal dialog or overlay is currently open, blocking plain
    /// single-key shortcuts.
    fn modal_open(&self) -> bool {
        let update_open = !matches!(
            self.updates.phase,
            crate::update::Phase::Idle | crate::update::Phase::Checking { manual: false }
        );
        self.viewer.is_some()
            || self.slideshow.is_some()
            || self.timeline.is_some()
            || self.panel.is_some()
            || self.output_retry.is_some()
            || self.print.is_some()
            || self.collage.is_some()
            || self.output_panel
            || self.confirm_trash.is_some()
            || self.new_folder.is_some()
            || self.rename.is_some()
            || self.album_dialog.is_some()
            || self.album_picker.is_some()
            || self.shortcuts
            || self.batch_rename.is_some()
            || self.export_dialog.is_some()
            || self.html_dialog.is_some()
            || self.poster_dialog.is_some()
            || self.album_delete.is_some()
            || self.batch_edit.ask
            || self.folder_manager
            || self.guided_import
            || self.picasa_import.is_some()
            || self.about
            || self.setup.is_some()
            || update_open
    }

    /// Record an export completion toast with an optional path for Finder reveal.
    pub(super) fn show_toast(&mut self, message: String, reveal: Option<PathBuf>) {
        self.toast = Some(ExportToast {
            message,
            reveal,
            shown_at: Instant::now(),
        });
    }

    /// Which zoom preset (`Fit`, `Fill`, or `1:1`) currently matches the
    /// Edit viewport, or `None` once the user zooms away with slider or wheel.
    pub(super) fn active_zoom_preset(&self, lb: &Lightbox) -> Option<ScaleMode> {
        if (lb.viewport.relative - 1.0).abs() < 0.01 {
            Some(lb.viewport.mode)
        } else {
            None
        }
    }

    /// Live zoom readout beside the Edit zoom slider (e.g. `Fit (42%)` or `100%`).
    pub(super) fn zoom_readout(&self, lb: &Lightbox) -> String {
        let pct = self.stage_space(lb).map(|space| {
            let scale_1to1 = space.base_scale(ScaleMode::Pixel1To1);
            let shown_scale = lb.viewport.layout_in(&space).shown.0 / space.frame.0.max(1.0);
            if scale_1to1 > 0.0 {
                ((shown_scale / scale_1to1) * 100.0).round().max(1.0) as u32
            } else {
                100
            }
        });
        match self.active_zoom_preset(lb) {
            Some(ScaleMode::Fit) => match pct {
                Some(p) => format!("Fit ({p}%)"),
                None => "Fit".to_owned(),
            },
            Some(ScaleMode::Fill) => match pct {
                Some(p) => format!("Fill ({p}%)"),
                None => "Fill".to_owned(),
            },
            Some(ScaleMode::Pixel1To1) => "100%".to_owned(),
            None => match pct {
                Some(p) => format!("{p}%"),
                None => format!("{}%", (lb.viewport.relative * 100.0).round() as u32),
            },
        }
    }

    /// Reset a single effect shape slider back to its default without altering
    /// other adjustments. Commits one undo step if the effect is active.
    fn reset_shape(&mut self, which: ShapeReset) -> Task<Message> {
        self.commit();
        match which {
            ShapeReset::Focal(field) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::FocalBw))
                {
                    return Task::none();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let [cx, cy] = lb.focal.centre();
                let [dx, dy] = FocalBw::DEFAULT.centre();
                let (mut size, mut sharpness, mut cx, mut cy) =
                    (lb.focal.size(), lb.focal.sharpness(), cx, cy);
                match field {
                    FocalField::Size => size = FocalBw::DEFAULT.size(),
                    FocalField::Sharpness => sharpness = FocalBw::DEFAULT.sharpness(),
                    FocalField::CentreX => cx = dx,
                    FocalField::CentreY => cy = dy,
                }
                let Ok(shape) = FocalBw::new(0.0, size, sharpness, cx, cy) else {
                    return Task::none();
                };
                lb.focal = shape;
                let amount = value_of(lb, OpKind::FocalBw);
                if amount > 0.0 {
                    lb.drag = op_for(lb, OpKind::FocalBw, amount);
                    self.commit();
                    return self.render();
                }
                Task::none()
            }
            ShapeReset::Soft(field) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::SoftFocus))
                {
                    return Task::none();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let [cx, cy] = lb.soft.centre();
                let [dx, dy] = SoftFocus::DEFAULT.centre();
                let (mut size, mut sharpness, mut cx, mut cy) =
                    (lb.soft.size(), lb.soft.sharpness(), cx, cy);
                match field {
                    FocalField::Size => size = SoftFocus::DEFAULT.size(),
                    FocalField::Sharpness => sharpness = SoftFocus::DEFAULT.sharpness(),
                    FocalField::CentreX => cx = dx,
                    FocalField::CentreY => cy = dy,
                }
                let Ok(shape) = SoftFocus::new(0.0, size, sharpness, cx, cy) else {
                    return Task::none();
                };
                lb.soft = shape;
                let amount = value_of(lb, OpKind::SoftFocus);
                if amount > 0.0 {
                    lb.drag = op_for(lb, OpKind::SoftFocus, amount);
                    self.commit();
                    return self.render();
                }
                Task::none()
            }
            ShapeReset::GlowRadius => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::Glow))
                {
                    return Task::none();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let Ok(shape) = Glow::new(0.0, Glow::DEFAULT.radius()) else {
                    return Task::none();
                };
                lb.glow = shape;
                let intensity = value_of(lb, OpKind::Glow);
                if intensity > 0.0 {
                    lb.drag = op_for(lb, OpKind::Glow, intensity);
                    self.commit();
                    return self.render();
                }
                Task::none()
            }
            ShapeReset::Grad(field) => {
                if self
                    .lightbox
                    .as_ref()
                    .is_none_or(|lb| !lb.op_editable(OpKind::GraduatedTint))
                {
                    return Task::none();
                }
                let Some(lb) = self.lightbox.as_mut() else {
                    return Task::none();
                };
                let (mut shade, mut feather, mut split) =
                    (lb.grad.shade(), lb.grad.feather(), lb.grad.split());
                match field {
                    GradField::Shade => shade = GraduatedTint::DEFAULT.shade(),
                    GradField::Feather => feather = GraduatedTint::DEFAULT.feather(),
                    GradField::Split => split = GraduatedTint::DEFAULT.split(),
                }
                let Ok(shape) = GraduatedTint::new(lb.grad_colour, 0.0, shade, feather, split)
                else {
                    return Task::none();
                };
                lb.grad = shape;
                let amount = value_of(lb, OpKind::GraduatedTint);
                if amount > 0.0 {
                    lb.drag = op_for(lb, OpKind::GraduatedTint, amount);
                    self.commit();
                    return self.render();
                }
                Task::none()
            }
        }
    }

    /// Reset one Text panel slider back to its default as one undo step.
    fn reset_text_field(&mut self, field: TextField) -> Task<Message> {
        self.text_change(true, |t| match field {
            TextField::Size => t.with_size(TextBox::DEFAULT_SIZE),
            TextField::Rotation => t.with_rotation(0.0),
            TextField::Outline => t.with_outline_width(0.06),
        })
    }

    /// Reset one Retouch tool slider back to its default.
    fn reset_retouch_field(&mut self, field: RetouchField) -> Task<Message> {
        if let Some(lb) = self.lightbox.as_mut() {
            match field {
                RetouchField::Radius => lb.retouch_radius = Patch::RADIUS_BOUNDS.identity,
                RetouchField::Feather => lb.retouch_feather = Patch::FEATHER_BOUNDS.identity,
                RetouchField::Opacity => lb.retouch_opacity = Patch::OPACITY_BOUNDS.identity,
            }
            lb.retouch_preview = None;
        }
        self.retouch_hover()
    }

    /// The tray: held photos, then the selected photos not held.
    fn tray(&self) -> Vec<usize> {
        let mut t = self.held.clone();
        t.extend(
            self.selected_set()
                .into_iter()
                .filter(|i| !self.held.contains(i)),
        );
        t
    }

    /// The long edge, in pixels, the preview needs to fill the stage: the
    /// photo fitted to the stage's room, at the display's scale factor, in
    /// steps of 64 so a small resize does not rebuild the proxy. Never more
    /// than `base` itself.
    fn proxy_edge(&self, base: &Decoded) -> u32 {
        self.wanted_edge(base).min(base.width.max(base.height))
    }

    /// The long edge the stage would like the proxy at, before `base` caps
    /// it: [`Gallery::proxy_edge`]'s fit, times the zoom the viewport asks.
    fn wanted_edge(&self, base: &Decoded) -> u32 {
        let (w, h) = match self.lightbox.as_ref() {
            Some(lb) => self.pane_room(lb),
            None => self.stage_room(),
        };
        let (bw, bh) = (base.width.max(1) as f32, base.height.max(1) as f32);
        let fit =
            (w / bw).min(h / bh) * bw.max(bh) * self.metrics.scale_factor * self.zoom_factor();
        ((fit / 64.0).ceil() * 64.0).max(PROXY_MIN_EDGE as f32) as u32
    }

    /// How many times larger than the Fit view the viewport shows the frame,
    /// never below 1.0. The default viewport is exactly 1.0.
    fn zoom_factor(&self) -> f32 {
        let Some(lb) = self
            .lightbox
            .as_ref()
            .filter(|lb| !lb.viewport.is_default())
        else {
            return 1.0;
        };
        let Some(space) = self.stage_space(lb) else {
            return 1.0;
        };
        let fit = Viewport::default().layout_in(&space).shown.0;
        let now = lb.viewport.layout_in(&space).shown.0;
        if fit > 0.0 {
            (now / fit).max(1.0)
        } else {
            1.0
        }
    }

    /// The long edge of the photo's source pixels: its header's size when
    /// the Edit screen has read it, never less than what `base` holds.
    fn source_long(&self, lb: &Lightbox) -> u32 {
        let have = lb.base.as_ref().map_or(0, |b| b.width.max(b.height));
        let header = self
            .facts
            .as_ref()
            .filter(|(i, _)| *i == lb.index)
            .and_then(|(_, f)| f.info.dimensions)
            .map_or(0, |(w, h)| w.max(h));
        header.max(have)
    }

    /// What the viewport lays out: the room, the frame on the stage, the
    /// window's scale factor and the source pixels per frame pixel.
    fn stage_space(&self, lb: &Lightbox) -> Option<viewport::Space> {
        let (t, edges) = match (&lb.image, &self.slots[lb.index]) {
            (Some(Ok(t)), _) => (t, lb.image_edges),
            (None, Slot::Ready(t)) => (t, (0, 0)),
            _ => return None,
        };
        let mut space = viewport::Space {
            room: self.pane_room(lb),
            frame: settled_frame((t.width, t.height), edges),
            scale_factor: self.metrics.scale_factor,
            px_ratio: 1.0,
        };
        if edges.1 > 0 {
            space.px_ratio = (self.source_long(lb) as f32 / edges.1 as f32).max(1.0);
        }
        Some(space)
    }

    /// Where the viewport puts the frame on the stage now.
    fn stage_layout(&self) -> Option<viewport::Layout> {
        let lb = self.lightbox.as_ref()?;
        Some(lb.viewport.layout_in(&self.stage_space(lb)?))
    }

    /// After the viewport's scale changed: render again if the stage now
    /// wants another proxy size, and ask for the source-size photo if the
    /// zoom needs more pixels than `base` holds. A view that no longer needs
    /// them gives the source-size pixels (and their lease) back and renders
    /// from `base` again.
    fn view_changed(&mut self) -> Task<Message> {
        let wanted = self.detail_wanted();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let mut dropped = false;
        if !wanted && lb.detail == Detail::Done {
            lb.detail = Detail::Idle;
            dropped = lb.detail_px.take().is_some();
            if dropped {
                lb.proxies.clear();
            }
        }
        let Some(lb) = self.lightbox.as_ref() else {
            return Task::none();
        };
        let Some(source) = self.render_source(lb) else {
            return Task::none();
        };
        let render =
            if lb.image.is_some() && (dropped || self.proxy_edge(&source) != lb.image_edges.1) {
                self.render()
            } else {
                Task::none()
            };
        Task::batch([render, self.detail_task()])
    }

    /// The window or its scale factor changed: with a zoomed or panned view
    /// the centre is held to the new room, and the proxy and the source-size
    /// load follow as they do for any change of the view. The default view
    /// needs nothing.
    fn view_resized(&mut self) -> Task<Message> {
        if self
            .lightbox
            .as_ref()
            .is_none_or(|lb| lb.viewport.is_default())
        {
            return Task::none();
        }
        if let Some(layout) = self.stage_layout() {
            if let Some(lb) = self.lightbox.as_mut() {
                lb.viewport.centre = layout.centre;
            }
        }
        self.view_changed()
    }

    /// Whether the viewport wants more pixels than `base` holds and the
    /// photo has them to give.
    fn detail_wanted(&self) -> bool {
        self.lightbox
            .as_ref()
            .is_some_and(|lb| self.detail_wanted_for(lb))
    }

    fn detail_wanted_for(&self, lb: &Lightbox) -> bool {
        if lb.viewport.is_default() {
            return false;
        }
        let Some(base) = lb.base.as_ref() else {
            return false;
        };
        let have = base.width.max(base.height);
        self.source_long(lb) > have && self.wanted_edge(base) > have
    }

    /// The pixels the preview renders from: the source-size pixels while the
    /// viewport wants them and they are held, else `base`.
    fn render_source(&self, lb: &Lightbox) -> Option<Arc<Decoded>> {
        match &lb.detail_px {
            Some(d) if self.detail_wanted_for(lb) => Some(d.px.clone()),
            _ => lb.base.clone(),
        }
    }

    /// Zoom about the room point `pt` by `factor`.
    fn zoom_at(&mut self, pt: (f32, f32), factor: f32) -> Task<Message> {
        let Some(space) = self.lightbox.as_ref().and_then(|lb| self.stage_space(lb)) else {
            return Task::none();
        };
        if let Some(lb) = self.lightbox.as_mut() {
            lb.viewport.zoom_about(pt, factor, &space);
        }
        self.view_changed()
    }

    /// The source-size load a zoom needs, as the lightbox serial, the path and
    /// the edge to load at, and marks it in flight. `None` when the view is
    /// the default, `base` already holds the source, the zoom fits in `base`,
    /// or the load was asked for already.
    fn detail_job(&mut self) -> Option<(u64, PathBuf, u32)> {
        let lb = self.lightbox.as_ref()?;
        if lb.detail != Detail::Idle || !self.detail_wanted_for(lb) {
            return None;
        }
        let source = self.source_long(lb);
        let path = self.config.entries[lb.index].path.clone();
        let lb = self.lightbox.as_mut()?;
        lb.detail = Detail::Loading;
        // The note never replaces a message already on the line.
        if lb.status.is_empty() {
            lb.status = format!("{DETAIL_NOTE} ({source} px) for this zoom");
        }
        Some((lb.serial, path, source))
    }

    /// [`Gallery::detail_job`] run on a thread through the application's
    /// loader, the same governed decode the lightbox opens through.
    fn detail_task(&mut self) -> Task<Message> {
        let Some((serial, path, edge)) = self.detail_job() else {
            return Task::none();
        };
        let loader = self.config.loader.clone();
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(loader.load(&path, edge));
        });
        Task::perform(rx, move |r| {
            Message::Detail(
                serial,
                Arc::new(r.unwrap_or_else(|_| Err("loader thread died".into()))),
            )
        })
    }

    /// The logical size the stage shows the current frame at, as
    /// [`stage_fit`] gives it for the current stage room.
    fn shown_size(&self) -> Option<(f32, f32)> {
        let lb = self.lightbox.as_ref()?;
        lb.image.as_ref()?.as_ref().ok()?;
        Some(self.stage_layout()?.shown)
    }

    /// The `FOTELLA_STAGE_LOG` line for the frame on the stage.
    fn stage_line(&self) -> Option<String> {
        let lb = self.lightbox.as_ref()?;
        let t = lb.image.as_ref()?.as_ref().ok()?;
        let (w, h) = self.shown_size()?;
        Some(format!(
            "stage: frame={} settled={} drag={} shown={w:.1}x{h:.1}",
            t.width.max(t.height),
            lb.image_edges.1,
            u8::from(lb.drag.is_some()),
        ))
    }

    /// Re-render the lightbox preview from the proxy, the stored stack and
    /// the slider being dragged. At most one render runs; a slider move
    /// during it marks the preview dirty and the next render starts when
    /// this one lands.
    fn render(&mut self) -> Task<Message> {
        let Some((serial, job)) = self.render_job() else {
            return Task::none();
        };
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Arc::new(job()));
        });
        Task::perform(rx, move |r| Message::Rendered(serial, r.ok()))
    }

    /// The next preview render, as the lightbox serial it is for and the job
    /// that produces it, or `None` when no render should start now.
    fn render_job(&mut self) -> Option<RenderJob> {
        let lb0 = self.lightbox.as_ref()?;
        let base = lb0.base.clone()?;
        // The pixels the stage renders from: `base`, or the source-size
        // pixels while the view wants them.
        let source = self.render_source(lb0)?;
        let detail_used = !Arc::ptr_eq(&source, &base);
        let mut edge = self.proxy_edge(&source);
        let settled = edge;
        let lb = self.lightbox.as_mut()?;
        if lb.rendering {
            lb.dirty = true;
            return None;
        }
        lb.rendering = true;
        lb.dirty = false;
        // The preview shows the unsaved edit while one is held.
        let mut preview = lb.shown_stack().cloned().unwrap_or_default();
        if lb.crop.is_some() {
            // The crop tool draws over the photo as rotated: no crop, no straighten.
            preview.clear(OpKind::Crop);
            preview.clear(OpKind::Straighten);
        }
        if let Some(op) = lb.drag.clone() {
            // Every slider's range is its op's bounds, so this cannot fail.
            let _ = preview.set(op);
        }
        if let Some(list) = lb.retouch_preview.clone().filter(|_| lb.retouch_tool) {
            let _ = preview.set(Op::Retouch(list));
            edge = edge.min(DRAG_EDGE);
        }
        if lb.drag.is_some() {
            edge = edge.min(DRAG_EDGE);
        }
        let proxy = lb
            .proxies
            .iter()
            .find(|p| p.width.max(p.height) == edge)
            .cloned();
        let tile_parity = lb.tile_parity();
        let tiles: Vec<(usize, Op)> = (0..EFFECTS.len())
            .filter_map(|e| {
                Some((
                    e,
                    effect_preview(e, lb.tint, lb.filter, lb.grad_colour, lb.grain_seed)?,
                ))
            })
            .collect();
        let serial = lb.serial;
        let source_id = lb.source_id;
        let before_job = lb.before_job(settled, Arc::as_ptr(&source) as usize);
        let before_proxy = lb
            .proxies
            .iter()
            .find(|p| p.width.max(p.height) == settled)
            .cloned();
        // A float record previews as its live record, else the unsaved
        // candidate, with the slider being dragged applied.
        let record = match (&lb.unsaved, &lb.v2) {
            (
                Some(Unsaved {
                    candidate: Candidate::V2(c),
                    ..
                }),
                Some(_),
            ) => Some(fotella_edit::StackRecord::V2(c.clone())),
            (
                Some(Unsaved {
                    candidate: Candidate::V3(c),
                    ..
                }),
                Some(_),
            ) => Some(fotella_edit::StackRecord::V3(c.clone())),
            _ => lb.v2.clone(),
        }
        .map(|mut record| {
            // The version 3 crop tool draws over the rotated and straightened
            // frame, the frame a stored rect is a fraction of: no crop, and
            // Straighten stays applied. No crop tool opens on version 2.
            if let (true, fotella_edit::StackRecord::V3(f)) = (lb.crop.is_some(), &mut record) {
                let _ = f.set(Op::Crop(CropRect::FULL));
            }
            if let Some(op) = lb.drag.clone() {
                match &mut record {
                    fotella_edit::StackRecord::V2(f) => {
                        let _ = f.set(op);
                    }
                    fotella_edit::StackRecord::V3(f) => {
                        let _ = f.set(op);
                    }
                    fotella_edit::StackRecord::V1(_) => {}
                }
            }
            record
        });
        let handoff = self.display.as_ref().map(|d| d.handoff());
        let keep = self.keep_stage;
        let request = self.perf.backend;
        // The decode the stage's pixels came from: a RAW photo's shared worker
        // decode, named with its run, or the loader's plain decode.
        let decode = base.source.clone();
        let decode_row = move || crate::loader::decode_row(decode.as_deref(), request);
        // A version 2 preview leases from the application's governor, which
        // only the display path carries; without one it is refused, never
        // given a governor of its own. The application's GPU device is
        // consulted for the reason only: GPU preview kernels stay off until
        // their GPU memory is accounted for, so every node runs on the CPU.
        let governor = self.display.as_ref().map(|d| d.governor().clone());
        let gpu_ctx: Result<Arc<fotella_gpu::GpuContext>, String> =
            match self.display.as_ref().map(|d| d.gpu()) {
                Some(Ok(g)) => Ok(g.clone()),
                Some(Err(e)) => Err(format!("the application opened no GPU device: {e}")),
                None => Err("no display path is configured, so no GPU device".to_string()),
            };
        let cost_model = if gpu_ctx.is_ok() {
            fotella_gpu::MEASURED_COST_MODEL
        } else {
            fotella_edit::backend::NO_COST_MODEL
        };
        Some((
            serial,
            Box::new(move || {
                let run = |src: &Arc<Decoded>,
                           proxy: Option<Arc<Decoded>>,
                           edge: u32,
                           settled: u32|
                 -> Render {
                    let (proxy, built) = match proxy {
                        Some(p) => (p, None),
                        None => {
                            let p = Arc::new(downscale(src, edge));
                            (p.clone(), Some(p))
                        }
                    };
                    let t = Instant::now();
                    let (width, height, rgba, mut nodes, ms) = match &record {
                        // Float records render through the instrumented
                        // executor; its record, run identifier and all, is the one
                        // the report shows. The decode the loader ran leads it.
                        Some(record) => {
                            let gpu_ref: Result<&dyn fotella_image::accel::PixelAccelerator, &str> =
                                match &gpu_ctx {
                                    Ok(g) => Ok(g.as_ref()),
                                    Err(e) => Err(e.as_str()),
                                };
                            let backends = fotella_edit::Backends {
                                request,
                                gpu: gpu_ref,
                                cost: cost_model,
                            };
                            let done = governor
                                .as_ref()
                                .ok_or_else(|| {
                                    "no application memory governor is configured".to_string()
                                })
                                .and_then(|g| {
                                    render_v2_preview(record, &proxy, source_id, g, &backends)
                                });
                            match done {
                                Ok((width, height, rgba, mut nodes)) => {
                                    let ms = t.elapsed().as_secs_f64() * 1e3;
                                    nodes.nodes.insert(0, decode_row());
                                    (width, height, rgba, nodes, ms)
                                }
                                Err(e) => {
                                    return Render {
                                        shown: Err(format!("float preview not rendered: {e}")),
                                        mean: 0.0,
                                        hash: 0,
                                        ms: t.elapsed().as_secs_f64() * 1e3,
                                        histogram: Box::new([[0; HIST_BINS]; 3]),
                                        small: Decoded {
                                            width: 0,
                                            height: 0,
                                            rgba: Vec::new(),
                                            source: None,
                                        },
                                        effects: Vec::new(),
                                        proxy: built,
                                        nodes: Default::default(),
                                        stage: None,
                                        before: None,
                                        edges: (edge, settled),
                                    };
                                }
                            }
                        }
                        None => {
                            let (width, height, rgba) = render_banded(&preview, &proxy, source_id);
                            let ms = t.elapsed().as_secs_f64() * 1e3;
                            // Version 1 stacks render through the byte renderer: the
                            // decode the loader ran and every byte-renderer node, on
                            // the CPU. These rows are rebuilt from the stack after the
                            // render, and the record says so.
                            let v1 = fotella_edit::record_v1(
                                &preview,
                                proxy.width,
                                proxy.height,
                                fotella_core::backend::NodeStage::Preview,
                                request,
                            );
                            let mut nodes = fotella_core::backend::BackendRecord {
                                provenance: v1.provenance,
                                ..Default::default()
                            };
                            nodes.push(decode_row());
                            nodes.nodes.extend(v1.nodes);
                            (width, height, rgba, nodes, ms)
                        }
                    };
                    let image = Decoded {
                        width,
                        height,
                        rgba,
                        source: None,
                    };
                    let small = shrink(&image, PREVIEW_EDGE);
                    let effects = tiles
                        .iter()
                        .filter_map(|(e, op)| {
                            let tile = render_tile(
                                op,
                                tile_parity,
                                small.width,
                                small.height,
                                &small.rgba,
                                source_id,
                            )?;
                            Some((*e, tile))
                        })
                        .collect();
                    let mean = mean_rgb(&image.rgba);
                    let hash = fnv1a(&image.rgba);
                    let histogram = histogram(&image.rgba);
                    // The stage image is encoded for the display here, off the UI
                    // thread. The mean, hash and histogram describe the rendered sRGB
                    // pixels, before the display transform.
                    let stage = keep.then(|| image.clone());
                    // The Before frame, on the settled proxy of the same
                    // pixels, so its frame is the one the After settles at.
                    let before = before_job.as_ref().map(|job| {
                        let settled_proxy = if edge == settled {
                            proxy.clone()
                        } else {
                            match &before_proxy {
                                Some(p) => p.clone(),
                                None => Arc::new(downscale(src, settled)),
                            }
                        };
                        let gpu_ref: Result<&dyn fotella_image::accel::PixelAccelerator, &str> =
                            match &gpu_ctx {
                                Ok(g) => Ok(g.as_ref()),
                                Err(e) => Err(e.as_str()),
                            };
                        let backends = fotella_edit::Backends {
                            request,
                            gpu: gpu_ref,
                            cost: cost_model,
                        };
                        job.run(
                            &settled_proxy,
                            source_id,
                            governor.as_ref(),
                            &backends,
                            keep,
                            handoff.as_ref(),
                        )
                    });
                    let shown = match &handoff {
                        Some(h) => {
                            let (shown, node) = h.thumb_recorded(image);
                            nodes.push(node);
                            shown
                        }
                        None => Ok(to_thumb(image)),
                    };
                    Render {
                        mean,
                        hash,
                        ms,
                        histogram,
                        shown,
                        small,
                        effects,
                        proxy: built,
                        nodes,
                        stage,
                        before,
                        edges: (edge, settled),
                    }
                };
                // A render refused at the source size (a float preview or the
                // display frame) is not the stage's answer: it runs again
                // from `base`, which the stage always could hold.
                let first = run(&source, proxy, edge, settled);
                if detail_used && first.shown.is_err() {
                    let cap = base.width.max(base.height);
                    return run(&base, None, edge.min(cap), settled.min(cap));
                }
                first
            }),
        ))
    }

    /// Record the slider being dragged as one undoable edit and save it, if
    /// it changed anything.
    fn commit(&mut self) {
        let Some(lb) = self.lightbox.as_mut() else {
            return;
        };
        let Some(op) = lb.drag.take() else { return };
        // A failed save is unresolved: no further edit is taken until Retry
        // or Discard, so the held candidate is never built upon or lost.
        if lb.unsaved.is_some() {
            lb.status = UNSAVED_REFUSES.into();
            return;
        }
        let Some(mut candidate) = lb.live_candidate() else {
            return;
        };
        let now = candidate.get(op.kind());
        if now.as_ref() == Some(&op) || (now.is_none() && op.is_identity()) {
            return;
        }
        let path = self.config.entries[lb.index].path.clone();
        let kind = op.kind();
        let label = describe(op.clone());
        let announces_final_crop = matches!(candidate, Candidate::V3(_))
            && kind == OpKind::Straighten
            && candidate.get(OpKind::Crop).is_some();
        // WI-15: a version 1 stack draws crop before straighten, so an edit
        // that combines the two moves the record to version 3 first. The
        // other ops keep their values. A record that is not edited this way
        // keeps rendering through the frozen version 1 kernels.
        let mut promoted = false;
        if let (Candidate::V1(stack), Some(base)) = (&candidate, lb.base.as_ref()) {
            if fotella_edit::combines_straighten_and_crop(stack, &op) {
                if let Ok(fotella_edit::StackRecord::V3(f)) =
                    fotella_edit::promote_v1_to_final_crop(stack, base.width, base.height)
                {
                    candidate = Candidate::V3(f);
                    promoted = true;
                }
            }
        }
        // The change is made on a clone and the live stack is replaced only
        // when the store has saved it.
        match candidate.set(op) {
            Err(e) => lb.status = format!("Could not apply {}: {e}", kind.key()),
            Ok(()) => {
                lb.land(
                    self.config.edits.as_ref(),
                    path,
                    candidate,
                    if promoted {
                        format!("{PROMOTED_NOTE}. Saved {label}")
                    } else if announces_final_crop {
                        format!("Saved {label}; crop stays in the straightened frame")
                    } else {
                        format!("Saved {label}")
                    },
                    "the edit",
                );
            }
        }
    }

    /// Whether an edit the store refused is waiting for Retry or Discard.
    fn unsaved_open(&self) -> bool {
        self.lightbox
            .as_ref()
            .is_some_and(|lb| lb.unsaved.is_some())
    }

    /// Refuse to leave the photo while an edit is unsaved: say so on the
    /// status line and report true.
    fn blocked_by_unsaved(&mut self) -> bool {
        match self.lightbox.as_mut().filter(|lb| lb.unsaved.is_some()) {
            Some(lb) => {
                lb.status = UNSAVED_REFUSES.into();
                true
            }
            None => false,
        }
    }

    /// Exit, as the window close request, the menu and Cmd+Q ask for it. An
    /// unreleased drag is committed first. If that save fails, or an unsaved
    /// edit already stands, the window stays open on the Retry/Discard choice
    /// and the exit is remembered; resolving the choice completes it.
    fn request_exit(&mut self) -> Task<Message> {
        self.commit();
        if self.unsaved_open() {
            self.exit_requested = true;
            if let Some(lb) = self.lightbox.as_mut() {
                lb.status =
                    "The last edit is not saved. Retry or Discard it, then fotella closes".into();
            }
            return Task::none();
        }
        self.finish_exit()
    }

    fn finish_exit(&mut self) -> Task<Message> {
        self.exit_requested = false;
        self.flush_settings();
        // The viewer alone writes nothing, its session included; over a
        // library the library's session is saved.
        if self.viewer.is_none() || self.config.library.is_some() {
            self.save_session();
        }
        self.exit_issued = true;
        iced::exit()
    }

    /// Retry: save the held candidate again.
    fn retry_unsaved(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Some(u) = lb.unsaved.take() else {
            return Task::none();
        };
        lb.land(
            self.config.edits.as_ref(),
            u.path,
            u.candidate,
            "Saved the edit".into(),
            "the edit",
        );
        if self.exit_requested && !self.unsaved_open() {
            return self.finish_exit();
        }
        self.render()
    }

    /// Discard: drop the held candidate and show the last saved stack again.
    fn discard_unsaved(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if lb.unsaved.take().is_none() {
            return Task::none();
        }
        lb.status = "Discarded the unsaved edit".into();
        self.sync_controls();
        if self.exit_requested {
            return self.finish_exit();
        }
        self.render()
    }

    /// Point the effect, rotation and crop controls at the stack the
    /// lightbox now shows (after an undo, a redo or a discard).
    fn sync_controls(&mut self) {
        let Some(lb) = self.lightbox.as_mut() else {
            return;
        };
        let crop = match lb.shown_get(OpKind::Crop) {
            Some(Op::Crop(rect)) => rect,
            _ => CropRect::FULL,
        };
        resync_crop(&mut lb.crop, &mut lb.crop_grab, crop);
        lb.text_grab = None;
        if let Some(stack) = lb.v3_controls() {
            learn_effects(
                &mut lb.grain_seed,
                &mut lb.tint,
                &mut lb.filter,
                &mut lb.focal,
                &mut lb.grad_colour,
                &mut lb.grad,
                &stack,
            );
            learn_blurs(&mut lb.soft, &mut lb.glow, &stack);
            return;
        }
        let Some(stack) = lb.shown_stack().cloned() else {
            return;
        };
        learn_effects(
            &mut lb.grain_seed,
            &mut lb.tint,
            &mut lb.filter,
            &mut lb.focal,
            &mut lb.grad_colour,
            &mut lb.grad,
            &stack,
        );
        learn_blurs(&mut lb.soft, &mut lb.glow, &stack);
        let (i, t) = (lb.index, turns_of(&stack));
        (self.turns[i], self.turns_known[i]) = (t, true);
    }

    /// The Retry and Discard choice, to sit under the status line of the
    /// Edit screen while an edit is unsaved; `None` otherwise.
    fn unsaved_choice<'a>(&'a self, lb: &'a Lightbox) -> Option<iced::Element<'a, Message>> {
        let u = lb.unsaved.as_ref()?;
        let m = self.m();
        Some(
            iced::widget::column![
                iced::widget::text(format!("Not saved: {}", u.error)).size(m.text.small),
                iced::widget::row![
                    iced::widget::button("Retry").on_press(Message::RetrySave),
                    iced::widget::button("Discard").on_press(Message::DiscardUnsaved),
                ]
                .spacing(m.pad),
            ]
            .spacing(m.pad)
            .into(),
        )
    }

    /// Make `op` one undoable edit at once, as a button does, and re-render.
    /// Version 2 keeps its tools off, so only Reset takes it (Q8), through
    /// `edit_any_record`.
    fn edit_now(&mut self, op: Op) -> Task<Message> {
        if self
            .lightbox
            .as_ref()
            .is_some_and(|lb| !lb.final_frame_editable())
        {
            self.commit();
            return Task::none();
        }
        self.edit_any_record(op)
    }

    /// `edit_now` for any record that can take an edit, version 2 included.
    fn edit_any_record(&mut self, op: Op) -> Task<Message> {
        self.commit();
        let Some(lb) = self
            .lightbox
            .as_mut()
            .filter(|lb| lb.live_candidate().is_some())
        else {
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
        let (Some((x, y)), true, Some(base), Some(stack)) =
            (lb.hover, lb.picking, lb.base.clone(), lb.control_stack())
        else {
            return Task::none();
        };
        lb.picking = false;
        let source_id = lb.source_id;
        // WI-14a: a version 3 record crops in the straightened frame, so its
        // point maps back through crop, straighten and rotate in that order.
        let rgb = if lb.stack.is_err() {
            let (u, v) = final_crop_to_source(&stack, &base, x, y);
            sample_under(&without_geometry(&stack), &base, u, v, source_id)
        } else {
            sample_under(&stack, &base, x, y, source_id)
        };
        // A parity record (version 4 or 5) renders Picasa's cone gains, which
        // is what Picasa's own picker stores; older records keep Bradford.
        let b = if stack.parity() {
            fotella_edit::picasa_neutral_balance_from_sample(rgb)
        } else {
            fotella_edit::neutral_balance_from_sample(rgb)
        };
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

    /// The pixels the user kept, as a small analysis sample: the decoded photo
    /// subsampled to about one megapixel FIRST (so the UI thread never walks
    /// the full decode), then only the stack's rotate and crop applied. Straighten
    /// is skipped on purpose: it only rotates already-cropped pixels, so the
    /// histogram and mean match up to bilinear smoothing, and skipping it keeps
    /// the 0<alpha<255 edge pixels from being over-weighted in the sample.
    /// Source pixels per pixel of [`Self::kept_pixels`], for Auto Color.
    fn analysis_scale(&self) -> f64 {
        self.lightbox
            .as_ref()
            .and_then(|lb| lb.base.as_ref())
            .map_or(1.0, |base| {
                fotella_edit::analysis_scale(base.width, base.height, base.rgba.len())
            })
    }

    fn kept_pixels(&self) -> Option<std::borrow::Cow<'_, [u8]>> {
        self.kept_frame(true).map(|(_, _, px)| px)
    }

    /// [`Self::kept_pixels`] with its dimensions. `sampled == false` keeps the
    /// full decode (Auto Red Eye needs it: a pupil is a few pixels wide and
    /// the analysis sample drops pixels at random).
    fn kept_frame(&self, sampled: bool) -> Option<(u32, u32, std::borrow::Cow<'_, [u8]>)> {
        let lb = self.lightbox.as_ref()?;
        let base = lb.base.as_ref()?;
        let stack = lb.control_stack()?;
        let only = |kinds: &[OpKind]| {
            EditStack::from_ops(
                stack
                    .ops()
                    .into_iter()
                    .filter(|op| kinds.contains(&op.kind())),
            )
            .unwrap_or_default()
        };
        let (w, h, small) = if sampled {
            fotella_edit::analysis_sample(base.width, base.height, &base.rgba)
        } else {
            (
                base.width,
                base.height,
                std::borrow::Cow::Borrowed(base.rgba.as_slice()),
            )
        };
        // WI-14a: a version 3 record crops in the straightened frame, so its
        // sample straightens first and crops second, as its render does.
        let passes = if lb.stack.is_ok() {
            vec![only(&[OpKind::Rotate, OpKind::Flip, OpKind::Crop])]
        } else {
            vec![
                only(&[OpKind::Rotate, OpKind::Flip, OpKind::Straighten]),
                only(&[OpKind::Crop]),
            ]
        };
        if passes.iter().all(EditStack::is_empty) {
            return Some((w, h, small));
        }
        let (mut w, mut h, mut px) = (w, h, small.into_owned());
        for pass in passes.iter().filter(|p| !p.is_empty()) {
            (w, h, px) = fotella_edit::apply(pass, w, h, &px, lb.source_id);
        }
        Some((w, h, std::borrow::Cow::Owned(px)))
    }

    /// Auto Red Eye: find red eyes in the kept pixels (a heuristic, see
    /// [`fotella_edit::auto_redeye_for`]) and store them as one red-eye edit,
    /// added to any regions already stored. When nothing new is found, say so
    /// and store nothing.
    pub(super) fn auto_red_eye(&mut self) -> Task<Message> {
        self.commit();
        if !self
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.final_frame_editable())
        {
            return Task::none();
        }
        let found = self
            .kept_frame(false)
            .and_then(|(w, h, px)| fotella_edit::auto_redeye_for(&px, w, h));
        let current = match self
            .lightbox
            .as_ref()
            .and_then(|lb| lb.shown_get(OpKind::RedEye))
        {
            Some(Op::RedEye(r)) => r,
            _ => RedEye::EMPTY,
        };
        let mut merged = current;
        let mut added = 0;
        if let Some(Op::RedEye(f)) = found {
            for r in f.regions() {
                // A pupil already inside a stored region is not added twice.
                let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
                let covered = current
                    .regions()
                    .iter()
                    .any(|c| cx >= c[0] && cx <= c[0] + c[2] && cy >= c[1] && cy <= c[1] + c[3]);
                if !covered && merged.push_region(*r).is_ok() {
                    added += 1;
                }
            }
        }
        if added == 0 {
            if let Some(lb) = self.lightbox.as_mut() {
                lb.status = "No red eyes found".into();
            }
            return Task::none();
        }
        self.edit_now(Op::RedEye(merged))
    }

    /// Auto Contrast: store a levels stretch from the kept pixels, or say the
    /// photo already uses its range and store nothing.
    fn auto_contrast(&mut self) -> Task<Message> {
        if !self
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.op_editable(OpKind::Levels))
        {
            return Task::none();
        }
        let levels = self.kept_pixels().map(|px| fotella_edit::auto_levels(&px));
        let Some(levels) = levels else {
            return Task::none();
        };
        match levels {
            Some(l) => {
                // Four decimals keep the sidecar tidy.
                let r = |v: f32| (v * 1e4).round() / 1e4;
                let l = Levels::new(r(l.black()), r(l.white())).unwrap_or(l);
                self.edit_now(Op::Levels(l))
            }
            None => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.status = "This photo already uses its full range; nothing changed".into();
                }
                Task::none()
            }
        }
    }

    /// Auto Color: store a highlight-based neutral balance from the kept pixels, or
    /// say the photo is already neutral and store nothing.
    fn auto_colour(&mut self) -> Task<Message> {
        if !self
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.op_editable(OpKind::NeutralBalance))
        {
            return Task::none();
        }
        let parity = self.lightbox.as_ref().is_some_and(|lb| lb.tile_parity());
        let scale = self.analysis_scale();
        // Every new Auto Color edit takes the version 6 white, whatever the record
        // holds; the stored gains are all a render reads.
        let balance = self
            .kept_pixels()
            .map(|px| fotella_edit::auto_color_balance(&px, parity, scale));
        let Some(balance) = balance else {
            return Task::none();
        };
        match balance {
            Some(b) => self.edit_now(Op::NeutralBalance(b)),
            None => {
                if let Some(lb) = self.lightbox.as_mut() {
                    lb.status = "This photo is already neutral; nothing changed".into();
                }
                Task::none()
            }
        }
    }

    /// Open the crop tool on the stored rectangle (else the whole photo), or
    /// cancel it, leaving the stack and journal as they were.
    fn crop_tool(&mut self, on: bool) -> Task<Message> {
        if on {
            self.commit();
        }
        let Some(lb) = self
            .lightbox
            .as_mut()
            .filter(|lb| lb.final_frame_editable())
        else {
            return Task::none();
        };
        let was = lb.crop.is_some();
        let left = on && lb.leave_compare();
        lb.crop_grab = None;
        if on {
            let stored = match lb.shown_get(OpKind::Crop) {
                Some(Op::Crop(r)) => r,
                _ => CropRect::FULL,
            };
            lb.crop = Some(stored);
            lb.drop_retouch();
            lb.straighten = false;
            lb.picking = false;
            lb.red_eye = false;
            lb.red_press = None;
            lb.text_tool = false;
            lb.status = "Drag the corners or the box, then Apply".into();
        } else {
            lb.crop = None;
            lb.status = String::new();
        }
        if was == on && !left {
            Task::none()
        } else {
            self.render()
        }
    }

    /// Store the crop tool's rectangle as one edit (the whole photo removes
    /// the crop) and close the tool.
    fn crop_apply(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Some(rect) = lb.crop.take() else {
            return Task::none();
        };
        lb.crop_grab = None;
        lb.view_grab = None;
        lb.status = String::new();
        self.edit_now(Op::Crop(rect))
    }

    /// Open or close the Text tool. Closing it stores any text still being
    /// typed. The first opening reads the installed font families.
    fn open_text(&mut self, on: bool) -> Task<Message> {
        self.commit();
        if on && self.fonts.is_none() {
            self.fonts = Some(fotella_edit::font_families());
        }
        let Some(lb) = self
            .lightbox
            .as_mut()
            .filter(|lb| lb.final_frame_editable())
        else {
            return Task::none();
        };
        let mut was_cropping = false;
        if on {
            was_cropping = lb.crop.take().is_some();
            was_cropping |= lb.drop_retouch();
            was_cropping |= lb.leave_compare();
            lb.crop_grab = None;
            lb.picking = false;
            lb.red_eye = false;
            lb.red_press = None;
            lb.straighten = false;
        }
        lb.text_tool = on;
        lb.text_grab = None;
        lb.status = if on {
            "Type your text, then click the photo to place it".into()
        } else {
            String::new()
        };
        if was_cropping {
            self.render()
        } else {
            Task::none()
        }
    }

    /// A blemish is marked and waiting for its source.
    fn retouch_pending(&self) -> bool {
        self.lightbox
            .as_ref()
            .is_some_and(|lb| lb.retouch_tool && lb.retouch_target.is_some())
    }

    /// Open or close the Retouch tool. Closing it, or opening another tool,
    /// drops a blemish clicked but not yet matched and its preview.
    fn open_retouch(&mut self, on: bool) -> Task<Message> {
        self.commit();
        let Some(lb) = self
            .lightbox
            .as_mut()
            .filter(|lb| lb.op_editable(OpKind::Retouch))
        else {
            return Task::none();
        };
        let mut redraw = lb.drop_retouch();
        if on {
            redraw |= lb.crop.take().is_some();
            redraw |= lb.leave_compare();
            lb.crop_grab = None;
            lb.picking = false;
            lb.red_eye = false;
            lb.red_press = None;
            lb.straighten = false;
            lb.text_tool = false;
        }
        lb.retouch_tool = on;
        lb.status = if on {
            "Click the blemish, then the clean area to copy from".into()
        } else {
            String::new()
        };
        if redraw {
            self.render()
        } else {
            Task::none()
        }
    }

    /// The pointer as a point of the original frame: its fraction of the shown
    /// photo, through the frame map of the stack the shown photo was rendered
    /// from, at the size of the decoded photo it came from.
    fn original_at(lb: &Lightbox, (x, y): (f32, f32)) -> Option<[f32; 2]> {
        let base = lb.base.as_ref()?;
        let mut stack = lb.stack.clone().ok()?;
        if let Some(op) = lb.drag.clone() {
            let _ = stack.set(op);
        }
        let map = FrameMap::new(&stack, base.width, base.height);
        let (w, h) = map.current_size();
        let o = map.to_original([f64::from(x) * f64::from(w), f64::from(y) * f64::from(h)]);
        (o[0].is_finite() && o[1].is_finite()).then_some([o[0] as f32, o[1] as f32])
    }

    /// With a blemish clicked, preview the heal with the pointer as the source.
    /// Touches neither the stack nor the journal.
    fn retouch_hover(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.retouch_tool) else {
            return Task::none();
        };
        let (Some(target), Some(at)) = (lb.retouch_target, lb.hover) else {
            return Task::none();
        };
        let preview = Self::original_at(lb, at)
            .and_then(|source| {
                rounded_patch(
                    target,
                    source,
                    lb.retouch_radius,
                    lb.retouch_feather,
                    lb.retouch_opacity,
                )
                .ok()
            })
            .and_then(|p| retouch_list(lb)?.with_patch(p).ok());
        if preview == lb.retouch_preview {
            return Task::none();
        }
        lb.retouch_preview = preview;
        self.render()
    }

    /// A click on the photo with the Retouch tool open: the first marks the
    /// blemish, the second adds one patch as one undoable edit.
    fn retouch_place(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.retouch_tool) else {
            return Task::none();
        };
        let Some(at) = lb.hover.and_then(|h| Self::original_at(lb, h)) else {
            return Task::none();
        };
        let (r, f, o) = (lb.retouch_radius, lb.retouch_feather, lb.retouch_opacity);
        let Some(target) = lb.retouch_target else {
            lb.status = match rounded_patch(at, at, r, f, o) {
                Ok(p) => {
                    lb.retouch_target = Some(p.target());
                    "Now click the area to copy from".into()
                }
                Err(e) => format!("Could not mark that spot: {e}"),
            };
            return Task::none();
        };
        let added = rounded_patch(target, at, r, f, o)
            .and_then(|p| retouch_list(lb).unwrap_or_default().with_patch(p));
        match added {
            Ok(list) => {
                lb.retouch_target = None;
                lb.retouch_preview = None;
                lb.status = String::new();
                self.edit_now(Op::Retouch(list))
            }
            Err(e) => {
                lb.status = format!("Could not add the patch: {e}");
                Task::none()
            }
        }
    }

    /// The family a new text box starts with: Arial, else the first installed.
    fn text_family(&self) -> String {
        let fonts = self.fonts.as_deref().unwrap_or_default();
        if fonts.is_empty() || fonts.iter().any(|f| f == TextBox::DEFAULT_FAMILY) {
            TextBox::DEFAULT_FAMILY.into()
        } else {
            fonts[0].clone()
        }
    }

    /// Change the text box (a new one if there is none yet) with `f`: as a
    /// live preview to be stored when released (`now` false), or as one
    /// undoable edit at once.
    fn text_change(
        &mut self,
        now: bool,
        f: impl FnOnce(TextBox) -> fotella_edit::Result<TextBox>,
    ) -> Task<Message> {
        if self
            .lightbox
            .as_ref()
            .is_none_or(|lb| !lb.final_frame_editable())
        {
            return Task::none();
        }
        // Moving a second slider releases the first.
        if self
            .lightbox
            .as_ref()
            .and_then(|lb| lb.drag.as_ref())
            .is_some_and(|d| d.kind() != OpKind::Text)
        {
            self.commit();
        }
        let family = self.text_family();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let current = match text_of(lb) {
            Some(t) => Ok(t),
            None => TextBox::new("", &family),
        };
        match current.and_then(f) {
            Ok(t) if now => self.edit_now(Op::Text(t)),
            Ok(t) => {
                lb.drag = Some(Op::Text(t));
                self.render()
            }
            Err(e) => {
                lb.status = format!("Could not change the text: {e}");
                Task::none()
            }
        }
    }

    /// The red-eye drag ended: turn press and release into a region, ignoring
    /// a drag under 1% of a side, and add it to the stored red-eye op.
    fn add_red_eye_region(&mut self) -> Task<Message> {
        let Some(lb) = self.lightbox.as_mut().filter(|lb| lb.red_eye) else {
            return Task::none();
        };
        let (Some(start), Some(end)) = (lb.red_press.take(), lb.hover) else {
            return Task::none();
        };
        let unit = |v: f32| v.clamp(0.0, 1.0);
        let (x0, x1) = (unit(start.0.min(end.0)), unit(start.0.max(end.0)));
        let (y0, y1) = (unit(start.1.min(end.1)), unit(start.1.max(end.1)));
        let (w, h) = (x1 - x0, y1 - y0);
        if w < 0.01 || h < 0.01 {
            return Task::none();
        }
        if !lb.final_frame_editable() {
            return Task::none();
        }
        let current = match lb.shown_get(OpKind::RedEye) {
            Some(Op::RedEye(r)) => r,
            _ => RedEye::EMPTY,
        };
        match current.with_region([x0, y0, w, h]) {
            Ok(r) => self.edit_now(Op::RedEye(r)),
            Err(e) => {
                lb.status = format!("Could not add that red-eye region: {e}");
                Task::none()
            }
        }
    }

    fn undo(&mut self) -> Task<Message> {
        if self.lightbox.is_none() {
            return self.library_history(false);
        }
        // A drag not yet released is an edit too; record it so undo reverts it.
        self.commit();
        self.history_step(false)
    }

    fn redo(&mut self) -> Task<Message> {
        if self.lightbox.is_none() {
            return self.library_history(true);
        }
        self.history_step(true)
    }

    /// Undo or redo one edit on the open photo. The step is made on a clone
    /// of the live stack and saved; the live stack changes only when the
    /// store saved it, else the clone is held as the unsaved edit. Refused
    /// while an edit is already unsaved.
    fn history_step(&mut self, redo: bool) -> Task<Message> {
        if self.blocked_by_unsaved() {
            return Task::none();
        }
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        let Some(mut candidate) = lb.live_candidate() else {
            return Task::none();
        };
        if redo && lb.drag.is_some() {
            // An unreleased drag is a new edit, which would clear the redo
            // history; redo is offered only once it is released.
            lb.status = "Nothing to redo".into();
            return Task::none();
        }
        let (verb, past, r) = if redo {
            ("redo", "Redid", candidate.redo())
        } else {
            ("undo", "Undid", candidate.undo())
        };
        match r {
            Ok(None) => lb.status = format!("Nothing to {verb}"),
            Err(e) => lb.status = format!("Could not {verb}: {e}"),
            Ok(Some(kinds)) => {
                // A step that changes the frame ends a pan in progress.
                if kinds.iter().any(|k| {
                    matches!(
                        k,
                        OpKind::Rotate | OpKind::Flip | OpKind::Crop | OpKind::Straighten
                    )
                }) {
                    lb.view_grab = None;
                }
                let path = self.config.entries[lb.index].path.clone();
                lb.land(
                    self.config.edits.as_ref(),
                    path,
                    candidate,
                    history_status(past, &kinds),
                    &format!("the {verb}"),
                );
            }
        }
        self.sync_controls();
        self.render()
    }

    /// Why library undo, redo or rotate must not run on photo `i`, as the
    /// status line says it. `None` means the action may run. `verb` is "undo",
    /// "redo" or "rotate". The record is read fresh on every call, because
    /// `picked` can predate a change of render version made outside this
    /// window; a V1 `picked` is only trusted after the fresh record is
    /// confirmed V1.
    fn library_refusal(&self, i: usize, verb: &str) -> Option<String> {
        let journal = |r: &str| {
            format!(
                "Could not {verb}: this photo's undo journal could not be read ({r}). \
                 Nothing was changed"
            )
        };
        let picked = self.picked.as_ref()?;
        let record = match self.config.edits.load_record(&self.config.entries[i].path) {
            Err(e) => {
                return Some(format!(
                    "Could not {verb}: could not read this photo's edits: {e}. \
                     Nothing was changed"
                ))
            }
            Ok(fotella_edit::StackRecord::V1(fresh)) => {
                if picked.is_ok() {
                    return fresh.history_refusal().map(journal);
                }
                // The picked text is stale here and may name a version that is no longer true.
                return Some(format!(
                    "Could not {verb}: this photo's edits read differently now than when it \
                     was selected. Select it again. Nothing was changed"
                ));
            }
            Ok(record) => record,
        };
        let refusal = match &record {
            fotella_edit::StackRecord::V2(s) => s.history_refusal(),
            fotella_edit::StackRecord::V3(s) => s.history_refusal(),
            fotella_edit::StackRecord::V1(_) => None,
        };
        if let Some(r) = refusal {
            return Some(journal(r));
        }
        let n = record.render_version().as_u32();
        Some(if verb == "rotate" {
            format!("Rotate is off for render version {n}. Nothing was changed")
        } else {
            format!("Library {verb} is off for render version {n}. Open the photo to {verb} there")
        })
    }

    /// Whether the Rotate commands are offered: the open photo when it is a
    /// v1 photo, else the one photo selected in the library.
    fn rotate_offered(&self) -> bool {
        match &self.lightbox {
            Some(lb) => lb.op_editable(OpKind::Rotate),
            None => self.selected.is_some() && self.picked.is_some() && !self.several(),
        }
    }

    /// Undo or redo on the photo selected in the library, through the same
    /// durable journal the lightbox uses.
    fn library_history(&mut self, redo: bool) -> Task<Message> {
        let Some(i) = self.selected.filter(|_| !self.several()) else {
            return Task::none();
        };
        if let Some(text) = self.library_refusal(i, if redo { "redo" } else { "undo" }) {
            self.status = text;
            return Task::none();
        }
        let Some(Ok(live)) = self.picked.as_mut() else {
            return Task::none();
        };
        // The step is made on a clone; the picked stack is replaced only once
        // the store has saved it.
        let mut stack = live.clone();
        let (verb, r) = if redo {
            ("Redid", stack.redo())
        } else {
            ("Undid", stack.undo())
        };
        self.status = match r {
            Ok(None) => format!("Nothing to {}", if redo { "redo" } else { "undo" }),
            Err(e) => format!("Could not {}: {e}", if redo { "redo" } else { "undo" }),
            Ok(Some(a)) => {
                let kinds = a.kinds();
                match self.config.edits.save(&self.config.entries[i].path, &stack) {
                    Ok(()) => {
                        *live = stack;
                        format!(
                            "{} on {}",
                            history_status(verb, &kinds),
                            self.config.entries[i].caption
                        )
                    }
                    Err(e) => match kinds.as_slice() {
                        [kind] => format!(
                            "Could not save the {}: {e}. The {} change was not kept",
                            if redo { "redo" } else { "undo" },
                            kind.key()
                        ),
                        _ => format!(
                            "Could not save the {}: {e}. The {} edits were not kept",
                            if redo { "redo" } else { "undo" },
                            kinds.len()
                        ),
                    },
                }
            }
        };
        let t = turns_of(live);
        (self.turns[i], self.turns_known[i]) = (t, true);
        self.refresh_thumb(i);
        Task::none()
    }

    /// Whether Undo and Redo have something to act on, and if not, why.
    fn history_state(&self) -> (Result<(), &'static str>, Result<(), &'static str>) {
        let none = "Select a photo first";
        if self.lightbox.is_none() && self.several() {
            return (Err(ONE_AT_A_TIME), Err(ONE_AT_A_TIME));
        }
        if self
            .lightbox
            .as_ref()
            .is_some_and(|lb| lb.history_refusal().is_some())
        {
            return (
                Err("Editing is off for this photo"),
                Err("Editing is off for this photo"),
            );
        }
        let (undo, redo) = match (&self.lightbox, &self.picked) {
            (Some(lb), _) => match lb.shown_stack() {
                Some(s) => (
                    !s.journal_is_empty() || lb.drag.is_some(),
                    !s.redo_is_empty() && lb.drag.is_none(),
                ),
                None if lb.float().is_some() => (
                    !lb.float()
                        .is_some_and(fotella_edit::FloatStack::journal_is_empty)
                        || lb.drag.is_some(),
                    !lb.float()
                        .is_some_and(fotella_edit::FloatStack::redo_is_empty)
                        && lb.drag.is_none(),
                ),
                None if lb.v3().is_some() => (
                    !lb.v3().is_some_and(FinalCropStack::journal_is_empty) || lb.drag.is_some(),
                    !lb.v3().is_some_and(FinalCropStack::redo_is_empty) && lb.drag.is_none(),
                ),
                None => {
                    return (
                        Err("Editing is off for this photo"),
                        Err("Editing is off for this photo"),
                    )
                }
            },
            // library_history reports why, and a status line cannot say
            // anything for a command that never fires.
            (None, Some(Ok(s))) if self.selected.is_some() && s.history_refusal().is_some() => {
                return (Ok(()), Ok(()))
            }
            (None, Some(Ok(s))) if self.selected.is_some() => {
                (!s.journal_is_empty(), !s.redo_is_empty())
            }
            (None, Some(Err(_))) => {
                if self.selected.is_some() {
                    return (Ok(()), Ok(()));
                }
                return (
                    Err("Editing is off for this photo"),
                    Err("Editing is off for this photo"),
                );
            }
            _ => return (Err(none), Err(none)),
        };
        (
            undo.then_some(()).ok_or(if self.renamed_last {
                rename::RENAME_NO_UNDO
            } else {
                "Nothing to undo"
            }),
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
            if self.blocked_by_unsaved() {
                return Task::none();
            }
            let Some(lb) = self.lightbox.as_mut() else {
                return Task::none();
            };
            let i = lb.index;
            if !lb.op_editable(OpKind::Rotate) {
                return Task::none();
            }
            if let (Err(_), Some(record)) = (&lb.stack, lb.v3()) {
                // WI-14a: a version 3 record (every RAW) holds the turn as its
                // Rotate op, which the float renderer draws. The turn lands
                // through the same save route as any slider edit. The grid's
                // drawn turn stays a version 1 fact (`read_rotations`).
                let now = match record.get(OpKind::Rotate) {
                    Some(Op::Rotate(r)) => r.quarter_turns(),
                    _ => 0,
                };
                let to = Rotate::from_quarter_turns(i64::from(now + step));
                lb.view_grab = None;
                return self.edit_any_record(Op::Rotate(to));
            }
            let Ok(stack) = lb.stack.as_mut() else {
                return Task::none();
            };
            let path = self.config.entries[i].path.clone();
            let (status, saved, failed) = turn(stack, step, self.config.edits.as_ref(), &path);
            // The frame turned: the fraction a pan holds belongs to the old one.
            lb.view_grab = None;
            lb.status = status;
            lb.edited |= saved;
            if let Some((candidate, error)) = failed {
                lb.unsaved = Some(Unsaved {
                    candidate: Candidate::V1(candidate),
                    path,
                    error,
                });
            }
            let t = lb.shown_stack().map_or(0, turns_of);
            (self.turns[i], self.turns_known[i]) = (t, true);
            return self.render();
        }
        if self.several() {
            return Task::none();
        }
        let Some(i) = self.selected else {
            return Task::none();
        };
        if let Some(text) = self.library_refusal(i, "rotate") {
            self.status = text;
            return Task::none();
        }
        let Some(Ok(stack)) = self.picked.as_mut() else {
            return Task::none();
        };
        // A failed save leaves the picked stack as it was and says so.
        let (status, _, failed) = turn(
            stack,
            step,
            self.config.edits.as_ref(),
            &self.config.entries[i].path,
        );
        self.status = match failed {
            Some(_) => status.replace(". Retry or Discard it", ". The turn was not kept"),
            None => status,
        };
        let t = turns_of(stack);
        (self.turns[i], self.turns_known[i]) = (t, true);
        self.refresh_thumb(i);
        Task::none()
    }

    /// The open photo's mirror, from whichever record it holds.
    fn current_flip(&self) -> Flip {
        match self.lightbox.as_ref().and_then(|lb| lb.control_stack()) {
            Some(stack) => match stack.get(OpKind::Flip) {
                Some(Op::Flip(f)) => f,
                _ => Flip::NONE,
            },
            None => Flip::NONE,
        }
    }

    /// Whether the Flip commands are offered: the Edit screen's open photo,
    /// when its record can take a flip.
    fn flip_offered(&self) -> bool {
        self.lightbox
            .as_ref()
            .is_some_and(|lb| lb.op_editable(OpKind::Flip))
    }

    /// Mirror the open photo: toggle the horizontal or vertical bit of its
    /// Flip op. One press is one undoable edit, through the same route as any
    /// button.
    fn flip(&mut self, dir: FlipDir) -> Task<Message> {
        if !self.flip_offered() {
            return Task::none();
        }
        self.commit();
        if self.blocked_by_unsaved() {
            return Task::none();
        }
        let mut f = self.current_flip();
        match dir {
            FlipDir::Horizontal => f.h = !f.h,
            FlipDir::Vertical => f.v = !f.v,
        }
        if let Some(lb) = self.lightbox.as_mut() {
            lb.view_grab = None;
        }
        self.edit_now(Op::Flip(f))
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
        // A photo moved to the Trash is not part of the album.
        let all = self.library_photos();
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
                        durability: Durability::Confirmed,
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
        let stripped = results
            .iter()
            .filter(|r| r.outcome.is_ok() && r.metadata == MetadataChoice::Strip)
            .count();
        let stripped = if stripped == 0 {
            String::new()
        } else {
            format!(", {stripped} with metadata stripped, colour profile kept")
        };
        // WI-14b first step: a RAW that keeps metadata exports with no
        // camera EXIF, and the batch line says how many did.
        let raw_kept = results
            .iter()
            .filter(|r| {
                r.outcome.is_ok() && r.metadata == MetadataChoice::Keep && is_raw_photo(&r.photo)
            })
            .count();
        let stripped = if raw_kept == 0 {
            stripped
        } else {
            format!("{stripped}, {raw_kept} RAW with camera EXIF not carried")
        };
        let unconfirmed = results
            .iter()
            .filter(|r| r.outcome.is_ok() && r.durability != Durability::Confirmed)
            .count();
        let stripped = if unconfirmed == 0 {
            stripped
        } else {
            format!("{stripped}, {unconfirmed} written but with the folder write not confirmed")
        };
        let ok_count = results.len() - failed.len();
        if let Some(first_out) = results
            .iter()
            .find_map(|r| r.outcome.as_ref().ok().cloned())
        {
            let msg = if ok_count == 1 {
                format!("Exported {}", file_name(&first_out))
            } else {
                format!("Exported {}", photos(ok_count))
            };
            self.show_toast(msg, Some(first_out));
        }
        self.album_status = format!(
            "{}: {} exported{into}{stripped}, {} failed{}{}",
            match batch {
                Batch::Album => "Album",
                Batch::Tray => "Tray",
            },
            ok_count,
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
                Ok(out) => println!(
                    "{tag} photo={photo} metadata={m} ok={}{}{}",
                    out.display(),
                    kept_note(r.metadata),
                    durability_note(&r.durability)
                ),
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
        // The open stack is the version 1 record being edited, exported
        // through the byte renderer as before. With no version 1 stack open,
        // which is how the lightbox holds a version 2 record, the store
        // exports the saved record: a version 2 one through the governed plan
        // and executor, and an unreadable one fails with the reason.
        let stack = lb.stack.clone().ok();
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
            let _ = tx.send(match stack {
                Some(stack) => edits.export_reported(&path, &stack, metadata),
                None => edits.export_saved_reported(&path, metadata),
            });
        });
        Task::perform(rx, move |r| {
            Message::ExportedReported(
                serial,
                r.unwrap_or_else(|_| Err("export thread died".into())),
                metadata,
            )
        })
    }

    /// File > Save a Copy (`ask` false) and File > Save As (`ask` true) on the
    /// open photo. Neither touches the original file. Save a Copy is silent
    /// apart from the status line; Save As asks for the path in the platform's
    /// dialog, which confirms any replacement.
    fn save_file(&mut self, ask: bool) -> Task<Message> {
        self.commit();
        let Some(lb) = self.lightbox.as_mut() else {
            return Task::none();
        };
        if lb.exporting {
            return Task::none();
        }
        lb.exporting = true;
        lb.status = if ask {
            "Choosing a file"
        } else {
            "Saving a copy"
        }
        .into();
        let (serial, path, edits) = (
            lb.serial,
            self.config.entries[lb.index].path.clone(),
            self.config.edits.clone(),
        );
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let done = if ask {
                match edits.save_as_dialog(&path) {
                    Ok(Some(dest)) => {
                        let replace = dest.exists();
                        edits
                            .save_as(&path, &dest, replace)
                            .map(|p| format!("Saved as {}", p.display()))
                    }
                    Ok(None) => Ok("Save As cancelled".to_owned()),
                    Err(e) => Err(e),
                }
            } else {
                edits
                    .save_copy(&path)
                    .map(|p| format!("Saved a copy as {}", p.display()))
            };
            let _ = tx.send(done);
        });
        Task::perform(rx, move |r| {
            Message::SavedFile(serial, r.unwrap_or_else(|_| Err("save thread died".into())))
        })
    }

    /// Run the next scripted edit step once nothing is in flight.
    fn script_idle(&mut self) -> Task<Message> {
        // Back to Library leaves no photo open, and the script carries on.
        let busy = self.album_running
            || self.script_wait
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
            | EditStep::FilteredBw(..)
            | EditStep::FocalBw(..)
            | EditStep::SoftFocus(..)
            | EditStep::Glow(..)
            | EditStep::GraduatedTint(..)
            | EditStep::Grain(..)
            | EditStep::Neutral(..)
            | EditStep::Reset(_)
            | EditStep::Effect(_)
            | EditStep::Drag(..)
            | EditStep::Caption(_)
            | EditStep::Keywords(_)
            | EditStep::Text(_)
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
            EditStep::FilteredBw(c, amount) => {
                let f = self.update(Message::FilterColour(c));
                let t = self.update(Message::Slide(OpKind::FilteredBw, amount));
                let c = self.update(Message::Commit);
                self.print_status("filteredbw");
                Task::batch([f, t, c, self.script_idle()])
            }
            EditStep::FocalBw(amount, size, sharpness, cx, cy) => {
                if let (Some(lb), Ok(shape)) = (
                    self.lightbox.as_mut(),
                    FocalBw::new(0.0, size, sharpness, cx, cy),
                ) {
                    lb.focal = shape;
                }
                let t = self.update(Message::Slide(OpKind::FocalBw, amount));
                let c = self.update(Message::Commit);
                self.print_status("focalbw");
                Task::batch([t, c, self.script_idle()])
            }
            EditStep::SoftFocus(amount, size, sharpness, cx, cy) => {
                if let (Some(lb), Ok(shape)) = (
                    self.lightbox.as_mut(),
                    SoftFocus::new(0.0, size, sharpness, cx, cy),
                ) {
                    lb.soft = shape;
                }
                let t = self.update(Message::Slide(OpKind::SoftFocus, amount));
                let c = self.update(Message::Commit);
                self.print_status("softfocus");
                Task::batch([t, c, self.script_idle()])
            }
            EditStep::Glow(intensity, radius) => {
                if let (Some(lb), Ok(shape)) = (self.lightbox.as_mut(), Glow::new(0.0, radius)) {
                    lb.glow = shape;
                }
                let t = self.update(Message::Slide(OpKind::Glow, intensity));
                let c = self.update(Message::Commit);
                self.print_status("glow");
                Task::batch([t, c, self.script_idle()])
            }
            EditStep::GraduatedTint(c, amount, shade, feather, split) => {
                if let (Some(lb), Ok(shape)) = (
                    self.lightbox.as_mut(),
                    GraduatedTint::new(c, 0.0, shade, feather, split),
                ) {
                    lb.grad_colour = c;
                    lb.grad = shape;
                }
                let t = self.update(Message::Slide(OpKind::GraduatedTint, amount));
                let c = self.update(Message::Commit);
                self.print_status("graduatedtint");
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
                let (name, _) = EFFECTS[e];
                let t = self.update(Message::Effect(e));
                let lb = self.lightbox.as_ref();
                println!(
                    "EDIT effect name={name:?} open={} status={:?}",
                    lb.is_some_and(|lb| lb.effect == Some(e)),
                    lb.map_or("", |lb| lb.status.as_str())
                );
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
                let t = self.scroll_to_folder();
                let name = f.map_or("all", |f| self.folders[f].name.as_str());
                let y = f.and_then(|f| self.folder_scroll_y(f));
                println!(
                    "EDIT folder name={name:?} shown={} scroll={}",
                    self.shown.len(),
                    y.map_or("none".into(), |y| y.to_string())
                );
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
            EditStep::Caption(c) => self.script_caption(c),
            EditStep::Keywords(k) => self.script_keywords(k),
            EditStep::AlbumTitle(t) => self.script_album_title(&t),
            EditStep::AlbumDescription(d) => self.script_album_description(&d),
            EditStep::Text(t) => {
                let t = self.text_change(true, |b| b.with_text(&t));
                self.print_status("text");
                Task::batch([t, self.script_idle()])
            }
            EditStep::Rotate(dir) => {
                let t = self.rotate(dir);
                self.print_status("rotate");
                self.then_idle(t)
            }
            EditStep::Flip(dir) => {
                let t = self.flip(dir);
                self.print_status("flip");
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
                    caption_mode: filename_mode(on),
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
            EditStep::Menu(press) => {
                if let Some(name) = press {
                    // A title press toggles, as a click does; `none` closes.
                    let id = MenuId::ALL.into_iter().find(|id| id.key() == name);
                    let _ = self.update(Message::Menu(id));
                }
                let m = &self.metrics;
                println!(
                    "EDIT menu open={} cursor={} window={}x{} gutter={} menu_w={} menu_h={}",
                    self.menu.map_or("none", MenuId::key),
                    self.menu_cursor.map_or("none".into(), |i| i.to_string()),
                    self.window.width,
                    self.window.height,
                    m.gutter,
                    m.menu_w,
                    m.menu_h
                );
                self.script_idle()
            }
            EditStep::Pointer => {
                self.print_pointer();
                self.script_idle()
            }
            EditStep::PrintPdf {
                path,
                template,
                paper,
                dpi,
            } => {
                self.script_enqueue("print-pdf", |sources| crate::print_view::OutputRequest {
                    content: crate::print_view::OutputContent::Print(
                        crate::print_view::template_spec(template, paper, dpi, sources.len()),
                    ),
                    sources,
                    target: crate::print_view::OutputTarget::PdfFile { path },
                })
            }
            EditStep::PrintSpool { template, paper } => self.script_spool_start(template, paper),
            EditStep::Collage {
                mode,
                paper,
                dpi,
                path,
            } => self.script_enqueue("collage", |sources| {
                let n = sources.len();
                let mode = crate::collage_view::mode_for(mode.token(), 1, n);
                crate::print_view::OutputRequest {
                    content: crate::print_view::OutputContent::Collage(
                        crate::collage_view::collage_spec(mode, paper, dpi, n),
                    ),
                    sources,
                    target: crate::print_view::OutputTarget::PdfFile { path },
                }
            }),
            EditStep::CancelOutput => self.script_cancel_output(),
            EditStep::OutputWait => self.script_output_wait(),
            EditStep::Wait(ms) => {
                self.script_wait = true;
                let (tx, rx) = oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    let _ = tx.send(());
                });
                Task::perform(rx, |_| Message::ScriptWake)
            }
            EditStep::Prefs => {
                let m = &self.metrics;
                println!(
                    "EDIT prefs labels={} captions={} grid_caption_px={} window={}x{} scale={} step={} \
                     type={}/{}/{}/{} {} \
                     file={}",
                    on_off(self.prefs.labels),
                    on_off(self.prefs.caption_mode != CaptionMode::None),
                    self.layout().spec.caption,
                    self.window.width,
                    self.window.height,
                    m.scale_factor,
                    m.step,
                    m.text.small,
                    m.text.body,
                    m.text.header,
                    m.text.title,
                    self.metrics_line(),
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
            .enumerate()
            .map(|(k, f)| format!("{}:{}:{}", f.name, self.folder_size(k), date_label(f.date)))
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
        // While an edit is unsaved, Enter is Retry and Delete is Discard; the
        // other keys fall through to their handlers, which refuse to leave.
        if self.unsaved_open() && self.menu.is_none() {
            match named {
                Named::Enter => return self.retry_unsaved(),
                Named::Delete | Named::Backspace => return self.discard_unsaved(),
                _ => {}
            }
        }
        // The Batch Rename dialog, Album Picker, and the Delete Album confirmation
        // are modal: Esc closes them and no other key reaches the grid.
        if self.batch_rename.is_some()
            || self.export_dialog.is_some()
            || self.html_dialog.is_some()
            || self.poster_dialog.is_some()
            || self.album_delete.is_some()
            || self.album_picker.is_some()
            || self.batch_edit.ask
        {
            if *named == Named::Escape {
                self.batch_edit.ask = false;
                self.batch_rename = None;
                self.export_dialog = None;
                self.html_dialog = None;
                self.poster_dialog = None;
                self.album_delete = None;
                self.album_picker = None;
            }
            return Task::none();
        }
        // An open menu is consulted first: it takes Escape, the arrows and
        // Enter before the open photo or the grid does.
        if self.menu.is_some() {
            if let Some(t) = self.menu_key(*named) {
                return t;
            }
        } else if *named == Named::F10 {
            self.menu = Some(MenuId::File);
            self.menu_cursor = self.menu_next(MenuId::File, None, true);
            return Task::none();
        }
        match (named, self.lightbox.is_some()) {
            (Named::Escape, true) if self.retouch_pending() => match self.lightbox.as_mut() {
                Some(lb) => {
                    lb.retouch_target = None;
                    lb.retouch_preview = None;
                    lb.status = "Click the blemish".into();
                    self.render()
                }
                None => Task::none(),
            },
            // Escape closes what is on top: the menu (above), then the
            // About box, then the photo.
            (Named::Escape, _) if self.about => {
                self.about = false;
                Task::none()
            }
            (Named::Escape, _) if self.props.is_some() => {
                self.close_properties();
                Task::none()
            }
            (Named::Escape, true) => self.close(),
            // WI-24: Esc with no menu open resets an active date filter.
            (Named::Escape, false) if self.menu.is_none() && self.date.filter.is_some() => {
                self.date_update(DateMsg::Reset)
            }
            (Named::Escape, false) => {
                self.menu = None;
                Task::none()
            }
            // WI-23: with a tree node picked and no photo focused, Left and
            // Right collapse and expand the tree.
            (Named::ArrowLeft | Named::ArrowRight, false) if self.tree_keys_active() => {
                self.tree_arrow(*named == Named::ArrowRight)
            }
            (Named::ArrowLeft, _) => self.step(-1),
            (Named::ArrowRight | Named::Space, _) => self.step(1),
            (Named::ArrowUp, false) => self.vertical(false),
            (Named::ArrowDown, false) => self.vertical(true),
            (Named::Home, false) => self.jump(false),
            (Named::End, false) => self.jump(true),
            (Named::PageUp, false) => self.page(false),
            (Named::PageDown, false) => self.page(true),
            (Named::Tab, _) => {
                self.step_shell_focus(!self.modifiers.shift());
                Task::none()
            }
            (Named::Enter, _) if self.shell_focus.is_some() => self.activate_shell_focus(),
            (Named::Enter, false) => self.selected.map_or_else(Task::none, |i| self.open(i)),
            _ => Task::none(),
        }
    }

    /// A key while a menu is open: Escape or F10 closes it, Left and Right
    /// move along the menu bar (wrapping), Up and Down move the highlight
    /// through the enabled items (wrapping, skipping separators and
    /// disabled items), and Enter picks the highlighted item. Other keys are
    /// left to the screen.
    fn menu_key(&mut self, named: Named) -> Option<Task<Message>> {
        let open = self.menu?;
        match named {
            Named::Escape | Named::F10 => {
                (self.menu, self.menu_cursor) = (None, None);
            }
            Named::ArrowLeft | Named::ArrowRight if open.on_bar() => {
                let n = shell::MENUS.len();
                let at = shell::MENUS.iter().position(|(id, _)| *id == open)?;
                let to = if named == Named::ArrowRight {
                    (at + 1) % n
                } else {
                    (at + n - 1) % n
                };
                let id = shell::MENUS[to].0;
                self.menu = Some(id);
                self.menu_cursor = self.menu_next(id, None, true);
            }
            // The gear's menu and a right-click menu are not on the menu
            // bar: nothing to move to.
            Named::ArrowLeft | Named::ArrowRight => {}
            Named::ArrowDown | Named::ArrowUp => {
                self.menu_cursor =
                    self.menu_next(open, self.menu_cursor, named == Named::ArrowDown);
            }
            Named::Enter => {
                let picked = self.menu_cursor.and_then(|i| {
                    match self.menu_entries(open).into_iter().nth(i)? {
                        shell::MenuEntry::Item(_, on, _, _) => on,
                        shell::MenuEntry::Sep => None,
                    }
                });
                if let Some(msg) = picked {
                    return Some(self.update(Message::Pick(Box::new(msg))));
                }
            }
            _ => return None,
        }
        Some(Task::none())
    }

    /// The next enabled item of `menu` after `from` (before it, going up),
    /// wrapping; from nothing, the first (or last). None if none is enabled.
    fn menu_next(&self, menu: MenuId, from: Option<usize>, down: bool) -> Option<usize> {
        let enabled: Vec<usize> = self
            .menu_entries(menu)
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, shell::MenuEntry::Item(_, Some(_), _, _)))
            .map(|(i, _)| i)
            .collect();
        let pos = from.and_then(|f| enabled.iter().position(|&i| i == f));
        let n = enabled.len();
        if n == 0 {
            return None;
        }
        let to = match (pos, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(p), true) => (p + 1) % n,
            (Some(p), false) => (p + n - 1) % n,
        };
        Some(enabled[to])
    }

    /// Move the selection, or the lightbox, by `delta` through the shown
    /// photos. A current photo the filter hides starts from the first shown.
    fn step(&mut self, delta: isize) -> Task<Message> {
        if self.blocked_by_unsaved() {
            return Task::none();
        }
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

    /// Home (`false`) selects the first shown photo, End (`true`) the last.
    fn jump(&mut self, end: bool) -> Task<Message> {
        let n = self.shown.len();
        if n == 0 {
            return Task::none();
        }
        self.move_to(if end { n - 1 } else { 0 }, self.selected)
    }

    /// The rows Page Up and Page Down move by: as many whole thumbnail rows
    /// as the grid's viewport shows, and at least one.
    fn page_rows(&self) -> usize {
        let row = self.layout().spec.row_height();
        ((self.visible.height / row).floor() as usize).max(1)
    }

    /// Page Up (`false`) or Page Down (`true`): move the selection by
    /// [`Self::page_rows`] rows, row by row as the arrows do, so it keeps
    /// its column, crosses folder headers, and stops at either end.
    fn page(&mut self, down: bool) -> Task<Message> {
        if self.shown.is_empty() {
            return Task::none();
        }
        let from = self.selected.and_then(|i| self.pos_of(i));
        let to = from.map_or(0, |p| {
            let layout = self.layout();
            (0..self.page_rows()).fold(p, |q, _| layout.vertical(self.visible.width, q, down))
        });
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
            // The scroll lands on the next frame; until the grid reports it,
            // the gallery already knows where it will be, so the photo is
            // visible to its own reckoning, and thumbnails are asked for there.
            if self.visible.width > 0.0 {
                self.visible.top = y;
                self.request_visible();
            }
            Task::batch([
                facts,
                operation::scroll_to(GRID_ID, AbsoluteOffset { x: 0.0, y }),
            ])
        }
    }

    /// The focused photo is wholly inside the grid's viewport: what the grid
    /// draws at its last reported scroll, as [`Sections::visible_items`]
    /// culls, and with the whole cell and caption on screen.
    #[cfg(test)]
    fn selected_visible(&self) -> bool {
        let Some(p) = self.selected.and_then(|i| self.pos_of(i)) else {
            return false;
        };
        let v = self.visible;
        let layout = self.layout();
        let (_, y) = layout.cell_origin(v.width, p);
        let bottom = y + layout.spec.cell + layout.spec.caption;
        layout
            .visible_items(v.width, v.top, v.height, 0)
            .contains(&p)
            && y >= v.top
            && bottom <= v.top + v.height
    }

    fn open(&mut self, index: usize) -> Task<Message> {
        // Opening a photo replaces the lightbox, which would drop an edit the
        // store refused; it waits for Retry or Discard. A drag not yet
        // released is saved first, as `open_lightbox` would, so a refusal of
        // that save is seen here, before anything is replaced.
        self.commit();
        if self.blocked_by_unsaved() {
            return Task::none();
        }
        let (serial, path) = self.open_lightbox(index);
        self.sync_properties();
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

    /// Everything `open` does before it starts loading the photo: the
    /// lightbox for `index`, its serial, and the path to load.
    fn open_lightbox(&mut self, index: usize) -> (u64, PathBuf) {
        self.commit();
        self.meta_enter(index);
        // Stepping on from an edited photo: its grid thumbnail is stale too.
        if let Some(prev) = self.lightbox.as_ref().filter(|lb| lb.edited) {
            let i = prev.index;
            self.drop_thumb(i);
        }
        self.selected = Some(index);
        self.serial += 1;
        let serial = self.serial;
        // Navigation keeps the mode; each photo derives its own panes.
        let compare = self
            .lightbox
            .as_ref()
            .map_or(CompareMode::Off, |lb| lb.compare);
        let path = self.config.entries[index].path.clone();
        // The stored record decides the version. Float records stay in `v2`,
        // leaving the version 1 stack unavailable to version 1-only tools.
        let (stack, v2) = match self.config.edits.load_record(&path) {
            Ok(fotella_edit::StackRecord::V1(s)) => (Ok(s), None),
            Ok(r @ fotella_edit::StackRecord::V2(_)) => (
                Err("render version 2: the version 1 tools are off for this record".to_string()),
                Some(r),
            ),
            Ok(r @ fotella_edit::StackRecord::V3(_)) => (
                Err("render version 3: the version 1 tools are off for this record".to_string()),
                Some(r),
            ),
            Err(e) => (Err(e), None),
        };
        // Film grain is seeded from the stored record's identity: the
        // path-derived one for version 1 (frozen bytes) and the content-derived
        // one for version 2 and 3, so a folder move keeps their grain.
        let source_id = match &v2 {
            Some(r) => fotella_edit::source_identity(r, &path),
            None => fotella_edit::source_fingerprint(&path),
        }
        .unwrap_or(0);
        let history_refusal = match (&stack, &v2) {
            (Ok(s), _) => s.history_refusal(),
            (_, Some(fotella_edit::StackRecord::V2(f))) => f.history_refusal(),
            (_, Some(fotella_edit::StackRecord::V3(f))) => f.history_refusal(),
            _ => None,
        };
        let status = match (history_refusal, &stack, &v2) {
            (Some(refusal), _, _) => format!(
                "Editing is off: this photo's undo journal could not be read ({refusal}). Its edits still show"
            ),
            (None, Ok(_), _) => String::new(),
            (None, Err(_), Some(fotella_edit::StackRecord::V3(_))) => V3_EDITING_NOTE.to_string(),
            (None, Err(_), Some(_)) => V2_EDITING_NOTE.to_string(),
            (None, Err(e), None) => {
                format!("Could not read edits: {e}. Showing the unedited photo")
            }
        };
        if let Ok(s) = &stack {
            self.learn_turns(index, s);
        }
        self.picked = Some(stack.clone());
        // Stepping to the next photo keeps the tab, as the legacy app does, and the
        // effect showing and its tint and filter colours.
        let (tab, effect, mut tint, mut filter, mut focal, mut grad_colour, mut grad) =
            self.lightbox.as_ref().map_or(
                (
                    EditTab::default(),
                    None,
                    TINT_SWATCHES[0],
                    FILTER_SWATCHES[0],
                    FocalBw::DEFAULT,
                    GraduatedTint::DEFAULT.color(),
                    GraduatedTint::DEFAULT,
                ),
                |lb| {
                    (
                        lb.tab,
                        lb.effect,
                        lb.tint,
                        lb.filter,
                        lb.focal,
                        lb.grad_colour,
                        lb.grad,
                    )
                },
            );
        let (mut soft, mut glow) = self
            .lightbox
            .as_ref()
            .map_or((SoftFocus::DEFAULT, Glow::DEFAULT), |lb| (lb.soft, lb.glow));
        let mut grain_seed = fresh_seed(&path);
        // A version 3 amount slider writes the shape these hold, and its shape
        // controls are off, so they must start from what the record stores.
        let v3_controls = match &v2 {
            Some(fotella_edit::StackRecord::V3(f)) => EditStack::from_ops(f.ops()).ok(),
            _ => None,
        };
        if let Some(s) = stack.as_ref().ok().or(v3_controls.as_ref()) {
            learn_effects(
                &mut grain_seed,
                &mut tint,
                &mut filter,
                &mut focal,
                &mut grad_colour,
                &mut grad,
                s,
            );
            learn_blurs(&mut soft, &mut glow, s);
        }
        self.lightbox = Some(Lightbox {
            index,
            tab,
            serial,
            image: None,
            image_edges: (0, 0),
            opened: Instant::now(),
            base: None,
            proxies: Vec::new(),
            stack,
            v2,
            unsaved: None,
            drag: None,
            grain_seed,
            source_id,
            tint,
            filter,
            focal,
            soft,
            glow,
            grad_colour,
            grad,
            effect,
            effect_tab: effect.map_or(0, effect_tab_of),
            picking: false,
            red_eye: false,
            red_press: None,
            crop: None,
            crop_grab: None,
            straighten: false,
            text_tool: false,
            text_grab: None,
            retouch_tool: false,
            retouch_target: None,
            retouch_preview: None,
            retouch_radius: Patch::RADIUS_BOUNDS.identity,
            retouch_feather: Patch::FEATHER_BOUNDS.identity,
            retouch_opacity: Patch::OPACITY_BOUNDS.identity,
            hover: None,
            viewport: Viewport::default(),
            view_grab: None,
            compare,
            hold: false,
            before: None,
            detail: Detail::Idle,
            detail_px: None,
            sampled: None,
            edited: false,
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
        (serial, path)
    }

    fn close(&mut self) -> Task<Message> {
        // Leaving the photo leaves no menu open over the library.
        (self.menu, self.menu_cursor) = (None, None);
        self.commit();
        // Closing drops the lightbox, and with it an edit the store refused
        // (including a drag whose commit just failed): stay until resolved.
        if self.blocked_by_unsaved() {
            return Task::none();
        }
        self.meta_leave();
        let Some(lb) = self.lightbox.take() else {
            return Task::none();
        };
        // Edits saved on the Edit screen show in the grid's thumbnail; a visit
        // that saved none leaves it as it was.
        if lb.edited {
            self.drop_thumb(lb.index);
        }
        // The Edit screen narrowed the loader to its filmstrip; widen it back
        // to the grid, which may not scroll and so may not report itself.
        self.request_visible();
        // The library's stack for this photo is the lightbox's, edits and all.
        if let Ok(s) = &lb.stack {
            self.picked = Some(Ok(s.clone()));
        }
        self.sync_properties();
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
        self.fill_caption_inputs();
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
        for &p in &order {
            let i = self.shown[p];
            if matches!(self.slots[i], Slot::Ready(_)) {
                self.touch_slot(i);
            }
        }
        let todo: Vec<usize> = order
            .into_iter()
            .map(|p| self.shown[p])
            .filter(|&i| matches!(self.slots[i], Slot::Empty))
            .collect();
        for &i in &todo {
            self.set_slot(i, Slot::Pending);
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
        let reach = STRIP_REACH.max(self.filmstrip_count() + 2);
        let around = p.saturating_sub(reach)..(p + reach + 1).min(self.shown.len());
        for q in around.clone() {
            let i = self.shown[q];
            if matches!(self.slots[i], Slot::Ready(_)) {
                self.touch_slot(i);
            }
        }
        let todo: Vec<usize> = around
            .clone()
            .map(|q| self.shown[q])
            .filter(|&i| matches!(self.slots[i], Slot::Empty))
            .collect();
        if todo.is_empty() {
            return;
        }
        for &i in &todo {
            self.set_slot(i, Slot::Pending);
        }
        self.pending += todo.len();
        self.pipeline.request(&todo, self.covering(around));
    }

    /// The thumbnail the Edit screen's filmstrip draws for photo `i`: for the
    /// open photo the current preview, shrunk, so its edits and an unreleased
    /// drag show; until one has rendered, and for every other photo, its slot.
    fn strip_thumb<'a>(&'a self, lb: &'a Lightbox, i: usize) -> Option<&'a Thumb> {
        match (&lb.small, &self.slots[i]) {
            (Some(t), _) if i == lb.index => Some(t),
            (_, Slot::Ready(t)) => Some(t),
            _ => None,
        }
    }

    fn touch_slot(&mut self, i: usize) {
        self.slot_clock = self.slot_clock.saturating_add(1);
        if let Some(tick) = self.slot_ticks.get_mut(i) {
            *tick = self.slot_clock;
        }
    }

    fn set_slot(&mut self, i: usize, next: Slot) {
        let prev_cost = slot_byte_cost(&self.slots[i]);
        let next_cost = slot_byte_cost(&next);
        self.slot_bytes = self
            .slot_bytes
            .saturating_sub(prev_cost)
            .saturating_add(next_cost);
        self.slots[i] = next;
    }

    pub(super) fn push_slot(&mut self, next: Slot) {
        let cost = slot_byte_cost(&next);
        let tick = if matches!(next, Slot::Ready(_)) {
            self.slot_clock = self.slot_clock.saturating_add(1);
            self.slot_clock
        } else {
            0
        };
        self.slot_bytes = self.slot_bytes.saturating_add(cost);
        self.slots.push(next);
        self.slot_ticks.push(tick);
    }

    fn strip_keep(&self) -> Range<usize> {
        let Some(index) = self.lightbox.as_ref().map(|lb| lb.index) else {
            return 0..0;
        };
        let Some(p) = self.pos_of(index) else {
            return 0..0;
        };
        let reach = STRIP_REACH.max(self.filmstrip_count() + 2);
        let around = p.saturating_sub(reach)..(p + reach + 1).min(self.shown.len());
        self.covering(around)
    }

    fn drop_evicted_slot(&mut self, i: usize) {
        self.set_slot(i, Slot::Empty);
        if let Some(tick) = self.slot_ticks.get_mut(i) {
            *tick = 0;
        }
        self.ready -= 1;
    }

    /// Keep decoded thumbnails within the self-managed byte budget, evicting
    /// oldest/furthest `Ready` slots outside `keep` down to 90% hysteresis.
    fn evict(&mut self) {
        if self.slot_bytes <= self.slot_budget_bytes {
            return;
        }
        let target = self.slot_budget_bytes * 9 / 10;
        let keep = self.covering(self.wanted());
        let strip_keep = self.strip_keep();
        let centre = if !keep.is_empty() {
            (keep.start + keep.end) / 2
        } else {
            (strip_keep.start + strip_keep.end) / 2
        };
        let mut far: Vec<usize> = (0..self.slots.len())
            .filter(|&i| {
                !keep.contains(&i)
                    && !strip_keep.contains(&i)
                    && matches!(self.slots[i], Slot::Ready(_))
            })
            .collect();
        far.sort_by_key(|&i| {
            (
                self.slot_ticks.get(i).copied().unwrap_or(0),
                std::cmp::Reverse(i.abs_diff(centre)),
            )
        });
        for i in far {
            if self.slot_bytes <= target {
                break;
            }
            self.drop_evicted_slot(i);
        }
    }

    fn evict_offscreen(&mut self) {
        let keep = self.covering(self.wanted());
        let strip_keep = self.strip_keep();
        for i in 0..self.slots.len() {
            if !keep.contains(&i)
                && !strip_keep.contains(&i)
                && matches!(self.slots[i], Slot::Ready(_))
            {
                self.drop_evicted_slot(i);
            }
        }
    }

    fn relieve_minimized_pressure(&mut self) {
        self.evict_offscreen();
        if let Some(d) = self.config.display.as_ref() {
            let _ = d.governor.relieve_pressure();
        }
        fotella_core::trim_process_working_set();
    }

    fn on_loaded(&mut self, batch: Vec<Loaded>) -> Task<Message> {
        self.pending = self.pending.saturating_sub(batch.len());
        for l in batch {
            match l {
                Loaded::Done(i, Ok(d)) => {
                    let was_ready = matches!(self.slots[i], Slot::Ready(_));
                    self.set_slot(i, Slot::Ready(to_thumb(d)));
                    self.touch_slot(i);
                    if !was_ready {
                        self.ready += 1;
                    }
                }
                Loaded::Done(i, Err(e)) => {
                    eprintln!(
                        "thumbnail failed: {}: {e}",
                        self.config.entries[i].path.display()
                    );
                    decoder_notice::note(&mut self.decoder_notices, &e);
                    let was_failed = matches!(self.slots[i], Slot::Failed);
                    self.set_slot(i, Slot::Failed);
                    if !was_failed {
                        self.failed += 1;
                    }
                }
                Loaded::Skipped(i) => {
                    if matches!(self.slots[i], Slot::Pending) {
                        self.set_slot(i, Slot::Empty);
                    }
                }
            }
        }
        self.evict();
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
            event::listen_with(key_message),
            window::close_requests().map(|_| Message::Exit),
            iced::system::theme_changes().map(Message::OsTheme),
            window::resize_events().map(|(_, size)| Message::Resized(size)),
            // A move may cross to another monitor, whose profile differs.
            event::listen_with(|e, _, _| match e {
                Event::Window(window::Event::Moved(at)) => Some(Message::Moved(at)),
                Event::Window(window::Event::Unfocused) => Some(Message::Unfocused),
                Event::Window(window::Event::Focused) => Some(Message::Focused),
                _ => None,
            }),
            Subscription::run(native_menu_stream).map(Message::NativeMenu),
        ];
        if self.shots.live {
            subs.push(crate::screenshot::subscription().map(Message::Screenshot));
        }
        if !self.minimized {
            if self.pending > 0
                || self.settle > 0
                || self.shot.is_some()
                || self.slideshow_wants_frames()
                || self.measuring.is_some()
                || self.erase_hold.is_some()
                || self.viewer.as_ref().is_some_and(|v| v.loading())
            {
                subs.push(window::frames().map(|_| Message::Frame));
            }
            if self.library_polling() || self.output_polling() || self.toast.is_some() {
                subs.push(Subscription::run(poll_ticks).map(|()| Message::Frame));
            }
            if self.library_watch_ticking() {
                if self.library_wake_registered {
                    subs.push(
                        Subscription::run(library_wake_stream).map(|()| Message::LibraryTick),
                    );
                } else {
                    subs.push(Subscription::run(watch_ticks).map(|()| Message::LibraryTick));
                }
            }
        }
        if self.prefs_dirty_at.is_some() || self.perf_dirty_at.is_some() {
            subs.push(Subscription::run(settings_debounce_tick).map(|()| Message::FlushSettings));
        }
        if !self.window_focused && !self.idle_relieved && self.unfocused_since.is_some() {
            subs.push(Subscription::run(idle_relief_tick).map(|()| Message::IdleMemoryRelief));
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

/// Zero-CPU event-driven subscription for native macOS `NSMenu` bar items.
fn native_menu_stream(
) -> impl iced::futures::Stream<Item = fotella_platform::macos_menu::NativeMenuAction> {
    let (tx, rx) = mpsc::unbounded();
    fotella_platform::macos_menu::set_action_sink(move |action| {
        let _ = tx.unbounded_send(action);
    });
    rx
}

static LIBRARY_WAKE_TX: std::sync::OnceLock<std::sync::Mutex<Option<mpsc::UnboundedSender<()>>>> =
    std::sync::OnceLock::new();

fn notify_library_wake() {
    if let Some(lock) = LIBRARY_WAKE_TX.get() {
        if let Ok(guard) = lock.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.unbounded_send(());
            }
        }
    }
}

/// Event-driven library watcher stream; wakes only when `LibraryController` reports changes.
fn library_wake_stream() -> impl iced::futures::Stream<Item = ()> {
    let (tx, rx) = mpsc::unbounded();
    let lock = LIBRARY_WAKE_TX.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(tx);
    }
    rx
}

/// One-shot 400 ms timer that flushes debounced Settings saves.
fn settings_debounce_tick() -> impl iced::futures::Stream<Item = ()> {
    let (tx, rx) = mpsc::unbounded();
    let _ = std::thread::Builder::new()
        .name("fotella-settings-debounce".into())
        .spawn(move || {
            std::thread::sleep(SETTINGS_SAVE_DEBOUNCE);
            let _ = tx.unbounded_send(());
        });
    rx
}

/// One-shot unfocused idle timer that releases offscreen thumbnail memory.
fn idle_relief_tick() -> impl iced::futures::Stream<Item = ()> {
    let (tx, rx) = mpsc::unbounded();
    let _ = std::thread::Builder::new()
        .name("fotella-idle-relief".into())
        .spawn(move || {
            std::thread::sleep(IDLE_MEMORY_RELIEF_AFTER);
            let _ = tx.unbounded_send(());
        });
    rx
}

impl Gallery {
    fn reset_settings_card(&mut self, card: SettingsCard) -> Task<Message> {
        match card {
            SettingsCard::Appearance => {
                let d = Presentation::default();
                theme::set_ui_style(d.ui_style);
                theme::set_active(theme::resolve(d.theme, self.os_mode));
                theme::set_motion(d.reduced_motion);
                self.set_prefs(Presentation {
                    color_management: self.prefs.color_management,
                    ..d
                })
            }
            SettingsCard::Import => {
                let d = fotella_core::ImportPrefs::default();
                self.update(Message::DetectDuplicates(d.detect_duplicates))
            }
            SettingsCard::FileTypes => {
                let d = fotella_core::FileTypes::default();
                let mut tasks = Vec::new();
                for kind in fotella_core::FileKind::ALL {
                    if self.file_types.get(kind) != d.get(kind) {
                        tasks.push(self.update(Message::FileType(kind, d.get(kind))));
                    }
                }
                Task::batch(tasks)
            }
            SettingsCard::Output => {
                let s = fotella_core::SlideshowPrefs::default();
                let e = fotella_core::EmailPrefs::default();
                let t1 = self.update(Message::SlideshowLoop(s.loop_show));
                let t2 = self.update(Message::EmailSize(e.size));
                Task::batch([t1, t2])
            }
            SettingsCard::Performance => {
                let b = self.perf_default.backend;
                let t1 = self.update(Message::Perf(PerfSet::Backend(b)));
                let t2 = self.update(Message::Perf(PerfSet::Budget(None)));
                let t3 = self.update(Message::Perf(PerfSet::Workers(None)));
                Task::batch([t1, t2, t3])
            }
        }
    }

    fn handle_native_menu(
        &mut self,
        action: fotella_platform::macos_menu::NativeMenuAction,
    ) -> Task<Message> {
        use fotella_platform::macos_menu::NativeMenuAction as A;
        match action {
            A::About => self.update(Message::About(true)),
            A::Settings => self.update(Message::Panel(self.panel.is_none())),
            A::NewAlbum => self.update(Message::NewAlbum),
            A::AddFolder => self.update(Message::LibraryAddFolder),
            A::AddFile => self.update(Message::LibraryAddFile),
            A::ImportFrom => self.update(Message::GuidedImport(true)),
            A::Export => self.update(Message::ExportDialog(ExportDialogMsg::Open)),
            A::Print => {
                let (_, on, _) = self.command(commands::Cmd::Print);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::Email => {
                let (_, on, _) = self.command(commands::Cmd::Email);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::Close => {
                let (_, on, _) = self.command(commands::Cmd::ClosePhoto);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::Quit => self.update(Message::Exit),
            A::Undo => {
                let (_, on, _) = self.command(commands::Cmd::Undo);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::Redo => {
                let (_, on, _) = self.command(commands::Cmd::Redo);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::SelectAll => {
                let (_, on, _) = self.command(commands::Cmd::SelectAll);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::InvertSelection => {
                let (_, on, _) = self.command(commands::Cmd::InvertSelection);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::ToggleSidebar => self.update(Message::ToggleSidebar),
            A::ToggleInspector => {
                let (_, on, _) = self.command(commands::Cmd::Properties);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::FocusSearch => {
                let (_, on, _) = self.command(commands::Cmd::FocusSearch);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::Slideshow => {
                let (_, on, _) = self.command(commands::Cmd::Slideshow);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::Timeline => {
                let (_, on, _) = self.command(commands::Cmd::Timeline);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::TreeView => self.update(Message::Tree(TreeMsg::Mode(true))),
            A::FlatList => self.update(Message::Tree(TreeMsg::Mode(false))),
            A::FullScreen => self.update(Message::FullScreen),
            A::RotateCw => {
                let (_, on, _) = self.command(commands::Cmd::RotateCw);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::RotateCcw => {
                let (_, on, _) = self.command(commands::Cmd::RotateCcw);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::ToggleStar => {
                let (_, on, _) = self.command(commands::Cmd::Star);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::ToggleHold => {
                let (_, on, _) = self.command(commands::Cmd::Hold);
                on.map_or_else(Task::none, |m| self.update(m))
            }
            A::FolderManager => {
                if self.config.library.is_some() {
                    self.update(Message::FolderManager(true))
                } else {
                    Task::none()
                }
            }
            A::Shortcuts => self.update(Message::Shortcuts(true)),
            A::CheckUpdates => self.update(Message::Update(crate::update::UpdateMsg::Check {
                manual: true,
            })),
        }
    }

    fn shell_focus_stops(&self) -> Vec<ShellFocus> {
        if self.lightbox.is_some() {
            let mut stops = vec![
                ShellFocus::EditTab(crate::edit::EditTab::BasicFixes),
                ShellFocus::EditTab(crate::edit::EditTab::Tuning),
                ShellFocus::EditTab(crate::edit::EditTab::Effects),
                ShellFocus::ExportCta,
                ShellFocus::Inspector,
            ];
            stops.dedup();
            return stops;
        }
        let mut stops = vec![
            ShellFocus::Import,
            ShellFocus::AddToAlbum,
            ShellFocus::FlatView,
            ShellFocus::TreeView,
            ShellFocus::StarFilter,
            ShellFocus::DupesFilter,
        ];
        if self.sidebar_open && !self.collapsed[0] && !self.tree.on {
            for f in self.rail_order() {
                stops.push(ShellFocus::RailFolder(f));
            }
        }
        stops.push(ShellFocus::ExportCta);
        stops.push(ShellFocus::Inspector);
        stops
    }

    fn step_shell_focus(&mut self, forward: bool) {
        let stops = self.shell_focus_stops();
        if stops.is_empty() {
            self.shell_focus = None;
            return;
        }
        let next = match self
            .shell_focus
            .and_then(|cur| stops.iter().position(|&s| s == cur))
        {
            Some(i) if forward => (i + 1) % stops.len(),
            Some(i) => (i + stops.len() - 1) % stops.len(),
            None if forward => 0,
            None => stops.len() - 1,
        };
        self.shell_focus = Some(stops[next]);
    }

    fn activate_shell_focus(&mut self) -> Task<Message> {
        let Some(target) = self.shell_focus else {
            return Task::none();
        };
        match target {
            ShellFocus::Import => {
                if self.config.library.is_some() {
                    self.update(Message::GuidedImport(true))
                } else {
                    Task::none()
                }
            }
            ShellFocus::AddToAlbum => {
                if !self.targets().is_empty() {
                    self.update(Message::OpenAlbumPicker)
                } else {
                    Task::none()
                }
            }
            ShellFocus::FlatView => self.update(Message::Tree(TreeMsg::Mode(false))),
            ShellFocus::TreeView => self.update(Message::Tree(TreeMsg::Mode(true))),
            ShellFocus::StarFilter => {
                self.update(Message::StarredOnly(!self.meta_filter.starred_only))
            }
            ShellFocus::DupesFilter => {
                if self.dupes.is_some() {
                    self.update(Message::DuplicatesOnly(!self.dupes_only))
                } else {
                    Task::none()
                }
            }
            ShellFocus::Inspector => {
                if self.props.is_some() {
                    self.update(Message::Properties(false))
                } else if self.current().is_some() {
                    self.update(Message::Properties(true))
                } else {
                    Task::none()
                }
            }
            ShellFocus::ExportCta => {
                if !self.album_running && (!self.tray().is_empty() || self.lightbox.is_some()) {
                    self.update(Message::ExportDialog(ExportDialogMsg::Open))
                } else {
                    Task::none()
                }
            }
            ShellFocus::EditTab(tab) => self.update(Message::Tab(tab)),
            ShellFocus::RailFolder(f) => self.update(Message::PickFolder(Some(f))),
        }
    }
}

/// Low-frequency 100 ms polling stream for `library_polling()` and
/// `output_polling()`, keeping `window::frames()` strictly for active smooth
/// animations and pending thumbnail drains.
fn poll_ticks() -> impl iced::futures::Stream<Item = ()> {
    let (tx, rx) = mpsc::unbounded();
    let spawned = std::thread::Builder::new()
        .name("fotella-poll-tick".into())
        .spawn(move || loop {
            std::thread::sleep(OUTPUT_POLL_EVERY);
            if tx.unbounded_send(()).is_err() {
                break;
            }
        });
    if let Err(error) = spawned {
        eprintln!("library: the poll timer did not start: {error}");
    }
    rx
}

/// One unit every [`LIBRARY_WATCH_EVERY`], from a plain thread: the default
/// executor has no timer. The thread ends at the first tick after the
/// subscription drops the stream.
fn watch_ticks() -> impl iced::futures::Stream<Item = ()> {
    let (tx, rx) = mpsc::unbounded();
    let spawned = std::thread::Builder::new()
        .name("fotella-watch-tick".into())
        .spawn(move || loop {
            std::thread::sleep(LIBRARY_WATCH_EVERY);
            if tx.unbounded_send(()).is_err() {
                break;
            }
        });
    if let Err(error) = spawned {
        eprintln!("library: the watch timer did not start: {error}");
    }
    rx
}

impl Gallery {
    /// A folder's display name: its basename, or `name · parent` when two or
    /// more listed folders share the same basename.
    pub(super) fn folder_display_name(&self, f: usize) -> String {
        let folder = &self.folders[f];
        let dupes = (0..self.folders.len())
            .filter(|&i| self.folder_listed(i) && self.folders[i].name == folder.name)
            .count();
        if dupes > 1 {
            if let Some(parent) = folder
                .path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy())
                .filter(|s| !s.is_empty())
            {
                return format!("{} \u{00b7} {parent}", folder.name);
            }
        }
        folder.name.clone()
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

    fn caption(&self, pos: usize) -> String {
        let i = self.shown[pos];
        let entry = &self.config.entries[i];
        let meta = self.meta_held(i);
        crate::caption::caption_text(
            &crate::caption::CaptionPhoto {
                name: &entry.caption,
                caption: meta.map_or("", |m| m.caption.as_str()),
                dimensions: self.sizes.get(&entry.path).copied().flatten(),
                tags: meta.map_or(&[][..], |m| m.keywords.as_slice()),
            },
            self.prefs.caption_mode,
        )
    }

    fn marked(&self, pos: usize) -> bool {
        self.strip[self.shown[pos]] || !self.keep_metadata
    }

    fn chosen(&self, pos: usize) -> bool {
        self.several() && self.selection.binary_search(&self.shown[pos]).is_ok()
    }

    /// The thumbnail is rendered with its edit stack, rotation included, so
    /// the grid adds no turn of its own.
    fn quarter_turns(&self, _pos: usize) -> u8 {
        0
    }

    /// Folder header: title, date/count, and working folder actions.
    fn header(&self, section: usize) -> SectionHeader {
        let Some(&(f, n)) = self.sections.get(section) else {
            return SectionHeader::default();
        };
        let folder = &self.folders[f];
        let total = self.folder_library_count(f);
        let count = self.count_of(n, total);
        SectionHeader {
            title: self.folder_display_name(f),
            detail: format!("{}    {count}", date_label(folder.date)),
            actions: vec![HeaderAction {
                label: "Play",
                glyph: Some(Glyph::Play),
                why: "Start a slideshow of this folder",
                live: true,
            }],
            prompt: String::new(),
            prompt_why: "",
            right: None,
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

/// A launch's status line: what it did, or that it failed and why.
fn launch_note(done: &str, verb: &str, what: &str, r: Result<(), String>) -> String {
    match r {
        Ok(()) => format!("{done} {what}"),
        Err(e) => format!("Could not {verb} {what}: {e}"),
    }
}

fn photos(n: usize) -> String {
    if n == 1 {
        "1 photo".into()
    } else {
        format!("{n} photos")
    }
}

/// A date as the legacy app writes it, "Oct 17, 2026", in UTC.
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

/// Turn `stack` by `step` clockwise quarter turns and save it. The turn is made
/// on a clone and `stack` is replaced only when the store saved it. The status
/// line, whether the turn was saved, and, if the store refused it, the clone
/// that holds the turn with the error.
fn turn(
    stack: &mut EditStack,
    step: u8,
    edits: &dyn EditStore,
    path: &std::path::Path,
) -> (String, bool, Option<(EditStack, String)>) {
    let to = Rotate::from_quarter_turns(i64::from(turns_of(stack) + step));
    let mut candidate = stack.clone();
    match candidate.set(Op::Rotate(to)) {
        Err(e) => (format!("Could not rotate: {e}"), false, None),
        Ok(_) => match edits.save(path, &candidate) {
            Ok(()) => {
                *stack = candidate;
                (
                    format!(
                        "Rotated {} to {} degrees",
                        file_name(path),
                        u16::from(to.quarter_turns()) * 90
                    ),
                    true,
                    None,
                )
            }
            Err(e) => (
                format!("Could not save the rotation: {e}. Retry or Discard it"),
                false,
                Some((candidate, e)),
            ),
        },
    }
}

/// What an export did to the metadata, for the status line. Stripping drops
/// EXIF, XMP and IPTC but the ICC profile is always kept.
/// Whether `path` is a camera RAW, by the classifier the decoders use.
fn is_raw_photo(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .and_then(fotella_image::decode_capability_for_extension)
        == Some(fotella_image::DecodeCapability::RawWorker)
}

/// The status note after one export. A RAW that keeps metadata exports with
/// the sRGB profile and no camera EXIF (WI-14b), and the note says so.
fn export_note(raw: bool, metadata: MetadataChoice) -> &'static str {
    match (raw, metadata) {
        (true, MetadataChoice::Keep) => RAW_EXIF_NOT_CARRIED,
        _ => kept_note(metadata),
    }
}

fn kept_note(metadata: MetadataChoice) -> &'static str {
    match metadata {
        MetadataChoice::Keep => "",
        MetadataChoice::Strip => ", metadata stripped, colour profile kept",
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The caption mode the file-name toggles pick: Filename on, None off.
fn filename_mode(on: bool) -> CaptionMode {
    if on {
        CaptionMode::Filename
    } else {
        CaptionMode::None
    }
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

/// A slider op's value: the scalar, an effect's amount, or Glow's intensity.
fn scalar_of(op: &Op) -> Option<f32> {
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
        | Op::Sepia(v)
        | Op::Warmify(v)
        | Op::Invert(v)
        | Op::Cinemascope(v)
        | Op::Infrared(v)
        | Op::HeatMap(v)
        | Op::DuoTone(v)
        | Op::PencilSketch(v)
        | Op::Neon(v)
        | Op::ComicBook(v)
        | Op::Lomo(v)
        | Op::Holga(v)
        | Op::Hdr(v)
        | Op::Orton(v)
        | Op::Sixties(v)
        | Op::CrossProcess(v)
        | Op::Boost(v)
        | Op::Soften(v)
        | Op::FocalZoom(v)
        | Op::Pixelate(v) => Some(*v),
        Op::Vignette(v) => Some(v.amount()),
        Op::Tint(t) => Some(t.amount()),
        Op::FilteredBw(f) => Some(f.amount()),
        Op::FocalBw(f) => Some(f.amount()),
        Op::GraduatedTint(g) => Some(g.amount()),
        Op::SoftFocus(f) => Some(f.amount()),
        Op::Glow(g) => Some(g.intensity()),
        Op::FilmGrain(g) => Some(g.amount()),
        Op::Rotate(_)
        | Op::Flip(_)
        | Op::Crop(_)
        | Op::NeutralBalance(_)
        | Op::RedEye(_)
        | Op::Retouch(_)
        | Op::Levels(_)
        | Op::Posterize(_)
        | Op::Border(_)
        | Op::Polaroid(_)
        | Op::DropShadow(_)
        | Op::MuseumMatte(_)
        | Op::Text(_) => None,
    }
}

/// The text box being shown: the one being dragged, else the stored one.
fn text_of(lb: &Lightbox) -> Option<TextBox> {
    match lb.drag.as_ref().filter(|d| d.kind() == OpKind::Text) {
        Some(Op::Text(t)) => Some(t.clone()),
        _ => match lb.shown_get(OpKind::Text) {
            Some(Op::Text(t)) => Some(t),
            _ => None,
        },
    }
}

/// What a slider of `kind` shows: the value being dragged, else the stored
/// one, else the op's neutral.
fn value_of(lb: &Lightbox, kind: OpKind) -> f32 {
    lb.drag
        .clone()
        .filter(|d| d.kind() == kind)
        .or_else(|| lb.shown_get(kind))
        .as_ref()
        .and_then(scalar_of)
        .or_else(|| kind.identity())
        .unwrap_or(0.0)
}

/// The op a slider of `kind` sets at `v`, with the lightbox's tint and filter
/// colours and grain seed; `None` for a kind no slider drives or a value outside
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
        OpKind::Warmify => Op::Warmify(v),
        OpKind::Invert => Op::Invert(v),
        OpKind::Pixelate => Op::Pixelate(v),
        OpKind::Cinemascope => Op::Cinemascope(v),
        OpKind::Infrared => Op::Infrared(v),
        OpKind::HeatMap => Op::HeatMap(v),
        OpKind::DuoTone => Op::DuoTone(v),
        OpKind::PencilSketch => Op::PencilSketch(v),
        OpKind::Neon => Op::Neon(v),
        OpKind::ComicBook => Op::ComicBook(v),
        OpKind::Lomo => Op::Lomo(v),
        OpKind::Holga => Op::Holga(v),
        OpKind::Hdr => Op::Hdr(v),
        OpKind::Orton => Op::Orton(v),
        OpKind::Sixties => Op::Sixties(v),
        OpKind::CrossProcess => Op::CrossProcess(v),
        OpKind::Boost => Op::Boost(v),
        OpKind::Soften => Op::Soften(v),
        OpKind::FocalZoom => Op::FocalZoom(v),
        OpKind::Straighten => Op::Straighten(v),
        OpKind::Tint => Op::Tint(Tint::new(lb.tint, v).ok()?),
        OpKind::FilteredBw => Op::FilteredBw(FilteredBw::new(lb.filter, v).ok()?),
        OpKind::FocalBw => Op::FocalBw(lb.focal.with_amount(v).ok()?),
        OpKind::SoftFocus => Op::SoftFocus(lb.soft.with_amount(v).ok()?),
        OpKind::Glow => Op::Glow(lb.glow.with_intensity(v).ok()?),
        OpKind::GraduatedTint => Op::GraduatedTint(
            GraduatedTint::new(
                lb.grad_colour,
                v,
                lb.grad.shade(),
                lb.grad.feather(),
                lb.grad.split(),
            )
            .ok()?,
        ),
        OpKind::FilmGrain => Op::FilmGrain(FilmGrain::new(v, lb.grain_seed).ok()?),
        _ => return None,
    }
    .validate()
    .ok()
}

/// The least a crop may keep of each side, so its rectangle is never empty.
const MIN_CROP: f32 = 0.02;
/// How near a corner, per axis as a fraction of the side, a press grabs it.
const CROP_GRAB: f32 = 0.04;

/// What a press on the crop stage took hold of.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CropGrab {
    /// A corner: the opposite corner stays where it is.
    Corner { fx: f32, fy: f32 },
    /// The inside: the box moves, keeping its size and where it was held.
    Body { dx: f32, dy: f32, w: f32, h: f32 },
    /// Outside: a new box from the press point.
    Fresh { sx: f32, sy: f32 },
}

impl CropGrab {
    /// What a press at `p` takes hold of on `r`.
    fn press(r: CropRect, p: (f32, f32)) -> CropGrab {
        let (x1, y1) = (r.x + r.w, r.y + r.h);
        let corners = [
            ((r.x, r.y), (x1, y1)),
            ((x1, r.y), (r.x, y1)),
            ((r.x, y1), (x1, r.y)),
            ((x1, y1), (r.x, r.y)),
        ];
        let near = corners
            .iter()
            .filter(|((cx, cy), _)| (p.0 - cx).abs() <= CROP_GRAB && (p.1 - cy).abs() <= CROP_GRAB)
            .min_by(|((ax, ay), _), ((bx, by), _)| {
                let d = |cx: f32, cy: f32| (p.0 - cx).powi(2) + (p.1 - cy).powi(2);
                d(*ax, *ay).total_cmp(&d(*bx, *by))
            });
        if let Some(&(_, (fx, fy))) = near {
            CropGrab::Corner { fx, fy }
        } else if p.0 >= r.x && p.0 <= x1 && p.1 >= r.y && p.1 <= y1 {
            CropGrab::Body {
                dx: p.0 - r.x,
                dy: p.1 - r.y,
                w: r.w,
                h: r.h,
            }
        } else {
            CropGrab::Fresh {
                sx: p.0.clamp(0.0, 1.0),
                sy: p.1.clamp(0.0, 1.0),
            }
        }
    }

    /// The rectangle with the pointer at `p`: always valid, inside the photo
    /// and at least [`MIN_CROP`] of each side.
    fn rect(self, p: (f32, f32)) -> CropRect {
        match self {
            CropGrab::Corner { fx, fy } | CropGrab::Fresh { sx: fx, sy: fy } => {
                let (x0, x1) = crop_span(fx, p.0);
                let (y0, y1) = crop_span(fy, p.1);
                crop_rect(x0, y0, x1 - x0, y1 - y0)
            }
            CropGrab::Body { dx, dy, w, h } => crop_rect(
                (p.0 - dx).clamp(0.0, 1.0 - w),
                (p.1 - dy).clamp(0.0, 1.0 - h),
                w,
                h,
            ),
        }
    }
}

/// The ends of the span from `fixed` toward `p`, clamped to the photo and
/// kept at least [`MIN_CROP`] long.
fn crop_span(fixed: f32, p: f32) -> (f32, f32) {
    let p = if p.is_finite() {
        p.clamp(0.0, 1.0)
    } else {
        fixed
    };
    let mut q = if p >= fixed {
        fixed + (p - fixed).max(MIN_CROP)
    } else {
        fixed - (fixed - p).max(MIN_CROP)
    };
    if q > 1.0 {
        q = fixed - MIN_CROP;
    } else if q < 0.0 {
        q = fixed + MIN_CROP;
    }
    (fixed.min(q), fixed.max(q))
}

/// A crop rectangle to four decimals, which the sidecar keeps tidy, nudged
/// in by a float step where rounding would push its far edge past the photo.
fn crop_rect(x: f32, y: f32, w: f32, h: f32) -> CropRect {
    let q = |v: f32| (v * 1e4).round() / 1e4;
    let mut r = CropRect {
        x: q(x).clamp(0.0, 1.0),
        y: q(y).clamp(0.0, 1.0),
        w: q(w).clamp(MIN_CROP, 1.0),
        h: q(h).clamp(MIN_CROP, 1.0),
    };
    while r.x + r.w > 1.0 {
        r.w = f32::from_bits(r.w.to_bits() - 1);
    }
    while r.y + r.h > 1.0 {
        r.h = f32::from_bits(r.h.to_bits() - 1);
    }
    r
}

/// The op that puts `kind` back to neutral.
fn neutral_op(lb: &Lightbox, kind: OpKind) -> Option<Op> {
    match kind {
        OpKind::NeutralBalance => Some(Op::NeutralBalance(NeutralBalance::IDENTITY)),
        OpKind::Levels => Some(Op::Levels(Levels::IDENTITY)),
        OpKind::RedEye => Some(Op::RedEye(RedEye::EMPTY)),
        OpKind::Text => Some(Op::Text(TextBox::new("", &stored_family(lb)).ok()?)),
        OpKind::Retouch => Some(Op::Retouch(RetouchStack::new())),
        OpKind::Tint => Some(Op::Tint(Tint::identity(lb.tint))),
        OpKind::FilteredBw => Some(Op::FilteredBw(FilteredBw::identity(lb.filter))),
        OpKind::FocalBw => Some(Op::FocalBw(lb.focal.with_amount(0.0).ok()?)),
        OpKind::SoftFocus => Some(Op::SoftFocus(lb.soft.with_amount(0.0).ok()?)),
        OpKind::Glow => Some(Op::Glow(lb.glow.with_intensity(0.0).ok()?)),
        OpKind::GraduatedTint => Some(Op::GraduatedTint(GraduatedTint::identity(
            lb.grad_colour,
            lb.grad.shade(),
            lb.grad.feather(),
            lb.grad.split(),
        ))),
        OpKind::FilmGrain => Some(Op::FilmGrain(FilmGrain::identity(lb.grain_seed))),
        OpKind::Posterize => Some(Op::Posterize(0)),
        OpKind::Border => frame_off(Frame::BORDER).map(Op::Border),
        OpKind::Polaroid => frame_off(Frame::POLAROID).map(Op::Polaroid),
        OpKind::DropShadow => frame_off(Frame::DROP_SHADOW).map(Op::DropShadow),
        OpKind::MuseumMatte => frame_off(Frame::MUSEUM_MATTE).map(Op::MuseumMatte),
        OpKind::Vignette => Vignette::new(0.0, Vignette::DEFAULT.size(), Vignette::DEFAULT.color())
            .ok()
            .map(Op::Vignette),
        _ => op_for(lb, kind, kind.identity()?),
    }
}

/// `frame` with both widths zero: the frame effect switched off.
fn frame_off(frame: Frame) -> Option<Frame> {
    Frame::new(0.0, 0.0, frame.angle(), frame.color(), frame.color2()).ok()
}

/// A patch from the tool's values, rounded short because the undo journal
/// stores whole patch lists per step (64 patches stay near ~170 KB): points and
/// radius to 4 decimals, feather and opacity to 2, clamped into their bounds.
/// Points outside the position bounds are still rejected by `Patch::new`.
fn rounded_patch(
    target: [f32; 2],
    source: [f32; 2],
    radius: f32,
    feather: f32,
    opacity: f32,
) -> fotella_edit::Result<Patch> {
    let r = |v: f32, d: f32| (v * d).round() / d;
    let point = |p: [f32; 2]| [r(p[0], 1e4), r(p[1], 1e4)];
    let b = |bounds: fotella_edit::Bounds, v: f32| v.clamp(bounds.min, bounds.max);
    Patch::new(
        point(target),
        point(source),
        b(Patch::RADIUS_BOUNDS, r(radius, 1e4)),
        b(Patch::FEATHER_BOUNDS, r(feather, 1e2)),
        b(Patch::OPACITY_BOUNDS, r(opacity, 1e2)),
    )
}

/// The stored retouch patches, else none.
fn retouch_list(lb: &Lightbox) -> Option<RetouchStack> {
    match lb.stack.as_ref().ok()?.get(OpKind::Retouch) {
        Some(Op::Retouch(l)) => Some(l),
        _ => Some(RetouchStack::new()),
    }
}

/// The stored text box's family, else the default.
fn stored_family(lb: &Lightbox) -> String {
    text_of(lb).map_or_else(|| TextBox::DEFAULT_FAMILY.into(), |t| t.family().into())
}

/// The status line's words for an op just saved.
fn describe(op: Op) -> String {
    match op {
        Op::Exposure(stops) => format!("exposure {stops:+.2} EV"),
        _ => format!("{} {}", op.kind().key(), op.serialize_value()),
    }
}

/// The status words for an undo or redo step. A one-member step keeps the
/// existing wording; a group names its edit count rather than one member.
fn history_status(past: &str, kinds: &[OpKind]) -> String {
    match kinds {
        [kind] => format!("{past} {}", kind.key()),
        _ => format!("{past} {} edits", kinds.len()),
    }
}

/// Take the stored Soft Focus shape and Glow radius from `stack`, where it
/// has them.
/// After undo or redo with the crop tool open, the working rectangle follows
/// the stack's crop (the whole photo when there is none) and any grab ends.
fn resync_crop(crop: &mut Option<CropRect>, grab: &mut Option<CropGrab>, rect: CropRect) {
    if crop.is_some() {
        *crop = Some(rect);
        *grab = None;
    }
}

fn learn_blurs(soft: &mut SoftFocus, glow: &mut Glow, stack: &EditStack) {
    if let Some(Op::SoftFocus(f)) = stack.get(OpKind::SoftFocus) {
        let [cx, cy] = f.centre();
        if let Ok(shape) = SoftFocus::new(0.0, f.size(), f.sharpness(), cx, cy) {
            *soft = shape;
        }
    }
    if let Some(Op::Glow(g)) = stack.get(OpKind::Glow) {
        if let Ok(shape) = Glow::new(0.0, g.radius()) {
            *glow = shape;
        }
    }
}

/// Take the stored grain seed, the tint and filter colours and the focal
/// shape from `stack`, where it has them.
fn learn_effects(
    seed: &mut u64,
    tint: &mut [u8; 3],
    filter: &mut [u8; 3],
    focal: &mut FocalBw,
    grad_colour: &mut [u8; 3],
    grad: &mut GraduatedTint,
    stack: &EditStack,
) {
    if let Some(Op::GraduatedTint(g)) = stack.get(OpKind::GraduatedTint) {
        *grad_colour = g.color();
        if let Ok(shape) = GraduatedTint::new(g.color(), 0.0, g.shade(), g.feather(), g.split()) {
            *grad = shape;
        }
    }
    if let Some(Op::FocalBw(f)) = stack.get(OpKind::FocalBw) {
        let [cx, cy] = f.centre();
        if let Ok(shape) = FocalBw::new(0.0, f.size(), f.sharpness(), cx, cy) {
            *focal = shape;
        }
    }
    if let Some(Op::FilmGrain(g)) = stack.get(OpKind::FilmGrain) {
        *seed = g.seed();
    }
    if let Some(Op::Tint(t)) = stack.get(OpKind::Tint) {
        *tint = t.color();
    }
    if let Some(Op::FilteredBw(f)) = stack.get(OpKind::FilteredBw) {
        *filter = f.color();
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
/// `stack` without its rotate, crop and straighten, for a sample whose point
/// is already in the source frame.
fn without_geometry(stack: &EditStack) -> EditStack {
    EditStack::from_ops(stack.ops().into_iter().filter(|op| {
        !matches!(
            op.kind(),
            OpKind::Rotate | OpKind::Flip | OpKind::Crop | OpKind::Straighten
        )
    }))
    .unwrap_or_default()
}

/// WI-14a: a point on a version 3 stage, as fractions, mapped to fractions of
/// the source photo. Version 3 renders rotate, then straighten, then crop in
/// the straightened frame, so the point maps back in the reverse order.
fn final_crop_to_source(stack: &EditStack, base: &Decoded, x: f32, y: f32) -> (f32, f32) {
    let (mut u, mut v) = (f64::from(x.clamp(0.0, 1.0)), f64::from(y.clamp(0.0, 1.0)));
    if let Some(Op::Crop(c)) = stack.get(OpKind::Crop) {
        u = f64::from(c.x) + u * f64::from(c.w);
        v = f64::from(c.y) + v * f64::from(c.h);
    }
    let rotate = match stack.get(OpKind::Rotate) {
        Some(Op::Rotate(r)) => r,
        _ => Rotate::None,
    };
    let (tw, th) = match rotate {
        Rotate::Cw90 | Rotate::Cw270 => (base.height.max(1), base.width.max(1)),
        Rotate::None | Rotate::Cw180 => (base.width.max(1), base.height.max(1)),
    };
    if let Some(Op::Straighten(deg)) = stack.get(OpKind::Straighten) {
        if deg != 0.0 {
            use fotella_image::float::geometry;
            let parity = stack.parity();
            let (nw, nh) = geometry::straighten_size_with(tw, th, deg, parity);
            let zoom = if parity {
                geometry::straighten_zoom(tw, th, deg)
            } else {
                1.0
            };
            let (nw, nh, tw, th) = (f64::from(nw), f64::from(nh), f64::from(tw), f64::from(th));
            let (sin, cos) = f64::from(deg).to_radians().sin_cos();
            let (rx, ry) = (u * nw - nw / 2.0, v * nh - nh / 2.0);
            u = ((rx * cos + ry * sin) / zoom + tw / 2.0) / tw;
            v = ((-rx * sin + ry * cos) / zoom + th / 2.0) / th;
        }
    }
    if let Some(Op::Flip(f)) = stack.get(OpKind::Flip) {
        if f.h {
            u = 1.0 - u;
        }
        if f.v {
            v = 1.0 - v;
        }
    }
    let (u, v) = (u as f32, v as f32);
    match rotate {
        Rotate::Cw90 => (v, 1.0 - u),
        Rotate::Cw180 => (1.0 - u, 1.0 - v),
        Rotate::Cw270 => (1.0 - v, u),
        Rotate::None => (u, v),
    }
}

fn sample_under(stack: &EditStack, base: &Decoded, x: f32, y: f32, source_id: u64) -> [u8; 3] {
    let (mut u, mut v) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    if let Some(Op::Crop(c)) = stack.get(OpKind::Crop) {
        (u, v) = (c.x + u * c.w, c.y + v * c.h);
    }
    if let Some(Op::Flip(f)) = stack.get(OpKind::Flip) {
        if f.h {
            u = 1.0 - u;
        }
        if f.v {
            v = 1.0 - v;
        }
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
            OpKind::Rotate
                | OpKind::Flip
                | OpKind::Crop
                | OpKind::Straighten
                | OpKind::RedEye
                | OpKind::Retouch
        ) && rank(op.kind()) < before
    });
    let pre = EditStack::from_ops(tone)
        .unwrap_or_default()
        .with_parity(stack.parity());
    let (_, _, px) = fotella_edit::apply(&pre, 1, 1, &[rgba[0], rgba[1], rgba[2], 255], source_id);
    [px[0], px[1], px[2]]
}

/// [`fotella_edit::apply`], byte for byte, with the ops that work on each
/// pixel alone run over bands of rows on every core. Geometry, Sharpen (which
/// reads its neighbours) and Film Grain (which is seeded from the source photo
/// id and numbers its pixels by index in the whole buffer) run whole, in their
/// places in the canonical order. Retouch reads a source disc anywhere in the
/// frame and maps its patches through the geometry, so it runs whole, between
/// the banded stage that ends with Red Eye and the one that holds the rest of
/// the tone ops, through [`fotella_edit::apply_retouch`] with the full stack
/// and the decoded size. Filtered B&W works on each pixel alone, so it
/// runs banded in the finish stage with Sepia and Tint. Focal B&W reads its
/// position in the whole image, so each band is told its first row and the full
/// height, and it runs in the finish stage too. Soft Focus and Glow blur across
/// rows, so after the finish stage they run whole, in one whole-buffer stage of
/// their own, before Film Grain. Text runs whole in a last stage of its own,
/// after Film Grain, because a turned glyph crosses band seams.
/// Render a version 2 record over the stage proxy through the instrumented
/// executor, planned and leased under `governor`, the application's. Returns
/// the sRGB frame and the record the executor appended, run identifier
/// included. A plan that ends in tiles is refused with that reason rather
/// than assembled outside the budget.
fn render_v2_preview(
    record: &fotella_edit::StackRecord,
    proxy: &Decoded,
    source_id: u64,
    governor: &fotella_core::MemoryGovernor,
    backends: &fotella_edit::Backends<'_>,
) -> Result<(u32, u32, Vec<u8>, fotella_core::backend::BackendRecord), String> {
    let mut source =
        fotella_image::tiled::Srgb8TileSource::new(proxy.width, proxy.height, &proxy.rgba)
            .map_err(|e| e.to_string())?;
    let work = fotella_edit::FloatWork {
        record,
        source: &source,
        retained_bytes: 0,
        interactive: true,
        export: None,
        available_temporary_bytes: 0,
    };
    let plan = fotella_edit::plan_float_work(&work, governor).map_err(|e| e.to_string())?;
    let done = fotella_edit::execute_plan_with(
        record,
        &plan,
        &mut source,
        source_id,
        governor,
        None,
        backends,
    )
    .map_err(|e| e.to_string())?;
    match done.output {
        fotella_edit::Output::Image(leased) => {
            let image = leased.image();
            Ok((image.width(), image.height(), image.to_srgb8(), done.nodes))
        }
        fotella_edit::Output::Tiled(_) => {
            Err("the plan rendered on tiles, which the stage preview does not assemble".to_string())
        }
        fotella_edit::Output::Exported(_) => Err("an interactive plan wrote an export".to_string()),
    }
}

fn render_banded(stack: &EditStack, d: &Decoded, source_id: u64) -> (u32, u32, Vec<u8>) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    render_bands(stack, d, source_id, threads)
}

/// [`render_banded`] over `threads` bands, so a test can pick the seams.
fn render_bands(
    stack: &EditStack,
    d: &Decoded,
    source_id: u64,
    threads: usize,
) -> (u32, u32, Vec<u8>) {
    let ops = stack.ops();
    let pick = |keep: &dyn Fn(OpKind) -> bool| {
        // Each stage keeps the stack's parity, or a V4/V5 canvas would render
        // with the old kernels.
        EditStack::from_ops(ops.iter().filter(|op| keep(op.kind())).cloned())
            .unwrap_or_default()
            .with_parity(stack.parity())
    };
    let geometry = pick(&|k| {
        matches!(
            k,
            OpKind::Rotate | OpKind::Flip | OpKind::Crop | OpKind::Straighten
        )
    });
    let (w, h, mut buf) = if geometry.is_empty() {
        (d.width, d.height, d.rgba.clone())
    } else {
        fotella_edit::apply(&geometry, d.width, d.height, &d.rgba, source_id)
    };
    let rank = |k: OpKind| OpKind::ALL.iter().position(|&a| a == k);
    let retouch_at = rank(OpKind::Retouch);
    // Per-pixel ops ranked before Retouch (Red Eye), then the ones after it.
    let early = pick(&|k| {
        rank(k) < retouch_at
            && !matches!(
                k,
                OpKind::Rotate | OpKind::Flip | OpKind::Crop | OpKind::Straighten
            )
    });
    let tone = pick(&|k| {
        rank(k) > retouch_at
            && !matches!(
                k,
                OpKind::Sharpen
                    | OpKind::FilteredBw
                    | OpKind::FocalBw
                    | OpKind::GraduatedTint
                    | OpKind::Sepia
                    | OpKind::Warmify
                    | OpKind::Tint
                    | OpKind::Invert
                    | OpKind::Posterize
                    | OpKind::Pixelate
                    | OpKind::SoftFocus
                    | OpKind::Glow
                    | OpKind::Vignette
                    | OpKind::Border
                    | OpKind::Polaroid
                    | OpKind::DropShadow
                    | OpKind::MuseumMatte
                    | OpKind::Cinemascope
                    | OpKind::Infrared
                    | OpKind::HeatMap
                    | OpKind::DuoTone
                    | OpKind::PencilSketch
                    | OpKind::Neon
                    | OpKind::ComicBook
                    | OpKind::Lomo
                    | OpKind::Holga
                    | OpKind::Hdr
                    | OpKind::Orton
                    | OpKind::Sixties
                    | OpKind::CrossProcess
                    | OpKind::Boost
                    | OpKind::Soften
                    | OpKind::FocalZoom
                    | OpKind::FilmGrain
                    | OpKind::Text
            )
    });
    let finish = pick(&|k| {
        matches!(
            k,
            OpKind::FilteredBw
                | OpKind::FocalBw
                | OpKind::GraduatedTint
                | OpKind::Sepia
                | OpKind::Warmify
                | OpKind::Tint
        )
    });
    for (stage, banded) in [
        (early, true),
        // Retouch runs whole, on the full stack: its patches are placed through
        // the geometry, which a stage holding only Retouch would not have.
        (pick(&|k| k == OpKind::Retouch), false),
        (tone, true),
        (pick(&|k| k == OpKind::Sharpen), false),
        (finish, true),
        // The blurs read across rows, so they run whole-buffer, never banded.
        (
            pick(&|k| matches!(k, OpKind::SoftFocus | OpKind::Glow)),
            false,
        ),
        (pick(&|k| k == OpKind::FilmGrain), false),
        // Tabs 4 and 5 act on the finished picture: Invert and Posterize are
        // per pixel; Pixelate reads whole cells, so it runs whole-buffer; the
        // vignette reads its place in the frame from the band.
        (
            pick(&|k| matches!(k, OpKind::Invert | OpKind::Posterize)),
            true,
        ),
        (pick(&|k| k == OpKind::Pixelate), false),
        (pick(&|k| k == OpKind::Vignette), true),
        // Frames: Border and Cinemascope read their place from the band; the
        // three that scale the photo down need the whole frame.
        (
            pick(&|k| matches!(k, OpKind::Border | OpKind::Cinemascope)),
            true,
        ),
        (
            pick(&|k| {
                matches!(
                    k,
                    OpKind::Polaroid | OpKind::DropShadow | OpKind::MuseumMatte
                )
            }),
            false,
        ),
        // The stylise effects follow the frames: the three colour maps are per
        // pixel; Pencil Sketch, Neon and Comic Book read their neighbours, so
        // they run whole-buffer.
        (
            pick(&|k| matches!(k, OpKind::Infrared | OpKind::HeatMap | OpKind::DuoTone)),
            true,
        ),
        (
            pick(&|k| matches!(k, OpKind::PencilSketch | OpKind::Neon | OpKind::ComicBook)),
            false,
        ),
        // The looks of tabs 4 and 5 follow in canonical order: Lomo and the
        // three colour curves are per pixel (Lomo reads its place from the
        // band); the blurred blends and Focal Zoom read their neighbours, so
        // they run whole-buffer.
        (pick(&|k| k == OpKind::Lomo), true),
        (
            pick(&|k| matches!(k, OpKind::Holga | OpKind::Hdr | OpKind::Orton)),
            false,
        ),
        (
            pick(&|k| matches!(k, OpKind::Sixties | OpKind::CrossProcess | OpKind::Boost)),
            true,
        ),
        (
            pick(&|k| matches!(k, OpKind::Soften | OpKind::FocalZoom)),
            false,
        ),
        // Text composites over the finished image, whole and last.
        (pick(&|k| k == OpKind::Text), false),
    ] {
        if stage.is_empty() {
            continue;
        }
        if stage.get(OpKind::Retouch).is_some() {
            fotella_edit::apply_retouch(stack, d.width, d.height, &mut buf, w, h);
            continue;
        }
        if !banded {
            buf = fotella_edit::apply(&stage, w, h, &buf, source_id).2;
            continue;
        }
        let rows = (h as usize).div_ceil(threads).max(1);
        std::thread::scope(|s| {
            for (i, band) in buf.chunks_mut(rows * w as usize * 4).enumerate() {
                let stage = &stage;
                s.spawn(move || {
                    let bh = (band.len() / (w as usize * 4)) as u32;
                    let at = Band {
                        top: (i * rows) as u32,
                        full_height: h,
                    };
                    fotella_edit::apply_band(stage, w, bh, band, source_id, at);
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
        source: None,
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
        source: None,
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

fn slot_budget_for_governor(governor: &fotella_core::MemoryGovernor) -> u64 {
    governor
        .thumbnail_share_bytes()
        .clamp(SLOT_BUDGET_MIN, SLOT_BUDGET_MAX)
}

fn slot_byte_cost(slot: &Slot) -> u64 {
    match slot {
        Slot::Empty => 0,
        Slot::Pending | Slot::Failed => SLOT_NOMINAL_BYTES,
        Slot::Ready(t) => u64::from(t.width)
            .saturating_mul(u64::from(t.height))
            .saturating_mul(4)
            .saturating_add(SLOT_NOMINAL_BYTES),
    }
}

pub(crate) fn to_thumb(d: Decoded) -> Thumb {
    Thumb {
        handle: Handle::from_rgba(d.width, d.height, Bytes::from(d.rgba)),
        width: d.width,
        height: d.height,
    }
}

/// Output jobs: the print modal, the collage workspace and the job panel.
impl Gallery {
    /// Whether the window has to keep reading the jobs: one is running, or a
    /// scripted `output-wait` watches one.
    fn output_polling(&self) -> bool {
        self.config.output.is_some()
            && (self.output_wait.is_some()
                || self.output_jobs.iter().any(crate::print_view::job_active))
    }

    /// Read `jobs()` again. It must not block, so this runs on the UI thread.
    fn poll_output(&mut self) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        self.output_poll_at = Instant::now();
        self.output_jobs = out.jobs();
        let completed_toast: Option<(OutputJobId, String, PathBuf)> = self
            .output_jobs
            .iter()
            .filter(|v| {
                self.session_output_jobs.contains(&v.id)
                    && !self.toasted_output_jobs.contains(&v.id)
            })
            .find_map(|v| match &v.outcome {
                Some(OutputOutcome::Published { path, .. })
                | Some(OutputOutcome::Unconfirmed { path, .. }) => {
                    Some((v.id, format!("Saved {}", file_name(path)), path.clone()))
                }
                _ => None,
            });
        if let Some((id, msg, path)) = completed_toast {
            self.toasted_output_jobs.insert(id);
            self.show_toast(msg, Some(path));
        }
        // What the journal restored as `unknown` shows at launch.
        if !self.output_restored_shown {
            self.output_restored_shown = true;
            if self
                .output_jobs
                .iter()
                .any(|v| matches!(v.outcome, Some(OutputOutcome::Unknown { .. })))
            {
                self.output_panel = true;
            }
        }
        let Some((id, last)) = self.output_wait else {
            return Task::none();
        };
        let Some(v) = self.output_jobs.iter().find(|v| v.id == id).cloned() else {
            println!("OUTPUT error=no-such-job id={}", id.0);
            self.output_wait = None;
            self.script_wait = false;
            return self.script_idle();
        };
        if v.state != last {
            println!(
                "OUTPUT state id={} state={}",
                id.0,
                crate::print_view::state_text(&v)
            );
            self.output_wait = Some((id, v.state));
        }
        match &v.outcome {
            Some(o) => {
                println!(
                    "OUTPUT outcome id={} state={} {}",
                    id.0,
                    v.state,
                    crate::print_view::outcome_text(o)
                );
                self.output_wait = None;
                self.script_wait = false;
                self.script_idle()
            }
            None => Task::none(),
        }
    }

    /// File > Print...: the modal on the selection, with discovery running off
    /// the UI thread.
    fn print_open(&mut self) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        let items = self.targets();
        if items.is_empty() {
            self.say("Select a photo first".into());
            return Task::none();
        }
        self.print_serial += 1;
        let serial = self.print_serial;
        self.print = Some(PrintDialog::new(self.paths_of(&items), serial));
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(out.discover());
        });
        Task::perform(rx, move |r| {
            Message::PrintDiscovered(
                serial,
                r.unwrap_or_else(|_| SpoolAvailability::NotReachable {
                    state: "discovery_failed".into(),
                    reason: "Printer discovery stopped without an answer".into(),
                }),
            )
        })
    }

    /// Queue what the modal has chosen: a PDF, or (`spool`) a print.
    fn print_enqueue(&mut self, spool: bool) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        if self.output_enqueue.is_some() {
            return Task::none();
        }
        let Some(d) = self.print.as_mut() else {
            return Task::none();
        };
        let actions = d.actions();
        let request = if spool {
            match (actions.print, d.form.queue.as_deref()) {
                (true, Some(q)) => Ok(d.form.spool_request(&d.sources, q)),
                _ => Err(format!("Print is off: {}", actions.print_reason)),
            }
        } else if actions.save {
            d.form.pdf_request(&d.sources)
        } else {
            Err("Select photos first".into())
        };
        match request {
            Ok(r) => {
                d.enqueuing = true;
                d.notice = "Queueing this job".into();
                self.start_enqueue(out, r)
            }
            Err(e) => {
                d.notice = e;
                Task::none()
            }
        }
    }

    /// Capture hashes every source, so it runs off the UI thread. The modal
    /// stays open, its actions off, until the answer arrives.
    fn start_enqueue(
        &mut self,
        out: Arc<dyn OutputSurface>,
        r: crate::print_view::OutputRequest,
    ) -> Task<Message> {
        let slot = Arc::new(std::sync::Mutex::new(None));
        self.output_enqueue = Some(slot.clone());
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let answer = out.enqueue(r);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
            let _ = tx.send(());
        });
        Task::perform(rx, |_| Message::OutputEnqueueDone)
    }

    fn output_enqueue_done(&mut self) -> Task<Message> {
        let Some(slot) = self.output_enqueue.clone() else {
            return Task::none();
        };
        // A dropped thread leaves no answer, and says so.
        let answer = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        let answer = answer.unwrap_or_else(|| Err("The job could not be queued".into()));
        self.output_enqueue = None;
        match answer {
            Ok(id) => {
                self.session_output_jobs.insert(id);
                self.print = None;
                self.collage = None;
                self.output_panel = true;
                self.say(format!("Queued output job {}", id.0));
                self.poll_output()
            }
            Err(e) => {
                let mut shown = false;
                if let Some(d) = self.print.as_mut().filter(|d| d.enqueuing) {
                    d.enqueuing = false;
                    d.notice = e.clone();
                    shown = true;
                }
                if let Some(d) = self.collage.as_mut().filter(|d| d.enqueuing) {
                    d.enqueuing = false;
                    d.notice = e.clone();
                    shown = true;
                }
                // The modal was closed meanwhile, and the failure still shows.
                if !shown {
                    self.output_notice = e;
                    self.output_panel = true;
                }
                Task::none()
            }
        }
    }

    fn collage_open(&mut self) {
        if self.config.output.is_none() {
            return;
        }
        let tray = self.tray();
        if tray.is_empty() {
            self.say("The photo tray is empty".into());
            return;
        }
        self.collage = Some(CollageDialog::new(self.paths_of(&tray)));
    }

    fn collage_export(&mut self) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        if self.output_enqueue.is_some() {
            return Task::none();
        }
        let Some(d) = self.collage.as_mut() else {
            return Task::none();
        };
        if d.enqueuing {
            return Task::none();
        }
        match d.request() {
            Ok(r) => {
                d.enqueuing = true;
                d.notice = "Queueing this job".into();
                self.start_enqueue(out, r)
            }
            Err(e) => {
                d.notice = e;
                Task::none()
            }
        }
    }

    /// Cancel is offered only while the job says a cancel can promise its
    /// result; a stale click on a job that moved on does nothing.
    fn output_cancel(&mut self, id: OutputJobId) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        if self.output_jobs.iter().any(|v| v.id == id && v.cancellable) {
            out.cancel(id);
        }
        self.poll_output()
    }

    /// Check again: `check_unknown` blocks, so it runs off the UI thread.
    fn output_check(&mut self, id: OutputJobId) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        let unknown = self.output_jobs.iter().any(|v| {
            v.id == id
                && crate::print_view::job_actions(v)
                    .contains(&crate::print_view::JobAction::CheckAgain)
        });
        if !unknown || self.output_checking.contains(&id) {
            return Task::none();
        }
        self.output_checking.push(id);
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(out.check_unknown(id));
        });
        Task::perform(rx, move |r| {
            Message::OutputChecked(
                id,
                r.unwrap_or_else(|_| Err("the check stopped without an answer".into())),
            )
        })
    }

    /// The retry dialog's confirm: the one place a duplicate risk is accepted,
    /// and only for the job the dialog stated.
    fn output_retry_confirmed(&mut self, id: OutputJobId) -> Task<Message> {
        if self.output_retry.take() != Some(id) {
            return Task::none();
        }
        let Some(out) = self.config.output.clone() else {
            return Task::none();
        };
        let accepted = crate::print_view::DuplicateRiskAccepted;
        self.output_notice = match out.retry_unknown(id, accepted) {
            Ok(new) => format!("Printing again as job {}", new.0),
            Err(e) => format!("Print again failed: {e}"),
        };
        self.poll_output()
    }

    /// The photos a scripted output step acts on: the tray, else the open
    /// photo, else every photo showing.
    fn script_sources(&self) -> Vec<PathBuf> {
        let mut items = self.tray();
        if items.is_empty() {
            items = match &self.lightbox {
                Some(lb) => vec![lb.index],
                None => self.shown.clone(),
            };
        }
        self.paths_of(&items)
    }

    fn script_enqueue(
        &mut self,
        kind: &str,
        build: impl FnOnce(Vec<PathBuf>) -> crate::print_view::OutputRequest,
    ) -> Task<Message> {
        match self.config.output.clone() {
            None => println!("OUTPUT error=no-output-surface kind={kind}"),
            Some(out) => {
                let sources = self.script_sources();
                let n = sources.len();
                match out.enqueue(build(sources)) {
                    Ok(id) => println!("OUTPUT enqueue kind={kind} id={} sources={n}", id.0),
                    Err(e) => println!("OUTPUT error=enqueue-refused kind={kind} message={e}"),
                }
            }
        }
        let t = self.poll_output();
        Task::batch([t, self.script_idle()])
    }

    /// `print-spool`: discover off the UI thread, then send to the default
    /// destination.
    fn script_spool_start(&mut self, template: PrintTemplate, paper: PaperSize) -> Task<Message> {
        let Some(out) = self.config.output.clone() else {
            println!("OUTPUT error=no-output-surface kind=print-spool");
            return self.script_idle();
        };
        self.script_wait = true;
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(out.discover());
        });
        Task::perform(rx, move |r| {
            Message::ScriptSpool(
                template,
                paper,
                r.unwrap_or_else(|_| SpoolAvailability::NotReachable {
                    state: "discovery_failed".into(),
                    reason: "Printer discovery stopped without an answer".into(),
                }),
            )
        })
    }

    fn script_spool(
        &mut self,
        template: PrintTemplate,
        paper: PaperSize,
        availability: SpoolAvailability,
    ) -> Task<Message> {
        self.script_wait = false;
        match availability {
            SpoolAvailability::Reachable {
                destinations,
                default,
            } => match default.or_else(|| destinations.first().cloned()) {
                Some(queue) => {
                    return self.script_enqueue("print-spool", |sources| {
                        let spec =
                            crate::print_view::template_spec(template, paper, 300, sources.len());
                        crate::print_view::spool_request(spec, &sources, &queue)
                    });
                }
                None => println!("OUTPUT error=spool-no-destination"),
            },
            SpoolAvailability::NotReachable { state, reason } => {
                println!("OUTPUT error=spool-not-reachable state={state} reason={reason}");
            }
        }
        self.script_idle()
    }

    /// `cancel-output`: cancel the newest job.
    fn script_cancel_output(&mut self) -> Task<Message> {
        let t = self.poll_output();
        match (self.config.output.clone(), self.output_jobs.last()) {
            (Some(out), Some(v)) => {
                println!("OUTPUT cancel id={} state={}", v.id.0, v.state);
                out.cancel(v.id);
            }
            _ => println!("OUTPUT error=no-job"),
        }
        Task::batch([t, self.script_idle()])
    }

    /// `output-wait`: hold the script until the newest job is terminal.
    fn script_output_wait(&mut self) -> Task<Message> {
        let _ = self.poll_output();
        match self.output_jobs.last().map(|v| v.id) {
            None => {
                println!("OUTPUT error=no-job");
                self.script_idle()
            }
            Some(id) => {
                self.output_wait = Some((id, ""));
                self.script_wait = true;
                self.poll_output()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn char_press(c: &str, modifiers: keyboard::Modifiers) -> Event {
        let key = Key::Character(c.into());
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: Some(c.into()),
            repeat: false,
        })
    }

    #[test]
    fn a_focused_field_passes_command_shortcuts_but_keeps_typing_and_its_chords() {
        let cmd = keyboard::Modifiers::COMMAND;
        let none = keyboard::Modifiers::empty();
        let heard = |e: Event, s| key_message(e, s, window::Id::unique()).is_some();
        // Cmd+4, Slideshow, pressed in the search field reaches the gallery.
        assert!(heard(char_press("4", cmd), event::Status::Captured));
        // Plain typing stays in the field.
        assert!(!heard(char_press("4", none), event::Status::Captured));
        // The field's own editing chords stay in the field.
        for c in FIELD_CHORDS {
            assert!(!heard(char_press(c, cmd), event::Status::Captured), "{c}");
        }
        // A Command chord no command uses stays in the field.
        assert!(!heard(char_press("j", cmd), event::Status::Captured));
        // Backspace and Delete captured by a focused text field stay in the field.
        for k in [Key::Named(Named::Backspace), Key::Named(Named::Delete)] {
            for m in [none, cmd] {
                let ev = Event::Keyboard(keyboard::Event::KeyPressed {
                    modified_key: k.clone(),
                    key: k.clone(),
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Standard,
                    modifiers: m,
                    text: None,
                    repeat: false,
                });
                assert!(!heard(ev, event::Status::Captured), "{k:?} {m:?}");
            }
        }
        // Keys no widget took reach the gallery, as before.
        assert!(heard(char_press("4", none), event::Status::Ignored));
        assert!(heard(
            Event::Keyboard(keyboard::Event::ModifiersChanged(cmd)),
            event::Status::Captured
        ));
    }

    #[test]
    fn a_command_shortcut_types_nothing_into_the_search_field() {
        let cmd = keyboard::Modifiers::COMMAND;
        assert!(shortcut_insertion("IMG", "IMG4", cmd));
        assert!(shortcut_insertion("IMG", "I4MG", cmd));
        assert!(!shortcut_insertion(
            "IMG",
            "IMG4",
            keyboard::Modifiers::empty()
        ));
        // A paste of more than one character is text.
        assert!(!shortcut_insertion("IMG", "IMG44", cmd));
        // A character that is one of the field's own chords is not refused.
        assert!(!shortcut_insertion("IMG", "IMGv", cmd));
    }

    /// No gallery test opens a GPU, so no test arms the display lookup
    /// table, including the one that injects a compositor observation.
    const NO_TEST_GPU: &str = "gallery tests open no GPU device";

    /// A loader with a cache that only records the budget it is given.
    struct Budgeted(std::sync::Mutex<u64>);
    impl Loader for Budgeted {
        fn load(&self, _: &std::path::Path, _: u32) -> Result<Decoded, String> {
            Err("no pixels in this test".into())
        }
        fn cache_status(&self) -> Option<crate::loader::CacheStatus> {
            let mb = *self.0.lock().unwrap();
            Some(crate::loader::CacheStatus {
                budget_bytes: Some((mb << 20) / fotella_core::THUMBNAIL_SHARE_DIVISOR),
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

    /// A gallery over no photos whose preferences live at `prefs`.
    /// The WI-19 Settings tests. The gate, `cargo test -p fotella-ui
    /// settings`, matches this module's path.
    mod settings {
        use super::*;

        #[test]
        fn gpu_choice_resolves_to_cpu_and_says_so() {
            let dir = std::env::temp_dir().join(format!("gf-gpu-choice-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let mut g = prefs_gallery(&dir.join("settings.json"));
            // A GPU request, as an older settings file or the edit script
            // makes it, runs on the CPU and says so.
            let _ = g.update(Message::Perf(PerfSet::Backend(ComputeBackend::Gpu)));
            assert_eq!(g.perf.backend_selection().active, ComputeBackend::Cpu);
            assert!(
                g.perf_note.contains(fotella_core::USING_CPU),
                "{}",
                g.perf_note
            );
            assert!(
                g.perf_note.contains(fotella_core::GPU_CHOICE_FACE),
                "{}",
                g.perf_note
            );
            // The per-node report lists the thumbnail pipeline on the CPU and
            // no row on the GPU.
            let rows = g.backend_rows();
            assert!(
                rows.last()
                    .is_some_and(|r| r.starts_with("Thumbnails: CPU")),
                "{rows:#?}"
            );
            assert!(
                !rows
                    .iter()
                    .any(|r| r.contains(": GPU") || r.contains("on GPU")),
                "{rows:#?}"
            );
            // The panel builds with the disabled GPU face.
            let _ = g.update(Message::Panel(true));
            let _ = g.view();
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn persisted_gpu_setting_loads_without_error() {
            let (g, _) = Gallery::new(Config {
                performance: Performance {
                    settings: PerformanceSettings {
                        backend: ComputeBackend::Gpu,
                        ..PerformanceSettings::default()
                    },
                    path: None,
                    load_error: None,
                },
                ..prefs_config(None)
            });
            assert_eq!(
                g.perf.backend,
                ComputeBackend::Gpu,
                "the saved value is kept"
            );
            assert_eq!(g.perf.backend_selection().active, ComputeBackend::Cpu);
            assert!(g
                .perf
                .backend_selection()
                .status_line()
                .starts_with(fotella_core::USING_CPU));
        }
    }

    fn prefs_config(prefs: Option<std::path::PathBuf>) -> Config {
        Config {
            title: String::new(),
            entries: Vec::new(),
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(NoEdits),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: prefs,
            performance: Performance {
                settings: PerformanceSettings::default(),
                path: None,
                load_error: None,
            },
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        }
    }

    fn prefs_gallery(prefs: &std::path::Path) -> Gallery {
        Gallery::new(Config {
            title: String::new(),
            entries: Vec::new(),
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(NoEdits),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: Some(prefs.to_path_buf()),
            performance: Performance {
                settings: PerformanceSettings::default(),
                path: None,
                load_error: None,
            },
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        })
        .0
    }

    /// Two fake displays, sRGB left of x = 1000 and Display P3 right of it.
    struct TwoDisplays;

    impl fotella_image::display::DisplayProfileSource for TwoDisplays {
        fn name(&self) -> &'static str {
            "test"
        }
        fn display_at(
            &self,
            x: f64,
            y: f64,
        ) -> Result<fotella_image::display::DisplayId, fotella_image::display::DisplayProfileError>
        {
            use fotella_image::display::{DisplayId, DisplayProfileError};
            match x {
                x if (0.0..1000.0).contains(&x) => Ok(DisplayId(1)),
                x if (1000.0..2000.0).contains(&x) => Ok(DisplayId(2)),
                _ => Err(DisplayProfileError::NoDisplayAt { x, y }),
            }
        }
        fn main_display(
            &self,
        ) -> Result<fotella_image::display::DisplayId, fotella_image::display::DisplayProfileError>
        {
            Ok(fotella_image::display::DisplayId(1))
        }
        fn profile_bytes(
            &self,
            display: fotella_image::display::DisplayId,
        ) -> Result<Vec<u8>, fotella_image::display::DisplayProfileError> {
            use fotella_image::{BuiltinProfile, Profile};
            let which = if display.0 == 1 {
                BuiltinProfile::Srgb
            } else {
                BuiltinProfile::DisplayP3
            };
            Ok(Profile::builtin(which).icc_bytes().to_vec())
        }
    }

    /// The display path starts as an sRGB fallback, names the surface's
    /// colour match when one is declared, names the unmeasured compositor
    /// step for a surface that declares none, and follows the window to
    /// another display. No observation is injected: the runtime reads only
    /// the retained table, which is empty, so every row here is a fallback.
    /// What would make it managed is stated as a key, which is not evidence:
    /// a retained observation for this platform and pixel format.
    /// WI-20: View > Use Color Management.
    mod color_management {
        use super::shell::MenuEntry;
        use super::*;
        use crate::display::{DisplayConfig, DisplayRuntime, NOT_VERIFIED_HERE, TURNED_OFF};
        use fotella_image::display::DisplayTarget;

        fn declared() -> crate::surface::SurfaceDeclaration {
            crate::surface::SurfaceDeclaration {
                layer_class: "CAMetalLayer".into(),
                pixel_format: 80,
                colorspace: None,
                extended_dynamic_range: false,
                window_colorspace: None,
                display: Some(1),
            }
        }

        fn runtime() -> DisplayRuntime {
            DisplayRuntime::new(DisplayConfig {
                governor: fotella_core::MemoryGovernor::new(16 << 20).unwrap(),
                source: Arc::new(TwoDisplays),
                gpu: Err(NO_TEST_GPU.into()),
            })
        }

        fn view_item(g: &Gallery) -> (String, bool, &'static str) {
            g.menu_entries(MenuId::View)
                .into_iter()
                .find_map(|e| match e {
                    MenuEntry::Item(label, on, why, _)
                        if label.ends_with("Use Color Management") =>
                    {
                        Some((label, on.is_some(), why))
                    }
                    _ => None,
                })
                .expect("View has Use Color Management")
        }

        #[test]
        fn toggle_enabled_only_when_managed() {
            let mut d = runtime();
            // Before the surface is read, and on a surface no observation
            // covers, the toggle is disabled and says why.
            assert!(!d.color_management_available());
            let _ = d.set_surface(Ok(declared()));
            let proven = declared().observed().is_some();
            assert_eq!(d.color_management_available(), proven);
            if !proven {
                assert_eq!(
                    d.color_management_disabled_reason(),
                    Some(NOT_VERIFIED_HERE)
                );
            }
            // A colour-matched layer is never proven.
            let _ = d.set_surface(Ok(crate::surface::SurfaceDeclaration {
                colorspace: Some("kCGColorSpaceSRGB".into()),
                ..declared()
            }));
            assert!(!d.color_management_available());
            assert!(d.color_management_disabled_reason().is_some());

            // The menu item follows the runtime: no message when disabled.
            let mut g = prefs_gallery(
                &std::env::temp_dir()
                    .join(format!("gf-cm-menu-{}/settings.json", std::process::id())),
            );
            let (label, enabled, why) = view_item(&g);
            assert!(!enabled, "no display runtime: disabled");
            assert_eq!(why, NOT_VERIFIED_HERE);
            assert!(label.contains("Use Color Management"));
            g.display = Some(runtime());
            let _ = g.display.as_mut().unwrap().set_surface(Ok(declared()));
            let (_, enabled, why) = view_item(&g);
            assert_eq!(enabled, proven, "{why}");
        }

        #[test]
        fn toggle_off_reports_srgb_fallback_reason() {
            let mut d = runtime();
            let _ = d.set_surface(Ok(declared()));
            let before = d.transform().target().clone();
            let changed = d.set_color_management(false);
            let after = d.transform().target().clone();
            if declared().observed().is_some() {
                // A proven surface: off falls back to sRGB and says why.
                assert!(changed);
                match &after {
                    DisplayTarget::SrgbFallback { reason } => {
                        assert!(reason.contains(TURNED_OFF), "{reason}")
                    }
                    other => panic!("off must fall back: {other:?}"),
                }
                assert!(d.rows()[0].contains(TURNED_OFF), "{:?}", d.rows());
                assert!(d.set_color_management(true));
                assert!(matches!(
                    d.transform().target(),
                    DisplayTarget::Managed { .. }
                ));
            } else {
                // No observation covers this platform: the path is already
                // the fallback, and its own reason stays.
                assert!(!changed);
                assert_eq!(before, after);
                assert!(!d.rows()[0].contains(TURNED_OFF), "{:?}", d.rows());
            }
            assert!(!d.color_management());
        }

        #[test]
        fn toggle_choice_persists() {
            let dir = std::env::temp_dir().join(format!("gf-cm-persist-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let path = dir.join("settings.json");
            assert!(Presentation::load(&path).color_management, "on by default");
            let mut g = prefs_gallery(&path);
            assert!(g.prefs.color_management);
            let _ = g.update(Message::ToggleColorManagement);
            assert!(!g.prefs.color_management);
            assert!(!Presentation::load(&path).color_management, "saved off");
            // The next launch reads it and hands it to the display runtime.
            let (g2, _) = Gallery::new(Config {
                display: Some(DisplayConfig {
                    governor: fotella_core::MemoryGovernor::new(16 << 20).unwrap(),
                    source: Arc::new(TwoDisplays),
                    gpu: Err(NO_TEST_GPU.into()),
                }),
                ..prefs_config(Some(path.clone()))
            });
            assert!(!g2.prefs.color_management);
            assert!(!g2.display.as_ref().unwrap().color_management());
            // The rest of the settings file is untouched by the toggle.
            let s = fotella_core::Settings::load(&path);
            assert!(!s.presentation.color_management);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn the_display_path_follows_the_surface_and_the_monitor() {
        let declared = |colorspace: Option<&str>| crate::surface::SurfaceDeclaration {
            layer_class: "CAMetalLayer".into(),
            pixel_format: 80,
            colorspace: colorspace.map(Into::into),
            extended_dynamic_range: false,
            window_colorspace: None,
            display: Some(1),
        };
        let unmeasured = format!(
            "Display: sRGB fallback ({}: the compositor step is unmeasured: the layer declares no colour match",
            crate::surface::PLATFORM
        );
        let mut shipped = crate::display::DisplayRuntime::new(crate::display::DisplayConfig {
            governor: fotella_core::MemoryGovernor::new(16 << 20).unwrap(),
            source: Arc::new(TwoDisplays),
            gpu: Err(NO_TEST_GPU.into()),
        });
        let _ = shipped.set_surface(Ok(declared(None)));
        let rows = shipped.rows();
        println!("{rows:#?}");
        assert!(rows[0].starts_with(&unmeasured), "{rows:?}");
        assert!(
            rows[3].starts_with("Grid thumbnails: sRGB bytes, the same as the sRGB fallback"),
            "{rows:?}"
        );
        assert!(rows[4].starts_with(
            "Display memory: colour transform tables 65536 bytes estimated, not leased"
        ));
        // The one change that would flip this surface: a retained
        // observation with this key. The table holds none.
        let key = declared(None).key();
        assert_eq!(
            key,
            crate::surface::ObservationKey {
                platform: crate::surface::PLATFORM,
                pixel_format: 80
            }
        );
        assert!(declared(None).covered_by(key));
        assert!(!declared(Some("kCGColorSpaceSRGB")).covered_by(key));
        assert!(fotella_image::display::covering(key).is_none());

        let mut config = Gallery::new(Config {
            title: String::new(),
            entries: Vec::new(),
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(NoEdits),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: Some((800.0, 600.0)),
            snapshot: None,
            display: Some(crate::display::DisplayConfig {
                governor: fotella_core::MemoryGovernor::new(16 << 20).unwrap(),
                source: Arc::new(TwoDisplays),
                gpu: Err(NO_TEST_GPU.into()),
            }),
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let g = &mut config.0;
        let rows = g.display_rows();
        assert!(
            rows[0].contains(": the window's surface declaration has not been read yet"),
            "{rows:?}"
        );
        assert!(rows[0].starts_with("Display: sRGB fallback ("), "{rows:?}");

        let _ = g.update(Message::Surface(Ok(declared(Some("kCGColorSpaceSRGB")))));
        let rows = g.display_rows();
        assert!(
            rows[0].contains(": the surface is colour-matched"),
            "{rows:?}"
        );

        let tracked = |g: &Gallery| g.display.as_ref().and_then(|d| d.display()).map(|d| d.0);
        let _ = g.update(Message::Surface(Ok(declared(None))));
        let rows = g.display_rows();
        assert!(rows[0].starts_with(&unmeasured), "{rows:?}");
        assert!(
            rows[1].starts_with("Display transform: CPU to sRGB (fallback: "),
            "{rows:?}"
        );
        assert!(
            rows[3].starts_with("Grid thumbnails: sRGB bytes"),
            "{rows:?}"
        );
        assert_eq!(tracked(g), Some(1));

        // The window's top left at x = 1200 puts its centre on display 2.
        let before = g.display.as_ref().unwrap().resolutions();
        let _ = g.update(Message::Moved(iced::Point::new(1200.0, 100.0)));
        assert_eq!(tracked(g), Some(2));
        assert_eq!(
            g.display.as_ref().unwrap().resolutions(),
            before + 1,
            "re-resolved on the crossing"
        );
        assert!(
            g.display_rows()[0].starts_with(&unmeasured),
            "{:?}",
            g.display_rows()
        );
        let _ = g.update(Message::Moved(iced::Point::new(100.0, 100.0)));
        assert_eq!(tracked(g), Some(1));

        // The window's own screen is display 2: tracked without a move.
        let _ = g.update(Message::Surface(Ok(crate::surface::SurfaceDeclaration {
            display: Some(2),
            ..declared(None)
        })));
        assert_eq!(tracked(g), Some(2));
        assert!(
            g.display_rows()[0].starts_with(&unmeasured),
            "{:?}",
            g.display_rows()
        );
        assert!(
            g.display_rows().iter().all(|r| !r.contains("managed (")),
            "no row may call the display managed: {:?}",
            g.display_rows()
        );

        let _ = g.update(Message::Surface(Err("no layer".into())));
        assert!(g.display_rows()[0].contains("surface declaration unreadable: no layer"));
    }

    #[test]
    fn selecting_a_folder_scrolls_the_grid_to_it_rather_than_filtering() {
        let names = ["Year 3", "Year 2", "Year 1"];
        let mut entries = Vec::new();
        let mut folders = Vec::new();
        for (f, name) in names.iter().enumerate() {
            let start = entries.len();
            for n in 0..12 {
                entries.push(Entry {
                    path: PathBuf::from(format!("/lib/{name}/f{f}-{n}.jpg")),
                    caption: String::new(),
                });
            }
            folders.push(Folder {
                name: (*name).into(),
                path: PathBuf::from(format!("/lib/{name}")),
                date: None,
                range: start..entries.len(),
            });
        }
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries,
            folders,
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(NoEdits),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance {
                settings: PerformanceSettings::default(),
                path: None,
                load_error: None,
            },
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        g.visible = Visible {
            width: 900.0,
            top: 0.0,
            height: 400.0,
        };

        let _ = g.update(Message::PickFolder(Some(1)));
        assert_eq!(g.folder, Some(1), "the rail row is selected");
        assert_eq!(g.shown.len(), 36, "every folder stays in the grid");
        assert_eq!(g.sections.len(), 3);
        // The grid scrolled to the folder's header, and the headers run in
        // the rail's order.
        let ys: Vec<f32> = (0..3).map(|f| g.folder_scroll_y(f).unwrap()).collect();
        assert_eq!(ys[0], 0.0);
        assert!(ys[0] < ys[1] && ys[1] < ys[2], "{ys:?}");
        assert_eq!(g.visible.top, ys[1], "the view moved to Year 2");

        // A search still narrows; a folder it hides has nowhere to scroll to.
        let _ = g.update(Message::Search("f0-".into()));
        assert_eq!(g.shown.len(), 12);
        assert_eq!(g.folder_scroll_y(1), None);
        assert_eq!(g.folder_scroll_y(0), Some(0.0));

        // Picking the selected folder again clears the selection only.
        let _ = g.update(Message::Search(String::new()));
        let _ = g.update(Message::PickFolder(Some(1)));
        assert_eq!((g.folder, g.shown.len()), (None, 36));
    }

    #[test]
    fn the_labels_toggle_reaches_the_drawn_headers_and_persists() {
        let dir = std::env::temp_dir().join(format!("gf-labels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        let mut g = prefs_gallery(&path);
        assert!(!g.grid_header_style().labels, "icons alone by default");
        let _ = g.update(Message::Labels(true));
        assert!(
            g.grid_header_style().labels,
            "the headers draw labels at once"
        );
        // The next launch reads the choice back.
        assert!(prefs_gallery(&path).grid_header_style().labels);
        let _ = g.update(Message::Labels(false));
        assert!(!prefs_gallery(&path).grid_header_style().labels);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn captions_are_off_by_default_and_the_toggle_reaches_the_grid() {
        let dir = std::env::temp_dir().join(format!("gf-captions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        let mut g = prefs_gallery(&path);
        // The grid draws captions exactly when its layout reserves room.
        assert_eq!(g.layout().spec.caption, 0.0, "no captions by default");
        let _ = g.update(Message::Captions(true));
        assert!(g.layout().spec.caption > 0.0, "room for a caption at once");
        assert!(
            prefs_gallery(&path).layout().spec.caption > 0.0,
            "persisted"
        );
        let _ = g.update(Message::Captions(false));
        assert_eq!(prefs_gallery(&path).layout().spec.caption, 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refused `theme.toml` reaches the panel's text, keeps the preset, and
    /// the panel still builds with its scrolling body.
    #[test]
    fn a_refused_theme_file_is_reported_and_changes_nothing() {
        let _guard = theme::test_lock();
        let before = theme::tokens();
        let dir = std::env::temp_dir().join(format!("gf-theme-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("theme.toml"), "nonsense = \"#123456\"").unwrap();
        let mut g = prefs_gallery(&dir.join("settings.json"));
        assert!(g.theme_note.contains("theme.toml"), "{}", g.theme_note);
        assert!(g.theme_note.contains("nonsense"), "{}", g.theme_note);
        assert_eq!(g.status, g.theme_note);
        assert_eq!(theme::tokens(), before);
        let _ = g.update(Message::Panel(true));
        drop(g.view());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A refused quarantine removal shows its reason in the panel.
    #[test]
    fn settings_quarantine_removal_error_shows_in_the_panel() {
        let dir =
            std::env::temp_dir().join(format!("fotella-quarantine-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut g = prefs_gallery(&dir.join("settings.json"));
        let _ = g.update(Message::Panel(true));
        assert!(g.quarantine.is_empty());
        let _ = g.update(Message::QuarantineRemove(dir.join("x")));
        assert!(
            g.quarantine_note.starts_with("Could not remove"),
            "{}",
            g.quarantine_note
        );
        drop(g.view());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each preset builds the whole library view and settings panel, and the
    /// toolkit theme the application asks for follows the choice. Holds the
    /// shared lock: this flips the process's tokens.
    #[test]
    fn every_preset_builds_the_view_and_the_panel_keys_reach_it() {
        let _guard = theme::test_lock();
        let dir = std::env::temp_dir().join(format!("gf-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        let mut g = prefs_gallery(&path);
        assert_eq!(g.prefs.theme, ThemeChoice::ClassicLight);
        assert_eq!(theme::tokens(), theme::Preset::ClassicLight.tokens());
        let _ = g.update(Message::Panel(true));
        for (choice, preset) in [
            (ThemeChoice::Dark, theme::Preset::Dark),
            (ThemeChoice::Pro, theme::Preset::ProGrey),
            (ThemeChoice::Oled, theme::Preset::OledBlack),
            (ThemeChoice::ClassicLight, theme::Preset::ClassicLight),
        ] {
            let _ = g.update(Message::ThemeChoice(choice));
            assert_eq!(theme::tokens(), preset.tokens());
            assert_eq!(g.theme().palette(), theme::iced_theme(preset).palette());
            drop(g.view());
        }
        // The keys: Right steps from Classic Light to Dark, D restores it.
        let press = |key: Key| {
            Message::Key(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key.clone(),
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
        };
        let _ = g.update(Message::PanelFocus(PanelRow::Theme));
        let _ = g.update(press(Key::Named(Named::ArrowRight)));
        assert_eq!(g.prefs.theme, ThemeChoice::Dark);
        assert_eq!(theme::tokens(), theme::Preset::Dark.tokens());
        let _ = g.update(press(Key::Character("d".into())));
        assert_eq!(g.prefs.theme, ThemeChoice::ClassicLight);
        assert_eq!(theme::tokens(), theme::Preset::ClassicLight.tokens());
        let _ = g.update(Message::PanelFocus(PanelRow::Motion));
        let _ = g.update(press(Key::Named(Named::ArrowRight)));
        assert_eq!(g.prefs.reduced_motion, MotionChoice::On);
        let _ = g.update(press(Key::Character("d".into())));
        assert_eq!(g.prefs.reduced_motion, MotionChoice::Auto);
        let _ = std::fs::remove_dir_all(&dir);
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: Some(prefs_path.clone()),
            performance: Performance {
                settings: start,
                path: Some(perf_path.clone()),
                load_error: None,
            },
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let named = |n| Key::Named(n);
        let _ = g.update(press(Key::Character(",".into()), true));
        assert_eq!(
            g.panel,
            Some(PanelRow::UiStyle),
            "Cmd+comma opens the panel"
        );

        // Step down from UiStyle to Labels, turn Labels on with Space, then down to Captions.
        let _ = g.update(press(named(Named::ArrowDown), false));
        assert_eq!(g.panel, Some(PanelRow::Labels));
        let _ = g.update(press(named(Named::Space), false));
        let _ = g.update(press(named(Named::ArrowDown), false));
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(
            g.prefs,
            Presentation {
                labels: true,
                caption_mode: fotella_core::CaptionMode::Filename,
                ..Presentation::default()
            }
        );

        // Past the theme and motion rows, which the keys leave as they are.
        let _ = g.update(press(named(Named::ArrowDown), false));
        assert_eq!(g.panel, Some(PanelRow::Theme));
        let _ = g.update(press(named(Named::ArrowDown), false));
        assert_eq!(g.panel, Some(PanelRow::Motion));

        // Jump straight to Backend in Advanced and test Backend, Budget, and Workers.
        let _ = g.update(Message::PanelFocus(PanelRow::Backend));
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(g.perf.backend, ComputeBackend::Cpu);
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(g.perf.backend, ComputeBackend::Auto);
        assert_eq!(g.perf.backend_selection().active, ComputeBackend::Cpu);
        assert!(
            g.perf_note.contains(fotella_core::USING_CPU),
            "{}",
            g.perf_note
        );
        let _ = g.update(press(named(Named::ArrowRight), false));
        assert_eq!(g.perf.backend, ComputeBackend::Cpu);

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
                caption_mode: fotella_core::CaptionMode::Filename,
                ..Presentation::default()
            }
        );
        assert_eq!(
            fotella_core::Settings::try_load(&perf_path)
                .unwrap()
                .performance,
            PerformanceSettings {
                backend: ComputeBackend::Cpu,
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
    fn dates_read_as_legacy_writes_them() {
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
            source: None,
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
                source: None,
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
            let preview = effect_preview(
                e,
                TINT_SWATCHES[0],
                FILTER_SWATCHES[0],
                GraduatedTint::DEFAULT.color(),
                7,
            );
            match effect {
                Effect::Apply(op) => assert_eq!(preview, Some(op.clone()), "{name}"),
                Effect::Slider(kind) => {
                    let op = preview
                        .clone()
                        .unwrap_or_else(|| panic!("{name} has no preview"));
                    assert_eq!(op.kind(), *kind, "{name}");
                    assert!(!op.is_identity(), "{name} previews as a no-op");
                }
            }
            if let Some(op) = preview {
                assert!(EditStack::new().set(op).is_ok(), "{name}");
            }
        }
        assert_eq!(EFFECTS.len(), 36);
        assert_eq!(crate::edit::EFFECT_KEYS.len(), EFFECTS.len());
    }

    #[test]
    fn the_effect_tabs_tile_the_effects_in_order_and_place_the_picasa_tiles() {
        let mut next = 0;
        for (label, tiles) in &EFFECT_TABS {
            assert_eq!(tiles.start, next, "{label} starts where the last tab ended");
            assert!(!tiles.is_empty(), "{label}");
            next = tiles.end;
        }
        assert_eq!(next, EFFECTS.len(), "every tile is on a tab");
        let names = |tab: usize| -> Vec<&str> {
            EFFECT_TABS[tab].1.clone().map(|e| EFFECTS[e].0).collect()
        };
        assert_eq!(
            names(1),
            [
                "Invert",
                "Posterize",
                "Infrared Film",
                "Heat Map",
                "Duo-Tone",
                "Lomo-ish",
                "Holga-ish",
                "HDR-ish",
                "Orton-ish",
                "1960's",
                "Cross Process",
                "Cinemascope"
            ],
            "Picasa tab 4"
        );
        assert_eq!(
            names(2),
            [
                "Vignette",
                "Pixelate",
                "Border",
                "Polaroid",
                "Drop Shadow",
                "Museum Matte",
                "Pencil Sketch",
                "Neon",
                "Comic Book",
                "Boost",
                "Soften",
                "Focal Zoom"
            ],
            "Picasa tab 5"
        );
        for (e, key) in crate::edit::EFFECT_KEYS.iter().enumerate() {
            assert_eq!(
                effect_tab_of(e),
                EFFECT_TABS
                    .iter()
                    .position(|(_, t)| t.contains(&e))
                    .unwrap(),
                "{key}"
            );
        }
        // The new tiles are one-click ops, as Picasa's default lines are.
        for name in [
            "Invert",
            "Posterize",
            "Vignette",
            "Pixelate",
            "Border",
            "Polaroid",
            "Drop Shadow",
            "Museum Matte",
            "Cinemascope",
            "Infrared Film",
            "Heat Map",
            "Duo-Tone",
            "Pencil Sketch",
            "Neon",
            "Comic Book",
            "Lomo-ish",
            "Holga-ish",
            "HDR-ish",
            "Orton-ish",
            "1960's",
            "Cross Process",
            "Boost",
            "Soften",
            "Focal Zoom",
        ] {
            let tile = EFFECTS.iter().find(|(n, _)| *n == name).unwrap();
            assert!(matches!(tile.1, Effect::Apply(_)), "{name}");
        }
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();
        let lb = |g: &Gallery| g.lightbox.as_ref().unwrap().drag.clone();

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
    fn a_filter_swatch_recolours_filtered_bw_and_leaves_tint_alone() {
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();

        let _ = g.update(Message::Slide(OpKind::Tint, 0.5));
        let _ = g.update(Message::Slide(OpKind::FilteredBw, 0.6));
        let _ = g.update(Message::Commit);
        let journal = saved().journal().len();
        let _ = g.update(Message::FilterColour(FILTER_SWATCHES[4]));
        // One edit recoloured the filter in force; the tint did not move.
        assert_eq!(
            saved().get(OpKind::FilteredBw),
            Some(Op::FilteredBw(
                FilteredBw::new(FILTER_SWATCHES[4], 0.6).unwrap()
            ))
        );
        assert_eq!(
            saved().get(OpKind::Tint),
            Some(Op::Tint(Tint::new(TINT_SWATCHES[0], 0.5).unwrap()))
        );
        assert_eq!(saved().journal().len(), journal + 1);
        assert_eq!(g.lightbox.as_ref().unwrap().tint, TINT_SWATCHES[0]);

        // With no filter in force a swatch only waits for the slider.
        let _ = g.update(Message::Reset(OpKind::FilteredBw));
        let journal = saved().journal().len();
        let _ = g.update(Message::FilterColour(FILTER_SWATCHES[1]));
        assert_eq!(saved().get(OpKind::FilteredBw), None);
        assert_eq!(saved().journal().len(), journal);
        assert_eq!(g.lightbox.as_ref().unwrap().filter, FILTER_SWATCHES[1]);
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
            source: None,
        };
        let every = [
            Op::Rotate(Rotate::Cw90),
            Op::RedEye(RedEye::new(1.0, &[[0.1, 0.2, 0.6, 0.5], [0.4, 0.4, 0.5, 0.5]]).unwrap()),
            Op::Retouch(two_patches()),
            Op::Levels(Levels::new(0.04, 0.8).unwrap()),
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
            Op::FilteredBw(FilteredBw::new([220, 50, 40], 0.7).unwrap()),
            Op::FocalBw(FocalBw::new(0.9, 0.25, 0.3, 0.4, 0.55).unwrap()),
            Op::GraduatedTint(GraduatedTint::new([123, 180, 216], 0.8, 0.5, 0.6, 0.4).unwrap()),
            Op::Sepia(0.4),
            Op::Tint(Tint::new([60, 110, 190], 0.5).unwrap()),
            Op::SoftFocus(SoftFocus::new(0.8, 0.25, 0.4, 0.4, 0.55).unwrap()),
            Op::Glow(Glow::new(0.7, 0.5).unwrap()),
            Op::FilmGrain(FilmGrain::new(0.6, 99).unwrap()),
        ];
        // Each op alone, then all of them together, over bands a few rows
        // tall: a blur run on bands would clip its taps at every seam.
        let stacks = every
            .iter()
            .map(|op| EditStack::from_ops([op.clone()]).unwrap())
            .chain([
                EditStack::from_ops(every.clone()).unwrap(),
                EditStack::new(),
            ]);
        for stack in stacks {
            let whole = fotella_edit::apply(&stack, w, h, &d.rgba, 0);
            assert_eq!(render_banded(&stack, &d, 0), whole, "{:?}", stack.ops());
            for threads in [2, 3, 7, 37] {
                assert_eq!(
                    render_bands(&stack, &d, 0, threads),
                    whole,
                    "{threads} threads, {:?}",
                    stack.ops()
                );
            }
        }
    }

    /// Two patches on the test photo, one healing across the middle.
    fn two_patches() -> RetouchStack {
        let patch = |t, s, r| Patch::new(t, s, r, 0.5, 1.0).unwrap();
        RetouchStack::new()
            .with_patch(patch([0.3, 0.4], [0.7, 0.6], 0.2))
            .unwrap()
            .with_patch(patch([0.6, 0.2], [0.2, 0.8], 0.15))
            .unwrap()
    }

    #[test]
    fn retouch_with_crop_and_straighten_renders_the_same_banded_or_whole() {
        let (w, h) = (53u32, 31u32);
        let rgba: Vec<u8> = (0..w * h * 4)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8)
            .collect();
        let d = Decoded {
            width: w,
            height: h,
            rgba,
            source: None,
        };
        let stack = EditStack::from_ops([
            Op::Rotate(Rotate::Cw90),
            Op::Crop(CropRect {
                x: 0.1,
                y: 0.05,
                w: 0.8,
                h: 0.9,
            }),
            Op::Straighten(4.0),
            Op::RedEye(RedEye::new(1.0, &[[0.1, 0.2, 0.6, 0.5]]).unwrap()),
            Op::Retouch(two_patches()),
            Op::Exposure(0.3),
            Op::Sharpen(1.0),
        ])
        .unwrap();
        let whole = fotella_edit::apply(&stack, w, h, &d.rgba, 5);
        let plain = EditStack::from_ops(
            stack
                .ops()
                .into_iter()
                .filter(|o| o.kind() != OpKind::Retouch),
        )
        .unwrap();
        assert_ne!(
            whole.2,
            fotella_edit::apply(&plain, w, h, &d.rgba, 5).2,
            "the patches must change something"
        );
        for threads in [1, 2, 5, 31] {
            assert_eq!(render_bands(&stack, &d, 5, threads), whole, "{threads}");
        }
    }

    #[test]
    fn focal_bw_bands_meet_without_a_seam() {
        let (w, h) = (32u32, 32u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 7) as u8, (y * 7) as u8, ((x ^ y) * 5) as u8, 255]);
            }
        }
        let d = Decoded {
            width: w,
            height: h,
            rgba,
            source: None,
        };
        // A feather as wide as the radius allows puts every 8-row boundary in it.
        let focal = Op::FocalBw(FocalBw::new(1.0, 0.25, 0.0, 0.5, 0.5).unwrap());
        let stacks = [
            EditStack::from_ops([focal.clone()]).unwrap(),
            EditStack::from_ops([Op::Sharpen(1.0), focal, Op::Sepia(0.5)]).unwrap(),
        ];
        for stack in &stacks {
            let whole = fotella_edit::apply(stack, w, h, &d.rgba, 0);
            assert_ne!(whole.2, d.rgba, "the op did something");
            for threads in [1, 2, 3, 4, 7, 32] {
                assert_eq!(
                    render_bands(stack, &d, 0, threads),
                    whole,
                    "{threads} threads"
                );
            }
        }
        // The focal op alone changes pixels on both sides of each 8-row seam.
        let whole = fotella_edit::apply(&stacks[0], w, h, &d.rgba, 0).2;
        let row_changed = |y: u32| {
            let r = (y * w * 4) as usize..((y + 1) * w * 4) as usize;
            whole[r.clone()] != d.rgba[r]
        };
        for seam in [8, 16, 24] {
            assert!(row_changed(seam - 1), "row {} changed", seam - 1);
            assert!(row_changed(seam), "row {seam} changed");
        }
    }

    #[test]
    fn a_focal_shape_slider_reshapes_focal_bw_and_keeps_its_amount() {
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();

        let _ = g.update(Message::Slide(OpKind::FocalBw, 0.8));
        let _ = g.update(Message::FocalShape(FocalField::Size, 0.5));
        let _ = g.update(Message::Commit);
        assert_eq!(
            saved().get(OpKind::FocalBw),
            Some(Op::FocalBw(FocalBw::new(0.8, 0.5, 0.5, 0.5, 0.5).unwrap()))
        );

        let _ = g.update(Message::Reset(OpKind::FocalBw));
        assert_eq!(saved().get(OpKind::FocalBw), None);
        // The shape outlives the reset, waiting for the amount slider.
        assert_eq!(g.lightbox.as_ref().unwrap().focal.size(), 0.5);
    }

    #[test]
    fn the_blur_shape_sliders_reshape_their_effects_and_keep_their_strength() {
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();

        let _ = g.update(Message::Slide(OpKind::SoftFocus, 0.6));
        let _ = g.update(Message::SoftShape(FocalField::CentreX, 0.25));
        let _ = g.update(Message::Commit);
        assert_eq!(
            saved().get(OpKind::SoftFocus),
            Some(Op::SoftFocus(
                SoftFocus::new(0.6, 0.3, 0.5, 0.25, 0.5).unwrap()
            ))
        );
        let _ = g.update(Message::Reset(OpKind::SoftFocus));
        assert_eq!(saved().get(OpKind::SoftFocus), None);
        assert_eq!(g.lightbox.as_ref().unwrap().soft.centre(), [0.25, 0.5]);

        let _ = g.update(Message::Slide(OpKind::Glow, 0.65));
        let _ = g.update(Message::GlowRadius(0.8));
        let _ = g.update(Message::Commit);
        assert_eq!(
            saved().get(OpKind::Glow),
            Some(Op::Glow(Glow::new(0.65, 0.8).unwrap()))
        );
        let _ = g.update(Message::Reset(OpKind::Glow));
        assert_eq!(saved().get(OpKind::Glow), None);
        // The radius outlives the reset, waiting for the intensity slider.
        assert_eq!(g.lightbox.as_ref().unwrap().glow.radius(), 0.8);
    }

    fn text_of_store(store: &Memory) -> Option<TextBox> {
        match store.0.lock().unwrap().get(OpKind::Text) {
            Some(Op::Text(t)) => Some(t),
            _ => None,
        }
    }

    #[test]
    fn typed_text_previews_then_commits_one_undoable_edit() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::TextTool(true));
        let _ = g.update(Message::TextInput("H".into()));
        let _ = g.update(Message::TextInput("Hi".into()));
        let lb = g.lightbox.as_ref().unwrap();
        assert!(matches!(&lb.drag, Some(Op::Text(t)) if t.text() == "Hi"));
        assert!(
            store.0.lock().unwrap().journal_is_empty(),
            "nothing saved yet"
        );
        let _ = g.update(Message::TextSubmit);
        assert_eq!(text_of_store(&store).unwrap().text(), "Hi");
        assert_eq!(store.0.lock().unwrap().journal().len(), 1);
        assert_eq!(store.0.lock().unwrap().ops().len(), 1);

        // Leaving the tool stores text still being typed.
        let _ = g.update(Message::TextInput("Hi there".into()));
        let _ = g.update(Message::TextTool(false));
        assert_eq!(text_of_store(&store).unwrap().text(), "Hi there");
        assert_eq!(store.0.lock().unwrap().journal().len(), 2);
        let _ = g.update(Message::Undo);
        assert_eq!(text_of_store(&store).unwrap().text(), "Hi");
    }

    fn retouch_of_store(store: &Memory) -> RetouchStack {
        match store.0.lock().unwrap().get(OpKind::Retouch) {
            Some(Op::Retouch(l)) => l,
            _ => RetouchStack::new(),
        }
    }

    #[test]
    fn two_clicks_with_the_retouch_tool_commit_one_patch_and_hover_commits_none() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = Some(Arc::new(Decoded {
            width: 40,
            height: 20,
            rgba: vec![128; 40 * 20 * 4],
            source: None,
        }));
        let _ = g.update(Message::RetouchTool(true));
        let _ = g.update(Message::Hover(0.25, 0.5));
        let _ = g.update(Message::RetouchPlace);
        let lb = g.lightbox.as_ref().unwrap();
        let t = lb.retouch_target.expect("the blemish is marked");
        assert!(
            (t[0] - 0.25).abs() < 0.01 && (t[1] - 0.5).abs() < 0.01,
            "{t:?}"
        );
        assert!(store.0.lock().unwrap().journal_is_empty());

        // Moving the pointer previews the heal and stores nothing.
        let _ = g.update(Message::Hover(0.75, 0.5));
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(lb.retouch_preview.as_ref().map(|l| l.len()), Some(1));
        assert!(lb.drag.is_none());
        assert!(store.0.lock().unwrap().journal_is_empty());

        // Escape drops the pending blemish and its preview, and stays open.
        let _ = g.on_key(&Key::Named(Named::Escape));
        let lb = g
            .lightbox
            .as_ref()
            .expect("Escape only cancelled the patch");
        assert!(lb.retouch_target.is_none() && lb.retouch_preview.is_none());

        let _ = g.update(Message::Hover(0.25, 0.5));
        let _ = g.update(Message::RetouchPlace);
        let _ = g.update(Message::Hover(0.75, 0.5));
        let _ = g.update(Message::RetouchPlace);
        let list = retouch_of_store(&store);
        assert_eq!(list.len(), 1);
        assert_eq!(store.0.lock().unwrap().journal().len(), 1);
        let lb = g.lightbox.as_ref().unwrap();
        assert!(lb.retouch_target.is_none() && lb.retouch_preview.is_none());

        // Remove is one more undo step; Remove all on an empty list is none.
        let _ = g.update(Message::RetouchRemove(0));
        assert!(retouch_of_store(&store).is_empty());
        assert_eq!(store.0.lock().unwrap().journal().len(), 2);

        // Toggling the tool off clears a pending blemish.
        let _ = g.update(Message::Hover(0.5, 0.5));
        let _ = g.update(Message::RetouchPlace);
        let _ = g.update(Message::RetouchTool(false));
        let lb = g.lightbox.as_ref().unwrap();
        assert!(lb.retouch_target.is_none() && !lb.retouch_tool);
        assert_eq!(store.0.lock().unwrap().journal().len(), 2);
    }

    #[test]
    fn clicking_the_photo_with_the_text_tool_moves_only_the_centre() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::TextTool(true));
        let _ = g.update(Message::TextInput("Hi".into()));
        let _ = g.update(Message::TextSubmit);
        let before = text_of_store(&store).unwrap();
        let _ = g.update(Message::Hover(0.25, 0.75));
        let _ = g.update(Message::TextPlace);
        let after = text_of_store(&store).unwrap();
        assert_eq!(after.position(), [0.25, 0.75]);
        assert_eq!(after, before.with_position(0.25, 0.75).unwrap());
        assert_eq!(store.0.lock().unwrap().journal().len(), 2);

        // With the tool closed a click does nothing.
        let _ = g.update(Message::TextTool(false));
        let _ = g.update(Message::Hover(0.9, 0.9));
        let _ = g.update(Message::TextPlace);
        assert_eq!(text_of_store(&store).unwrap(), after);
    }

    #[test]
    fn changing_the_text_fill_changes_only_the_fill() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::TextTool(true));
        let _ = g.update(Message::TextInput("Hi".into()));
        let _ = g.update(Message::TextSubmit);
        let before = text_of_store(&store).unwrap();
        let _ = g.update(Message::TextFill(TEXT_SWATCHES[2]));
        let after = text_of_store(&store).unwrap();
        assert_eq!(after.fill(), TEXT_SWATCHES[2]);
        assert_eq!(after, before.with_fill(TEXT_SWATCHES[2]).unwrap());
    }

    #[test]
    fn a_text_slider_previews_and_commits_on_release() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::TextTool(true));
        let _ = g.update(Message::TextInput("Hi".into()));
        let _ = g.update(Message::TextSubmit);
        let _ = g.update(Message::TextSlide(TextField::Size, 60.0));
        let _ = g.update(Message::TextSlide(TextField::Rotation, 90.0));
        assert_eq!(store.0.lock().unwrap().journal().len(), 1, "not saved yet");
        let _ = g.update(Message::Commit);
        let t = text_of_store(&store).unwrap();
        assert_eq!(t.size(), 60.0);
        assert!((t.rotation() - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert_eq!(store.0.lock().unwrap().journal().len(), 2);
    }

    #[test]
    fn resetting_the_text_removes_the_op() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::TextTool(true));
        let _ = g.update(Message::TextInput("Hi".into()));
        let _ = g.update(Message::TextSubmit);
        assert!(text_of_store(&store).is_some());
        let _ = g.update(Message::Reset(OpKind::Text));
        assert!(text_of_store(&store).is_none());
        let _ = g.update(Message::Undo);
        assert_eq!(text_of_store(&store).unwrap().text(), "Hi");
    }

    #[test]
    fn banded_render_with_a_text_op_equals_apply() {
        let (w, h) = (48u32, 40u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 5) as u8, (y * 6) as u8, ((x ^ y) * 4) as u8, 255]);
            }
        }
        let d = Decoded {
            width: w,
            height: h,
            rgba,
            source: None,
        };
        let text = TextBox::new("Hi", TextBox::DEFAULT_FAMILY)
            .unwrap()
            .with_size(30.0)
            .unwrap()
            .with_rotation(0.4)
            .unwrap();
        let stack = EditStack::from_ops([
            Op::Sharpen(0.5),
            Op::Sepia(0.5),
            Op::FilmGrain(FilmGrain::new(0.3, 7).unwrap()),
            Op::Text(text),
        ])
        .unwrap();
        let whole = fotella_edit::apply(&stack, w, h, &d.rgba, 3);
        for threads in [1, 2, 3, 7] {
            assert_eq!(
                render_bands(&stack, &d, 3, threads),
                whole,
                "{threads} threads"
            );
        }
    }

    #[test]
    fn graduated_tint_bands_meet_without_a_seam() {
        let (w, h) = (32u32, 32u32);
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 7) as u8, (y * 7) as u8, ((x ^ y) * 5) as u8, 255]);
            }
        }
        let d = Decoded {
            width: w,
            height: h,
            rgba,
            source: None,
        };
        // A feather of 1.0 spreads the transition over the whole height, so
        // every 8-row boundary is inside it.
        let grad =
            Op::GraduatedTint(GraduatedTint::new([123, 180, 216], 1.0, 0.5, 1.0, 0.5).unwrap());
        let stacks = [
            EditStack::from_ops([grad.clone()]).unwrap(),
            EditStack::from_ops([Op::Sharpen(1.0), grad, Op::Sepia(0.5)]).unwrap(),
        ];
        for stack in &stacks {
            let whole = fotella_edit::apply(stack, w, h, &d.rgba, 0);
            assert_ne!(whole.2, d.rgba, "the op did something");
            for threads in [1, 2, 3, 4, 7, 32] {
                assert_eq!(
                    render_bands(stack, &d, 0, threads),
                    whole,
                    "{threads} threads"
                );
            }
        }
        // The op alone changes pixels on both sides of the seams in its
        // transition; rows below it are untouched by design.
        let whole = fotella_edit::apply(&stacks[0], w, h, &d.rgba, 0).2;
        let row_changed = |y: u32| {
            let r = (y * w * 4) as usize..((y + 1) * w * 4) as usize;
            whole[r.clone()] != d.rgba[r]
        };
        for seam in [8, 16, 24] {
            assert!(row_changed(seam - 1), "row {} changed", seam - 1);
            assert!(row_changed(seam), "row {seam} changed");
        }
    }

    #[test]
    fn a_graduated_shape_slider_reshapes_the_tint_and_keeps_its_amount() {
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();

        let _ = g.update(Message::Slide(OpKind::GraduatedTint, 0.8));
        let _ = g.update(Message::GradShape(GradField::Shade, 0.9));
        let _ = g.update(Message::Commit);
        assert_eq!(
            saved().get(OpKind::GraduatedTint),
            Some(Op::GraduatedTint(
                GraduatedTint::new([123, 180, 216], 0.8, 0.9, 0.6, 0.5).unwrap()
            ))
        );

        let _ = g.update(Message::Reset(OpKind::GraduatedTint));
        assert_eq!(saved().get(OpKind::GraduatedTint), None);
        // The shape outlives the reset, waiting for the amount slider.
        assert_eq!(g.lightbox.as_ref().unwrap().grad.shade(), 0.9);
    }

    #[test]
    fn a_graduated_colour_is_its_own_and_recolours_only_its_op() {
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
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();

        let _ = g.update(Message::Slide(OpKind::GraduatedTint, 0.6));
        let _ = g.update(Message::GradShape(GradField::Split, 0.3));
        let _ = g.update(Message::Commit);
        let _ = g.update(Message::Slide(OpKind::Tint, 0.5));
        let _ = g.update(Message::Commit);
        let _ = g.update(Message::Slide(OpKind::FilteredBw, 0.4));
        let _ = g.update(Message::Commit);

        // Picking a graduated colour keeps the amount and shape, and moves
        // no other op's colour.
        let _ = g.update(Message::GradColour(TINT_SWATCHES[2]));
        assert_eq!(
            saved().get(OpKind::GraduatedTint),
            Some(Op::GraduatedTint(
                GraduatedTint::new(TINT_SWATCHES[2], 0.6, 0.5, 0.6, 0.3).unwrap()
            ))
        );
        let tint = saved().get(OpKind::Tint);
        let filtered = saved().get(OpKind::FilteredBw);
        assert_eq!(
            tint,
            Some(Op::Tint(Tint::new(TINT_SWATCHES[0], 0.5).unwrap()))
        );
        assert_eq!(
            filtered,
            Some(Op::FilteredBw(
                FilteredBw::new(FILTER_SWATCHES[0], 0.4).unwrap()
            ))
        );

        // And the other way round.
        let _ = g.update(Message::TintColour(TINT_SWATCHES[4]));
        let _ = g.update(Message::FilterColour(FILTER_SWATCHES[3]));
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(lb.grad_colour, TINT_SWATCHES[2]);
        assert!(matches!(
            saved().get(OpKind::GraduatedTint),
            Some(Op::GraduatedTint(gt)) if gt.color() == TINT_SWATCHES[2]
        ));

        // With none in force a swatch only waits for the slider.
        let _ = g.update(Message::Reset(OpKind::GraduatedTint));
        let journal = saved().journal().len();
        let _ = g.update(Message::GradColour(TINT_SWATCHES[5]));
        assert_eq!(saved().get(OpKind::GraduatedTint), None);
        assert_eq!(saved().journal().len(), journal);
        assert_eq!(g.lightbox.as_ref().unwrap().grad_colour, TINT_SWATCHES[5]);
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
            source: None,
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
            source: None,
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
    fn the_neutral_sample_ignores_red_eye_but_carries_levels() {
        let base = Decoded {
            width: 4,
            height: 4,
            rgba: [200u8, 30, 30, 255].repeat(16),
            source: None,
        };
        let mut stack = EditStack::new();
        stack
            .set(Op::RedEye(
                RedEye::new(1.0, &[[0.0, 0.0, 1.0, 1.0]]).unwrap(),
            ))
            .unwrap();
        assert_eq!(sample_under(&stack, &base, 0.5, 0.5, 0), [200, 30, 30]);
        stack
            .set(Op::Levels(Levels::new(0.0, 0.5).unwrap()))
            .unwrap();
        let s = sample_under(&stack, &base, 0.5, 0.5, 0);
        assert!(s[0] > 200, "levels brighten the sample: {s:?}");
    }

    #[test]
    fn the_red_eye_tool_and_auto_tiles_are_live_only_with_a_loaded_photo() {
        // Without a lightbox there is nothing to arm; the messages are inert.
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.update(Message::RedEyeTool(true));
        let _ = g.update(Message::AutoContrast);
        let _ = g.update(Message::AutoColor);
        let _ = g.update(Message::RedEyePress);
        let _ = g.update(Message::RedEyeRelease);
        assert!(g.lightbox.is_none());
    }

    fn crop_of(g: &Gallery) -> Option<CropRect> {
        g.lightbox.as_ref().unwrap().crop
    }

    fn drag_on_stage(g: &mut Gallery, from: (f32, f32), to: (f32, f32)) {
        let _ = g.update(Message::Hover(from.0, from.1));
        let _ = g.update(Message::CropPress);
        let _ = g.update(Message::Hover(to.0, to.1));
        let _ = g.update(Message::CropRelease);
    }

    #[test]
    fn crop_mode_opens_on_the_whole_photo_or_the_stored_rectangle() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        assert_eq!(crop_of(&g), None);
        let _ = g.update(Message::CropTool(true));
        assert_eq!(crop_of(&g), Some(CropRect::FULL));
        let _ = g.update(Message::CropTool(false));
        assert_eq!(crop_of(&g), None);

        let stored = CropRect {
            x: 0.1,
            y: 0.2,
            w: 0.5,
            h: 0.4,
        };
        let _ = g.close();
        store.0.lock().unwrap().set(Op::Crop(stored)).unwrap();
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        assert_eq!(crop_of(&g), Some(stored));
    }

    #[test]
    fn leaving_the_stage_mid_grab_stops_the_rectangle_following_the_pointer() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        let _ = g.update(Message::Hover(1.0, 1.0));
        let _ = g.update(Message::CropPress);
        let _ = g.update(Message::Hover(0.5, 0.5));
        let moved = crop_of(&g);
        assert_ne!(moved, Some(CropRect::FULL));
        // The button is released off the stage: only the exit arrives.
        let _ = g.update(Message::CropRelease);
        assert!(g.lightbox.as_ref().unwrap().crop_grab.is_none());
        let _ = g.update(Message::Hover(0.2, 0.2));
        assert_eq!(crop_of(&g), moved);
    }

    #[test]
    fn undo_and_redo_resync_the_open_crop_tool_to_the_stack() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        drag_on_stage(&mut g, (1.0, 1.0), (0.5, 0.5));
        let _ = g.update(Message::CropApply);
        let want = CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        };
        let _ = g.update(Message::CropTool(true));
        assert_eq!(crop_of(&g), Some(want));
        let _ = g.update(Message::Hover(1.0, 1.0));
        let _ = g.update(Message::CropPress);
        let _ = g.update(Message::Undo);
        assert_eq!(crop_of(&g), Some(CropRect::FULL));
        assert!(g.lightbox.as_ref().unwrap().crop_grab.is_none());
        let _ = g.update(Message::Redo);
        assert_eq!(crop_of(&g), Some(want));
    }

    #[test]
    fn crop_drags_clamp_to_the_photo_and_keep_a_minimum_size() {
        let from_full = CropGrab::press(CropRect::FULL, (1.0, 1.0));
        assert!(matches!(from_full, CropGrab::Corner { .. }));
        // Far past every edge: the box stays on the photo.
        for p in [(-3.0, -3.0), (9.0, 9.0), (-3.0, 9.0), (f32::NAN, 0.5)] {
            let r = from_full.rect(p);
            assert!(r.validate().is_ok(), "{p:?} gave {r:?}");
        }
        assert_eq!(from_full.rect((-3.0, -3.0)).x, 0.0);
        // Dragging a corner onto the opposite one keeps the minimum.
        let r = from_full.rect((0.0, 0.0));
        assert!(r.w >= MIN_CROP && r.h >= MIN_CROP, "{r:?}");
        // The minimum holds against the photo's far edge too.
        let at_edge = CropGrab::Fresh { sx: 1.0, sy: 1.0 };
        let r = at_edge.rect((1.0, 1.0));
        assert!(
            r.validate().is_ok() && r.w >= MIN_CROP && r.h >= MIN_CROP,
            "{r:?}"
        );
        let r = (CropGrab::Fresh { sx: 0.0, sy: 0.0 }).rect((0.001, 0.001));
        assert!(
            r.validate().is_ok() && r.w >= MIN_CROP && r.h >= MIN_CROP,
            "{r:?}"
        );
        // A box dragged far off the photo stops at its edges, size intact.
        let body = CropGrab::Body {
            dx: 0.1,
            dy: 0.1,
            w: 0.3,
            h: 0.3,
        };
        let r = body.rect((5.0, 5.0));
        assert_eq!((r.x + r.w, r.y + r.h), (1.0, 1.0));
        let r = body.rect((-5.0, -5.0));
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 0.0, 0.3, 0.3));
    }

    #[test]
    fn a_corner_drag_resizes_and_a_body_drag_moves_and_outside_starts_afresh() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        // Pull the bottom-right corner in to the middle.
        drag_on_stage(&mut g, (1.0, 1.0), (0.5, 0.5));
        assert_eq!(
            crop_of(&g),
            Some(CropRect {
                x: 0.0,
                y: 0.0,
                w: 0.5,
                h: 0.5
            })
        );
        // Press inside, away from every corner, and move by (0.25, 0.25).
        drag_on_stage(&mut g, (0.25, 0.25), (0.5, 0.5));
        assert_eq!(
            crop_of(&g),
            Some(CropRect {
                x: 0.25,
                y: 0.25,
                w: 0.5,
                h: 0.5
            })
        );
        // Press outside the box and drag out a new one.
        drag_on_stage(&mut g, (0.9, 0.9), (0.8, 0.7));
        let r = crop_of(&g).unwrap();
        assert!(
            (r.x - 0.8).abs() < 1e-6 && (r.y - 0.7).abs() < 1e-6,
            "{r:?}"
        );
        assert!(
            (r.w - 0.1).abs() < 1e-3 && (r.h - 0.2).abs() < 1e-3,
            "{r:?}"
        );
        // Moves without a press change nothing.
        let before = crop_of(&g);
        let _ = g.update(Message::Hover(0.1, 0.1));
        assert_eq!(crop_of(&g), before);
        // Nothing of this touched the stack.
        let lb = g.lightbox.as_ref().unwrap();
        assert!(lb.stack.as_ref().unwrap().journal_is_empty());
    }

    #[test]
    fn crop_apply_is_one_edit_cancel_is_none_and_reset_removes_the_crop() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();

        // Cancel leaves the stack and journal as they were.
        let _ = g.update(Message::CropTool(true));
        drag_on_stage(&mut g, (1.0, 1.0), (0.5, 0.5));
        let _ = g.update(Message::CropTool(false));
        assert_eq!(crop_of(&g), None);
        assert!(saved().is_empty() && saved().journal_is_empty());
        assert!(g
            .lightbox
            .as_ref()
            .unwrap()
            .stack
            .as_ref()
            .unwrap()
            .journal_is_empty());

        // Apply is exactly one Crop op and one journal entry.
        let _ = g.update(Message::CropTool(true));
        drag_on_stage(&mut g, (1.0, 1.0), (0.5, 0.5));
        let _ = g.update(Message::CropApply);
        let want = CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        };
        assert_eq!(saved().ops(), [Op::Crop(want)]);
        assert_eq!(saved().journal().len(), 1);
        assert_eq!(crop_of(&g), None, "applying closes the tool");

        // Reopened it shows the stored rectangle; Reset then Apply removes it.
        let _ = g.update(Message::CropTool(true));
        assert_eq!(crop_of(&g), Some(want));
        let _ = g.update(Message::CropReset);
        assert_eq!(crop_of(&g), Some(CropRect::FULL));
        let _ = g.update(Message::CropApply);
        assert!(saved().ops().is_empty());
        assert_eq!(saved().journal().len(), 2);

        // Undo restores the prior state, then the one before it.
        let _ = g.update(Message::Undo);
        assert_eq!(saved().ops(), [Op::Crop(want)]);
        let _ = g.update(Message::Undo);
        assert!(saved().ops().is_empty());
        let _ = g.update(Message::Redo);
        assert_eq!(saved().ops(), [Op::Crop(want)]);

        // Applying the whole photo with no crop stored is not an edit.
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        let _ = g.update(Message::CropApply);
        assert!(g
            .lightbox
            .as_ref()
            .unwrap()
            .stack
            .as_ref()
            .unwrap()
            .journal_is_empty());
    }

    #[test]
    fn straighten_previews_without_a_journal_entry_and_commits_one_on_release() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let saved = || store.0.lock().unwrap().clone();
        let _ = g.update(Message::StraightenPanel(true));
        assert!(g.lightbox.as_ref().unwrap().straighten);

        let _ = g.update(Message::Slide(OpKind::Straighten, 3.04));
        let _ = g.update(Message::Slide(OpKind::Straighten, 3.26));
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(lb.drag, Some(Op::Straighten(3.3)), "rounded to a tenth");
        assert!(lb.stack.as_ref().unwrap().journal_is_empty());
        assert!(saved().journal_is_empty());
        let _ = g.update(Message::Commit);
        assert_eq!(saved().ops(), [Op::Straighten(3.3)]);
        assert_eq!(saved().journal().len(), 1);

        // Out of range values are not offered by the slider; the ends hold.
        let _ = g.update(Message::Slide(OpKind::Straighten, 45.0));
        assert_eq!(
            g.lightbox.as_ref().unwrap().drag,
            Some(Op::Straighten(45.0))
        );
        let _ = g.update(Message::Slide(OpKind::Straighten, 90.0));
        assert_eq!(g.lightbox.as_ref().unwrap().drag, None, "past the bound");
        let _ = g.update(Message::Slide(OpKind::Straighten, -45.0));
        let _ = g.update(Message::Commit);
        assert_eq!(saved().ops(), [Op::Straighten(-45.0)]);

        // Zero removes the op rather than storing it.
        let _ = g.update(Message::Slide(OpKind::Straighten, 0.04));
        let _ = g.update(Message::Commit);
        assert!(saved().get(OpKind::Straighten).is_none());
        assert_eq!(saved().journal().len(), 3);
        // Zero with nothing stored is not an edit.
        let _ = g.update(Message::Slide(OpKind::Straighten, 0.0));
        let _ = g.update(Message::Commit);
        assert_eq!(saved().journal().len(), 3);

        // Reset is one commit back to zero; undo brings the angle back.
        let _ = g.update(Message::Slide(OpKind::Straighten, 7.5));
        let _ = g.update(Message::Commit);
        let _ = g.update(Message::Reset(OpKind::Straighten));
        assert!(saved().get(OpKind::Straighten).is_none());
        let _ = g.update(Message::Undo);
        assert_eq!(saved().ops(), [Op::Straighten(7.5)]);
    }

    #[test]
    fn the_straighten_panel_reads_the_stored_angle_on_open() {
        let store = Arc::new(Memory(Default::default()));
        store.0.lock().unwrap().set(Op::Straighten(-2.5)).unwrap();
        let mut g = one_photo(store);
        let _ = g.open(0);
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(value_of(lb, OpKind::Straighten), -2.5);
        // A fresh photo reads zero.
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        assert_eq!(
            value_of(g.lightbox.as_ref().unwrap(), OpKind::Straighten),
            0.0
        );
    }

    #[test]
    fn crop_and_straighten_survive_a_save_and_reload() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        drag_on_stage(&mut g, (1.0, 1.0), (0.7, 0.6));
        let _ = g.update(Message::CropApply);
        let _ = g.update(Message::Slide(OpKind::Straighten, -4.2));
        let _ = g.update(Message::Commit);
        let saved = store.0.lock().unwrap().clone();
        assert_eq!(saved.ops().len(), 2);
        // The sidecar text of each op reads back to the same op.
        for op in saved.ops() {
            let text = op.serialize_value();
            assert_eq!(Op::parse(op.kind(), &text).unwrap(), op, "{text}");
        }
        // Reopened through the store, both are on the stack and the tool.
        let _ = g.close();
        let _ = g.open(0);
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(lb.stack.as_ref().unwrap().ops(), saved.ops());
        assert_eq!(value_of(lb, OpKind::Straighten), -4.2);
        let _ = g.update(Message::CropTool(true));
        let Some(Op::Crop(want)) = saved.get(OpKind::Crop) else {
            panic!("no crop saved")
        };
        assert_eq!(crop_of(&g), Some(want));
    }

    #[test]
    fn leaving_a_photo_or_the_tab_exits_crop_and_straighten() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let _ = g.update(Message::CropTool(true));
        let _ = g.update(Message::Tab(EditTab::Tuning));
        assert_eq!(crop_of(&g), None, "another tab cancels the crop");
        let _ = g.update(Message::CropTool(true));
        let _ = g.update(Message::StraightenPanel(true));
        assert_eq!(crop_of(&g), None, "the two tools do not overlap");
        let _ = g.update(Message::CropTool(true));
        assert!(!g.lightbox.as_ref().unwrap().straighten);
        let _ = g.update(Message::StraightenPanel(true));
        let _ = g.close();
        let _ = g.open(0);
        let lb = g.lightbox.as_ref().unwrap();
        assert!(lb.crop.is_none() && !lb.straighten && lb.crop_grab.is_none());
        // With the tool closed, its messages are inert.
        let _ = g.update(Message::CropApply);
        let _ = g.update(Message::CropReset);
        assert!(g.lightbox.as_ref().unwrap().crop.is_none());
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

    #[test]
    fn the_metrics_line_follows_every_resize_and_clamps_a_dragged_rail() {
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries: Vec::new(),
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(Memory(Default::default())),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        let mut lines = Vec::new();
        for size in [Size::new(1280.0, 800.0), Size::new(2560.0, 1440.0)] {
            let _ = g.update(Message::Resized(size));
            let m = Metrics::new(size, g.metrics.scale_factor);
            assert_eq!(g.metrics, m);
            let want = format!(
                "menu={} toolbar={} rail={} header={} strip={} tray={} gutter={} icon={}",
                m.menu_h, m.toolbar_h, m.rail_w, m.header_h, m.strip_h, m.tray_h, m.gutter, m.icon
            );
            assert_eq!(g.metrics_line(), want);
            lines.push(want);
        }
        assert_ne!(lines[0], lines[1]);

        // A rail dragged wide on a big window cannot outgrow a small one.
        g.panel_w = Some(g.metrics.rail_max);
        let _ = g.update(Message::Resized(Size::new(1280.0, 800.0)));
        assert_eq!(g.rail_width(), g.metrics.rail_max);
        assert!(g.rail_width() <= 384.0 + f32::EPSILON);
    }

    /// A gallery over one photo `a.png`, edits held in `store`.
    fn one_photo(store: Arc<dyn EditStore>) -> Gallery {
        Gallery::new(Config {
            title: String::new(),
            entries: vec![Entry {
                path: "a.png".into(),
                caption: "a.png".into(),
            }],
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: store,
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        })
        .0
    }

    /// A store whose saves fail while `failing` is set, so one test can fail a
    /// save and then let the same candidate succeed on Retry. It keeps the last
    /// saved version 1 stack, or the last saved version 2 record when `v2` is
    /// set (then `load` refuses, as the sidecar reader does for version 2).
    struct Flaky {
        failing: std::sync::atomic::AtomicBool,
        v2: bool,
        saved: std::sync::Mutex<EditStack>,
        saved_record: std::sync::Mutex<fotella_edit::FloatStack>,
        saved_v3: std::sync::Mutex<Option<fotella_edit::FinalCropStack>>,
    }
    impl Flaky {
        fn new(v2: bool) -> Arc<Flaky> {
            Arc::new(Flaky {
                failing: false.into(),
                v2,
                saved: Default::default(),
                saved_record: Default::default(),
                saved_v3: Default::default(),
            })
        }
        fn fail(&self, on: bool) {
            self.failing.store(on, std::sync::atomic::Ordering::SeqCst);
        }
        fn attempt(&self) -> Result<(), String> {
            if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
                Err("disk full".into())
            } else {
                Ok(())
            }
        }
        fn exposure(&self) -> Option<Op> {
            if self.v2 {
                self.saved_record.lock().unwrap().get(OpKind::Exposure)
            } else {
                self.saved.lock().unwrap().get(OpKind::Exposure)
            }
        }
    }
    impl EditStore for Flaky {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            if self.v2 {
                Err("render version 2: no version 1 stack to edit".into())
            } else {
                Ok(self.saved.lock().unwrap().clone())
            }
        }
        fn load_record(&self, p: &std::path::Path) -> Result<fotella_edit::StackRecord, String> {
            if let Some(f) = self.saved_v3.lock().unwrap().clone() {
                return Ok(fotella_edit::StackRecord::V3(f));
            }
            if self.v2 {
                Ok(fotella_edit::StackRecord::V2(
                    self.saved_record.lock().unwrap().clone(),
                ))
            } else {
                self.load(p).map(fotella_edit::StackRecord::V1)
            }
        }
        fn save(&self, _: &std::path::Path, s: &EditStack) -> Result<(), String> {
            self.attempt()?;
            *self.saved.lock().unwrap() = s.clone();
            Ok(())
        }
        fn save_record(
            &self,
            _: &std::path::Path,
            r: &fotella_edit::StackRecord,
        ) -> Result<(), String> {
            self.attempt()?;
            match r {
                fotella_edit::StackRecord::V2(f) => *self.saved_record.lock().unwrap() = f.clone(),
                fotella_edit::StackRecord::V1(_) => return Err("a version 1 record".into()),
                fotella_edit::StackRecord::V3(f) => {
                    *self.saved_v3.lock().unwrap() = Some(f.clone())
                }
            }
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

    /// Three photos over `store`.
    fn three_photos(store: Arc<dyn EditStore>) -> Config {
        Config {
            title: String::new(),
            entries: ["a.png", "b.png", "c.png"]
                .map(|n| Entry {
                    path: n.into(),
                    caption: n.into(),
                })
                .to_vec(),
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: store,
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        }
    }

    /// The settings file's `watched_folders` is a copy of the library's roots
    /// file, refreshed after each change: a stale list is replaced, a removal
    /// is followed, a new profile stays without a file, and a damaged file is
    /// never overwritten.
    #[test]
    fn the_settings_copy_of_the_watched_folders_follows_the_roots() {
        use fotella_core::Settings;
        let dir = std::env::temp_dir().join(format!("gf-watched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let stale = Settings {
            watched_folders: vec![PathBuf::from("/stale")],
            ..Settings::default()
        };
        stale.save(&path).unwrap();

        let root = |id: &str, p: &str| LibraryRootView {
            id: id.into(),
            path: p.into(),
            status: LibraryRootStatus::Available,
            folders: Vec::new(),
            unreadable: Vec::new(),
            nested_roots: Vec::new(),
        };
        let library = Arc::new(FakeLibrary::default());
        library.0.lock().unwrap().roots = vec![root("fr-0", "/a"), root("fr-1", "/b")];
        library.0.lock().unwrap().revision = 1;
        let mut config = three_photos(Arc::new(Memory(Default::default())));
        config.library = Some(library.clone() as Arc<dyn LibrarySurface>);
        config.prefs_path = Some(path.clone());
        let mut g = Gallery::new(config).0;
        let _ = g.library_tick();
        let on_disk = || Settings::try_load(&path).unwrap().watched_folders;
        assert_eq!(on_disk(), vec![PathBuf::from("/a"), PathBuf::from("/b")]);

        // A removal in the panel changes the roots; the copy follows.
        {
            let mut snap = library.0.lock().unwrap();
            snap.roots.remove(0);
            snap.revision = 2;
        }
        let _ = g.library_tick();
        assert_eq!(on_disk(), vec![PathBuf::from("/b")]);
        // The panel draws the list it holds.
        let _ = g.update(Message::Panel(true));
        let _ = g.view();

        // The last folder removed leaves an empty list, once roots were seen.
        {
            let mut snap = library.0.lock().unwrap();
            snap.roots.clear();
            snap.revision = 3;
        }
        let _ = g.library_tick();
        assert!(on_disk().is_empty());

        // A damaged settings file is left as it is.
        std::fs::write(&path, b"{ not json").unwrap();
        {
            let mut snap = library.0.lock().unwrap();
            snap.roots = vec![root("fr-2", "/c")];
            snap.revision = 4;
        }
        let _ = g.library_tick();
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A library whose next snapshot a test sets by hand.
    #[derive(Default)]
    struct FakeLibrary(std::sync::Mutex<LibrarySnapshot>);

    /// How many times a test library was asked to rescan.
    static FAKE_RESCANS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl LibrarySurface for FakeLibrary {
        fn snapshot(&self) -> LibrarySnapshot {
            self.0.lock().unwrap().clone()
        }
        fn start_scan(&self) -> Result<(), String> {
            Ok(())
        }
        fn rescan(&self) -> Result<(), String> {
            FAKE_RESCANS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn reread(&self) {}
        fn pick_add_folder(&self) -> Result<(), String> {
            Ok(())
        }
        fn pick_add_file(&self) -> Result<(), String> {
            Ok(())
        }
        fn remove_root(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn pick_root(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn refresh_sources(&self) -> Result<(), String> {
            Ok(())
        }
        fn import_folder(&self, _: &std::path::Path, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn erase_shoot(&self, shoot: &str) -> Result<(), String> {
            Err(format!("Erase refused: {shoot}"))
        }
    }

    impl FakeLibrary {
        fn set(&self, revision: u64, names: &[&str], busy: bool) {
            let entries: Vec<Entry> = names
                .iter()
                .map(|n| Entry {
                    path: (*n).into(),
                    caption: (*n).into(),
                })
                .collect();
            *self.0.lock().unwrap() = LibrarySnapshot {
                revision,
                entries: Arc::new(entries),
                busy,
                ..LibrarySnapshot::default()
            };
        }
    }

    fn library_gallery(library: &Arc<FakeLibrary>) -> Gallery {
        let store: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
        let mut config = three_photos(store);
        config.library = Some(library.clone() as Arc<dyn LibrarySurface>);
        Gallery::new(config).0
    }

    fn shown_paths(g: &Gallery) -> Vec<PathBuf> {
        g.config.entries.iter().map(|e| e.path.clone()).collect()
    }

    #[test]
    fn a_new_projection_keeps_what_the_user_chose_by_path() {
        let library = Arc::new(FakeLibrary::default());
        let mut g = library_gallery(&library);
        g.selected = Some(2);
        g.anchor = Some(1);
        g.selection = vec![1, 2];
        g.held = vec![2];
        g.turns[2] = 3;
        g.turns_known[2] = true;
        // A folder found earlier in the walk lands in front of them.
        library.set(5, &["0.png", "a.png", "b.png", "c.png"], false);
        let _ = g.library_tick();
        assert_eq!(g.config.entries.len(), 4);
        assert_eq!(g.selected, Some(3));
        assert_eq!(g.anchor, Some(2));
        assert_eq!(g.selection, vec![2, 3]);
        assert_eq!(g.held, vec![3]);
        assert_eq!(g.turns[3], 3);
        assert!(g.turns_known[3] && !g.turns_known[0]);
        assert_eq!((g.slots.len(), g.strip.len(), g.meta.len()), (4, 4, 4));

        // A selected photo that left the library is dropped, not remapped.
        library.set(6, &["0.png", "a.png"], false);
        let _ = g.library_tick();
        assert_eq!(g.selected, None);
        assert!(g.selection.is_empty());
        assert_eq!(g.anchor, None);
        assert!(g.held.is_empty());
    }

    #[test]
    fn a_new_projection_waits_for_the_photo_open_on_screen() {
        let library = Arc::new(FakeLibrary::default());
        let mut g = library_gallery(&library);
        let _ = g.open(1);
        assert_eq!(g.lightbox.as_ref().map(|lb| lb.index), Some(1));
        library.set(5, &["0.png", "a.png", "b.png", "c.png"], false);
        let _ = g.library_tick();
        assert_eq!(
            g.lightbox.as_ref().map(|lb| lb.index),
            Some(1),
            "still open"
        );
        assert_eq!(g.config.entries.len(), 3, "not adopted under it");
        assert!(g.library_polling(), "and it is still owed");
        let _ = g.close();
        let _ = g.library_tick();
        assert_eq!(g.config.entries.len(), 4);
        assert!(!g.library_polling());
    }

    #[test]
    fn the_window_polls_only_while_the_library_is_busy() {
        let library = Arc::new(FakeLibrary::default());
        library.set(1, &["a.png", "b.png", "c.png"], true);
        let mut g = library_gallery(&library);
        let _ = g.library_tick();
        assert!(g.library_polling());
        library.set(2, &["a.png", "b.png", "c.png"], false);
        let _ = g.library_tick();
        assert!(!g.library_polling(), "an idle window asks for no frames");
    }

    #[test]
    fn an_idle_watched_library_ticks_on_a_timer_and_a_busy_one_on_frames() {
        let library = Arc::new(FakeLibrary::default());
        let mut g = library_gallery(&library);
        library.set(5, &["a.png", "b.png", "c.png"], false);
        let _ = g.library_tick();
        let _ = g.library_tick();
        assert!(!g.library_polling());
        assert!(!g.library_watch_ticking(), "nothing is watched");

        library.0.lock().unwrap().watching = true;
        library.0.lock().unwrap().revision = 6;
        let _ = g.library_tick();
        assert!(!g.library_polling(), "idle, so no frames");
        assert!(
            g.library_watch_ticking(),
            "an idle watched library ticks on the timer"
        );

        // Busy: the frame tick polls, and the timer is not also asked for.
        library.0.lock().unwrap().busy = true;
        library.0.lock().unwrap().revision = 7;
        let _ = g.library_tick();
        assert!(g.library_polling());
        assert!(!g.library_watch_ticking());
    }

    #[test]
    fn a_running_scan_is_adopted_at_most_once_a_second_and_its_end_at_once() {
        let library = Arc::new(FakeLibrary::default());
        let mut g = library_gallery(&library);
        library.set(5, &["0.png", "a.png", "b.png", "c.png"], true);
        let _ = g.library_tick();
        assert_eq!(g.config.entries.len(), 3, "too soon, and still scanning");
        library.set(6, &["0.png", "1.png", "a.png", "b.png", "c.png"], false);
        let _ = g.library_tick();
        assert_eq!(g.config.entries.len(), 5, "the last of it lands at once");
    }

    #[test]
    fn a_scripted_run_waits_for_the_first_scan() {
        let library = Arc::new(FakeLibrary::default());
        library.set(1, &[], true);
        let store: Arc<dyn EditStore> = Arc::new(Memory(Default::default()));
        let mut config = three_photos(store);
        config.entries = Vec::new();
        config.library = Some(library.clone() as Arc<dyn LibrarySurface>);
        config.edit_script = vec![EditStep::Open(1)];
        let mut g = Gallery::new(config).0;
        assert!(g.script.is_none() && g.held_run.is_some(), "held");
        let _ = g.library_tick();
        assert!(g.held_run.is_some(), "the scan is still running");
        library.set(2, &["a.png", "b.png", "c.png"], false);
        let _ = g.library_tick();
        assert!(g.held_run.is_none());
        assert_eq!(shown_paths(&g).len(), 3);
        assert_eq!(g.lightbox.as_ref().map(|lb| lb.index), Some(1), "step ran");
    }

    #[test]
    fn a_library_refusal_reaches_the_status_line() {
        let library = Arc::new(FakeLibrary::default());
        let mut g = library_gallery(&library);
        let _ = g.update(Message::LibraryErase("ab".into()));
        assert_eq!(g.status, "Erase refused: ab");
    }

    #[test]
    fn both_library_panels_build_for_every_root_state() {
        let library = Arc::new(FakeLibrary::default());
        let statuses = [
            LibraryRootStatus::Available,
            LibraryRootStatus::Absent,
            LibraryRootStatus::MarkerMissing,
            LibraryRootStatus::Unreadable,
            LibraryRootStatus::Relocated {
                from: "/old".into(),
            },
            LibraryRootStatus::Corrupt,
            LibraryRootStatus::VersionTooNew,
            LibraryRootStatus::Cloned,
        ];
        *library.0.lock().unwrap() = LibrarySnapshot {
            revision: 2,
            roots: statuses
                .into_iter()
                .map(|status| LibraryRootView {
                    id: "fr-0".into(),
                    path: "/lib".into(),
                    status,
                    folders: vec!["/lib/2026".into()],
                    unreadable: vec!["/lib/locked".into()],
                    nested_roots: vec!["/lib/other".into()],
                })
                .collect(),
            sources: vec![ImportSourceView {
                label: "CARD".into(),
                folders: vec!["/card/DCIM/100CANON".into()],
                capability: "mounted-volume DCIM import supported".into(),
                supported: true,
            }],
            imports: vec![ImportProgressView {
                shoot: "ab".into(),
                completed: 1,
                total: 2,
                states: vec![("cataloged".into(), 1), ("failed".into(), 1)],
                erase_offered: true,
                erase_refusal: Some("Erase not offered".into()),
                notices: vec!["entry 1 was left on the source".into()],
            }],
            ..LibrarySnapshot::default()
        };
        let mut g = library_gallery(&library);
        let _ = g.library_tick();
        g.folder_manager = true;
        g.guided_import = true;
        let _ = g.view();
    }

    #[test]
    fn the_folder_tree_has_every_parent_in_order() {
        let root = std::path::Path::new("/lib");
        let rows = folder_tree(
            root,
            &[
                PathBuf::from("/lib/2026/june"),
                PathBuf::from("/lib/2026/may/day"),
            ],
        );
        let rows: Vec<(usize, &str)> = rows.iter().map(|(d, n)| (*d, n.as_str())).collect();
        assert_eq!(rows, [(1, "2026"), (2, "june"), (2, "may"), (3, "day")]);
    }

    /// Photo 1 of 3 open, with an exposure edit the failing store refused.
    fn refused_edit(store: &Arc<Flaky>) -> Harness {
        let mut h = Harness::new(three_photos(store.clone()));
        h.open(1);
        assert_eq!(h.lightbox_index(), Some(1));
        store.fail(true);
        h.set_exposure(0.5);
        assert!(h.is_dirty(), "the refused save is held: {}", h.status());
        h
    }

    #[test]
    fn a_refused_save_blocks_every_way_off_the_photo_until_retry() {
        let store = Flaky::new(false);
        let mut h = refused_edit(&store);
        assert_eq!(
            h.saved_exposure_live(),
            Some(0.0),
            "the live stack is the last saved one"
        );
        assert_eq!(
            h.exposure_shown(),
            Some(0.5),
            "the lightbox shows the held edit"
        );
        for named in [
            Named::ArrowLeft,
            Named::ArrowRight,
            Named::Space,
            Named::Escape,
        ] {
            h.key(named);
            assert_eq!(h.lightbox_index(), Some(1), "{named:?} stays on the photo");
            assert!(h.is_dirty(), "{named:?} keeps the candidate");
            assert_eq!(
                h.exposure_shown(),
                Some(0.5),
                "{named:?} keeps the candidate"
            );
        }
        // Further edits are refused too, and leave the held candidate alone.
        h.set_exposure(0.9);
        assert_eq!(h.exposure_shown(), Some(0.5));
        // Retry while the store still fails keeps the choice open.
        h.retry();
        assert!(h.is_dirty());
        assert_eq!(h.saved_exposure_live(), Some(0.0));
        // Retry with the store fixed saves the same candidate.
        store.fail(false);
        h.retry();
        assert!(!h.is_dirty());
        assert_eq!(h.saved_exposure_live(), Some(0.5));
        assert_eq!(
            store.exposure(),
            Some(Op::Exposure(0.5)),
            "the store holds the candidate"
        );
        h.key(Named::ArrowRight);
        assert_eq!(
            h.lightbox_index(),
            Some(2),
            "navigation works once resolved"
        );
        h.key(Named::Escape);
        assert_eq!(h.lightbox_index(), None);
    }

    #[test]
    fn discard_reverts_to_the_last_saved_exposure_and_frees_navigation() {
        let store = Flaky::new(false);
        let mut h = Harness::new(three_photos(store.clone()));
        h.open(1);
        h.set_exposure(0.25);
        assert!(!h.is_dirty());
        assert_eq!(store.exposure(), Some(Op::Exposure(0.25)));
        store.fail(true);
        h.set_exposure(0.75);
        assert!(h.is_dirty());
        assert_eq!(h.saved_exposure_live(), Some(0.25));
        h.key(Named::ArrowLeft);
        assert_eq!(h.lightbox_index(), Some(1));
        h.discard();
        assert!(!h.is_dirty());
        assert_eq!(h.saved_exposure_live(), Some(0.25));
        assert_eq!(h.exposure_shown(), Some(0.25));
        assert_eq!(
            store.exposure(),
            Some(Op::Exposure(0.25)),
            "the refused edit never reached the store"
        );
        h.key(Named::ArrowLeft);
        assert_eq!(
            h.lightbox_index(),
            Some(0),
            "navigation works after Discard"
        );
    }

    #[test]
    fn exit_waits_for_the_choice_and_then_completes() {
        for (via_menu, retry) in [(true, true), (false, true), (true, false), (false, false)] {
            let store = Flaky::new(false);
            let mut h = refused_edit(&store);
            if via_menu {
                h.menu_exit();
            } else {
                h.window_close();
            }
            assert!(!h.exit_issued(), "menu={via_menu}: the exit waits");
            assert!(h.is_dirty(), "menu={via_menu}");
            assert_eq!(h.lightbox_index(), Some(1));
            // A second close request changes nothing.
            h.window_close();
            assert!(!h.exit_issued());
            if retry {
                h.retry();
                assert!(!h.exit_issued(), "a failing Retry does not exit");
                store.fail(false);
                h.retry();
                assert_eq!(
                    store.exposure(),
                    Some(Op::Exposure(0.5)),
                    "the edit was saved before exit"
                );
            } else {
                h.discard();
            }
            assert!(
                h.exit_issued(),
                "menu={via_menu} retry={retry}: the choice completes the exit"
            );
        }
    }

    #[test]
    fn exit_with_nothing_unsaved_is_immediate() {
        let store = Flaky::new(false);
        let mut h = Harness::new(three_photos(store.clone()));
        h.open(1);
        h.set_exposure(0.5);
        assert!(!h.is_dirty());
        h.window_close();
        assert!(h.exit_issued());
    }

    #[test]
    fn exit_with_an_unreleased_drag_whose_final_save_fails_stays_open() {
        let store = Flaky::new(false);
        let (mut g, _) = Gallery::new(three_photos(store.clone()));
        let _ = g.open(1);
        let _ = g.update(Message::Slide(OpKind::Exposure, 0.5));
        store.fail(true);
        let _ = g.update(Message::Exit);
        assert!(!g.exit_issued, "the final commit failed");
        assert!(g.unsaved_open());
        store.fail(false);
        let _ = g.update(Message::RetrySave);
        assert!(g.exit_issued);
        assert_eq!(store.exposure(), Some(Op::Exposure(0.5)));
    }

    #[test]
    fn undo_and_rotate_with_a_refused_save_keep_the_last_saved_stack() {
        let store = Flaky::new(false);
        let (mut g, _) = Gallery::new(three_photos(store.clone()));
        let _ = g.open(1);
        let _ = g.update(Message::Slide(OpKind::Exposure, 0.5));
        let _ = g.update(Message::Commit);
        store.fail(true);
        let _ = g.update(Message::Undo);
        assert!(g.unsaved_open(), "{}", g.lightbox.as_ref().unwrap().status);
        let live = |g: &Gallery| {
            g.lightbox
                .as_ref()
                .unwrap()
                .stack
                .as_ref()
                .unwrap()
                .get(OpKind::Exposure)
        };
        assert_eq!(
            live(&g),
            Some(Op::Exposure(0.5)),
            "the live stack is still the saved one"
        );
        let _ = g.update(Message::DiscardUnsaved);
        let _ = g.rotate(RotateDir::Right);
        assert!(g.unsaved_open(), "a refused rotation is held");
        assert_eq!(
            turns_of(g.lightbox.as_ref().unwrap().stack.as_ref().unwrap()),
            0
        );
        let _ = g.update(Message::DiscardUnsaved);
        assert_eq!(g.turns[1], 0);
    }

    #[test]
    fn a_version_2_record_edits_and_saves_through_save_record() {
        let store = Flaky::new(true);
        let mut h = Harness::new(three_photos(store.clone()));
        h.open(0);
        assert!(h.record_is_v2_editable());
        h.set_exposure(0.4);
        assert!(!h.is_dirty(), "{}", h.status());
        assert_eq!(h.saved_exposure_live(), Some(0.4));
        assert_eq!(
            store.exposure(),
            Some(Op::Exposure(0.4)),
            "save_record received the V2 exposure"
        );
        // A refused V2 save is held and blocks the way off like a V1 one.
        store.fail(true);
        h.set_exposure(0.8);
        assert!(h.is_dirty());
        h.key(Named::ArrowRight);
        assert_eq!(h.lightbox_index(), Some(0));
        assert_eq!(h.saved_exposure_live(), Some(0.4));
        store.fail(false);
        h.retry();
        assert!(!h.is_dirty());
        assert_eq!(store.exposure(), Some(Op::Exposure(0.8)));
        assert_eq!(h.saved_exposure_live(), Some(0.8));
    }

    /// A store whose saved record is version 2. `load` refuses it, as the
    /// sidecar reader does, so the lightbox opens with no editable stack;
    /// each export entry point records that it was called.
    #[derive(Default)]
    struct SavedVersion2 {
        saved: std::sync::Mutex<Vec<PathBuf>>,
        open_stack: std::sync::atomic::AtomicUsize,
    }
    impl EditStore for SavedVersion2 {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            Err("render version 2: no version 1 stack to edit".into())
        }
        fn save(&self, _: &std::path::Path, _: &EditStack) -> Result<(), String> {
            Err("no save in this test".into())
        }
        fn export(
            &self,
            _: &std::path::Path,
            _: &EditStack,
            _: MetadataChoice,
        ) -> Result<PathBuf, String> {
            self.open_stack
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("the open stack was exported".into())
        }
        fn export_saved(
            &self,
            photo: &std::path::Path,
            _: MetadataChoice,
        ) -> Result<PathBuf, String> {
            self.saved.lock().unwrap().push(photo.to_path_buf());
            Ok(PathBuf::from("/out/a-fotella.png"))
        }
    }

    /// The lightbox's Export on a version 2 record exports the saved record,
    /// which the application's store sends through the governed plan, and
    /// never a version 1 stack.
    #[test]
    fn lightbox_export_of_a_version_2_record_exports_the_saved_record() {
        let store = Arc::new(SavedVersion2::default());
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        assert!(g.lightbox.as_ref().unwrap().stack.is_err());
        let _ = g.update(Message::Export);
        assert!(g.lightbox.as_ref().unwrap().exporting);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while store.saved.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*store.saved.lock().unwrap(), vec![PathBuf::from("a.png")]);
        assert_eq!(
            store.open_stack.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    /// A store with an editable stack that records Save a Copy and Save As.
    #[derive(Default)]
    struct SaveFiles {
        copies: std::sync::Mutex<Vec<PathBuf>>,
        saved_as: std::sync::Mutex<Vec<(PathBuf, PathBuf, bool)>>,
    }
    impl EditStore for SaveFiles {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            Ok(EditStack::new())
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
            Err("not exported in this test".into())
        }
        fn save_copy(&self, photo: &std::path::Path) -> Result<PathBuf, String> {
            self.copies.lock().unwrap().push(photo.to_path_buf());
            Ok(PathBuf::from("/out/a-001.png"))
        }
        fn save_as_dialog(&self, _: &std::path::Path) -> Result<Option<PathBuf>, String> {
            Ok(Some(PathBuf::from("/out/chosen.png")))
        }
        fn save_as(
            &self,
            photo: &std::path::Path,
            dest: &std::path::Path,
            replace: bool,
        ) -> Result<PathBuf, String> {
            self.saved_as
                .lock()
                .unwrap()
                .push((photo.to_path_buf(), dest.to_path_buf(), replace));
            Ok(dest.to_path_buf())
        }
    }

    fn file_menu_item(g: &Gallery, label: &str) -> (bool, &'static str) {
        g.menu_entries(MenuId::File)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, why, _) if l == label => Some((on.is_some(), why)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no File menu item {label}"))
    }

    /// File > Save a Copy and Save As exist and run the store's save paths on
    /// the open photo; File > Save is off and says the original needs a
    /// product ruling.
    #[test]
    fn file_menu_save_a_copy_and_save_as_run_and_save_is_off_with_its_reason() {
        let store = Arc::new(SaveFiles::default());
        let mut g = one_photo(store.clone());
        assert!(
            !file_menu_item(&g, "Save a Copy").0,
            "off with no photo open"
        );
        let _ = g.open(0);
        assert!(file_menu_item(&g, "Save a Copy").0);
        assert!(file_menu_item(&g, "Save As...").0);
        assert!(
            !g.menu_entries(MenuId::File)
                .into_iter()
                .any(|e| matches!(e, shell::MenuEntry::Item(l, ..) if l == "Save")),
            "disabled Save stub is removed"
        );
        let wait = |done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !done() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let serial = g.lightbox.as_ref().unwrap().serial;
        let _ = g.update(Message::SaveCopy);
        wait(&|| !store.copies.lock().unwrap().is_empty());
        assert_eq!(*store.copies.lock().unwrap(), vec![PathBuf::from("a.png")]);
        let _ = g.update(Message::SavedFile(
            serial,
            Ok("Saved a copy as /out/a-001.png".into()),
        ));
        assert_eq!(
            g.lightbox.as_ref().unwrap().status,
            "Saved a copy as /out/a-001.png"
        );
        let _ = g.update(Message::SaveAs);
        wait(&|| !store.saved_as.lock().unwrap().is_empty());
        assert_eq!(
            *store.saved_as.lock().unwrap(),
            vec![(
                PathBuf::from("a.png"),
                PathBuf::from("/out/chosen.png"),
                false
            )]
        );
    }

    #[test]
    fn an_unconfirmed_export_says_the_file_exists_but_the_folder_write_was_not_confirmed() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let serial = g.lightbox.as_ref().unwrap().serial;
        let file = |durability| {
            Ok(ExportedFile {
                path: PathBuf::from("/out/a-edited.png"),
                durability,
            })
        };
        let _ = g.update(Message::ExportedReported(
            serial,
            file(Durability::Unconfirmed("dir sync failed".into())),
            MetadataChoice::Keep,
        ));
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(
            status.starts_with("Exported to /out/a-edited.png"),
            "{status}"
        );
        assert!(status.contains("the file exists"), "{status}");
        assert!(
            status.contains("folder write was not confirmed"),
            "{status}"
        );
        assert!(status.contains("dir sync failed"), "{status}");
        let _ = g.update(Message::ExportedReported(
            serial,
            file(Durability::Confirmed),
            MetadataChoice::Keep,
        ));
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(!status.contains("confirmed"), "{status}");
    }

    #[test]
    fn stripped_export_label_says_the_colour_profile_was_kept() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let _ = g.open(0);
        let serial = g.lightbox.as_ref().unwrap().serial;
        let out = || Ok(PathBuf::from("/out/a-edited.png"));

        let _ = g.update(Message::Exported(serial, out(), MetadataChoice::Strip));
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(status.contains("metadata stripped"), "{status}");
        assert!(status.contains("colour profile kept"), "{status}");

        let _ = g.update(Message::Exported(serial, out(), MetadataChoice::Keep));
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(status.starts_with("Exported to "), "{status}");
        assert!(!status.contains("strip"), "{status}");
    }

    #[test]
    fn stripped_album_summary_says_the_colour_profile_was_kept() {
        let mut g = one_photo(Arc::new(Memory(Default::default())));
        let result = |metadata| AlbumResult {
            photo: "a.png".into(),
            metadata,
            outcome: Ok(PathBuf::from("/out/a.png")),
            durability: Durability::Confirmed,
        };
        let _ = g.batch_done(Batch::Album, vec![result(MetadataChoice::Strip)]);
        assert!(g
            .album_status
            .contains("1 with metadata stripped, colour profile kept"));
        let _ = g.batch_done(Batch::Album, vec![result(MetadataChoice::Keep)]);
        assert!(!g.album_status.contains("strip"), "{}", g.album_status);
    }

    #[test]
    fn rotating_from_the_grid_refreshes_the_thumbnail_without_turning_it_twice() {
        let store = Arc::new(Memory(Default::default()));
        let mut g = one_photo(store);
        g.visible = Visible {
            width: 900.0,
            top: 0.0,
            height: 400.0,
        };
        g.slots[0] = Slot::Ready(to_thumb(Decoded {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
            source: None,
        }));
        g.ready = 1;
        g.select(0);
        let _ = g.update(Message::Rotate(RotateDir::Right));
        assert_eq!(g.turns[0], 1, "the stored turn is still tracked");
        assert_eq!(
            CellSource::quarter_turns(&g, 0),
            0,
            "the rendered thumbnail already carries the turn"
        );
        assert!(
            !matches!(g.slots[0], Slot::Ready(_)),
            "the stale thumbnail is dropped and asked for again"
        );
        assert_eq!(g.ready, 0);
    }

    /// A gallery over `a.png` and `b.png` with the grid laid out and both
    /// thumbnails ready, `w` pixels wide for `a` and `w + 1` for `b`.
    fn two_ready(store: Arc<Memory>, w: u32) -> Gallery {
        let entry = |n: &str| Entry {
            path: n.into(),
            caption: n.into(),
        };
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries: vec![entry("a.png"), entry("b.png")],
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: store,
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        g.visible = Visible {
            width: 900.0,
            top: 0.0,
            height: 400.0,
        };
        for (i, w) in [w, w + 1].into_iter().enumerate() {
            g.slots[i] = Slot::Ready(to_thumb(Decoded {
                width: w,
                height: 1,
                rgba: vec![0; 4 * w as usize],
                source: None,
            }));
        }
        g.ready = 2;
        g
    }

    #[test]
    fn stage_fit_shows_a_drag_frame_at_the_settled_frames_size() {
        let room = (1200.0, 800.0);
        let drag = stage_fit(room, (768, 512), (768, 2304));
        let settled = stage_fit(room, (2304, 1536), (2304, 2304));
        assert_eq!(drag, settled);
        assert_eq!(settled, (1200.0, 800.0));
    }

    #[test]
    fn stage_fit_sizes_a_settled_frame_as_before() {
        // The fit the stage used before drag frames were scaled up.
        let before = |room: (f32, f32), w: u32, h: u32| {
            let s = (room.0 / w.max(1) as f32)
                .min(room.1 / h.max(1) as f32)
                .clamp(0.01, 1.0);
            (w as f32 * s, h as f32 * s)
        };
        for (room, w, h) in [
            ((1123.0, 842.0), 2304, 1536),
            ((900.0, 300.0), 1000, 1700),
            ((640.0, 480.0), 3, 7),
        ] {
            let edge = w.max(h);
            assert_eq!(stage_fit(room, (w, h), (edge, edge)), before(room, w, h));
            // A cropped settled frame is smaller than the edge it was
            // rendered at; it is not scaled either.
            assert_eq!(
                stage_fit(room, (w / 2, h), (edge, edge)),
                before(room, w / 2, h)
            );
            // No render yet: the slot thumbnail sizes as before.
            assert_eq!(stage_fit(room, (w, h), (0, 0)), before(room, w, h));
        }
    }

    #[test]
    fn stage_fit_leaves_a_photo_smaller_than_the_room_unchanged() {
        assert_eq!(
            stage_fit((1200.0, 800.0), (300, 200), (300, 300)),
            (300.0, 200.0)
        );
        // A drag frame of that photo shows at the settled size too.
        assert_eq!(
            stage_fit((1200.0, 800.0), (150, 100), (150, 300)),
            (300.0, 200.0)
        );
    }

    /// Run the lightbox's render job now and land it, as the render thread
    /// would; the stage's shown size and the render's edges after it.
    fn land_render(g: &mut Gallery) -> ((f32, f32), (u32, u32)) {
        g.lightbox.as_mut().unwrap().rendering = false;
        let (serial, job) = g.render_job().expect("a render starts");
        let render = job();
        let edges = render.edges;
        let _ = g.update(Message::Rendered(serial, Some(Arc::new(render))));
        (g.shown_size().expect("a frame on the stage"), edges)
    }

    /// A two photo gallery open on a large photo on a 2x display, where a
    /// settled render is larger than [`DRAG_EDGE`].
    fn open_large() -> Gallery {
        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        g.window = Size::new(1600.0, 1000.0);
        g.metrics.scale_factor = 2.0;
        let _ = g.open(0);
        let (w, h) = (1800u32, 1200u32);
        g.lightbox.as_mut().unwrap().base = Some(Arc::new(Decoded {
            width: w,
            height: h,
            rgba: vec![128; 4 * (w * h) as usize],
            source: None,
        }));
        g
    }

    #[test]
    fn a_held_slider_does_not_shrink_the_photo() {
        let mut g = open_large();
        let (open, edges) = land_render(&mut g);
        assert_eq!(edges.0, edges.1, "a settled render");
        assert!(
            edges.1 > DRAG_EDGE,
            "the settled edge {edges:?} is above the drag edge"
        );

        let _ = g.update(Message::Slide(OpKind::Exposure, 0.5));
        let (held, edges) = land_render(&mut g);
        assert_eq!(edges.0, DRAG_EDGE, "a drag render");
        assert_eq!(held, open, "held");

        let _ = g.update(Message::Commit);
        let (released, edges) = land_render(&mut g);
        assert_eq!(edges.0, edges.1, "a settled render after release");
        assert_eq!(released, open, "released");
    }

    #[test]
    fn a_live_text_edit_does_not_shrink_the_photo() {
        let mut g = open_large();
        let (open, _) = land_render(&mut g);
        let _ = g.update(Message::TextTool(true));
        let _ = g.update(Message::TextInput("Hi".into()));
        let (typing, edges) = land_render(&mut g);
        assert_eq!(
            edges.0, DRAG_EDGE,
            "a live text edit renders at the drag edge"
        );
        assert_eq!(typing, open);
        let _ = g.update(Message::TextSubmit);
        let (submitted, _) = land_render(&mut g);
        assert_eq!(submitted, open);
    }

    #[test]
    fn a_one_click_effect_renders_settled_and_keeps_the_photos_size() {
        let mut g = open_large();
        let (open, _) = land_render(&mut g);
        let e = EFFECTS
            .iter()
            .position(|(_, effect)| matches!(effect, Effect::Apply(_)))
            .expect("a one-click effect");
        let _ = g.update(Message::Effect(e));
        let (applied, edges) = land_render(&mut g);
        assert_eq!(edges.0, edges.1, "edit_now renders at the settled edge");
        assert_eq!(applied, open);
    }

    #[test]
    fn closing_the_edit_screen_without_an_edit_keeps_the_grid_thumbnail() {
        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        let _ = g.open(0);
        let _ = g.close();
        assert!(matches!(g.slots[0], Slot::Ready(_)), "nothing to re-render");
        assert_eq!(g.ready, 2);
    }

    #[test]
    fn closing_after_a_saved_edit_renders_the_grid_thumbnail_again() {
        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        let _ = g.open(0);
        let _ = g.update(Message::Slide(OpKind::Exposure, 0.5));
        assert!(
            !g.lightbox.as_ref().unwrap().edited,
            "not saved until released"
        );
        // Closing records the unreleased drag, which counts.
        let _ = g.close();
        assert!(
            !matches!(g.slots[0], Slot::Ready(_)),
            "dropped and asked for"
        );
        assert!(
            matches!(g.slots[1], Slot::Ready(_)),
            "the neighbour is untouched"
        );
    }

    #[test]
    fn a_button_edit_and_a_rotation_both_mark_the_photo_edited() {
        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        let _ = g.open(0);
        let _ = g.update(Message::Reset(OpKind::FillLight));
        assert!(
            !g.lightbox.as_ref().unwrap().edited,
            "a no-op saves nothing"
        );
        let _ = g.update(Message::Rotate(RotateDir::Right));
        assert!(g.lightbox.as_ref().unwrap().edited);
        let _ = g.close();
        assert!(!matches!(g.slots[0], Slot::Ready(_)));
    }

    #[test]
    fn an_undo_that_saves_marks_the_photo_edited() {
        let store = Arc::new(Memory(Default::default()));
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(1.0)).unwrap();
        *store.0.lock().unwrap() = stack;
        let mut g = two_ready(store, 1);
        let _ = g.open(0);
        assert!(
            !g.lightbox.as_ref().unwrap().edited,
            "opening is not editing"
        );
        let _ = g.update(Message::Undo);
        assert!(g.lightbox.as_ref().unwrap().edited);
        let _ = g.update(Message::Redo);
        let _ = g.close();
        assert!(!matches!(g.slots[0], Slot::Ready(_)));
    }

    #[test]
    fn the_filmstrip_shows_the_open_photos_preview_and_the_others_thumbnails() {
        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        let _ = g.open(0);
        let serial = g.lightbox.as_ref().unwrap().serial;
        fn lb(g: &Gallery) -> &Lightbox {
            g.lightbox.as_ref().unwrap()
        }
        let width = |t: Option<&Thumb>| t.map(|t| t.width);

        // Before a render the open photo falls back to its slot.
        assert_eq!(width(g.strip_thumb(lb(&g), 0)), Some(1));

        let px = |w: u32| Decoded {
            width: w,
            height: 1,
            rgba: vec![0; 4 * w as usize],
            source: None,
        };
        let _ = g.update(Message::Rendered(
            serial,
            Some(Arc::new(Render {
                shown: Ok(to_thumb(px(4))),
                mean: 0.0,
                hash: 0,
                ms: 0.0,
                histogram: Box::new([[0; HIST_BINS]; 3]),
                small: px(7),
                effects: Vec::new(),
                proxy: None,
                nodes: Default::default(),
                stage: None,
                before: None,
                edges: (0, 0),
            })),
        ));
        assert_eq!(width(g.strip_thumb(lb(&g), 0)), Some(7), "the preview");
        assert_eq!(width(g.strip_thumb(lb(&g), 1)), Some(2), "the slot");
        g.slots[1] = Slot::Empty;
        assert!(g.strip_thumb(lb(&g), 1).is_none());
    }

    /// A governor too small for any display frame refuses the stage, the
    /// small preview and an effect tile through the real hand-off. None of
    /// them is shown as the renderer's untransformed bytes: the stage holds
    /// the refusal, the small preview and the tile are absent, the report
    /// names all three, and no lease is left open.
    #[test]
    fn a_refused_display_frame_is_reported_and_not_shown() {
        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        let governor = fotella_core::MemoryGovernor::new(1).unwrap();
        g.display = Some(crate::display::DisplayRuntime::new(
            crate::display::DisplayConfig {
                governor: governor.clone(),
                source: Arc::new(TwoDisplays),
                gpu: Err(NO_TEST_GPU.into()),
            },
        ));
        let _ = g.open(0);
        let serial = g.lightbox.as_ref().unwrap().serial;
        let px = |w: u32| Decoded {
            width: w,
            height: 1,
            rgba: vec![9; 4 * w as usize],
            source: None,
        };
        // The stage is encoded on the render thread; the same hand-off.
        let stage = g.display.as_ref().unwrap().handoff().thumb(px(4));
        assert!(stage.is_err(), "a one-byte budget refuses a 16-byte frame");
        let tile = EFFECTS
            .iter()
            .position(|(name, _)| !name.is_empty())
            .expect("an effect");
        let _ = g.update(Message::Rendered(
            serial,
            Some(Arc::new(Render {
                shown: stage,
                mean: 0.0,
                hash: 0,
                ms: 0.0,
                histogram: Box::new([[0; HIST_BINS]; 3]),
                small: px(7),
                effects: vec![(tile, px(5))],
                proxy: None,
                nodes: Default::default(),
                stage: None,
                before: None,
                edges: (0, 0),
            })),
        ));
        let lb = g.lightbox.as_ref().unwrap();
        let shown = lb.image.as_ref().expect("a render result");
        let Err(why) = shown else {
            panic!("the stage shows a frame the hand-off refused");
        };
        assert!(
            why.starts_with("display frame refused: display frame: memory request"),
            "{why}"
        );
        assert!(
            lb.small.is_none(),
            "the small preview is not shown untransformed"
        );
        assert!(
            lb.effects.is_empty(),
            "the effect tile is not shown untransformed"
        );
        let rows = g.display_rows();
        println!("{rows:#?}");
        let transform = &rows[1];
        assert!(
            transform.contains("last render refused 3 frames, not shown"),
            "{transform}"
        );
        for surface in [
            "stage: ",
            "small preview: ",
            &format!("effect tile {}: ", EFFECTS[tile].0),
        ] {
            assert!(
                transform.contains(surface),
                "{surface} missing from {transform}"
            );
        }
        assert!(
            governor.snapshot().is_settled(),
            "a refusal leaves no lease open"
        );
    }

    /// A store whose saved record is version 2, as `SidecarEdits` reads it:
    /// `load` refuses the record and `load_record` returns it.
    struct StoredVersion2(fotella_edit::StackRecord);
    impl EditStore for StoredVersion2 {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            Err("render version 2: no version 1 stack to edit".into())
        }
        fn load_record(&self, _: &std::path::Path) -> Result<fotella_edit::StackRecord, String> {
            Ok(self.0.clone())
        }
        fn save(&self, _: &std::path::Path, _: &EditStack) -> Result<(), String> {
            Err("no save in this test".into())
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

    /// A store whose saved record is version 3, counting every save attempt of
    /// either kind so a test can prove none happened.
    struct StoredVersion3 {
        record: fotella_edit::StackRecord,
        saves: std::sync::atomic::AtomicUsize,
        record_saves: std::sync::atomic::AtomicUsize,
    }
    impl EditStore for StoredVersion3 {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            Err("render version 3: no version 1 stack to edit".into())
        }
        fn load_record(&self, _: &std::path::Path) -> Result<fotella_edit::StackRecord, String> {
            Ok(self.record.clone())
        }
        fn save(&self, _: &std::path::Path, _: &EditStack) -> Result<(), String> {
            self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("no save in this test".into())
        }
        fn save_record(
            &self,
            _: &std::path::Path,
            _: &fotella_edit::StackRecord,
        ) -> Result<(), String> {
            self.record_saves
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err("no save in this test".into())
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

    /// A store that holds whichever record it was given, of any render
    /// version, and saves into it. `failing` makes every save err with "disk
    /// full". `load` answers as the sidecar does: the version 1 stack, else an
    /// error. Both save routes are counted.
    struct HeldRecord {
        record: std::sync::Mutex<fotella_edit::StackRecord>,
        failing: std::sync::atomic::AtomicBool,
        saves: std::sync::atomic::AtomicUsize,
        record_saves: std::sync::atomic::AtomicUsize,
    }
    impl HeldRecord {
        fn new(record: fotella_edit::StackRecord) -> Arc<HeldRecord> {
            Arc::new(HeldRecord {
                record: std::sync::Mutex::new(record),
                failing: false.into(),
                saves: Default::default(),
                record_saves: Default::default(),
            })
        }
        fn fail(&self, on: bool) {
            self.failing.store(on, std::sync::atomic::Ordering::SeqCst);
        }
        fn attempt(&self) -> Result<(), String> {
            if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
                Err("disk full".into())
            } else {
                Ok(())
            }
        }
        /// Every save attempt of either kind so far.
        fn all_saves(&self) -> usize {
            use std::sync::atomic::Ordering::SeqCst;
            self.saves.load(SeqCst) + self.record_saves.load(SeqCst)
        }
        fn held(&self) -> fotella_edit::StackRecord {
            self.record.lock().unwrap().clone()
        }
        fn ops(&self) -> Vec<Op> {
            match self.held() {
                fotella_edit::StackRecord::V1(s) => s.ops(),
                fotella_edit::StackRecord::V2(f) => f.ops(),
                fotella_edit::StackRecord::V3(f) => f.ops(),
            }
        }
        fn get(&self, kind: OpKind) -> Option<Op> {
            self.ops().into_iter().find(|o| o.kind() == kind)
        }
    }
    impl EditStore for HeldRecord {
        fn load(&self, _: &std::path::Path) -> Result<EditStack, String> {
            match self.held() {
                fotella_edit::StackRecord::V1(s) => Ok(s),
                fotella_edit::StackRecord::V2(_) => {
                    Err("render version 2: no version 1 stack to edit".into())
                }
                fotella_edit::StackRecord::V3(_) => {
                    Err("render version 3: no version 1 stack to edit".into())
                }
            }
        }
        fn load_record(&self, _: &std::path::Path) -> Result<fotella_edit::StackRecord, String> {
            Ok(self.held())
        }
        fn save(&self, _: &std::path::Path, s: &EditStack) -> Result<(), String> {
            self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.attempt()?;
            *self.record.lock().unwrap() = fotella_edit::StackRecord::V1(s.clone());
            Ok(())
        }
        fn save_record(
            &self,
            _: &std::path::Path,
            r: &fotella_edit::StackRecord,
        ) -> Result<(), String> {
            self.record_saves
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.attempt()?;
            *self.record.lock().unwrap() = r.clone();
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

    /// A decoded 4 by 4 photo, so the guards that need `lb.base` can be told
    /// apart from the ones that do not.
    fn tiny_base() -> Option<Arc<Decoded>> {
        Some(Arc::new(Decoded {
            width: 4,
            height: 4,
            rgba: vec![128; 4 * 4 * 4],
            source: None,
        }))
    }

    /// Whether any Edit screen tool is open on the lightbox.
    fn any_tool_open(lb: &Lightbox) -> bool {
        lb.crop.is_some()
            || lb.straighten
            || lb.red_eye
            || lb.text_tool
            || lb.retouch_tool
            || lb.picking
    }

    fn v3_record(ops: impl IntoIterator<Item = Op>) -> fotella_edit::StackRecord {
        fotella_edit::StackRecord::V3(fotella_edit::FinalCropStack::from_ops(ops).unwrap())
    }

    /// A version 3 record is editable and persists through save_record.
    #[test]
    fn a_version_3_record_edits_and_uses_the_record_save_route() {
        use std::sync::atomic::Ordering::SeqCst;
        let store = Arc::new(StoredVersion3 {
            record: fotella_edit::StackRecord::V3(
                fotella_edit::FinalCropStack::from_ops([Op::Exposure(0.5)]).unwrap(),
            ),
            saves: Default::default(),
            record_saves: Default::default(),
        });
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let lb = g.lightbox.as_ref().expect("the lightbox opens");
        assert_eq!(lb.status, V3_EDITING_NOTE);
        assert!(lb.editable(), "a version 3 record is editable");
        assert!(
            lb.live_candidate().is_some(),
            "has a live candidate to change"
        );

        let _ = g.update(Message::Slide(OpKind::Exposure, 0.8));
        let _ = g.update(Message::Commit);
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(
            lb.unsaved
                .as_ref()
                .and_then(|u| u.candidate.get(OpKind::Exposure)),
            Some(Op::Exposure(0.8))
        );
        assert_eq!(
            lb.status,
            "Could not save the edit: no save in this test. Retry or Discard it"
        );
        assert_eq!(store.saves.load(SeqCst), 0, "save was never called");
        assert_eq!(
            store.record_saves.load(SeqCst),
            1,
            "V3 candidate uses save_record"
        );
    }

    /// A version 3 record saves through `save_record` and undoes and resets
    /// through the same route.
    #[test]
    fn a_version_3_record_saves_undoes_and_resets() {
        let store = HeldRecord::new(v3_record([Op::Exposure(0.5)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::Slide(OpKind::Exposure, 0.8));
        let _ = g.update(Message::Commit);
        assert_eq!(store.record_saves.load(SeqCst), 1);
        assert_eq!(store.saves.load(SeqCst), 0);
        assert_eq!(store.get(OpKind::Exposure), Some(Op::Exposure(0.8)));
        assert!(g.lightbox.as_ref().unwrap().unsaved.is_none());

        let _ = g.update(Message::Undo);
        assert_eq!(store.record_saves.load(SeqCst), 2);
        assert_eq!(store.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
        assert_eq!(
            g.lightbox.as_ref().unwrap().status,
            format!("Undid {}", OpKind::Exposure.key())
        );

        let _ = g.update(Message::Reset(OpKind::Exposure));
        assert_eq!(store.record_saves.load(SeqCst), 3);
        assert_eq!(store.get(OpKind::Exposure), None);
    }

    use std::sync::atomic::Ordering::SeqCst;

    /// Every message of the version 1 only tools and effect shapes, as a
    /// fresh list each call. `Message` is not `Clone`.
    fn v1_only_messages(colour: [u8; 3]) -> Vec<(&'static str, Message)> {
        vec![
            ("retouch", Message::RetouchTool(true)),
            ("neutral", Message::NeutralPick(true)),
            ("tint colour", Message::TintColour(colour)),
            ("filter colour", Message::FilterColour(colour)),
            ("grad colour", Message::GradColour(colour)),
            ("focal shape", Message::FocalShape(FocalField::Size, 0.5)),
            ("soft shape", Message::SoftShape(FocalField::CentreX, 0.25)),
            ("glow radius", Message::GlowRadius(0.8)),
            ("grad shape", Message::GradShape(GradField::Shade, 0.5)),
            ("rotate", Message::Rotate(RotateDir::Left)),
            ("auto contrast", Message::AutoContrast),
            ("auto color", Message::AutoColor),
            ("auto red eye", Message::AutoRedEye),
        ]
    }

    /// Version 2 keeps its sliders and Reset only; every tool message is a
    /// no-op, with no save and no change.
    #[test]
    fn version_2_tools_stay_off_but_reset_works() {
        let store = HeldRecord::new(fotella_edit::StackRecord::V2(
            fotella_edit::FloatStack::from_ops([Op::Exposure(0.5)]).unwrap(),
        ));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        let lb = g.lightbox.as_ref().unwrap();
        assert!(lb.editable() && !lb.final_frame_editable());
        assert!(
            OpKind::ALL.iter().all(|&k| !lb.op_editable(k)),
            "no tool control is on for version 2"
        );
        let before = store.ops();
        let bw = EFFECTS.iter().position(|(n, _)| *n == "B&W").unwrap();
        let mut messages = vec![
            ("crop", Message::CropTool(true)),
            ("straighten", Message::StraightenPanel(true)),
            ("red-eye", Message::RedEyeTool(true)),
            ("text", Message::TextTool(true)),
            ("effect", Message::Effect(bw)),
        ];
        messages.extend(v1_only_messages([200, 100, 50]));
        for (name, m) in messages {
            let _ = g.update(m);
            let lb = g.lightbox.as_ref().unwrap();
            assert!(!any_tool_open(lb), "{name} opened a tool on version 2");
            assert_eq!(store.all_saves(), 0, "{name} saved on version 2");
            assert_eq!(store.ops(), before, "{name} changed version 2");
        }
        let _ = g.update(Message::Reset(OpKind::Exposure));
        assert_eq!(store.record_saves.load(SeqCst), 1);
        assert_eq!(store.get(OpKind::Exposure), None);
    }

    /// WI-14a acceptance: on a RAW record (version 3) every control is on
    /// exactly when the engine has a kernel for its op and the record can hold
    /// it. Retouch is the one kind the version 3 record still refuses (the lift
    /// is WI-14b), and its tool stays shut.
    #[test]
    fn raw_record_enables_every_tool_whose_kernel_exists() {
        let store = HeldRecord::new(v3_record([Op::Exposure(0.5)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        let lb = g.lightbox.as_ref().unwrap();
        for kind in OpKind::ALL {
            let capable = fotella_edit::op_capable(fotella_edit::RenderVersion::V3, kind);
            assert_eq!(lb.op_editable(kind), capable, "{kind:?} on a RAW record");
            assert_eq!(
                capable,
                fotella_edit::float_kernel_for(kind) && kind != OpKind::Retouch,
                "{kind:?}: only Retouch differs from the kernel list"
            );
        }
        let _ = g.update(Message::RetouchTool(true));
        assert!(
            !g.lightbox.as_ref().unwrap().retouch_tool,
            "Retouch opened on version 3"
        );
        let _ = g.update(Message::NeutralPick(true));
        assert!(
            g.lightbox.as_ref().unwrap().picking,
            "the neutral picker is on"
        );
        let _ = g.update(Message::NeutralPick(false));
        for (name, m) in [
            ("focal shape", Message::FocalShape(FocalField::Size, 0.5)),
            ("soft shape", Message::SoftShape(FocalField::CentreX, 0.25)),
            ("glow radius", Message::GlowRadius(0.8)),
            ("grad shape", Message::GradShape(GradField::Shade, 0.5)),
        ] {
            // No effect is in force, so a shape waits for its amount slider:
            // the control is live and saves nothing yet.
            let _ = g.update(m);
            assert_eq!(store.all_saves(), 0, "{name} saved with no effect in force");
        }
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(lb.focal.size(), 0.5, "the focal shape slider moved");
        assert_eq!(lb.glow.radius(), 0.8, "the glow radius slider moved");
        // The auto fixes read the kept pixels of a version 3 record.
        assert!(g.kept_pixels().is_some(), "no analysis sample on version 3");
    }

    /// WI-14a acceptance: Rotate on a RAW record stores a Rotate op on the
    /// version 3 stack, and a fresh gallery over the same sidecar reads it.
    #[test]
    fn raw_rotate_survives_restart() {
        let store = HeldRecord::new(v3_record([Op::Exposure(0.5)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        let _ = g.update(Message::Rotate(RotateDir::Right));
        assert_eq!(store.get(OpKind::Rotate), Some(Op::Rotate(Rotate::Cw90)));
        let _ = g.update(Message::Rotate(RotateDir::Right));
        assert_eq!(store.get(OpKind::Rotate), Some(Op::Rotate(Rotate::Cw180)));
        assert!(
            matches!(store.held(), fotella_edit::StackRecord::V3(_)),
            "the record stays version 3"
        );
        assert_eq!(store.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
        drop(g);
        let mut again = one_photo(store.clone());
        let _ = again.open(0);
        let lb = again.lightbox.as_ref().unwrap();
        assert_eq!(
            lb.v3().and_then(|f| f.get(OpKind::Rotate)),
            Some(Op::Rotate(Rotate::Cw180)),
            "the turn did not survive the restart"
        );
    }

    /// A 4 by 4 photo with a warm cast, so a neutral pick or Auto Color has
    /// something to correct.
    fn cast_base() -> Option<Arc<Decoded>> {
        Some(Arc::new(Decoded {
            width: 4,
            height: 4,
            rgba: [150u8, 120, 100, 255].repeat(16),
            source: None,
        }))
    }

    /// WI-14a: the neutral picker and I'm Feeling Lucky land a value on a
    /// version 3 record, not only open.
    #[test]
    fn v3_picker_and_lucky_land_a_balance() {
        let crop = CropRect {
            x: 0.2,
            y: 0.2,
            w: 0.6,
            h: 0.6,
        };
        let store = HeldRecord::new(v3_record([Op::Straighten(5.0), Op::Crop(crop)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = cast_base();
        let _ = g.update(Message::NeutralPick(true));
        g.lightbox.as_mut().unwrap().hover = Some((0.5, 0.5));
        let _ = g.pick_neutral();
        assert!(
            store.get(OpKind::NeutralBalance).is_some(),
            "the pick stored no balance: {}",
            g.lightbox.as_ref().unwrap().status
        );
        assert!(matches!(store.held(), fotella_edit::StackRecord::V3(_)));

        let store = HeldRecord::new(v3_record([Op::Exposure(0.25)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = cast_base();
        let _ = g.update(Message::Lucky);
        assert!(
            store.get(OpKind::NeutralBalance).is_some() || store.get(OpKind::Levels).is_some(),
            "Lucky stored nothing: {}",
            g.lightbox.as_ref().unwrap().status
        );
    }

    /// A loader that decodes every path to the same warm 40 by 20 photo.
    struct CastLoader;
    impl Loader for CastLoader {
        fn load(&self, _: &std::path::Path, _: u32) -> Result<Decoded, String> {
            Ok(Decoded {
                width: 40,
                height: 20,
                rgba: [150u8, 120, 100, 255].repeat(40 * 20),
                source: None,
            })
        }
    }

    fn wide_cast_base() -> Option<Arc<Decoded>> {
        CastLoader
            .load(std::path::Path::new("a.png"), 0)
            .ok()
            .map(Arc::new)
    }

    /// A photo with no edits, as a fresh open starts it: a version 4 record.
    fn fresh_v4(prior: &[Op]) -> Arc<HeldRecord> {
        let stack = EditStack::from_ops(prior.iter().cloned())
            .unwrap()
            .with_parity(true);
        HeldRecord::new(fotella_edit::StackRecord::V1(stack))
    }

    fn assert_still_v4(store: &HeldRecord) {
        match store.held() {
            fotella_edit::StackRecord::V1(s) => assert!(s.parity(), "a version 4 record"),
            r => panic!(
                "Auto Color promoted the record to version {}",
                r.render_version().as_u32()
            ),
        }
    }

    /// The lightbox button, I'm Feeling Lucky and batch Auto Color store the
    /// same gains for the same photo, on a fresh record and on one that already
    /// holds a crop or an exposure.
    #[test]
    fn auto_color_stores_the_same_balance_on_every_path() {
        let crop = Op::Crop(CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        });
        let priors: [&[Op]; 3] = [&[], &[crop], &[Op::Exposure(0.25)]];
        for prior in priors {
            let button = fresh_v4(prior);
            let mut g = one_photo(button.clone());
            let _ = g.open(0);
            g.lightbox.as_mut().unwrap().base = wide_cast_base();
            let _ = g.update(Message::AutoColor);
            let want = button.get(OpKind::NeutralBalance);
            assert!(
                want.is_some(),
                "{prior:?}: {}",
                g.lightbox.as_ref().unwrap().status
            );
            assert_still_v4(&button);

            let lucky = fresh_v4(prior);
            let mut g = one_photo(lucky.clone());
            let _ = g.open(0);
            g.lightbox.as_mut().unwrap().base = wide_cast_base();
            let _ = g.update(Message::Lucky);
            assert_eq!(lucky.get(OpKind::NeutralBalance), want, "Lucky {prior:?}");
            assert_still_v4(&lucky);

            for cmd in [batch_edit::BatchCmd::AutoColor, batch_edit::BatchCmd::Lucky] {
                let batch = fresh_v4(prior);
                let out = batch_edit::run_one(cmd, batch.as_ref(), &CastLoader, "a.png".as_ref());
                assert!(
                    matches!(out, batch_edit::Outcome::Changed),
                    "{cmd:?} {prior:?}: {out:?}"
                );
                assert_eq!(batch.get(OpKind::NeutralBalance), want, "{cmd:?} {prior:?}");
                assert_still_v4(&batch);
            }
        }
    }

    /// Auto Color as the first edit leaves a record that still holds Retouch,
    /// in either order, and both survive closing and reopening the photo.
    #[test]
    fn auto_color_and_retouch_in_either_order_both_persist() {
        for color_first in [true, false] {
            let store = fresh_v4(&[]);
            let mut g = one_photo(store.clone());
            let _ = g.open(0);
            g.lightbox.as_mut().unwrap().base = wide_cast_base();
            let color = |g: &mut Gallery| {
                let _ = g.update(Message::AutoColor);
            };
            let retouch = |g: &mut Gallery| {
                let _ = g.update(Message::RetouchTool(true));
                let _ = g.update(Message::Hover(0.25, 0.5));
                let _ = g.update(Message::RetouchPlace);
                let _ = g.update(Message::Hover(0.75, 0.5));
                let _ = g.update(Message::RetouchPlace);
                let _ = g.update(Message::RetouchTool(false));
            };
            if color_first {
                color(&mut g);
                assert!(
                    g.lightbox.as_ref().unwrap().op_editable(OpKind::Retouch),
                    "Auto Color left a record that cannot hold Retouch"
                );
                retouch(&mut g);
            } else {
                retouch(&mut g);
                color(&mut g);
            }
            assert_still_v4(&store);
            let has = |s: &HeldRecord| {
                (
                    s.get(OpKind::NeutralBalance).is_some(),
                    matches!(s.get(OpKind::Retouch), Some(Op::Retouch(l)) if l.len() == 1),
                )
            };
            assert_eq!(has(&store), (true, true), "color_first {color_first}");
            let _ = g.update(Message::Close);
            let _ = g.open(0);
            let lb = g.lightbox.as_ref().unwrap();
            assert!(lb.shown_get(OpKind::NeutralBalance).is_some());
            assert!(matches!(
                lb.shown_get(OpKind::Retouch),
                Some(Op::Retouch(_))
            ));
        }
    }

    /// WI-14a: the version 3 point map runs crop, straighten and rotate back
    /// in that order.
    #[test]
    fn final_crop_points_map_to_the_source() {
        let base = Decoded {
            width: 40,
            height: 20,
            rgba: vec![0; 40 * 20 * 4],
            source: None,
        };
        let close =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        let none = EditStack::new();
        assert!(close(
            final_crop_to_source(&none, &base, 0.3, 0.7),
            (0.3, 0.7)
        ));
        let crop = CropRect {
            x: 0.5,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        };
        let cropped = EditStack::from_ops([Op::Crop(crop)]).unwrap();
        assert!(close(
            final_crop_to_source(&cropped, &base, 0.0, 0.0),
            (0.5, 0.0)
        ));
        // A straighten turns about the centre, so the centre stays put.
        let straight = EditStack::from_ops([Op::Straighten(10.0)]).unwrap();
        assert!(close(
            final_crop_to_source(&straight, &base, 0.5, 0.5),
            (0.5, 0.5)
        ));
        // A quarter turn matches the version 1 map when nothing else is set.
        let turned = EditStack::from_ops([Op::Rotate(Rotate::Cw90)]).unwrap();
        assert!(close(
            final_crop_to_source(&turned, &base, 0.25, 0.75),
            (0.75, 0.75)
        ));
        // Off the centre, the straighten moves the point.
        let off = final_crop_to_source(&straight, &base, 0.9, 0.5);
        assert!(!close(off, (0.9, 0.5)), "{off:?}");
    }

    /// WI-14b first step, the status half of
    /// `raw_default_export_succeeds_and_status_says_exif_not_carried`: a RAW
    /// export that keeps metadata says camera EXIF is not carried. A JPEG
    /// keeps the old notes.
    #[test]
    fn raw_export_status_says_exif_not_carried() {
        let raw = std::path::Path::new("/album/IMG_0001.CR3");
        let jpeg = std::path::Path::new("/album/IMG_0002.jpg");
        assert!(is_raw_photo(raw) && !is_raw_photo(jpeg));
        assert_eq!(
            export_note(is_raw_photo(raw), MetadataChoice::Keep),
            RAW_EXIF_NOT_CARRIED
        );
        assert!(RAW_EXIF_NOT_CARRIED.contains("camera EXIF is not carried"));
        assert_eq!(export_note(is_raw_photo(jpeg), MetadataChoice::Keep), "");
        assert_eq!(
            export_note(true, MetadataChoice::Strip),
            kept_note(MetadataChoice::Strip)
        );

        // The lightbox status line itself, for a RAW exported with Keep.
        let mut g = one_photo(HeldRecord::new(v3_record([Op::Exposure(0.5)])));
        g.config.entries[0].path = "IMG_0001.CR3".into();
        let _ = g.open(0);
        let serial = g.lightbox.as_ref().unwrap().serial;
        let _ = g.update(Message::ExportedReported(
            serial,
            Ok(ExportedFile::confirmed("IMG_0001-fotella.jpg".into())),
            MetadataChoice::Keep,
        ));
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(status.ends_with(RAW_EXIF_NOT_CARRIED), "{status}");

        // The album line counts the RAW photos that carried no EXIF.
        let _ = g.update(Message::AlbumDone(
            Batch::Album,
            vec![
                AlbumResult {
                    photo: "IMG_0001.CR3".into(),
                    metadata: MetadataChoice::Keep,
                    outcome: Ok("IMG_0001-fotella.jpg".into()),
                    durability: Durability::Confirmed,
                },
                AlbumResult {
                    photo: "b.jpg".into(),
                    metadata: MetadataChoice::Keep,
                    outcome: Ok("b-fotella.jpg".into()),
                    durability: Durability::Confirmed,
                },
            ],
        ));
        assert!(
            g.album_status
                .contains("1 RAW with camera EXIF not carried"),
            "{}",
            g.album_status
        );
    }

    /// WI-15: Straighten on a cropped version 1 photo moves the record to
    /// version 3 once, keeps the other ops, and says so once.
    #[test]
    fn straighten_on_a_cropped_v1_photo_migrates_once() {
        let crop = CropRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        };
        let store = HeldRecord::new(fotella_edit::StackRecord::V1(
            EditStack::from_ops([Op::Crop(crop), Op::Exposure(0.5)]).unwrap(),
        ));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        let _ = g.update(Message::Slide(OpKind::Straighten, 8.0));
        let _ = g.update(Message::Commit);
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(status.starts_with(PROMOTED_NOTE), "no note: {status}");
        assert!(matches!(store.held(), fotella_edit::StackRecord::V3(_)));
        assert_eq!(store.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
        assert_eq!(store.get(OpKind::Straighten), Some(Op::Straighten(8.0)));
        assert!(store.get(OpKind::Crop).is_some(), "the crop was kept");
        let lb = g.lightbox.as_ref().unwrap();
        assert!(
            lb.stack.is_err() && lb.v3().is_some(),
            "the lightbox edits version 3"
        );
        let _ = g.update(Message::Slide(OpKind::Straighten, 5.0));
        let _ = g.update(Message::Commit);
        let status = g.lightbox.as_ref().unwrap().status.clone();
        assert!(
            !status.contains(PROMOTED_NOTE),
            "the note came twice: {status}"
        );
        assert_eq!(store.get(OpKind::Straighten), Some(Op::Straighten(5.0)));
    }

    /// WI-14a acceptance: the colour swatches of Tint, Filtered B&W and
    /// Graduated Tint set the colour of an effect in force on a version 3
    /// record, and the colour is what a reopened gallery reads.
    #[test]
    fn v3_effect_colour_swatches_set_and_persist() {
        let colour = TINT_SWATCHES[3];
        let first = TINT_SWATCHES[0];
        let grad = GraduatedTint::new(first, 0.5, 0.5, 0.5, 0.5).unwrap();
        let store = HeldRecord::new(v3_record([
            Op::Tint(Tint::new(first, 0.5).unwrap()),
            Op::FilteredBw(FilteredBw::new(first, 0.5).unwrap()),
            Op::GraduatedTint(grad),
        ]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        let _ = g.update(Message::TintColour(colour));
        let _ = g.update(Message::FilterColour(colour));
        let _ = g.update(Message::GradColour(colour));
        let want = [
            Op::Tint(Tint::new(colour, 0.5).unwrap()),
            Op::FilteredBw(FilteredBw::new(colour, 0.5).unwrap()),
            Op::GraduatedTint(
                GraduatedTint::new(colour, 0.5, grad.shade(), grad.feather(), grad.split())
                    .unwrap(),
            ),
        ];
        for op in &want {
            assert_eq!(
                store.get(op.kind()).as_ref(),
                Some(op),
                "{:?} not saved",
                op.kind()
            );
        }
        drop(g);
        let mut again = one_photo(store.clone());
        let _ = again.open(0);
        let lb = again.lightbox.as_ref().unwrap();
        for op in &want {
            assert_eq!(
                lb.v3().and_then(|f| f.get(op.kind())).as_ref(),
                Some(op),
                "{:?} did not persist",
                op.kind()
            );
        }
    }

    /// Version 3 opens Crop, Straighten, Red-eye and Text.
    #[test]
    fn version_3_on_list_opens() {
        type Flag = fn(&Lightbox) -> bool;
        let tools: [(&str, Message, Flag); 4] = [
            ("crop", Message::CropTool(true), |lb| lb.crop.is_some()),
            ("straighten", Message::StraightenPanel(true), |lb| {
                lb.straighten
            }),
            ("red-eye", Message::RedEyeTool(true), |lb| lb.red_eye),
            ("text", Message::TextTool(true), |lb| lb.text_tool),
        ];
        for (name, m, flag) in tools {
            let store = HeldRecord::new(v3_record([Op::Exposure(0.5)]));
            let mut g = one_photo(store);
            let _ = g.open(0);
            g.lightbox.as_mut().unwrap().base = tiny_base();
            let _ = g.update(m);
            assert!(flag(g.lightbox.as_ref().unwrap()), "{name} did not open");
        }
    }

    /// The control report: version 3 enables the on list, the sliders, the
    /// picker and the auto fixes, and keeps Retouch off; version 2 keeps the
    /// tiles, the picker and the effect entries off.
    #[test]
    fn the_control_report_follows_the_record_version() {
        let why = |g: &Gallery, name: &str| {
            let lb = g.lightbox.as_ref().unwrap();
            g.edit_controls(lb)
                .into_iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("no control {name}"))
                .why
        };
        let mut g = one_photo(HeldRecord::new(v3_record([Op::Exposure(0.5)])));
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        for name in ["Crop", "Straighten", "Redeye", "Text", "Highlights"] {
            assert_eq!(why(&g, name), None, "{name} is on for version 3");
        }
        for name in ["Auto Contrast", "Auto Color", "Neutral Color Picker"] {
            assert_eq!(why(&g, name), None, "{name} is on for version 3 (WI-14a)");
        }
        assert!(why(&g, "Retouch").is_some(), "Retouch is off for version 3");

        let v2 = fotella_edit::StackRecord::V2(
            fotella_edit::FloatStack::from_ops([Op::Exposure(0.5)]).unwrap(),
        );
        let mut g = one_photo(HeldRecord::new(v2));
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = tiny_base();
        let mut off = vec![
            "Crop",
            "Straighten",
            "Redeye",
            "Text",
            "Retouch",
            "Auto Contrast",
            "Auto Color",
            "Neutral Color Picker",
        ];
        off.extend(EFFECTS.iter().map(|(n, _)| *n));
        for name in off {
            assert!(why(&g, name).is_some(), "{name} is off for version 2");
        }
    }

    /// A version 3 Soft Focus keeps its stored size, sharpness and centre when
    /// the amount slider moves, and a Tint keeps its colour.
    #[test]
    fn version_3_keeps_the_stored_effect_shape() {
        let soft = SoftFocus::new(0.4, 0.3, 0.7, 0.2, 0.6).unwrap();
        let store = HeldRecord::new(v3_record([Op::SoftFocus(soft)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::Slide(OpKind::SoftFocus, 0.6));
        let _ = g.update(Message::Commit);
        let want = SoftFocus::new(0.6, 0.3, 0.7, 0.2, 0.6).unwrap();
        assert_eq!(store.get(OpKind::SoftFocus), Some(Op::SoftFocus(want)));

        let tint = Tint::new([200, 100, 50], 0.4).unwrap();
        let store = HeldRecord::new(v3_record([Op::Tint(tint)]));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::Slide(OpKind::Tint, 0.7));
        let _ = g.update(Message::Commit);
        let want = Tint::new([200, 100, 50], 0.7).unwrap();
        assert_eq!(store.get(OpKind::Tint), Some(Op::Tint(want)));
    }

    /// After an undo on version 3 the learned shape is the one undone to.
    #[test]
    fn version_3_learns_the_shape_after_undo() {
        let first = SoftFocus::new(0.4, 0.3, 0.7, 0.2, 0.6).unwrap();
        let second = SoftFocus::new(0.4, 0.5, 0.2, 0.7, 0.3).unwrap();
        let mut stack = fotella_edit::FinalCropStack::from_ops([Op::SoftFocus(first)]).unwrap();
        stack.set(Op::SoftFocus(second)).unwrap();
        let store = HeldRecord::new(fotella_edit::StackRecord::V3(stack));
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::Undo);
        assert_eq!(store.get(OpKind::SoftFocus), Some(Op::SoftFocus(first)));
        let _ = g.update(Message::Slide(OpKind::SoftFocus, 0.6));
        let _ = g.update(Message::Commit);
        let want = SoftFocus::new(0.6, 0.3, 0.7, 0.2, 0.6).unwrap();
        assert_eq!(store.get(OpKind::SoftFocus), Some(Op::SoftFocus(want)));
    }

    /// A version 1 stack with a two kind group and a journal to undo it by.
    fn grouped_v1() -> fotella_edit::StackRecord {
        let mut s = EditStack::new();
        s.set_group([Op::Exposure(0.5), Op::Contrast(1.2)]).unwrap();
        assert!(!s.journal().is_empty());
        fotella_edit::StackRecord::V1(s)
    }

    /// A failed undo of a group, in the lightbox and in the library.
    #[test]
    fn a_failed_group_undo_names_the_edits() {
        // Lightbox: the candidate is held, and Retry lands it.
        let store = HeldRecord::new(grouped_v1());
        let mut g = one_photo(store.clone());
        let _ = g.open(0);
        store.fail(true);
        let _ = g.update(Message::Undo);
        let lb = g.lightbox.as_ref().unwrap();
        assert_eq!(
            lb.status,
            "Could not save the undo: disk full. Retry or Discard it"
        );
        assert!(lb.unsaved.is_some());
        store.fail(false);
        let _ = g.update(Message::RetrySave);
        assert!(g.lightbox.as_ref().unwrap().unsaved.is_none());
        assert!(store.ops().is_empty(), "the retry landed the undo");

        // Library: no lightbox, one photo selected.
        let store = HeldRecord::new(grouped_v1());
        let mut g = one_photo(store.clone());
        let _ = g.update(Message::Press(Press::Select(0)));
        store.fail(true);
        let _ = g.update(Message::Undo);
        assert_eq!(
            g.status,
            "Could not save the undo: disk full. The 2 edits were not kept"
        );
        store.fail(false);
        let _ = g.update(Message::Undo);
        assert_eq!(g.status, "Undid 2 edits on a.png");

        // A one kind step names its kind.
        let mut s = EditStack::new();
        s.set(Op::Exposure(0.5)).unwrap();
        let store = HeldRecord::new(fotella_edit::StackRecord::V1(s));
        let mut g = one_photo(store.clone());
        let _ = g.update(Message::Press(Press::Select(0)));
        store.fail(true);
        let _ = g.update(Message::Undo);
        assert_eq!(
            g.status,
            format!(
                "Could not save the undo: disk full. The {} change was not kept",
                OpKind::Exposure.key()
            )
        );
    }

    // Item i (a flagged V1 photo) is not written here: `refuse_history` is
    // `pub(crate)` in fotella-edit, so only a real sidecar can set the flag.

    /// Integration row clause 1: the lightbox's version 2 preview runs through
    /// the instrumented executor under the application's governor, and the
    /// backend report the user sees names that run. The lightbox's real render
    /// job runs over a real version 2 stack. Two pieces of evidence the report
    /// path does not write are held against it: the executor's own run counter,
    /// bracketed around the job, and the pixels of an independent execution of
    /// the same record over the same proxy, which must equal the pixels the
    /// stage shows. A report rebuilt from a version 1 stack has no run and is
    /// marked rebuilt, so it fails here.
    #[test]
    fn v2_preview_report_shows_the_executor_run_id_of_the_displayed_pixels() {
        use fotella_core::backend::{Provenance, Ran, REBUILT_FROM_V1_STACK};
        let record = fotella_edit::StackRecord::V2(
            fotella_edit::FloatStack::from_ops([
                Op::Exposure(0.6),
                Op::Contrast(1.3),
                Op::Sharpen(0.5),
            ])
            .unwrap(),
        );
        let mut g = one_photo(Arc::new(StoredVersion2(record.clone())));
        let governor = fotella_core::MemoryGovernor::new(64 << 20).unwrap();
        g.display = Some(crate::display::DisplayRuntime::new(
            crate::display::DisplayConfig {
                governor: governor.clone(),
                source: Arc::new(TwoDisplays),
                gpu: Err(NO_TEST_GPU.into()),
            },
        ));
        g.perf.backend = ComputeBackend::Gpu;
        let _ = g.open(0);
        let (w, h) = (96u32, 64u32);
        let base = Decoded {
            width: w,
            height: h,
            rgba: (0..w * h)
                .flat_map(|i| [(i % w * 2) as u8, (i / w * 3) as u8, 90, 255])
                .collect(),
            source: None,
        };
        let lb = g.lightbox.as_mut().unwrap();
        assert!(
            lb.stack.is_err(),
            "the version 1 stack stays off for a version 2 record, which lb.v2 holds"
        );
        lb.base = Some(Arc::new(base));

        let before = fotella_edit::last_run_id();
        let (serial, job) = g.render_job().expect("a render starts");
        let render = job();
        let run = fotella_edit::last_run_id();
        assert_eq!(
            run,
            before + 1,
            "the preview job ran the executor exactly once"
        );
        let proxy = render.proxy.clone().expect("the job built the stage proxy");
        let _ = g.update(Message::Rendered(serial, Some(Arc::new(render))));

        // The report the user sees: the settings panel's backend rows.
        let rows = g.backend_rows();
        println!("{rows:#?}");
        assert_eq!(g.render_nodes.provenance, Provenance::Executed, "{rows:#?}");
        assert_eq!(
            g.render_nodes.run,
            Some(run),
            "the record carries the executor's run: {rows:#?}"
        );
        assert_eq!(
            rows[0],
            format!("Preview run {run}: rows below as the version 2 executor recorded them"),
            "the user sees the executor's run identifier"
        );
        assert!(
            !rows.iter().any(|r| r == REBUILT_FROM_V1_STACK),
            "{rows:#?}"
        );
        g.render_nodes.check().unwrap();
        let names: Vec<_> = g.render_nodes.nodes.iter().map(|n| n.decl.name).collect();
        assert_eq!(
            names,
            [
                "Decode",
                "Exposure",
                "Contrast",
                "Sharpen",
                "Display transform"
            ],
            "{rows:#?}"
        );
        for n in &g.render_nodes.nodes[1..4] {
            assert!(!n.ran.is_gpu() && n.ran != Ran::CpuCanonical, "{}", n.row());
            assert!(
                n.row().contains("(fallback: "),
                "a GPU request on the CPU says why: {}",
                n.row()
            );
        }

        // The displayed pixels are that run's: an independent execution of the
        // same record over the same proxy gives the stage's hash.
        let mut source =
            fotella_image::tiled::Srgb8TileSource::new(proxy.width, proxy.height, &proxy.rgba)
                .unwrap();
        let work = fotella_edit::FloatWork {
            record: &record,
            source: &source,
            retained_bytes: 0,
            interactive: true,
            export: None,
            available_temporary_bytes: 0,
        };
        let plan = fotella_edit::plan_float_work(&work, &governor).unwrap();
        let source_id = g.lightbox.as_ref().unwrap().source_id;
        let done =
            fotella_edit::execute_plan(&record, &plan, &mut source, source_id, &governor, None)
                .unwrap();
        assert_ne!(
            done.nodes.run,
            Some(run),
            "every run has its own identifier"
        );
        let fotella_edit::Output::Image(leased) = done.output else {
            panic!("an interactive proxy plan renders a contiguous frame");
        };
        let want = leased.image().to_srgb8();
        drop(leased);
        assert_ne!(want, proxy.rgba, "the stack changes the pixels");
        assert_eq!(
            g.lightbox.as_ref().unwrap().hash,
            fnv1a(&want),
            "the stage shows the executor's pixels"
        );
        // The stage's display frame holds its lease while shown; closing the
        // Edit screen returns it, and the executor's leases are already back.
        let _ = g.close();
        let s = governor.snapshot();
        assert!(s.is_settled(), "the preview leaves no lease open: {s:?}");
    }

    /// A gallery over `n` photos that load no pixels and keep no edits.
    fn menu_gallery(n: usize) -> Gallery {
        Gallery::new(Config {
            title: String::new(),
            entries: (0..n)
                .map(|i| Entry {
                    path: format!("{i}.png").into(),
                    caption: format!("{i}.png"),
                })
                .collect(),
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(NoEdits),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        })
        .0
    }

    /// A1: with a menu-bar menu open, the pointer entering another title
    /// opens that menu instead; the click still toggles its own title.
    #[test]
    fn hovering_a_different_title_switches_the_open_menu() {
        let mut g = menu_gallery(0);
        let _ = g.update(Message::Menu(Some(MenuId::File)));
        let _ = g.update(Message::MenuHover(MenuId::Edit));
        assert_eq!(
            g.menu,
            Some(MenuId::Edit),
            "a hover on another title switches to it"
        );

        // The click still toggles: the open title closes on its own click.
        let _ = g.update(Message::Menu(Some(MenuId::File)));
        let _ = g.update(Message::Menu(Some(MenuId::File)));
        assert_eq!(g.menu, None);
    }

    /// A1: entering the open title keeps its menu open.
    #[test]
    fn hovering_the_open_title_keeps_it_open() {
        let mut g = menu_gallery(0);
        let _ = g.update(Message::Menu(Some(MenuId::Edit)));
        let _ = g.update(Message::MenuHover(MenuId::Edit));
        assert_eq!(
            g.menu,
            Some(MenuId::Edit),
            "a hover on the open title keeps it open"
        );
    }

    /// A1: with no menu open, hovering a title opens nothing.
    #[test]
    fn hovering_with_no_menu_open_opens_nothing() {
        let mut g = menu_gallery(0);
        let _ = g.update(Message::MenuHover(MenuId::Edit));
        assert_eq!(g.menu, None, "a hover with no menu open opens nothing");
    }

    /// A1: the toolbar gear is not a hover target, and its open menu
    /// ignores the menu bar's hover.
    #[test]
    fn hovering_is_ignored_for_the_gear_menu() {
        let mut g = menu_gallery(0);
        let _ = g.update(Message::Menu(Some(MenuId::Edit)));
        let _ = g.update(Message::MenuHover(MenuId::Settings));
        assert_eq!(g.menu, Some(MenuId::Edit), "the gear is not a hover target");

        let _ = g.update(Message::Menu(Some(MenuId::Settings)));
        assert_eq!(g.menu, Some(MenuId::Settings));
        let _ = g.update(Message::MenuHover(MenuId::File));
        assert_eq!(
            g.menu,
            Some(MenuId::Settings),
            "the gear's menu ignores the menu bar's hover"
        );
    }

    /// With a photo open and a menu open, Escape closes the menu and leaves
    /// the photo; a second Escape closes the photo; closing the photo by any
    /// path leaves no menu open.
    #[test]
    fn escape_closes_an_open_menu_before_the_photo() {
        let mut g = menu_gallery(1);
        let _ = g.open(0);
        assert!(g.lightbox.is_some());
        let _ = g.update(Message::Menu(Some(MenuId::File)));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert_eq!(g.menu, None, "Escape closes the menu");
        assert!(g.lightbox.is_some(), "and leaves the photo open");
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(
            g.lightbox.is_none(),
            "with no menu open, Escape closes the photo"
        );

        let _ = g.open(0);
        let _ = g.update(Message::Menu(Some(MenuId::View)));
        let _ = g.update(Message::Close);
        assert!(g.lightbox.is_none());
        assert_eq!(g.menu, None, "the close path clears the menu");
    }

    /// The labels of `menu`'s enabled items, in order.
    fn enabled_items(g: &Gallery, menu: MenuId) -> Vec<(usize, String)> {
        g.menu_entries(menu)
            .into_iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                shell::MenuEntry::Item(label, Some(_), _, _) => Some((i, label)),
                _ => None,
            })
            .collect()
    }

    /// A2: F10 opens File with its first enabled item highlighted; Up and
    /// Down walk only the enabled items and wrap; Left and Right move along
    /// the menu bar and wrap; Enter picks the highlighted item.
    #[test]
    fn the_keyboard_walks_the_menus_and_skips_disabled_items() {
        let key = |n| press(Key::Named(n), false);
        let mut g = menu_gallery(0);
        let _ = g.update(key(Named::F10));
        assert_eq!(g.menu, Some(MenuId::File));
        // With no photos, File's enabled items are New Album, File Types, the
        // metadata choice and Exit.
        let live = enabled_items(&g, MenuId::File);
        let labels: Vec<&str> = live
            .iter()
            .map(|(_, l)| l.trim_start_matches('\u{2713}').trim())
            .collect();
        assert_eq!(
            labels,
            [
                "New Album...",
                "File Types...",
                "Keep Metadata on Export",
                "Quit"
            ]
        );
        assert_eq!(
            g.menu_cursor,
            Some(live[0].0),
            "the first enabled item, past the disabled ones"
        );
        let _ = g.update(key(Named::ArrowDown));
        assert_eq!(g.menu_cursor, Some(live[1].0));
        let _ = g.update(key(Named::ArrowDown));
        assert_eq!(g.menu_cursor, Some(live[2].0));
        let _ = g.update(key(Named::ArrowDown));
        assert_eq!(g.menu_cursor, Some(live[3].0));
        let _ = g.update(key(Named::ArrowDown));
        assert_eq!(g.menu_cursor, Some(live[0].0), "Down wraps to the top");
        let _ = g.update(key(Named::ArrowUp));
        assert_eq!(g.menu_cursor, Some(live[3].0), "Up wraps to the bottom");
        let _ = g.update(key(Named::ArrowUp));
        assert_eq!(g.menu_cursor, Some(live[2].0));

        // Enter picks the highlighted item and closes the menu.
        let before = g.keep_metadata;
        let _ = g.update(key(Named::Enter));
        assert_eq!(
            g.keep_metadata, !before,
            "Enter ran Keep Metadata on Export"
        );
        assert_eq!((g.menu, g.menu_cursor), (None, None));

        // Left from File wraps to Help; Right comes back to File.
        let _ = g.update(key(Named::F10));
        let _ = g.update(key(Named::ArrowLeft));
        assert_eq!(g.menu, Some(MenuId::Help));
        let help = enabled_items(&g, MenuId::Help);
        assert_eq!(g.menu_cursor, help.first().map(|(i, _)| *i));
        let _ = g.update(key(Named::ArrowRight));
        let _ = g.update(key(Named::ArrowRight));
        assert_eq!(g.menu, Some(MenuId::Edit));
        // A menu with nothing enabled highlights nothing, and Enter does nothing.
        if enabled_items(&g, MenuId::Edit).is_empty() {
            assert_eq!(g.menu_cursor, None);
            let _ = g.update(key(Named::Enter));
            assert_eq!(g.menu, Some(MenuId::Edit));
        }
        let _ = g.update(key(Named::Escape));
        assert_eq!(g.menu, None);
    }

    /// The scripted control report and the Basic Fixes tiles agree: with a
    /// decoded photo, Crop and Straighten are live in both.
    #[test]
    fn the_control_report_lists_crop_and_straighten_as_the_tiles_draw_them() {
        let mut g = menu_gallery(1);
        let _ = g.open(0);
        g.lightbox.as_mut().unwrap().base = Some(Arc::new(Decoded {
            width: 4,
            height: 4,
            rgba: vec![128; 4 * 4 * 4],
            source: None,
        }));
        let lb = g.lightbox.as_ref().unwrap();
        assert!(lb.stack.is_ok());
        let controls = g.edit_controls(lb);
        for name in ["Crop", "Straighten"] {
            let c = controls.iter().find(|c| c.name == name).unwrap();
            assert_eq!(c.why, None, "{name} is enabled, as its tile is");
        }
    }

    /// A press of `key` with Command (Cmd on macOS, Ctrl elsewhere) and
    /// optionally Shift.
    fn chord(c: &str, shift: bool) -> Message {
        let mut m = keyboard::Modifiers::COMMAND;
        if shift {
            m |= keyboard::Modifiers::SHIFT;
        }
        Message::Key(keyboard::Event::KeyPressed {
            modified_key: Key::Character(c.into()),
            key: Key::Character(c.into()),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: m,
            text: None,
            repeat: false,
        })
    }

    /// Every menu, in menu-bar order and then the gear's.
    const ALL_MENUS: [MenuId; 9] = [
        MenuId::File,
        MenuId::Edit,
        MenuId::View,
        MenuId::Folder,
        MenuId::Picture,
        MenuId::Create,
        MenuId::Tools,
        MenuId::Help,
        MenuId::Settings,
    ];

    /// No two rows of the command table share a shortcut, and every row
    /// has one.
    #[test]
    fn no_two_commands_share_a_shortcut() {
        let mut seen = Vec::new();
        for c in &commands::COMMANDS {
            assert!(!c.keys.is_empty(), "{} has no key", c.label);
            for k in c.keys {
                assert!(!seen.contains(k), "{} reuses {}", c.label, k.text());
                seen.push(*k);
            }
        }
    }

    /// The two flip commands are in the table with the Picasa keys, listed in
    /// the shortcuts window, and sit in the Picture menu beside Rotate.
    #[test]
    fn the_flip_commands_are_in_the_table_and_the_picture_menu() {
        for (label, key) in [("Flip Horizontal", "H"), ("Flip Vertical", "V")] {
            let row = commands::COMMANDS
                .iter()
                .find(|c| c.label == label)
                .unwrap_or_else(|| panic!("{label} has no row"));
            assert!(row.bound);
            assert_eq!(
                row.keys[0].text(),
                format!("{}{}{key}", commands::COMMAND_KEY, commands::SHIFT_KEY)
            );
            assert!(commands::listed().iter().any(|(_, l, _)| *l == label));
        }
        let g = menu_gallery(1);
        let labels: Vec<String> = g
            .menu_entries(MenuId::Picture)
            .into_iter()
            .filter_map(|e| match e {
                shell::MenuEntry::Item(l, ..) => Some(l),
                _ => None,
            })
            .collect();
        let at = |l: &str| labels.iter().position(|x| x == l).unwrap();
        assert_eq!(at("Flip Horizontal"), at("Rotate Counter-Clockwise") + 1);
        assert_eq!(at("Flip Vertical"), at("Flip Horizontal") + 1);
    }

    /// A3: no menu label carries shortcut text of its own; every shortcut a
    /// menu prints comes from the command table's row for that item, in
    /// both screens.
    #[test]
    fn every_printed_shortcut_comes_from_the_table() {
        let mut g = menu_gallery(1);
        for in_edit in [false, true] {
            if in_edit {
                let _ = g.open(0);
            } else {
                g.selected = Some(0);
            }
            for menu in ALL_MENUS {
                for e in g.menu_entries(menu) {
                    let shell::MenuEntry::Item(label, _, _, keys) = e else {
                        continue;
                    };
                    assert!(
                        !label.trim_start().contains("    "),
                        "{label:?} still carries inline shortcut text"
                    );
                    if let Some(k) = keys {
                        let row = commands::COMMANDS
                            .iter()
                            .find(|c| c.keys.first() == Some(&k))
                            .unwrap_or_else(|| panic!("{label:?} prints {} from no row", k.text()));
                        let bare = label.trim_start_matches('\u{2713}').trim();
                        assert!(
                            bare == row.label || row.id == commands::Cmd::MarkStrip,
                            "{label:?} prints {}'s key",
                            row.label
                        );
                    }
                }
            }
        }
    }

    /// E2: the bound rows run their command from the keyboard: Cmd+Z undoes
    /// and Cmd+Shift+Z redoes through the same history the menu reads, M
    /// marks the current photo in both screens, and Cmd+W closes the photo.
    #[test]
    fn bound_shortcuts_run_their_commands() {
        let mut g = menu_gallery(2);
        g.selected = Some(1);
        let _ = g.update(press(Key::Character("m".into()), false));
        assert!(g.strip[1], "M marks the selected photo");
        let _ = g.open(1);
        let _ = g.update(press(Key::Character("m".into()), false));
        assert!(
            !g.strip[1],
            "M works on the open photo too, as its menu item does"
        );

        // Undo and Redo dispatch exactly what their menu items would.
        for (c, shift, id) in [
            ("z", false, commands::Cmd::Undo),
            ("z", true, commands::Cmd::Redo),
            ("y", false, commands::Cmd::Redo),
        ] {
            let row = commands::find(
                &Key::Character(c.into()),
                if shift {
                    keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT
                } else {
                    keyboard::Modifiers::COMMAND
                },
            );
            assert_eq!(row.map(|r| r.id), Some(id));
            let _ = g.update(chord(c, shift));
        }

        assert!(g.lightbox.is_some());
        let _ = g.update(chord("w", false));
        assert!(g.lightbox.is_none(), "Cmd+W closes the open photo");
        assert!(
            !g.exit_issued,
            "Cmd+W on Edit returns to Library without quitting"
        );
        let (label, on, _) = g.command(commands::Cmd::ClosePhoto);
        assert_eq!(label, "Close Window");
        assert!(
            matches!(on, Some(Message::Exit)),
            "in Library mode, Cmd+W closes the window"
        );

        assert!(
            matches!(g.command(commands::Cmd::Quit).1, Some(Message::Exit)),
            "Cmd+Q runs Exit"
        );
        assert!(matches!(
            g.command(commands::Cmd::FocusSearch).1,
            Some(Message::FocusSearch)
        ));
        assert_eq!(
            g.update(chord("f", false)).units(),
            1,
            "Cmd+F returns the focus task"
        );
        let _ = g.open(0);
        assert!(
            g.command(commands::Cmd::FocusSearch).1.is_none(),
            "the Edit screen has no search field"
        );
        assert_eq!(g.update(chord("f", false)).units(), 0);
    }

    /// B1 and E2: Select All is bound and live; Cmd+A selects every photo
    /// the grid shows, which a search narrows, and the grid outlines each.
    /// In the Edit screen it is disabled with its reason.
    /// Invert Selection is bound too, and off in the Edit screen with its reason.
    #[test]
    fn select_all_selects_every_shown_photo() {
        let mut g = menu_gallery(12);
        g.selected = Some(1);
        assert!(commands::command_row(commands::Cmd::SelectAll).bound);
        assert!(matches!(
            g.command(commands::Cmd::SelectAll).1,
            Some(Message::SelectAll)
        ));
        let _ = g.update(chord("a", false));
        assert_eq!(g.selected_set(), (0..12).collect::<Vec<_>>());
        assert_eq!(g.selected, Some(1), "the focused photo stays focused");
        assert!(
            (0..12).all(|p| g.chosen(p)),
            "every shown cell carries the outline"
        );

        // A search narrows what is shown, and Select All selects only that.
        let _ = g.update(Message::Search("1".into()));
        assert_eq!(
            g.selected_set(),
            vec![1, 10, 11],
            "hidden photos leave the set"
        );
        let _ = g.update(Message::Deselect);
        let _ = g.update(Message::Pick(Box::new(Message::SelectAll)));
        assert_eq!(g.selected_set(), vec![1, 10, 11]);
        assert_eq!(
            g.selected,
            Some(1),
            "with no focus, the first shown is focused"
        );

        let _ = g.open(1);
        let (_, on, why) = g.command(commands::Cmd::SelectAll);
        assert!(on.is_none());
        assert_eq!(why, "Go back to the library first");
        let (_, on, why) = g.command(commands::Cmd::InvertSelection);
        assert!(on.is_none() && commands::command_row(commands::Cmd::InvertSelection).bound);
        assert_eq!(why, "Go back to the library first");
        assert!(commands::command_row(commands::Cmd::AddFile).bound);
        assert!(commands::command_row(commands::Cmd::Print).bound);
        let listed: Vec<&str> = commands::listed().into_iter().map(|(_, l, _)| l).collect();
        assert!(listed.contains(&"Add File to Library..."));
        assert!(listed.contains(&"Print..."));
        let unbound: Vec<commands::Cmd> = commands::COMMANDS
            .iter()
            .filter(|c| !c.bound)
            .map(|c| c.id)
            .collect();
        assert!(
            unbound.is_empty(),
            "expected no unbound commands: {unbound:?}"
        );
        // Every unbound row is disabled whatever the state.
        for c in commands::COMMANDS.iter().filter(|c| !c.bound) {
            assert!(
                g.command(c.id).1.is_none(),
                "{} is unbound but enabled",
                c.label
            );
        }
    }

    /// The modifiers changing, as the keyboard listener reports them.
    fn modifiers(m: keyboard::Modifiers) -> Message {
        Message::Key(keyboard::Event::ModifiersChanged(m))
    }

    /// B1: a Shift-click selects every shown photo from the last plain
    /// click to the clicked one, either way, and focuses the clicked one; a
    /// plain click goes back to one photo.
    #[test]
    fn shift_click_selects_a_range() {
        let mut g = menu_gallery(6);
        let _ = g.update(Message::Press(Press::Select(1)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(4)));
        assert_eq!(g.selected_set(), vec![1, 2, 3, 4]);
        assert_eq!(g.selected, Some(4));
        assert!(g.chosen(2) && !g.chosen(5));
        // The range runs from the same anchor, back past it.
        let _ = g.update(Message::Press(Press::Select(0)));
        assert_eq!(g.selected_set(), vec![0, 1]);
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
        let _ = g.update(Message::Press(Press::Select(3)));
        assert_eq!(g.selected_set(), vec![3]);
        assert!(!g.chosen(3), "one photo carries the focus outline only");
    }

    /// B1: Edit > Clear Selection empties a range selection, and is then
    /// disabled with its reason.
    #[test]
    fn clear_selection_empties_the_selection() {
        let mut g = menu_gallery(5);
        let _ = g.update(Message::Press(Press::Select(0)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(3)));
        assert_eq!(g.selected_set().len(), 4);
        let clear = |g: &Gallery| {
            g.menu_entries(MenuId::Edit)
                .into_iter()
                .find_map(|e| match e {
                    shell::MenuEntry::Item(l, on, why, _) if l == "Clear Selection" => {
                        Some((on, why))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let (on, _) = clear(&g);
        let _ = g.update(Message::Pick(Box::new(
            on.expect("Clear Selection is live"),
        )));
        assert!(g.selected_set().is_empty() && g.selection.is_empty());
        assert_eq!(g.selected, None);
        assert!(g.tray().is_empty());
        let (on, why) = clear(&g);
        assert!(on.is_none());
        assert_eq!(why, "Nothing is selected");
    }

    /// B1: a two-photo selection reaches the tray's export, which a single
    /// selection fed one photo: both go out in one batch. Hold, the strip
    /// mark, and Picture > Rotate take both too; the library's Undo, which
    /// acts on one photo's history, is disabled with its reason.
    #[test]
    fn a_two_photo_selection_reaches_the_tray_export() {
        let mut g = menu_gallery(4);
        let _ = g.update(Message::Press(Press::Select(1)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(2)));
        assert_eq!(g.tray(), vec![1, 2]);
        let export = g
            .menu_entries(MenuId::File)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, _, _) if l == "Export Picture to Folder..." => on,
                _ => None,
            })
            .expect("Export Picture to Folder is live");
        // E9: the menu command opens the Export dialog; the tray export
        // itself is still the direct `ExportTray` message.
        assert!(matches!(
            export,
            Message::ExportDialog(ExportDialogMsg::Open)
        ));
        let _ = g.update(Message::Pick(Box::new(export)));
        assert_eq!(
            g.export_dialog.as_ref().map(|d| d.targets.clone()),
            Some(vec![1, 2]),
            "the dialog is for both photos"
        );
        let _ = g.update(Message::ExportDialog(ExportDialogMsg::Cancel));
        let _ = g.update(Message::ExportTray);
        assert_eq!(g.album_status, "Exporting 2 from the tray");

        let _ = g.update(press(Key::Character("m".into()), false));
        assert_eq!(g.strip, vec![false, true, true, false], "M marks both");
        let _ = g.update(Message::Hold);
        assert_eq!(g.held, vec![1, 2], "Hold holds both");

        let (_, on, why) = g.command(commands::Cmd::Undo);
        assert!(on.is_none());
        assert_eq!(why, ONE_AT_A_TIME);
        let rotate_cw = g
            .menu_entries(MenuId::Picture)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, why, _) if l == "Rotate Clockwise" => Some((on, why)),
                _ => None,
            })
            .unwrap();
        assert!(matches!(
            rotate_cw.0,
            Some(Message::BatchEdit(BatchEditMsg::Run(BatchCmd::RotateCw)))
        ));
        assert_eq!(rotate_cw.1, "");
        let rotate_ccw = g
            .menu_entries(MenuId::Picture)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, why, _) if l == "Rotate Counter-Clockwise" => {
                    Some((on, why))
                }
                _ => None,
            })
            .unwrap();
        assert!(matches!(
            rotate_ccw.0,
            Some(Message::BatchEdit(BatchEditMsg::Run(BatchCmd::RotateCcw)))
        ));
        assert_eq!(rotate_ccw.1, "");
        let _ = g.update(Message::Rotate(RotateDir::Right));
        assert_eq!(g.turns, vec![0; 4], "a stray Rotate message turns nothing");
    }

    /// The live File > Export Picture to Folder message, if it is live.
    fn export_entry(g: &Gallery) -> Option<Message> {
        g.menu_entries(MenuId::File)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, _, _) if l == "Export Picture to Folder..." => on,
                _ => None,
            })
    }

    /// B1 fix, the verifier's case: select 1 through 4 and search `1`. The
    /// search hides the focused photo 4, so the focus moves to the shown
    /// selection's first photo, and the tray, Hold, the Mark Strip, Edit
    /// View and Enter all act on photo 1 alone, which is what is shown.
    #[test]
    fn a_search_that_hides_the_focus_moves_every_target_to_the_shown_selection() {
        let mut g = menu_gallery(6);
        let _ = g.update(Message::Press(Press::Select(1)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(4)));
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
        let _ = g.update(Message::Search("1".into()));
        assert_eq!(g.shown, vec![1]);
        assert_eq!(
            g.selected_set(),
            vec![1],
            "the stated selection is the shown one"
        );
        assert_eq!(g.selected, Some(1));
        assert_eq!(g.tray(), vec![1], "the tray export takes the shown photo");
        let _ = g.update(Message::Pick(Box::new(
            export_entry(&g).expect("export is live"),
        )));
        assert_eq!(
            g.export_dialog.as_ref().map(|d| d.targets.clone()),
            Some(vec![1]),
            "the dialog takes the shown photo"
        );
        let _ = g.update(Message::ExportDialog(ExportDialogMsg::Cancel));
        let _ = g.update(Message::ExportTray);
        assert_eq!(g.album_status, "Exporting 1 from the tray");
        let _ = g.update(press(Key::Character("m".into()), false));
        assert_eq!(
            g.strip,
            vec![false, true, false, false, false, false],
            "M marks 1 only"
        );
        let _ = g.update(Message::Hold);
        assert_eq!(g.held, vec![1], "Hold holds 1 only");
        assert!(matches!(
            g.command(commands::Cmd::EditView).1,
            Some(Message::Edit(1))
        ));
        let _ = g.update(press(Key::Named(Named::Enter), false));
        assert_eq!(
            g.lightbox.as_ref().map(|lb| lb.index),
            Some(1),
            "Enter opens 1"
        );
    }

    /// B1 fix: a search that hides the focus and every selected photo
    /// leaves nothing selected, and every photo command is disabled with
    /// its reason instead of acting on the hidden photo.
    #[test]
    fn a_search_that_hides_the_whole_selection_disables_every_photo_command() {
        let mut g = menu_gallery(6);
        let _ = g.update(Message::Press(Press::Select(2)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(4)));
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
        let _ = g.update(Message::Search("1".into()));
        assert_eq!((g.selected, g.selected_set()), (None, Vec::new()));
        assert!(g.tray().is_empty() && export_entry(&g).is_none());
        let (_, on, why) = g.command(commands::Cmd::MarkStrip);
        assert!(on.is_none());
        assert_eq!(why, "Select a photo first");
        let (_, on, why) = g.command(commands::Cmd::EditView);
        assert!(on.is_none());
        assert_eq!(why, "Select a photo first");
        let _ = g.update(press(Key::Character("m".into()), false));
        let _ = g.update(Message::Hold);
        let _ = g.update(press(Key::Named(Named::Enter), false));
        assert_eq!(g.strip, vec![false; 6]);
        assert!(g.held.is_empty() && g.lightbox.is_none());

        // A plain single focus the search hides goes the same way.
        let _ = g.update(Message::ShowAll);
        let _ = g.update(Message::Press(Press::Select(3)));
        let _ = g.update(Message::Search("1".into()));
        assert_eq!(g.selected, None);
        let _ = g.update(press(Key::Named(Named::Enter), false));
        assert!(g.lightbox.is_none(), "Enter opens nothing hidden");
    }

    /// A gallery of `n` photos whose grid is `width` wide and `rows` rows
    /// of thumbnails tall, scrolled to the top.
    fn laid_out(n: usize, width: f32, rows: f32) -> Gallery {
        let mut g = menu_gallery(n);
        let height = g.layout().spec.row_height() * rows;
        let _ = g.update(Message::Visible(Visible {
            width,
            top: 0.0,
            height,
        }));
        g
    }

    /// B4: Home selects the first shown photo and End the last; Page Down
    /// and Page Up move by the rows the viewport shows, keeping the column,
    /// and stop at either end.
    #[test]
    fn home_end_and_page_keys_move_by_their_stated_amount() {
        // 5 columns of 160 + 8, and two and a half rows on screen: a page is 2 rows.
        let mut g = laid_out(40, 5.0 * 168.0 - 8.0, 2.5);
        assert_eq!(g.layout().columns(g.visible.width), 5);
        assert_eq!(g.page_rows(), 2);
        let key = |g: &mut Gallery, k: Named| {
            let _ = g.update(press(Key::Named(k), false));
            g.selected
        };
        assert_eq!(key(&mut g, Named::End), Some(39));
        assert_eq!(key(&mut g, Named::Home), Some(0));
        assert_eq!(key(&mut g, Named::PageDown), Some(10), "two rows of five");
        assert_eq!(key(&mut g, Named::ArrowRight), Some(11));
        assert_eq!(key(&mut g, Named::PageDown), Some(21), "the column is kept");
        assert_eq!(key(&mut g, Named::PageUp), Some(11));
        assert_eq!(key(&mut g, Named::PageUp), Some(1));
        assert_eq!(key(&mut g, Named::PageUp), Some(1), "the top row stays put");
        let _ = key(&mut g, Named::End);
        assert_eq!(
            key(&mut g, Named::PageDown),
            Some(39),
            "the last row stays put"
        );
        // In the Edit screen the four keys leave the photo alone.
        let _ = g.open(5);
        for k in [Named::Home, Named::End, Named::PageUp, Named::PageDown] {
            assert_eq!(key(&mut g, k), Some(5), "{k:?}");
        }
    }

    /// B4: after each of the four keys the selected photo is wholly inside
    /// the grid's viewport, as the grid culls and draws it.
    #[test]
    fn the_selected_photo_is_visible_after_each_page_key() {
        let mut g = laid_out(40, 5.0 * 168.0 - 8.0, 2.5);
        for k in [
            Named::End,
            Named::PageUp,
            Named::PageUp,
            Named::Home,
            Named::PageDown,
            Named::PageDown,
        ] {
            let _ = g.update(press(Key::Named(k), false));
            assert!(
                g.selected_visible(),
                "{k:?}: {:?} at top {}",
                g.selected,
                g.visible.top
            );
        }
        let _ = g.update(press(Key::Named(Named::End), false));
        assert!(g.visible.top > 0.0, "End scrolled the grid down");
        let _ = g.update(press(Key::Named(Named::Home), false));
        assert_eq!(g.visible.top, 0.0, "Home scrolled it back to the top");
    }

    /// The `pointer` line's `key=value` fields.
    fn pointer_fields(g: &Gallery) -> std::collections::HashMap<String, String> {
        g.pointer_line()
            .split_whitespace()
            .skip(2)
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    /// The grid's content width as the library body lays it out: the
    /// window less the rail, the divider (`pad * 0.6` and a hairline) and
    /// the scrollable's gutter padding on both sides (shell.rs `body`,
    /// `grid_area`).
    fn drawn_grid_width(g: &Gallery) -> f32 {
        let m = &g.metrics;
        g.window.width - g.rail_width() - m.pad * 0.6 - m.hairline - 2.0 * m.gutter
    }

    /// Pointer-proof fix: the `pointer` report's thumbnail points are the
    /// first four cells of the grid the window draws, even before the grid
    /// has reported its width. The first report of a run comes straight
    /// after Back, before any frame, and it placed every thumbnail in one
    /// column, so the script's "second thumbnail" press landed on position
    /// 4 and its fourth fell below the window.
    #[test]
    fn the_pointer_report_places_thumbnails_on_the_drawn_grid() {
        let mut g = menu_gallery(60);
        let _ = g.update(Message::Resized(Size::new(1000.0, 700.0)));
        assert_eq!(g.visible.width, 0.0, "no width reported yet, as after Back");
        let width = drawn_grid_width(&g);
        let layout = g.layout();
        assert_eq!(
            layout.columns(width),
            4,
            "a 1000-point window draws 4 columns"
        );
        let m = &g.metrics;
        let top = m.menu_h + m.toolbar_h + 2.0 * m.hairline;
        let left = g.content_x();
        let f = pointer_fields(&g);
        let thumbs: Vec<(f32, f32)> = f["thumbs"]
            .split(';')
            .map(|s| {
                let (x, y) = s.split_once(':').unwrap();
                (x.parse().unwrap(), y.parse().unwrap())
            })
            .collect();
        assert_eq!(thumbs.len(), 4);
        for (k, &(x, y)) in thumbs.iter().enumerate() {
            assert!(y < g.window.height, "thumb {k} at {y} is inside the window");
            assert_eq!(
                layout.item_at(width, x - left, y - top),
                Some(k),
                "thumb {k} at ({x},{y})"
            );
        }
        // The script's thumb-menu check: a right press at the second point
        // targets the second thumbnail, and the report says so.
        let (x, y) = thumbs[1];
        let p = layout.item_at(width, x - left, y - top).unwrap();
        let _ = g.update(Message::Press(Press::Context(p, iced::Point::new(x, y))));
        assert_eq!(pointer_fields(&g)["target"], "thumb:1");
    }

    /// Pointer-proof fix: with a search that matches nothing, the reported
    /// `empty_at` point lies on the empty state's action button. The grid
    /// area puts the "Showing ..." banner above the empty state (shell.rs
    /// `grid_area`), so the state is centred in the space under it. Heights
    /// follow iced's default 1.3 line height: the banner is a row of body
    /// text and a button padded `pad * 0.25` top and bottom, in a container
    /// padded `pad * 0.5`; the state is the message, `pad * 2` spacing, then
    /// the button.
    #[test]
    fn the_empty_action_point_lies_on_the_button_under_the_search_banner() {
        let mut g = menu_gallery(6);
        let _ = g.update(Message::Resized(Size::new(1000.0, 700.0)));
        let _ = g.update(Message::Search("zzz".into()));
        let f = pointer_fields(&g);
        assert_eq!(f["empty"], "Clear_the_Search");
        let (ex, ey) = {
            let (x, y) = f["empty_at"].split_once(':').unwrap();
            (x.parse::<f32>().unwrap(), y.parse::<f32>().unwrap())
        };
        let m = &g.metrics;
        let line = m.text.body * 1.3;
        let button_h = line + m.pad * 0.5;
        let banner_h = button_h + m.pad;
        let area_top = m.menu_h + m.toolbar_h + 2.0 * m.hairline + banner_h;
        let area_bottom = g.window.height - m.strip_h - m.tray_h;
        let state_h = line + m.pad * 2.0 + button_h;
        let button_top = area_top + (area_bottom - area_top - state_h) / 2.0 + line + m.pad * 2.0;
        assert!(
            ey > button_top && ey < button_top + button_h,
            "empty_at y {ey} misses the button {button_top}..{}",
            button_top + button_h
        );
        let area_left = g.content_x() - m.gutter;
        let centre = area_left + (g.window.width - area_left) / 2.0;
        assert!(
            (ex - centre).abs() < 0.5,
            "empty_at x {ex}, the area's centre {centre}"
        );
    }

    /// A9: a right press opens a menu for a thumbnail, a folder's header
    /// band and a folder's rail row; every entry is the command table's row
    /// with its label, shortcut and state; an entry with no complete path is
    /// disabled with a reason; a live entry runs and closes the menu.
    #[test]
    fn right_click_menus_open_for_thumbnails_folder_headers_and_rail_rows() {
        let mut g = menu_gallery(3);
        let at = iced::Point::new(120.0, 240.0);
        let check = |g: &Gallery, ids: &[Option<commands::Cmd>], folder: bool| {
            let menu = g.menu.expect("a menu is open");
            let entries = g.menu_entries(menu);
            // A folder menu ends with a separator and Hide Folder (E15);
            // a photo context menu ends with a separator and Add to Album...
            assert_eq!(entries.len(), ids.len() + 2);
            assert!(matches!(&entries[ids.len()], shell::MenuEntry::Sep));
            if folder {
                assert!(matches!(
                    &entries[ids.len() + 1],
                    shell::MenuEntry::Item(l, _, _, _) if l == "Hide Folder"
                ));
            } else {
                assert!(matches!(
                    &entries[ids.len() + 1],
                    shell::MenuEntry::Item(l, _, _, _) if l == "Add to Album..."
                ));
            }
            for (e, id) in entries.into_iter().zip(ids) {
                match (e, id) {
                    (shell::MenuEntry::Sep, None) => {}
                    (shell::MenuEntry::Item(label, on, why, keys), Some(id)) => {
                        let (l, o, w) = if folder {
                            g.folder_command(*id, 0)
                        } else {
                            g.command(*id)
                        };
                        assert_eq!(
                            (label.as_str(), on.is_some(), why),
                            (l.as_str(), o.is_some(), w)
                        );
                        assert_eq!(keys, commands::command_row(*id).keys.first().copied());
                        assert!(
                            on.is_some() || !why.is_empty(),
                            "{label} is disabled with no reason"
                        );
                    }
                    _ => panic!("entry and table disagree"),
                }
            }
            let _ = g.view();
        };

        let _ = g.update(Message::Press(Press::Context(2, at)));
        assert_eq!(g.menu, Some(MenuId::Context(ContextTarget::Thumb(2))));
        assert_eq!(
            (g.selected, g.context_at),
            (Some(2), at),
            "the clicked photo is selected"
        );
        check(&g, commands::PHOTO_CONTEXT, false);
        let delete = g.command(commands::Cmd::DeleteFromDisk);
        if cfg!(any(target_os = "macos", target_os = "linux", windows)) {
            assert!(
                matches!(delete.1, Some(Message::TrashAsk(ref t)) if *t == vec![2]),
                "{delete:?}"
            );
        } else {
            // Moving to the Trash is macOS and Linux only in this build: the
            // entry is present but disabled, with its reason.
            assert!(delete.1.is_none(), "{delete:?}");
            assert_eq!(delete.2, desk::NO_TRASH_REASON);
        }
        // Left and Right do not walk a right-click menu onto the menu bar.
        let _ = g.update(press(Key::Named(Named::ArrowRight), false));
        assert_eq!(g.menu, Some(MenuId::Context(ContextTarget::Thumb(2))));
        let _ = g.update(Message::MenuHover(MenuId::File));
        assert_eq!(g.menu, Some(MenuId::Context(ContextTarget::Thumb(2))));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert_eq!(g.menu, None);

        let _ = g.update(Message::Press(Press::HeaderContext(0, at)));
        assert_eq!(
            g.menu,
            Some(MenuId::Context(ContextTarget::FolderHeader(0)))
        );
        check(&g, commands::FOLDER_CONTEXT, true);

        let _ = g.update(Message::RailContext(0));
        assert_eq!(g.menu, Some(MenuId::Context(ContextTarget::RailRow(0))));
        assert_eq!(g.context_at.x, g.rail_width(), "beside the rail row");
        check(&g, commands::FOLDER_CONTEXT, true);

        // A right press on a photo in a range keeps the range; a live entry
        // runs what its menu-bar item runs and closes the menu.
        let _ = g.update(Message::Press(Press::Select(0)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(2)));
        let _ = g.update(Message::Press(Press::Context(1, at)));
        assert_eq!((g.selected_set(), g.selected), (vec![0, 1, 2], Some(1)));
        let edit = g
            .menu_entries(g.menu.unwrap())
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, _, _) if l.trim() == "Edit View" => on,
                _ => None,
            })
            .expect("Edit View is live");
        let _ = g.update(Message::Pick(Box::new(edit)));
        assert_eq!(
            (g.menu, g.lightbox.as_ref().map(|lb| lb.index)),
            (None, Some(1))
        );
    }

    /// A9 fix: a folder's right-click menu gives folder reasons for Locate on
    /// Disk from its header band and its rail row alike, while the thumbnail
    /// menu keeps the photo reasons; labels and shortcuts are the table's in both.
    #[test]
    fn folder_menus_give_folder_reasons() {
        let mut g = menu_gallery(3);
        let at = iced::Point::new(120.0, 240.0);
        let reasons = |g: &Gallery| -> Vec<(String, bool, &'static str)> {
            g.menu_entries(g.menu.expect("a menu is open"))
                .into_iter()
                .filter_map(|e| match e {
                    shell::MenuEntry::Item(l, on, why, _) => Some((l, on.is_some(), why)),
                    shell::MenuEntry::Sep => None,
                })
                .filter(|(l, _, _)| {
                    ["Rename...", "Locate on Disk", "Delete from Disk"].contains(&l.as_str())
                })
                .collect()
        };
        let folder = vec![(
            "Locate on Disk".to_owned(),
            false,
            "fotella was not given this folder's path",
        )];
        let _ = g.update(Message::Press(Press::HeaderContext(0, at)));
        assert_eq!(reasons(&g), folder, "header band");
        let _ = g.update(Message::RailContext(0));
        assert_eq!(reasons(&g), folder, "rail row");
        for (_, _, why) in reasons(&g) {
            assert!(
                !why.contains("photo"),
                "{why:?} names photos on a folder menu"
            );
        }
        let _ = g.update(Message::Press(Press::Context(1, at)));
        for (_, _, why) in reasons(&g) {
            assert!(
                !why.contains("folder"),
                "{why:?} names folders on a photo menu"
            );
        }
    }

    /// A gallery of `n` photos whose desk is a fake that records calls; its
    /// trash is `bin` when given.
    fn desk_gallery(n: usize, bin: Option<PathBuf>) -> (Gallery, Arc<desk::tests::FakeDesk>) {
        let mut g = menu_gallery(n);
        let fake = Arc::new(desk::tests::FakeDesk {
            bin,
            ..Default::default()
        });
        g.desk = fake.clone();
        (g, fake)
    }

    /// `n` real photo files in a fresh scratch directory under `target/`,
    /// with a fake Trash beside them, as a gallery whose entries are those
    /// files.
    fn file_gallery(name: &str, n: usize) -> (Gallery, Arc<desk::tests::FakeDesk>, PathBuf) {
        let dir = desk::tests::scratch(name);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (mut g, fake) = desk_gallery(n, Some(bin));
        for (i, e) in g.config.entries.iter_mut().enumerate() {
            e.path = dir.join(format!("{i}.png"));
            std::fs::write(&e.path, format!("photo {i}")).unwrap();
        }
        (g, fake, dir)
    }

    fn calls(fake: &desk::tests::FakeDesk) -> Vec<String> {
        std::mem::take(&mut *fake.calls.lock().unwrap())
    }

    /// Run what `id` runs now, as its menu item would.
    fn run_cmd(g: &mut Gallery, id: commands::Cmd) {
        let msg = g.command(id).1.unwrap_or_else(|| panic!("{id:?} is live"));
        let _ = g.update(Message::Pick(Box::new(msg)));
    }

    /// C7: Locate on Disk and Open File(s) in an Editor act on the focused
    /// photo; with several selected they act on every selected photo and
    /// print the count in their label; with none they are disabled with the
    /// reason; a launch that fails says so in the status line; in the Edit
    /// screen they act on the open photo; a folder menu reveals the folder.
    #[test]
    fn reveal_and_open_act_on_the_stated_photos_and_say_when_they_fail() {
        let (mut g, fake) = desk_gallery(5, None);
        let (_, on, why) = g.command(commands::Cmd::LocateOnDisk);
        assert!(on.is_none());
        assert_eq!(why, "Select a photo first");
        assert!(g.command(commands::Cmd::OpenInEditor).1.is_none());

        let _ = g.update(Message::Press(Press::Select(2)));
        assert_eq!(g.command(commands::Cmd::LocateOnDisk).0, "Locate on Disk");
        run_cmd(&mut g, commands::Cmd::LocateOnDisk);
        assert_eq!(calls(&fake), vec!["reveal 2.png"]);
        assert_eq!(g.status, "Revealed 2.png");
        // Cmd+Enter is the same command.
        let _ = g.update(press(Key::Named(Named::Enter), true));
        assert_eq!(calls(&fake), vec!["reveal 2.png"]);

        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(4)));
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
        assert_eq!(
            g.command(commands::Cmd::LocateOnDisk).0,
            "Locate on Disk (3 photos)"
        );
        assert_eq!(
            g.command(commands::Cmd::OpenInEditor).0,
            "Open File(s) in an Editor (3 photos)"
        );
        run_cmd(&mut g, commands::Cmd::OpenInEditor);
        assert_eq!(calls(&fake), vec!["open 2.png 3.png 4.png"]);
        assert_eq!(g.status, "Opened 2.png, 3.png, 4.png");

        fake.fail.lock().unwrap().push("3.png".into());
        run_cmd(&mut g, commands::Cmd::LocateOnDisk);
        assert_eq!(
            g.status,
            "Could not reveal 2.png, 3.png, 4.png: refused 3.png"
        );

        let _ = g.open(1);
        run_cmd(&mut g, commands::Cmd::OpenInEditor);
        assert_eq!(calls(&fake).last().map(String::as_str), Some("open 1.png"));
        assert_eq!(g.lightbox.as_ref().unwrap().status, "Opened 1.png");

        let _ = g.close();
        g.folders[0].path = "/photos/trip".into();
        let (_, on, _) = g.folder_command(commands::Cmd::LocateOnDisk, 0);
        let _ = g.update(Message::Pick(Box::new(
            on.expect("a folder with a path reveals"),
        )));
        assert_eq!(
            calls(&fake).last().map(String::as_str),
            Some("reveal /photos/trip")
        );
    }

    /// C5: Delete from Disk states its count before acting, in its label and
    /// its dialog; the dialog moves exactly the stated photos to the Trash
    /// through the desk, never an unlink; they leave the grid; Undo Delete
    /// puts each back at its original path with its bytes.
    #[test]
    fn delete_states_its_count_trashes_exactly_that_set_and_undo_restores_it() {
        let (mut g, fake, dir) = file_gallery("delete-count", 4);
        let _ = g.update(Message::Press(Press::Select(1)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(2)));
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
        let (label, on, _) = g.command(commands::Cmd::DeleteFromDisk);
        assert_eq!(label, "Delete from Disk (2 photos)");
        assert!(matches!(on, Some(Message::TrashAsk(ref t)) if *t == vec![1, 2]));
        // The Delete key asks the same question; nothing moves yet.
        let _ = g.update(press(Key::Named(Named::Delete), false));
        assert_eq!(g.confirm_trash, Some(vec![1, 2]));
        assert_eq!(
            g.trash_question(&[1, 2]),
            "Move 2 photos to the Trash? 1.png, 2.png"
        );
        assert!(calls(&fake).is_empty() && dir.join("1.png").exists());
        let _ = g.view();
        // A confirm for any set but the stated one moves nothing.
        let _ = g.update(Message::TrashConfirm(vec![1, 2, 3]));
        assert!(calls(&fake).is_empty() && g.confirm_trash.is_none());
        // Escape cancels the dialog.
        let _ = g.update(press(Key::Named(Named::Delete), false));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(g.confirm_trash.is_none());
        // MacBook Delete key (Named::Backspace, and Cmd+Backspace on macOS)
        // dispatches DeleteFromDisk when no text field or modal is active.
        let _ = g.update(press(Key::Named(Named::Backspace), false));
        assert_eq!(g.confirm_trash, Some(vec![1, 2]));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        if cfg!(target_os = "macos") {
            let _ = g.update(press(Key::Named(Named::Backspace), true));
            assert_eq!(g.confirm_trash, Some(vec![1, 2]));
            let _ = g.update(press(Key::Named(Named::Escape), false));
        }
        // Modal dialogs (e.g. Export dialog) swallow Backspace/Delete.
        let _ = g.update(Message::ExportDialog(ExportDialogMsg::Open));
        assert!(g.export_dialog.is_some());
        let _ = g.update(press(Key::Named(Named::Backspace), false));
        let _ = g.update(press(Key::Named(Named::Delete), false));
        assert!(g.confirm_trash.is_none());
        let _ = g.update(Message::ExportDialog(ExportDialogMsg::Cancel));

        let _ = g.update(press(Key::Named(Named::Delete), false));
        let _ = g.update(Message::TrashConfirm(vec![1, 2]));
        let trashed: Vec<String> = vec![
            format!("trash {}", dir.join("1.png").display()),
            format!("trash {}", dir.join("2.png").display()),
        ];
        assert_eq!(
            calls(&fake),
            trashed,
            "the desk's trash, once per stated photo"
        );
        assert!(!dir.join("1.png").exists() && dir.join("bin/1.png").exists());
        assert_eq!(g.shown, vec![0, 3]);
        assert_eq!(
            (g.selected, g.selected_set()),
            (None, Vec::new()),
            "nothing hidden stays selected"
        );
        assert_eq!(
            g.status,
            "Moved 2 photos to the Trash; Edit > Undo Delete puts them back"
        );

        let (label, on, _) = g.undo_delete();
        assert_eq!(label, "Undo Delete (2 photos)");
        let _ = g.update(Message::Pick(Box::new(on.expect("Undo Delete is live"))));
        assert_eq!(
            std::fs::read_to_string(dir.join("1.png")).unwrap(),
            "photo 1"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("2.png")).unwrap(),
            "photo 2"
        );
        assert!(!dir.join("bin/1.png").exists());
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
        assert_eq!(g.status, "Put 2 photos back from the Trash");
        let (_, on, why) = g.undo_delete();
        assert!(on.is_none());
        assert_eq!(why, "Nothing has been moved to the Trash");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// C5: after a delete, every count the library states is the photos it
    /// shows and its commands act on, never the trashed ones; undo puts the
    /// count back.
    #[test]
    fn counts_after_a_delete_leave_out_the_trashed_photos() {
        let (mut g, _fake, dir) = file_gallery("delete-recount", 4);
        let _ = g.update(Message::Press(Press::Select(1)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(2)));
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
        let _ = g.update(Message::TrashAsk(vec![1, 2]));
        let _ = g.update(Message::TrashConfirm(vec![1, 2]));
        assert_eq!(g.shown, vec![0, 3]);
        assert!(
            g.facts_line().starts_with("2 photos,"),
            "{}",
            g.facts_line()
        );
        assert!(
            g.header(0).detail.ends_with("    2 photos"),
            "{}",
            g.header(0).detail
        );
        assert_eq!(g.library_photos(), vec![0, 3], "what Export Album acts on");
        let _ = g.update(Message::UndoTrash);
        assert!(
            g.facts_line().starts_with("4 photos,"),
            "{}",
            g.facts_line()
        );
        assert!(
            g.header(0).detail.ends_with("    4 photos"),
            "{}",
            g.header(0).detail
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// C5: the window title and the unselected library status state the set
    /// in front of the user, live: a delete or undo recounts the title, and a
    /// search states `n of total` as the folder headers do. Export Album
    /// still acts on the whole untrashed library and says so.
    #[test]
    fn the_title_and_library_status_count_what_is_shown() {
        let (mut g, _fake, dir) = file_gallery("title-recount", 4);
        g.config.title = "fotella: lib".into();
        assert_eq!(g.window_title(), "fotella: lib (4 photos)");
        let _ = g.update(Message::TrashAsk(vec![1, 2]));
        let _ = g.update(Message::TrashConfirm(vec![1, 2]));
        assert_eq!(
            g.window_title(),
            "fotella: lib (2 photos)",
            "no stale launch count"
        );
        let _ = g.update(Message::UndoTrash);
        assert_eq!(g.window_title(), "fotella: lib (4 photos)");
        let _ = g.update(Message::Search("3".into()));
        assert_eq!(g.shown, vec![3]);
        assert_eq!(g.window_title(), "fotella: lib (1 of 4 photos)");
        assert!(
            g.facts_line().starts_with("1 of 4 photos,"),
            "{}",
            g.facts_line()
        );
        assert!(
            g.header(0).detail.ends_with("    1 of 4 photos"),
            "{}",
            g.header(0).detail
        );
        assert_eq!(
            g.library_photos(),
            vec![0, 1, 2, 3],
            "what Export Album acts on"
        );
        assert_eq!(
            g.search_banner().as_deref(),
            Some("Showing matching \"3\": 1 of 4 photos")
        );
        let _ = g.update(Message::Search("png".into()));
        assert_eq!(g.shown, vec![0, 1, 2, 3], "a search matching everything");
        assert_eq!(g.window_title(), "fotella: lib (4 of 4 photos)");
        assert!(
            g.facts_line().starts_with("4 of 4 photos,"),
            "{}",
            g.facts_line()
        );
        assert!(
            g.header(0).detail.ends_with("    4 of 4 photos"),
            "{}",
            g.header(0).detail
        );
        assert_eq!(
            g.search_banner().as_deref(),
            Some("Showing matching \"png\": 4 of 4 photos")
        );
        let _ = g.update(Message::ShowAll);
        assert_eq!(g.search_banner(), None);
        assert!(
            g.facts_line().starts_with("4 photos,"),
            "{}",
            g.facts_line()
        );
        assert!(
            g.header(0).detail.ends_with("    4 photos"),
            "{}",
            g.header(0).detail
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn filtered_title_count_and_active_filter_chips_cover_every_filter() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a1.jpg",
            PhotoMeta {
                star: true,
                capture: Some(dated(
                    "2024-01-01T10:00:00",
                    crate::metadata::CaptureSource::Exif,
                )),
                ..Default::default()
            },
        );
        store.put(
            "/lib/A/a2.jpg",
            PhotoMeta {
                hidden: true,
                capture: Some(dated(
                    "2024-01-02T10:00:00",
                    crate::metadata::CaptureSource::Exif,
                )),
                ..Default::default()
            },
        );
        store.albums.lock().unwrap().push((
            crate::metadata::AlbumInfo {
                token: "t0".into(),
                title: "Trip".into(),
                description: String::new(),
                members: 2,
            },
            vec![
                PathBuf::from("/lib/A/a1.jpg"),
                PathBuf::from("/lib/B/b1.jpg"),
            ],
        ));
        *store.dups.lock().unwrap() = Some(vec![vec![
            PathBuf::from("/lib/A/a1.jpg"),
            PathBuf::from("/lib/B/b1.jpg"),
        ]]);

        let mut g = meta_gallery(store);
        g.config.title = "fotella: lib".into();
        let serial = g.date.serial;
        let d1 = crate::gallery::date_filter::capture_day("2024-01-01T10:00:00");
        let d2 = crate::gallery::date_filter::capture_day("2024-01-02T10:00:00");
        let _ = g.update(Message::Date(DateMsg::Loaded(
            serial,
            Some(vec![
                (PathBuf::from("/lib/A/a1.jpg"), d1),
                (PathBuf::from("/lib/A/a2.jpg"), d2),
            ]),
        )));
        // Hidden photo a2.jpg is excluded by default -> 3 of 4 photos.
        assert_eq!(g.window_title(), "fotella: lib (3 of 4 photos)");
        assert!(g.active_filter_chips().is_empty());

        // Show hidden -> all 4 photos shown, no active filters.
        let _ = g.update(Message::ShowHidden(true));
        assert_eq!(g.window_title(), "fotella: lib (4 photos)");
        assert!(g.active_filter_chips().is_empty());

        // Activate Starred, Duplicates, Date Range, Album, Tree Folder, Small Pictures, and Search.
        let _ = g.update(Message::StarredOnly(true));
        assert_eq!(g.window_title(), "fotella: lib (1 of 4 photos)");
        let _ = g.update(Message::DuplicatesOnly(true));
        let _ = g.update(Message::Date(DateMsg::From(d1.unwrap())));
        let _ = g.update(Message::PickAlbum(Some("t0".into())));
        let _ = g.update(Message::Tree(TreeMsg::Mode(true)));
        let _ = g.update(Message::Tree(TreeMsg::Pick(PathBuf::from("/lib/A"))));
        let _ = g.update(Message::SmallPictures(false));
        let _ = g.update(Message::Search("a1".into()));

        let chips = g.active_filter_chips();
        let labels: Vec<&str> = chips.iter().map(|(l, _, _)| l.as_str()).collect();
        assert_eq!(labels.len(), 7, "{labels:?}");
        assert!(labels.contains(&"Starred"));
        assert!(labels.contains(&"Duplicates"));
        assert!(labels.iter().any(|l| l.starts_with("Date Range:")));
        assert!(labels.contains(&"Album: Trip"));
        assert!(labels.contains(&"Folder: A"));
        assert!(labels.contains(&"Hide Small"));
        assert!(labels.contains(&"Search: \"a1\""));
        assert_eq!(g.window_title(), "fotella: lib (1 of 4 photos)");
        let _ = g.view();

        // Dismiss one chip (Starred) without clearing the rest.
        let (_, clear_star, _) = g
            .active_filter_chips()
            .into_iter()
            .find(|(l, _, _)| l == "Starred")
            .unwrap();
        let _ = g.update(clear_star);
        assert!(!g.meta_filter.starred_only);
        assert_eq!(g.active_filter_chips().len(), 6);

        // Clear All resets every active filter.
        let _ = g.update(Message::ClearFilters);
        assert!(g.active_filter_chips().is_empty());
        assert_eq!(g.window_title(), "fotella: lib (4 photos)");
        let _ = g.view();
    }

    /// C5: when one photo of a delete cannot move, the status line names the
    /// ones that moved and the one that did not; only the moved one leaves
    /// the grid and only it is in the undo. Delete is off in the Edit screen
    /// and where the system has no Trash, each with its reason.
    #[test]
    fn a_partial_delete_reports_which_photos_moved() {
        let (mut g, fake, dir) = file_gallery("delete-partial", 3);
        fake.fail.lock().unwrap().push(dir.join("2.png"));
        let _ = g.update(Message::Press(Press::Select(1)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(2)));
        run_cmd(&mut g, commands::Cmd::DeleteFromDisk);
        let _ = g.update(Message::TrashConfirm(vec![1, 2]));
        assert_eq!(
            g.status,
            format!(
                "Moved 1 of 2 to the Trash (1.png); could not move 2.png (refused {})",
                dir.join("2.png").display()
            )
        );
        assert_eq!(g.shown, vec![0, 2]);
        assert!(dir.join("2.png").exists() && !dir.join("1.png").exists());
        assert_eq!(g.undo_delete().0, "Undo Delete (1 photo)");
        let _ = g.update(Message::UndoTrash);
        assert!(dir.join("1.png").exists());

        let _ = g.open(0);
        let (_, on, why) = g.command(commands::Cmd::DeleteFromDisk);
        assert!(on.is_none());
        assert_eq!(why, "Go back to the library first");
        let (mut g, _) = desk_gallery(2, None);
        g.desk = Arc::new(desk::tests::FakeDesk {
            no_trash: true,
            ..Default::default()
        });
        g.selected = Some(0);
        let (_, on, why) = g.command(commands::Cmd::DeleteFromDisk);
        assert!(on.is_none());
        assert_eq!(why, desk::NO_TRASH_REASON);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// WI-18 Undo Delete tests, named under `desk` so the plan's gate
    /// filter `cargo test -p fotella-ui -p fotella-app desk` selects them.
    mod desk_undo {
        use super::*;

        /// A gallery over the files already in `dir`, `0.png` to `n - 1`, with
        /// the fake Trash `dir/bin` and the journal `dir/trash-undo.journal`, as
        /// a fresh launch would build it.
        fn journal_gallery(
            dir: &std::path::Path,
            n: usize,
        ) -> (Gallery, Arc<crate::gallery::desk::tests::FakeDesk>) {
            let (mut g, fake) = desk_gallery(n, Some(dir.join("bin")));
            for (i, e) in g.config.entries.iter_mut().enumerate() {
                e.path = dir.join(format!("{i}.png"));
            }
            g.trashed = vec![false; n];
            g.attach_trash_journal(&dir.join(crate::gallery::desk::TRASH_UNDO_JOURNAL));
            g.refilter();
            (g, fake)
        }

        /// WI-18: a delete written to the journal is undone after a restart.
        /// The second gallery reads the journal, hides the trashed photo, and
        /// Undo Delete puts it back at its own path.
        #[test]
        fn trash_undo_survives_restart() {
            let (g, _fake, dir) = file_gallery("trash-undo-restart", 3);
            drop(g);
            let (mut g, _fake) = journal_gallery(&dir, 3);
            let _ = g.update(Message::TrashAsk(vec![1]));
            let _ = g.update(Message::TrashConfirm(vec![1]));
            assert!(!dir.join("1.png").exists());
            assert_eq!(g.trash_undo.len(), 1);
            drop(g);

            let (mut g, _fake) = journal_gallery(&dir, 3);
            assert_eq!(g.trash_undo.len(), 1, "the undo came back from the journal");
            assert_eq!(g.shown, vec![0, 2], "the trashed photo stays hidden");
            assert_eq!(g.undo_delete().0, "Undo Delete (1 photo)");
            let _ = g.update(Message::UndoTrash);
            assert_eq!(std::fs::read(dir.join("1.png")).unwrap(), b"photo 1");
            assert!(g.trash_undo.is_empty());
            assert_eq!(g.shown, vec![0, 1, 2]);
            drop(g);

            let (g, _fake) = journal_gallery(&dir, 3);
            assert!(
                g.trash_undo.is_empty(),
                "a settled delete is not offered again"
            );
            drop(g);
            std::fs::remove_dir_all(&dir).unwrap();
        }

        /// WI-18: when a file is already at the original path, Undo Delete
        /// refuses, says so, and leaves both files and the undo as they are.
        #[test]
        fn undo_refuses_when_original_occupied() {
            let (g, _fake, dir) = file_gallery("trash-undo-occupied", 2);
            drop(g);
            let (mut g, _fake) = journal_gallery(&dir, 2);
            let _ = g.update(Message::TrashAsk(vec![0]));
            let _ = g.update(Message::TrashConfirm(vec![0]));
            std::fs::write(dir.join("0.png"), b"a new file").unwrap();
            let _ = g.update(Message::UndoTrash);
            assert!(g.status.contains("a file is already at"), "{}", g.status);
            assert_eq!(std::fs::read(dir.join("0.png")).unwrap(), b"a new file");
            assert_eq!(std::fs::read(dir.join("bin/0.png")).unwrap(), b"photo 0");
            assert_eq!(g.trash_undo.len(), 1, "the undo is kept");
            drop(g);
            std::fs::remove_dir_all(&dir).unwrap();
        }

        /// WI-18: a library reload keeps Undo Delete. The new projection has no
        /// row for the trashed photo, and undo still puts it back.
        #[test]
        fn replace_library_does_not_clear_undo() {
            let (mut g, _fake, dir) = file_gallery("trash-undo-reload", 3);
            let _ = g.update(Message::TrashAsk(vec![1]));
            let _ = g.update(Message::TrashConfirm(vec![1]));
            let rows: Vec<Entry> = [0, 2]
                .iter()
                .map(|i| Entry {
                    path: dir.join(format!("{i}.png")),
                    caption: format!("{i}.png"),
                })
                .collect();
            let _ = g.replace_library(rows, Vec::new());
            assert_eq!(g.trash_undo.len(), 1, "the reload kept the undo");
            let _ = g.update(Message::UndoTrash);
            assert_eq!(std::fs::read(dir.join("1.png")).unwrap(), b"photo 1");
            assert!(g.trash_undo.is_empty());
            assert!(g.status.starts_with("Put 1 photo back"), "{}", g.status);
            std::fs::remove_dir_all(&dir).unwrap();
        }

        /// WI-18: a Trash that cannot be read keeps the undo. Only a definite
        /// NotFound forgets a record.
        #[cfg(unix)]
        #[test]
        fn unreadable_trash_keeps_the_undo() {
            use std::os::unix::fs::PermissionsExt;
            let (mut g, _fake, dir) = file_gallery("trash-undo-unreadable", 2);
            let _ = g.update(Message::TrashAsk(vec![0]));
            let _ = g.update(Message::TrashConfirm(vec![0]));
            let bin = dir.join("bin");
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o000)).unwrap();
            let readable = std::fs::symlink_metadata(bin.join("0.png")).is_ok();
            let _ = g.update(Message::UndoTrash);
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            if readable {
                // Running as root: the folder stays searchable, so the case
                // cannot be built. The restore then simply works.
                assert!(dir.join("0.png").exists());
            } else {
                assert!(
                    g.status.contains("the Trash could not be read"),
                    "{}",
                    g.status
                );
                assert_eq!(g.trash_undo.len(), 1, "the undo is kept");
                let _ = g.update(Message::UndoTrash);
                assert_eq!(std::fs::read(dir.join("0.png")).unwrap(), b"photo 0");
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// B10: each empty state draws a message and an action that names the
    /// next step, and the action performs it: the empty library shows its
    /// folder, an empty search clears the search, and a library whose photos
    /// are all in the Trash puts them back. With no folder path the empty
    /// library's action is disabled with its reason.
    #[test]
    fn each_empty_state_has_an_action_that_performs_its_step() {
        let (mut g, fake) = desk_gallery(0, None);
        let (say, action, on, why) = g.empty_state().expect("empty");
        assert!(say.starts_with("No photos in this folder"));
        assert_eq!(
            (action, on.is_none(), why),
            (
                "Show the Folder",
                true,
                "fotella was not given the folder's path"
            )
        );
        let _ = g.view();
        g.config.root = Some("/photos".into());
        let (_, _, on, _) = g.empty_state().unwrap();
        let _ = g.update(on.expect("Show the Folder is live"));
        assert_eq!(calls(&fake), vec!["reveal /photos"]);
        assert_eq!(g.status, "Revealed /photos");

        let (mut g, _) = desk_gallery(3, None);
        assert!(g.empty_state().is_none(), "photos are showing");
        let _ = g.update(Message::Search("zzz".into()));
        let (say, action, on, _) = g.empty_state().unwrap();
        assert_eq!(
            (say.as_str(), action),
            ("No photos match \"zzz\"", "Clear the Search")
        );
        let _ = g.view();
        let _ = g.update(on.unwrap());
        assert_eq!((g.search.as_str(), g.shown.len()), ("", 3));

        let (mut g, _, dir) = file_gallery("empty-trash", 2);
        let _ = g.update(Message::SelectAll);
        run_cmd(&mut g, commands::Cmd::DeleteFromDisk);
        let _ = g.update(Message::TrashConfirm(vec![0, 1]));
        let (say, action, on, _) = g.empty_state().unwrap();
        assert_eq!(
            (say.as_str(), action),
            ("Every photo here is in the Trash", "Undo Delete")
        );
        let _ = g.view();
        let _ = g.update(on.unwrap());
        assert_eq!(g.shown, vec![0, 1]);
        assert!(dir.join("0.png").exists() && dir.join("1.png").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn star_filter_empty_state_offers_clear_filters_and_resets() {
        let (mut g, _) = desk_gallery(3, None);
        assert!(g.empty_state().is_none());
        let _ = g.update(Message::StarredOnly(true));
        assert!(g.shown.is_empty());
        let (say, action, on, why) = g.empty_state().expect("filtered empty state");
        assert_eq!(say, "No photos match the active filter");
        assert_eq!(action, "Clear Filters");
        assert_eq!(why, "");
        let _ = g.view();
        let _ = g.update(on.expect("Clear Filters is live"));
        assert!(!g.meta_filter.starred_only);
        assert_eq!(g.shown.len(), 3);
        assert!(g.empty_state().is_none());
    }

    #[test]
    fn duplicate_folder_headers_disambiguate_with_parent_name() {
        let mut c = menu_gallery(0).config;
        for (f, parent) in ["Desktop", "Documents"].iter().enumerate() {
            let path = PathBuf::from(format!("/tmp/{parent}/Screenshots"));
            let p = path.join(format!("{f}.png"));
            c.entries.push(Entry {
                caption: file_name(&p),
                path: p,
            });
            c.folders.push(Folder {
                name: "Screenshots".to_owned(),
                path,
                date: None,
                range: f..(f + 1),
            });
        }
        let (g, _) = Gallery::new(c);
        assert_eq!(g.folder_display_name(0), "Screenshots \u{00b7} Desktop");
        assert_eq!(g.folder_display_name(1), "Screenshots \u{00b7} Documents");
        assert_eq!(g.header(0).title, "Screenshots \u{00b7} Desktop");
        assert_eq!(g.header(1).title, "Screenshots \u{00b7} Documents");
        assert!(g.header(0).right.is_none());
    }

    /// A library of two real folders of `n` photos each under a scratch
    /// directory, with its preferences file there, as a fresh launch sees it.
    fn session_config(name: &str, n: usize) -> (Config, PathBuf) {
        let dir = desk::tests::scratch(name);
        let mut c = menu_gallery(0).config;
        for (f, folder) in ["a", "b"].iter().enumerate() {
            let path = dir.join(folder);
            std::fs::create_dir_all(&path).unwrap();
            for i in 0..n {
                let p = path.join(format!("{folder}{i}.png"));
                std::fs::write(&p, "photo").unwrap();
                c.entries.push(Entry {
                    caption: file_name(&p),
                    path: p,
                });
            }
            c.folders.push(Folder {
                name: folder.to_string(),
                path,
                date: None,
                range: f * n..(f + 1) * n,
            });
        }
        c.prefs_path = Some(dir.join("settings.json"));
        (c, dir)
    }

    /// E3: the folder, the Edit screen's photo, the thumbnail size and full
    /// screen are restored on the next launch through the settings file;
    /// the restored focus is a shown photo and is the whole selection; a
    /// full-screen resize is not kept as the windowed size; Exit saves.
    #[test]
    fn a_launch_restores_the_last_folder_view_and_full_screen() {
        let (c, dir) = session_config("session-restore", 3);
        // A display the test supplies, placed where no host display sits, so
        // the outcome is the same with or without a display attached.
        let display = crate::prefs::Display {
            x: 5000.0,
            y: 0.0,
            width: 2560.0,
            height: 1440.0,
        };
        let frame = fotella_core::WindowFrame {
            x: 5000.0,
            y: 30.0,
            width: 900.0,
            height: 640.0,
        };
        let saved = crate::prefs::Session {
            window: Some(frame),
            fullscreen: true,
            folder: Some(dir.join("b")),
            view: fotella_core::SessionView::Edit,
            photo: Some(dir.join("b/b1.png")),
            thumbnail_size: Some(96.0),
            ..Default::default()
        };
        crate::prefs::save_session(c.prefs_path.as_ref().unwrap(), &saved).unwrap();
        let (mut g, _) = Gallery::new_on(c.clone(), &[display]);
        assert_eq!(
            g.at,
            Some(iced::Point::new(5000.0, 30.0)),
            "the frame keeps its place on its display"
        );
        assert_eq!((g.folder, g.cell, g.fullscreen), (Some(1), 96.0, true));
        assert_eq!(
            g.lightbox.as_ref().map(|_| g.current()),
            Some(Some(4)),
            "b1 is entry 4"
        );
        assert_eq!(g.selected_set(), vec![4]);
        assert_eq!(g.windowed, Size::new(900.0, 640.0));
        let _ = g.update(Message::Resized(Size::new(1920.0, 1080.0)));
        assert_eq!(
            g.windowed,
            Size::new(900.0, 640.0),
            "the full-screen size is not the window's"
        );
        assert_eq!(g.session(), saved);

        let _ = g.close();
        let _ = g.update(Message::FullScreen);
        let _ = g.update(Message::Moved(iced::Point::new(50.0, 70.0)));
        let _ = g.update(Message::Resized(Size::new(1000.0, 700.0)));
        let _ = g.update(Message::Exit);
        let after = crate::prefs::load_session(c.prefs_path.as_ref().unwrap());
        assert_eq!(
            (
                after.window,
                after.fullscreen,
                after.view,
                after.photo,
                after.folder.clone()
            ),
            (
                Some(fotella_core::WindowFrame {
                    x: 50.0,
                    y: 70.0,
                    width: 1000.0,
                    height: 700.0
                }),
                false,
                fotella_core::SessionView::Library,
                None,
                Some(dir.join("b"))
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// E3: a saved folder or photo that has been moved or deleted is not
    /// restored: the library opens whole on the library view, nothing is
    /// selected, and the status line names the folder that is gone. A
    /// corrupt preferences file opens on the defaults.
    #[test]
    fn a_moved_folder_or_photo_does_not_restore_as_a_broken_view() {
        let (c, dir) = session_config("session-gone", 2);
        let saved = crate::prefs::Session {
            folder: Some(dir.join("b")),
            view: fotella_core::SessionView::Edit,
            photo: Some(dir.join("b/b0.png")),
            ..Default::default()
        };
        crate::prefs::save_session(c.prefs_path.as_ref().unwrap(), &saved).unwrap();
        std::fs::rename(dir.join("b"), dir.join("b-moved")).unwrap();
        let (g, _) = Gallery::new(c.clone());
        assert_eq!(
            (g.folder, g.lightbox.is_some(), g.selected),
            (None, false, None)
        );
        assert_eq!(
            g.status,
            format!(
                "The last folder, {}, is no longer in this library; showing every folder",
                dir.join("b").display()
            )
        );

        std::fs::write(c.prefs_path.as_ref().unwrap(), "{\"session\": [1, 2").unwrap();
        let (g, _) = Gallery::new(c.clone());
        assert_eq!(
            (g.folder, g.lightbox.is_some(), g.cell, g.fullscreen),
            (None, false, CELL_DEFAULT, false)
        );
        assert_eq!(g.status, "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// F4: Help > Show the Error Log reads the file the panic hook writes,
    /// from the hook's own path function; before any panic it is disabled
    /// and says nothing has been recorded; with a record it reveals the
    /// file through the desk and states the record's message.
    #[test]
    fn the_error_log_item_reveals_the_hook_s_file_and_states_its_last_error() {
        let (mut g, fake) = desk_gallery(1, None);
        assert_eq!(
            g.panic_log,
            fotella_core::panic_log::log_path(fotella_core::panic_log::APP)
        );
        let dir = desk::tests::scratch("error-log");
        let log = dir.join("fotella-panic.log");
        g.panic_log = Some(log.clone());
        let help = |g: &Gallery| {
            g.menu_entries(MenuId::Help)
                .into_iter()
                .find_map(|e| match e {
                    shell::MenuEntry::Item(l, on, why, _) if l == "Show the Error Log" => {
                        Some((on, why))
                    }
                    _ => None,
                })
                .expect("Help lists the item")
        };
        let (on, why) = help(&g);
        assert!(on.is_none());
        assert_eq!(
            why,
            "No error has been recorded; the log is written when one happens"
        );

        std::fs::write(
            &log,
            "=== fotella panic: pid 1, unix time 5, thread 'main' ===\npanicked at src/a.rs:1:2:\nfirst\nbacktrace:\n  0: x\n\
             === fotella panic: pid 1, unix time 6, thread 'main' ===\npanicked at src/b.rs:3:4:\nthe second error\nbacktrace:\n  0: y\n",
        )
        .unwrap();
        let (on, _) = help(&g);
        let _ = g.update(Message::Pick(Box::new(on.expect("live with a record"))));
        assert_eq!(calls(&fake), vec![format!("reveal {}", log.display())]);
        assert_eq!(
            g.status,
            "Last recorded error (last of 2): panicked at src/b.rs:3:4: the second error"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A4: Full Screen carries the check mark the other toggles do, on a
    /// fixed label.
    #[test]
    fn full_screen_shows_a_check_mark() {
        let mut g = menu_gallery(0);
        let label = |g: &Gallery| {
            g.menu_entries(MenuId::View)
                .into_iter()
                .find_map(|e| match e {
                    shell::MenuEntry::Item(l, Some(Message::FullScreen), _, _) => Some(l),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(label(&g), "     Display Mode: Full Screen");
        let _ = g.update(Message::FullScreen);
        assert_eq!(label(&g), "\u{2713}  Display Mode: Full Screen");
    }

    /// A10: Help > Keyboard Shortcuts is live and opens the window; the
    /// window lists exactly the table's bound rows; Escape closes it, after
    /// an open menu.
    #[test]
    fn the_shortcuts_window_lists_the_bound_rows_and_escape_closes_it() {
        let mut g = menu_gallery(0);
        let help = g.menu_entries(MenuId::Help);
        let item = help
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, _, _) if l == "Keyboard Shortcuts" => Some(on),
                _ => None,
            })
            .unwrap();
        let _ = g.update(Message::Menu(Some(MenuId::Help)));
        let _ = g.update(Message::Pick(Box::new(
            item.expect("the Help item is enabled"),
        )));
        assert!(g.shortcuts);
        assert_eq!(g.menu, None);

        let listed: Vec<&str> = commands::listed().into_iter().map(|(_, l, _)| l).collect();
        let bound: Vec<&str> = commands::COMMANDS
            .iter()
            .filter(|c| c.bound)
            .map(|c| c.label)
            .collect();
        assert_eq!(listed, bound);
        assert!(listed.contains(&"Undo") && listed.contains(&"Select All"));
        assert!(listed.contains(&"Invert Selection"));

        // The window is modal: other shortcuts wait, and Escape closes it.
        let _ = g.update(press(Key::Named(Named::F10), false));
        assert_eq!(g.menu, None);
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(!g.shortcuts);

        // With a menu open over it (opened by a click), Escape closes the
        // menu first, then the window.
        let _ = g.update(Message::Shortcuts(true));
        let _ = g.update(Message::Menu(Some(MenuId::File)));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert_eq!((g.menu, g.shortcuts), (None, true));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(!g.shortcuts);
        let _ = g.update(Message::Shortcuts(true));
        let _ = g.update(Message::Shortcuts(false));
        assert!(!g.shortcuts, "the Close button and the click-away close it");
    }

    /// Escape takes the About box before the open photo.
    #[test]
    fn escape_closes_about_before_the_photo() {
        let mut g = menu_gallery(1);
        let _ = g.open(0);
        let _ = g.update(Message::About(true));
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(!g.about);
        assert!(g.lightbox.is_some());
    }

    /// An in-memory metadata store: its index is the map itself. With
    /// `fail` set every save is refused.
    #[derive(Default)]
    struct MemMeta {
        /// The exact-duplicate groups; `None` answers `Ok(None)`.
        dups: std::sync::Mutex<Option<Vec<Vec<PathBuf>>>>,
        /// The photos `conflicts` reports, when asked about them.
        conflicted: std::sync::Mutex<Vec<PathBuf>>,
        map: std::sync::Mutex<std::collections::HashMap<PathBuf, PhotoMeta>>,
        saves: std::sync::Mutex<Vec<(PathBuf, crate::metadata::MetaField)>>,
        fail: std::sync::atomic::AtomicBool,
        /// The date each photo's file gives, which Revert falls back to.
        derived: std::sync::Mutex<std::collections::HashMap<PathBuf, crate::metadata::CaptureDate>>,
        /// The text search's answer; `None` answers `Ok(None)`.
        found: std::sync::Mutex<Option<Result<Option<Vec<PathBuf>>, String>>>,
        /// Every search asked, in order.
        queries: std::sync::Mutex<Vec<crate::metadata::SearchQuery>>,
        /// The capture order; `None` answers `Ok(None)`.
        order: std::sync::Mutex<Option<Vec<PathBuf>>>,
        /// The albums and their members.
        albums: std::sync::Mutex<Vec<(crate::metadata::AlbumInfo, Vec<PathBuf>)>>,
        /// With this set every album write is refused.
        album_fail: std::sync::atomic::AtomicBool,
        /// Every move and copy asked, in order: ("move" or "copy", photo, folder).
        transfers: std::sync::Mutex<Vec<(&'static str, PathBuf, PathBuf)>>,
        /// A file name every move and copy refuses.
        refuse: std::sync::Mutex<Option<String>>,
    }

    impl MemMeta {
        fn transfer(
            &self,
            kind: &'static str,
            photo: &std::path::Path,
            folder: &std::path::Path,
        ) -> Result<PathBuf, String> {
            let name = photo.file_name().unwrap_or_default().to_owned();
            if self.refuse.lock().unwrap().as_deref() == Some(name.to_string_lossy().as_ref()) {
                return Err("a file of that name is already there".into());
            }
            if photo.parent() == Some(folder) {
                return Err("it is already in that folder".into());
            }
            self.transfers
                .lock()
                .unwrap()
                .push((kind, photo.to_path_buf(), folder.to_path_buf()));
            Ok(folder.join(name))
        }
    }

    impl MemMeta {
        fn get(&self, p: &str) -> PhotoMeta {
            self.map
                .lock()
                .unwrap()
                .get(&PathBuf::from(p))
                .cloned()
                .unwrap_or_default()
        }

        fn put(&self, p: &str, m: PhotoMeta) {
            self.map.lock().unwrap().insert(PathBuf::from(p), m);
        }
    }

    impl MetadataStore for MemMeta {
        fn load(&self, photo: &std::path::Path) -> Result<PhotoMeta, String> {
            Ok(self
                .map
                .lock()
                .unwrap()
                .get(photo)
                .cloned()
                .unwrap_or_default())
        }

        fn save(
            &self,
            photo: &std::path::Path,
            field: crate::metadata::MetaField,
            meta: &PhotoMeta,
        ) -> Result<(), String> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("the disk is full".into());
            }
            self.saves
                .lock()
                .unwrap()
                .push((photo.to_path_buf(), field));
            self.map
                .lock()
                .unwrap()
                .insert(photo.to_path_buf(), meta.clone());
            Ok(())
        }

        fn matching(&self, filter: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
            // The index knows every photo, stored or not, and every copy
            // the store made.
            let map = self.map.lock().unwrap();
            let copies: Vec<PathBuf> = self
                .transfers
                .lock()
                .unwrap()
                .iter()
                .filter(|(kind, _, _)| *kind == "copy")
                .map(|(_, p, f)| f.join(p.file_name().unwrap_or_default()))
                .collect();
            Ok(Some(
                [
                    "/lib/A/a1.jpg",
                    "/lib/A/a2.jpg",
                    "/lib/B/b1.jpg",
                    "/lib/B/b2.jpg",
                ]
                .iter()
                .map(PathBuf::from)
                .chain(copies)
                .filter(|p| filter.admits(&map.get(p).cloned().unwrap_or_default()))
                .collect(),
            ))
        }

        fn set_capture_date(
            &self,
            photo: &std::path::Path,
            text: &str,
        ) -> Result<crate::metadata::CaptureDate, String> {
            // A fake: only the canonical shape is taken; the app normalises.
            if text.len() != 19 || text.as_bytes()[10] != b'T' {
                return Err(format!("\"{text}\" is not a date"));
            }
            let c = crate::metadata::CaptureDate {
                value: text.to_owned(),
                source: crate::metadata::CaptureSource::Fotella,
            };
            self.map
                .lock()
                .unwrap()
                .entry(photo.to_path_buf())
                .or_default()
                .capture = Some(c.clone());
            Ok(c)
        }

        fn clear(
            &self,
            photo: &std::path::Path,
            field: crate::metadata::MetaField,
        ) -> Result<PhotoMeta, String> {
            let derived = self.derived.lock().unwrap().get(photo).cloned();
            let mut map = self.map.lock().unwrap();
            let m = map.entry(photo.to_path_buf()).or_default();
            match field {
                crate::metadata::MetaField::Star => m.star = false,
                crate::metadata::MetaField::Caption => m.caption.clear(),
                crate::metadata::MetaField::Keywords => m.keywords.clear(),
                crate::metadata::MetaField::Hidden => m.hidden = false,
                crate::metadata::MetaField::CaptureDate => m.capture = derived,
            }
            Ok(m.clone())
        }

        fn search(
            &self,
            query: &crate::metadata::SearchQuery,
        ) -> Result<Option<Vec<PathBuf>>, String> {
            self.queries.lock().unwrap().push(query.clone());
            if let Some(t) = &query.album {
                if query.text.trim().is_empty() {
                    return Ok(self
                        .albums
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|(a, _)| &a.token == t)
                        .map(|(_, m)| m.clone()));
                }
            }
            self.found.lock().unwrap().clone().unwrap_or(Ok(None))
        }

        fn move_photo(
            &self,
            photo: &std::path::Path,
            folder: &std::path::Path,
        ) -> Result<PathBuf, String> {
            self.transfer("move", photo, folder)
        }

        fn copy_photo(
            &self,
            photo: &std::path::Path,
            folder: &std::path::Path,
        ) -> Result<PathBuf, String> {
            self.transfer("copy", photo, folder)
        }

        fn rename_photo(&self, photo: &std::path::Path, base: &str) -> Result<PathBuf, String> {
            let old = photo
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if self.refuse.lock().unwrap().as_deref() == Some(old.as_str()) {
                return Err("a file of that name is already there".into());
            }
            let name = super::check_photo_name(&old, base)?;
            let at = photo.with_file_name(name);
            self.transfers
                .lock()
                .unwrap()
                .push(("rename", photo.to_path_buf(), at.clone()));
            Ok(at)
        }

        fn capture_order(&self) -> Result<Option<Vec<PathBuf>>, String> {
            Ok(self.order.lock().unwrap().clone())
        }

        fn duplicates(&self) -> Result<Option<Vec<Vec<PathBuf>>>, String> {
            Ok(self.dups.lock().unwrap().clone())
        }

        fn conflicts(&self, photos: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
            let c = self.conflicted.lock().unwrap();
            Ok(photos.iter().filter(|p| c.contains(p)).cloned().collect())
        }

        fn albums(&self) -> Result<Vec<crate::metadata::AlbumInfo>, String> {
            Ok(self
                .albums
                .lock()
                .unwrap()
                .iter()
                .map(|(a, m)| crate::metadata::AlbumInfo {
                    members: m.len(),
                    ..a.clone()
                })
                .collect())
        }

        fn create_album(
            &self,
            title: &str,
            description: &str,
        ) -> Result<crate::metadata::AlbumInfo, String> {
            if self.album_fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("the album index is read-only".into());
            }
            let mut albums = self.albums.lock().unwrap();
            let a = crate::metadata::AlbumInfo {
                token: format!("t{}", albums.len()),
                title: title.into(),
                description: description.into(),
                members: 0,
            };
            albums.push((a.clone(), Vec::new()));
            Ok(a)
        }

        fn add_to_album(&self, photo: &std::path::Path, token: &str) -> Result<(), String> {
            if self.album_fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("the album index is read-only".into());
            }
            let mut albums = self.albums.lock().unwrap();
            let (_, m) = albums
                .iter_mut()
                .find(|(a, _)| a.token == token)
                .ok_or("no such album")?;
            if !m.iter().any(|p| p == photo) {
                m.push(photo.to_path_buf());
            }
            Ok(())
        }

        fn remove_from_album(&self, photo: &std::path::Path, token: &str) -> Result<(), String> {
            if self.album_fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("the album index is read-only".into());
            }
            let mut albums = self.albums.lock().unwrap();
            let (_, m) = albums
                .iter_mut()
                .find(|(a, _)| a.token == token)
                .ok_or("no such album")?;
            m.retain(|p| p != photo);
            Ok(())
        }
    }

    /// A capture date from `source`.
    fn dated(value: &str, source: crate::metadata::CaptureSource) -> crate::metadata::CaptureDate {
        crate::metadata::CaptureDate {
            value: value.into(),
            source,
        }
    }

    /// The menu item labelled `label`: its message and why it is off.
    fn menu_item(g: &Gallery, menu: MenuId, label: &str) -> (Option<Message>, &'static str) {
        g.menu_entries(menu)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, why, _) if l == label => Some((on, why)),
                _ => None,
            })
            .expect("the item is listed")
    }

    #[test]
    fn properties_opens_for_the_focused_photo_and_closes() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a2.jpg",
            PhotoMeta {
                capture: Some(dated(
                    "2019-05-05T10:00:00",
                    crate::metadata::CaptureSource::Exif,
                )),
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store);
        g.focus(1);
        let (on, _) = menu_item(&g, MenuId::View, "Properties");
        let _ = g.update(on.expect("Properties is on with a photo picked"));
        let p = g.props.as_ref().expect("the panel opened");
        assert_eq!(p.index, 1);
        assert!(!p.adjusting);
        assert_eq!(
            Gallery::capture_line(&p.meta),
            "2019-05-05T10:00:00 (camera (EXIF))"
        );
        let _ = g.update(Message::Properties(false));
        assert!(g.props.is_none(), "Close closes it");

        let (on, _) = menu_item(&g, MenuId::Picture, "Picture Properties...");
        let _ = g.update(on.expect("Picture Properties is on"));
        assert!(g.props.is_some());
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(g.props.is_none(), "Escape closes it");

        g.focus(0);
        let _ = g.update(Message::Properties(true));
        let p = g.props.as_ref().expect("opened again");
        assert_eq!(p.index, 0);
        assert_eq!(Gallery::capture_line(&p.meta), "No capture date");
    }

    #[test]
    fn the_properties_items_are_off_with_nothing_picked() {
        let g = meta_gallery(Arc::new(MemMeta::default()));
        assert_eq!(g.current(), None);
        for (menu, label) in [
            (MenuId::View, "Properties"),
            (MenuId::Picture, "Picture Properties..."),
            (MenuId::Tools, "Adjust Date and Time..."),
        ] {
            let (on, why) = menu_item(&g, menu, label);
            assert!(on.is_none(), "{label} is off");
            assert_eq!(why, "Select a photo first");
        }
    }

    #[test]
    fn set_date_goes_through_the_store_and_updates_the_panel() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(2);
        let (on, _) = menu_item(&g, MenuId::Tools, "Adjust Date and Time...");
        let _ = g.update(on.expect("Adjust Date is on"));
        assert!(g.props.as_ref().is_some_and(|p| p.adjusting));
        let _ = g.update(Message::DateDraft("2020-01-02T03:04:05".into()));
        let _ = g.update(Message::SetDate);
        let want = dated(
            "2020-01-02T03:04:05",
            crate::metadata::CaptureSource::Fotella,
        );
        assert_eq!(store.get("/lib/B/b1.jpg").capture, Some(want.clone()));
        assert_eq!(g.props.as_ref().unwrap().meta.capture, Some(want));
        assert_eq!(seen_status(&g), "Capture date set to 2020-01-02T03:04:05");
        assert_eq!(store.get("/lib/A/a1.jpg").capture, None, "one photo only");
    }

    #[test]
    fn an_unparseable_date_is_refused_and_nothing_changes() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::DateDraft("yesterday".into()));
        let _ = g.update(Message::SetDate);
        assert_eq!(seen_status(&g), "\"yesterday\" is not a date");
        assert_eq!(store.get("/lib/A/a1.jpg"), PhotoMeta::default());
        assert_eq!(g.props.as_ref().unwrap().meta.capture, None);
    }

    #[test]
    fn revert_is_off_unless_the_date_is_an_override() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a1.jpg",
            PhotoMeta {
                capture: Some(dated(
                    "2019-05-05T10:00:00",
                    crate::metadata::CaptureSource::Exif,
                )),
                ..Default::default()
            },
        );
        store.put(
            "/lib/A/a2.jpg",
            PhotoMeta {
                capture: Some(dated(
                    "2019-05-05T10:00:00",
                    crate::metadata::CaptureSource::Mtime,
                )),
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        for i in [0, 1, 2] {
            g.focus(i);
            let _ = g.update(Message::AdjustDate);
            assert!(!g.can_revert_date(), "photo {i} has no override");
            let _ = g.update(Message::RevertDate);
            assert!(store.get("/lib/A/a1.jpg").capture.is_some());
            let _ = g.update(Message::Properties(false));
        }
        g.focus(0);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::DateDraft("2021-06-07T08:09:10".into()));
        let _ = g.update(Message::SetDate);
        assert!(g.can_revert_date(), "an override can be reverted");
    }

    #[test]
    fn revert_clears_the_override_and_shows_the_file_date() {
        let store = Arc::new(MemMeta::default());
        let exif = dated("2019-05-05T10:00:00", crate::metadata::CaptureSource::Exif);
        store
            .derived
            .lock()
            .unwrap()
            .insert(PathBuf::from("/lib/A/a1.jpg"), exif.clone());
        store.put(
            "/lib/A/a1.jpg",
            PhotoMeta {
                capture: Some(dated(
                    "2001-01-01T00:00:00",
                    crate::metadata::CaptureSource::Fotella,
                )),
                ..Default::default()
            },
        );
        store.put(
            "/lib/A/a2.jpg",
            PhotoMeta {
                capture: Some(dated(
                    "2001-01-01T00:00:00",
                    crate::metadata::CaptureSource::Fotella,
                )),
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::RevertDate);
        assert_eq!(store.get("/lib/A/a1.jpg").capture, Some(exif.clone()));
        assert_eq!(g.props.as_ref().unwrap().meta.capture, Some(exif));
        assert_eq!(
            seen_status(&g),
            "Capture date reverted to 2019-05-05T10:00:00 (camera (EXIF))"
        );
        assert!(!g.can_revert_date());

        // No date derivable: the panel says so.
        let _ = g.update(Message::Properties(false));
        g.focus(1);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::RevertDate);
        assert_eq!(g.props.as_ref().unwrap().meta.capture, None);
        assert_eq!(
            seen_status(&g),
            "Capture date reverted; no date could be derived"
        );
    }

    #[test]
    fn no_metadata_refuses_set_and_clear_and_the_panel_holds() {
        let mut g = meta_gallery(Arc::new(MemMeta::default()));
        g.config.metadata = Arc::new(crate::metadata::NoMetadata);
        g.focus(0);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::DateDraft("2020-01-02T03:04:05".into()));
        let _ = g.update(Message::SetDate);
        assert_eq!(seen_status(&g), "metadata is not stored in this session");
        let p = g.props.as_ref().unwrap();
        assert_eq!(p.meta, PhotoMeta::default());
        assert_eq!(p.date_draft, "2020-01-02T03:04:05");
        g.status.clear();
        // An override shown in the panel: the store still refuses the clear.
        let shown = dated(
            "2001-01-01T00:00:00",
            crate::metadata::CaptureSource::Fotella,
        );
        g.props.as_mut().unwrap().meta.capture = Some(shown.clone());
        let _ = g.update(Message::RevertDate);
        assert_eq!(seen_status(&g), "metadata is not stored in this session");
        assert_eq!(g.props.as_ref().unwrap().meta.capture, Some(shown));
    }

    /// Two folders of two photos each over `store`.
    fn meta_gallery(store: Arc<MemMeta>) -> Gallery {
        let mut entries = Vec::new();
        let mut folders = Vec::new();
        for name in ["A", "B"] {
            let start = entries.len();
            for n in 1..=2 {
                entries.push(Entry {
                    path: PathBuf::from(format!("/lib/{name}/{}{n}.jpg", name.to_lowercase())),
                    caption: String::new(),
                });
            }
            folders.push(Folder {
                name: name.into(),
                path: PathBuf::from(format!("/lib/{name}")),
                date: None,
                range: start..entries.len(),
            });
        }
        let mut config = three_photos(Arc::new(NoEdits));
        config.entries = entries;
        config.folders = folders;
        config.metadata = store;
        Gallery::new(config).0
    }

    /// The status line the user sees now.
    fn seen_status(g: &Gallery) -> String {
        g.lightbox
            .as_ref()
            .map_or(g.status.clone(), |lb| lb.status.clone())
    }

    /// The entries a folder's grid section shows, in display order.
    fn section_of(g: &Gallery, f: usize) -> Vec<usize> {
        g.shown
            .iter()
            .copied()
            .filter(|&i| g.folder_of[i] == f)
            .collect()
    }

    #[test]
    fn invert_selection_flips_one_all_and_none() {
        let mut g = menu_gallery(4);
        // One selected: every other shown photo.
        g.select(1);
        let _ = g.update(Message::InvertSelection);
        assert_eq!(g.selected_set(), vec![0, 2, 3]);
        assert_eq!((g.selected, g.anchor), (Some(0), Some(0)));
        // All selected: nothing.
        let _ = g.update(Message::SelectAll);
        let _ = g.update(Message::InvertSelection);
        assert_eq!((g.selected, g.selection.clone()), (None, Vec::new()));
        // Nothing selected: every shown photo.
        let _ = g.update(Message::InvertSelection);
        assert_eq!(g.selected_set(), vec![0, 1, 2, 3]);
        assert_eq!(g.selected, Some(0));
    }

    #[test]
    fn invert_selection_respects_the_search() {
        let mut g = menu_gallery(12);
        let _ = g.update(Message::Search("1".into()));
        assert_eq!(g.shown, vec![1, 10, 11]);
        g.select(10);
        let _ = g.update(Message::InvertSelection);
        assert_eq!(g.selected_set(), vec![1, 11]);
        assert_eq!(g.selected, Some(1), "focus is the first in display order");
    }

    #[test]
    fn cut_then_paste_moves_the_photo_into_the_folder() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.meta[0] = Some(PhotoMeta {
            caption: "held".into(),
            ..Default::default()
        });
        g.focus(0);
        let _ = g.update(chord("x", false));
        assert_eq!(g.status, "1 photo cut");
        assert_eq!(section_of(&g, 0), vec![0, 1], "cutting removes nothing");
        g.focus(2);
        let _ = g.update(chord("v", false));
        assert_eq!(
            store.transfers.lock().unwrap().clone(),
            vec![(
                "move",
                PathBuf::from("/lib/A/a1.jpg"),
                PathBuf::from("/lib/B")
            )]
        );
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/B/a1.jpg"));
        assert_eq!(section_of(&g, 0), vec![1], "A's group shrinks");
        assert_eq!(section_of(&g, 1), vec![2, 3, 0], "it sits last in B");
        assert_eq!(g.sections, vec![(0, 1), (1, 3)]);
        assert_eq!(g.folder_library_count(1), 3);
        assert_eq!(g.clipboard, None, "a cut paste clears the clipboard");
        assert_eq!(g.meta[0].as_ref().unwrap().caption, "held");
        // The loader decodes the moved photo from its new path, and the
        // grid asks for it like any other photo.
        assert_eq!(g.pipeline.path(0), Some(PathBuf::from("/lib/B/a1.jpg")));
        g.slots[0] = Slot::Empty;
        g.request_strip(0);
        assert!(
            !matches!(g.slots[0], Slot::Empty),
            "the moved photo is requested"
        );
        assert_eq!(g.status, "Moved 1 photo to B");
    }

    #[test]
    fn copy_then_paste_adds_a_photo_and_keeps_the_clipboard() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/B/a1.jpg",
            PhotoMeta {
                caption: "copied".into(),
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(chord("c", false));
        assert_eq!(g.status, "1 photo copied");
        g.focus(3);
        let _ = g.update(chord("v", false));
        assert_eq!(g.config.entries.len(), 5);
        assert_eq!(g.config.entries[4].path, PathBuf::from("/lib/B/a1.jpg"));
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/A/a1.jpg"));
        assert_eq!(section_of(&g, 0), vec![0, 1], "the source stays");
        assert_eq!(section_of(&g, 1), vec![2, 3, 4]);
        assert_eq!(g.meta[4].as_ref().unwrap().caption, "copied");
        assert_eq!(g.pipeline.path(4), Some(PathBuf::from("/lib/B/a1.jpg")));
        assert_eq!(
            g.clipboard.as_ref().map(|c| c.photos.clone()),
            Some(vec![PathBuf::from("/lib/A/a1.jpg")]),
            "a copy paste keeps the clipboard"
        );
        assert_eq!(store.transfers.lock().unwrap()[0].0, "copy");
    }

    #[test]
    fn paste_stops_at_the_first_refusal() {
        let store = Arc::new(MemMeta::default());
        *store.refuse.lock().unwrap() = Some("a2.jpg".into());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        g.selection = vec![0, 1];
        let _ = g.update(Message::Cut);
        assert_eq!(g.status, "2 photos cut");
        g.focus(2);
        let _ = g.update(Message::Paste);
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/B/a1.jpg"));
        assert_eq!(g.config.entries[1].path, PathBuf::from("/lib/A/a2.jpg"));
        assert_eq!(section_of(&g, 0), vec![1]);
        assert_eq!(
            g.status,
            "Moved 1 of 2; a2.jpg: a file of that name is already there"
        );
    }

    #[test]
    fn paste_into_the_own_folder_shows_the_store_refusal() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(Message::Cut);
        g.focus(1);
        let _ = g.update(Message::Paste);
        assert_eq!(
            g.status,
            "Moved 0 of 1; a1.jpg: it is already in that folder"
        );
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/A/a1.jpg"));
    }

    #[test]
    fn paste_and_the_clipboard_commands_say_why_they_are_off() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store);
        g.focus(0);
        let (_, on, why) = g.command(commands::Cmd::Paste);
        assert!(on.is_none());
        assert_eq!(why, "Nothing to paste: cut or copy photos first");
        let _ = g.update(Message::CopyPhotos);
        let _ = g.update(Message::Deselect);
        let (_, on, why) = g.command(commands::Cmd::Paste);
        assert!(on.is_none());
        assert_eq!(why, "Select a photo in the folder to paste into");
        let (_, on, why) = g.command(commands::Cmd::Cut);
        assert!(on.is_none());
        assert_eq!(why, "Select a photo first");
        let _ = g.open(0);
        for c in [
            commands::Cmd::Cut,
            commands::Cmd::Copy,
            commands::Cmd::Paste,
            commands::Cmd::InvertSelection,
        ] {
            let (_, on, why) = g.command(c);
            assert!(on.is_none(), "{c:?} is off in the Edit screen");
            assert_eq!(why, "Go back to the library first");
        }
    }

    #[test]
    fn the_edit_menu_lists_the_clipboard_commands_enabled() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store);
        g.focus(0);
        g.selection = vec![0, 1];
        let (on, _) = menu_item(&g, MenuId::Edit, "Cut (2 photos)");
        assert!(matches!(on, Some(Message::Cut)));
        let (on, _) = menu_item(&g, MenuId::Edit, "Copy (2 photos)");
        assert!(matches!(on, Some(Message::CopyPhotos)));
        let (on, _) = menu_item(&g, MenuId::Edit, "Invert Selection");
        assert!(matches!(on, Some(Message::InvertSelection)));
        let _ = g.update(Message::CopyPhotos);
        let (on, _) = menu_item(&g, MenuId::Edit, "Paste (2 photos)");
        assert!(matches!(on, Some(Message::Paste)));
    }

    #[test]
    fn clipboard_and_invert_shortcuts_dispatch_through_the_key_handler() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(chord("i", false));
        assert!(g.props.is_some(), "Cmd+I opens the Inspector drawer");
        let _ = g.update(chord("i", false));
        assert!(
            g.props.is_none(),
            "Cmd+I toggles the Inspector drawer closed"
        );
        let _ = g.update(chord("i", true));
        assert_eq!(g.selected_set(), vec![1, 2, 3], "Cmd+Shift+I inverts");
        let _ = g.update(chord("c", false));
        assert_eq!(
            g.clipboard.as_ref().unwrap().mode,
            clipboard::ClipMode::Copy
        );
        let _ = g.update(chord("x", false));
        assert_eq!(g.clipboard.as_ref().unwrap().mode, clipboard::ClipMode::Cut);
        assert_eq!(g.clipboard.as_ref().unwrap().photos.len(), 3);
        g.select(0);
        let _ = g.update(chord("v", false));
        // The store is asked, and refuses a2.jpg, already in A.
        assert_eq!(
            g.status,
            "Moved 0 of 3; a2.jpg: it is already in that folder"
        );
        assert_eq!(g.clipboard, None);
    }

    #[test]
    fn the_star_toggles_on_the_selection_and_saves_each_way() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        g.selection = vec![0, 1];
        let _ = g.update(Message::ToggleStar);
        assert!(store.get("/lib/A/a1.jpg").star);
        assert!(store.get("/lib/A/a2.jpg").star);
        assert!(g.star_on(), "the star reads as on");
        let _ = g.update(Message::ToggleStar);
        assert!(!store.get("/lib/A/a1.jpg").star);
        assert!(!store.get("/lib/A/a2.jpg").star);
        assert!(!g.star_on());
        let saves = store.saves.lock().unwrap();
        assert_eq!(saves.len(), 4);
        assert!(saves
            .iter()
            .all(|(_, f)| *f == crate::metadata::MetaField::Star));
    }

    #[test]
    fn show_starred_only_narrows_the_grid_and_keeps_folders_grouped() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a2.jpg",
            PhotoMeta {
                star: true,
                ..Default::default()
            },
        );
        store.put(
            "/lib/B/b1.jpg",
            PhotoMeta {
                star: true,
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store);
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
        let _ = g.update(Message::StarredOnly(true));
        assert_eq!(g.shown, vec![1, 2]);
        assert_eq!(
            g.sections,
            vec![(0, 1), (1, 1)],
            "one photo under each folder"
        );
        let _ = g.update(Message::SelectStarred);
        assert_eq!(g.selected_set(), vec![1, 2]);
        let _ = g.update(Message::StarredOnly(false));
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
        assert_eq!(g.sections, vec![(0, 2), (1, 2)]);
    }

    #[test]
    fn a_hidden_photo_is_left_out_until_show_hidden_photos() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/B/b2.jpg",
            PhotoMeta {
                hidden: true,
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        assert_eq!(g.shown, vec![0, 1, 2], "hidden photos are out by default");
        let _ = g.update(Message::ShowHidden(true));
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
        let _ = g.update(Message::ShowHidden(false));
        // Hiding the selection takes it out of the grid.
        g.focus(0);
        let _ = g.update(Message::ToggleHidden);
        assert!(store.get("/lib/A/a1.jpg").hidden);
        assert_eq!(g.shown, vec![1, 2]);
        assert_eq!(g.sections, vec![(0, 1), (1, 1)]);
    }

    #[test]
    fn the_filter_without_an_index_reads_the_loaded_metadata() {
        struct NoIndex(MemMeta);
        impl MetadataStore for NoIndex {
            fn load(&self, p: &std::path::Path) -> Result<PhotoMeta, String> {
                self.0.load(p)
            }
            fn save(
                &self,
                p: &std::path::Path,
                f: crate::metadata::MetaField,
                m: &PhotoMeta,
            ) -> Result<(), String> {
                self.0.save(p, f, m)
            }
            fn matching(&self, _: MetaFilter) -> Result<Option<Vec<PathBuf>>, String> {
                Ok(None)
            }
        }
        let mut config = three_photos(Arc::new(NoEdits));
        config.metadata = Arc::new(NoIndex(MemMeta::default()));
        let (mut g, _) = Gallery::new(config);
        g.focus(1);
        let _ = g.update(Message::ToggleStar);
        let _ = g.update(Message::StarredOnly(true));
        assert_eq!(g.shown, vec![1], "only the loaded star is admitted");
    }

    #[test]
    fn a_caption_saves_on_enter_and_a_changed_draft_on_moving_on() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a1.jpg",
            PhotoMeta {
                caption: "old".into(),
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        let _ = g.open(0);
        assert_eq!(g.caption_draft, "old", "the field shows the stored caption");
        let _ = g.update(Message::CaptionInput("Beach day".into()));
        let _ = g.update(Message::CaptionSubmit);
        assert_eq!(store.get("/lib/A/a1.jpg").caption, "Beach day");
        let _ = g.update(Message::CaptionInput("Sunset".into()));
        let _ = g.open(1);
        assert_eq!(
            store.get("/lib/A/a1.jpg").caption,
            "Sunset",
            "moving on saves the draft"
        );
        assert_eq!(g.caption_draft, "", "the next photo's caption shows");
        let _ = g.update(Message::CaptionInput("Waves".into()));
        let _ = g.update(Message::Close);
        assert_eq!(
            store.get("/lib/A/a2.jpg").caption,
            "Waves",
            "closing saves the draft"
        );
        let _ = g.open(0);
        let _ = g.update(Message::CaptionInput(String::new()));
        let _ = g.update(Message::CaptionSubmit);
        assert_eq!(
            store.get("/lib/A/a1.jpg").caption,
            "",
            "an empty caption clears it"
        );
    }

    #[test]
    fn keywords_add_split_and_dedupe_and_remove_each_in_one_save() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a1.jpg",
            PhotoMeta {
                keywords: vec!["Beach".into()],
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        let _ = g.open(0);
        let _ = g.update(Message::KeywordInput(" sea, beach ,, Sun, sea ".into()));
        let _ = g.update(Message::KeywordAdd);
        assert_eq!(store.get("/lib/A/a1.jpg").keywords, ["Beach", "sea", "Sun"]);
        assert_eq!(g.keyword_draft, "");
        assert_eq!(store.saves.lock().unwrap().len(), 1);
        let _ = g.update(Message::KeywordRemove(0));
        assert_eq!(store.get("/lib/A/a1.jpg").keywords, ["sea", "Sun"]);
        assert_eq!(g.open_keywords(), ["sea", "Sun"]);
        let saves = store.saves.lock().unwrap();
        assert_eq!(saves.len(), 2);
        assert!(saves
            .iter()
            .all(|(_, f)| *f == crate::metadata::MetaField::Keywords));
    }

    #[test]
    fn a_refused_metadata_save_keeps_the_stored_value_and_says_why() {
        let store = Arc::new(MemMeta::default());
        store.put(
            "/lib/A/a1.jpg",
            PhotoMeta {
                caption: "kept".into(),
                ..Default::default()
            },
        );
        let mut g = meta_gallery(store.clone());
        store.fail.store(true, std::sync::atomic::Ordering::SeqCst);
        g.focus(0);
        let _ = g.update(Message::ToggleStar);
        assert!(!store.get("/lib/A/a1.jpg").star);
        assert!(!g.star_on(), "the held star is read back");
        assert!(
            seen_status(&g).contains("the disk is full"),
            "{}",
            seen_status(&g)
        );
        let _ = g.open(0);
        let _ = g.update(Message::CaptionInput("lost".into()));
        let _ = g.update(Message::CaptionSubmit);
        assert_eq!(store.get("/lib/A/a1.jpg").caption, "kept");
        assert_eq!(
            g.caption_draft, "kept",
            "the field shows the stored caption again"
        );
        assert!(
            seen_status(&g).contains("Could not save the caption"),
            "{}",
            seen_status(&g)
        );
        let _ = g.update(Message::KeywordInput("x".into()));
        let _ = g.update(Message::KeywordAdd);
        assert!(g.open_keywords().is_empty());
    }

    #[test]
    fn no_metadata_loads_defaults_and_refuses_saves() {
        let s = crate::metadata::NoMetadata;
        let p = std::path::Path::new("/x.jpg");
        assert_eq!(s.load(p), Ok(PhotoMeta::default()));
        assert!(s
            .save(p, crate::metadata::MetaField::Star, &PhotoMeta::default())
            .is_err());
        assert_eq!(s.matching(MetaFilter::default()), Ok(None));
    }

    fn paths(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_store_search_narrows_the_grid_to_its_answer() {
        let store = Arc::new(MemMeta::default());
        // A keyword-only match: "sunset" is in no file name.
        *store.found.lock().unwrap() = Some(Ok(Some(paths(&["/lib/B/b2.jpg"]))));
        let mut g = meta_gallery(store.clone());
        let _ = g.update(Message::Search("sunset".into()));
        assert_eq!(g.shown, vec![3]);
        let q = store.queries.lock().unwrap().last().cloned().unwrap();
        assert_eq!(q.text, "sunset");
        assert_eq!(q.album, None);
        assert_eq!(q.filter, g.meta_filter);
        let _ = g.update(Message::Search(String::new()));
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_store_without_an_index_falls_back_to_the_file_name() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store);
        let _ = g.update(Message::Search("b1".into()));
        assert_eq!(g.shown, vec![2]);
        let _ = g.update(Message::Search("sunset".into()));
        assert!(g.shown.is_empty(), "the local match misses keywords");
    }

    #[test]
    fn a_refused_search_shows_the_reason_and_keeps_the_grid() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        let _ = g.update(Message::Search("a".into()));
        let before = g.shown.clone();
        *store.found.lock().unwrap() = Some(Err("the index is locked".into()));
        let _ = g.update(Message::Search("b".into()));
        assert!(seen_status(&g).contains("the index is locked"));
        assert_eq!(g.shown, before);
    }

    fn album(token: &str, title: &str) -> crate::metadata::AlbumInfo {
        crate::metadata::AlbumInfo {
            token: token.into(),
            title: title.into(),
            description: String::new(),
            members: 0,
        }
    }

    #[test]
    fn albums_list_from_the_store_and_selecting_one_narrows_the_grid() {
        let store = Arc::new(MemMeta::default());
        store.albums.lock().unwrap().push((
            album("t0", "Trip"),
            paths(&["/lib/A/a2.jpg", "/lib/B/b1.jpg"]),
        ));
        let mut g = meta_gallery(store);
        assert_eq!(g.albums.len(), 1);
        assert_eq!(
            (g.albums[0].title.as_str(), g.albums[0].members),
            ("Trip", 2)
        );
        assert!(!g.album_rows().is_empty());
        let _ = g.update(Message::PickAlbum(Some("t0".into())));
        assert_eq!(g.shown, vec![1, 2]);
        let _ = g.update(Message::PickAlbum(Some("t0".into())));
        assert_eq!(g.album, None, "selecting it again clears it");
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
        let _ = g.update(Message::PickAlbum(Some("t0".into())));
        let _ = g.update(Message::PickAlbum(None));
        assert_eq!(g.shown, vec![0, 1, 2, 3], "All Photos clears it");
    }

    #[test]
    fn album_writes_go_through_the_store_and_a_refusal_changes_nothing() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        let _ = g.update(Message::NewAlbum);
        let _ = g.update(Message::AlbumTitle("Trip".into()));
        let _ = g.update(Message::AlbumSave);
        assert!(g.album_dialog.is_none());
        assert_eq!(g.albums.len(), 1);
        let _ = g.update(Message::PickAlbum(Some("t0".into())));
        assert!(g.shown.is_empty(), "the new album has no members");
        let _ = g.update(Message::ShowAll);
        g.focus(0);
        g.selection = vec![0, 3];
        g.album = Some("t0".into());
        let _ = g.update(Message::AlbumMembership(true));
        assert_eq!(
            store.albums.lock().unwrap()[0].1,
            paths(&["/lib/A/a1.jpg", "/lib/B/b2.jpg"])
        );
        assert_eq!(g.albums[0].members, 2);
        assert_eq!(g.shown, vec![0, 3]);
        g.focus(3);
        g.selection.clear();
        let _ = g.update(Message::AlbumMembership(false));
        assert_eq!(store.albums.lock().unwrap()[0].1, paths(&["/lib/A/a1.jpg"]));
        assert_eq!(g.shown, vec![0]);

        store
            .album_fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let albums = g.albums.clone();
        let shown = g.shown.clone();
        g.focus(0);
        let _ = g.update(Message::AlbumMembership(false));
        assert_eq!(seen_status(&g), "the album index is read-only");
        assert_eq!((g.albums.clone(), g.shown.clone()), (albums.clone(), shown));
        let _ = g.update(Message::NewAlbum);
        let _ = g.update(Message::AlbumTitle("Other".into()));
        let _ = g.update(Message::AlbumSave);
        assert_eq!(seen_status(&g), "the album index is read-only");
        assert_eq!(g.albums, albums);
        assert!(g.album_dialog.is_some(), "the dialog stays as typed");
    }

    #[test]
    fn a_new_capture_date_reorders_its_folder_and_the_photo_stays_current() {
        let store = Arc::new(MemMeta::default());
        *store.order.lock().unwrap() = Some(paths(&["/lib/B/b2.jpg", "/lib/A/a2.jpg"]));
        let mut g = meta_gallery(store);
        g.select(3);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::DateDraft("1999-01-01T00:00:00".into()));
        let _ = g.update(Message::SetDate);
        assert_eq!(g.shown, vec![1, 0, 3, 2], "within each folder, the order");
        assert_eq!(g.current(), Some(3), "the same photo stays current");
        assert_eq!(g.pos_of(3), Some(2));
        assert_eq!(
            g.config.entries[g.shown[2]].path,
            PathBuf::from("/lib/B/b2.jpg")
        );
    }

    #[test]
    fn a_resort_ranks_a_moved_photo_within_its_destination_folder() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(chord("x", false));
        g.focus(2);
        let _ = g.update(chord("v", false));
        assert_eq!(section_of(&g, 1), vec![2, 3, 0], "pasted last in B");
        // The moved a1 dates between b1 and b2.
        *store.order.lock().unwrap() =
            Some(paths(&["/lib/B/b1.jpg", "/lib/B/a1.jpg", "/lib/B/b2.jpg"]));
        g.resort();
        assert_eq!(section_of(&g, 0), vec![1], "A keeps only a2");
        assert_eq!(section_of(&g, 1), vec![2, 0, 3], "ranked inside B");
        assert_eq!(g.shown, vec![1, 2, 0, 3]);
    }

    #[test]
    fn a_resort_ranks_a_pasted_copy() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(chord("c", false));
        g.focus(2);
        let _ = g.update(chord("v", false));
        assert_eq!(section_of(&g, 1), vec![2, 3, 4]);
        *store.order.lock().unwrap() =
            Some(paths(&["/lib/B/a1.jpg", "/lib/B/b2.jpg", "/lib/B/b1.jpg"]));
        g.resort();
        assert_eq!(section_of(&g, 0), vec![0, 1]);
        assert_eq!(section_of(&g, 1), vec![4, 3, 2]);
    }

    #[test]
    fn the_duplicate_chip_shows_only_duplicates_and_off_restores() {
        let store = Arc::new(MemMeta::default());
        *store.dups.lock().unwrap() = Some(vec![paths(&["/lib/A/a1.jpg", "/lib/B/b2.jpg"])]);
        let mut g = meta_gallery(store.clone());
        assert!(g.dupes.is_some(), "the chip is enabled");
        let _ = g.update(Message::DuplicatesOnly(true));
        assert_eq!(g.shown, vec![0, 3]);
        let _ = g.update(Message::DuplicatesOnly(false));
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
        assert!(store.saves.lock().unwrap().is_empty(), "it writes nothing");
    }

    #[test]
    fn without_an_index_the_duplicate_chip_is_disabled() {
        let mut g = meta_gallery(Arc::new(MemMeta::default()));
        assert!(g.dupes.is_none());
        let _ = g.update(Message::DuplicatesOnly(true));
        assert!(!g.dupes_only);
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_conflict_shows_a_status_line_and_none_shows_nothing() {
        let store = Arc::new(MemMeta::default());
        let g = meta_gallery(store.clone());
        assert_eq!(g.conflict_status, "");
        *store.conflicted.lock().unwrap() = paths(&["/lib/B/b1.jpg"]);
        let mut g = meta_gallery(store);
        assert_eq!(g.conflict_status, "1 in conflict, Fotella values kept");
        // A search that hides the photo clears the line.
        let _ = g.update(Message::Search("a1".into()));
        assert_eq!(g.conflict_status, "");
    }

    #[test]
    fn a_refused_capture_date_keeps_the_order() {
        let store = Arc::new(MemMeta::default());
        *store.order.lock().unwrap() = Some(paths(&["/lib/B/b2.jpg"]));
        let mut g = meta_gallery(store);
        g.select(3);
        let _ = g.update(Message::AdjustDate);
        let _ = g.update(Message::DateDraft("yesterday".into()));
        let _ = g.update(Message::SetDate);
        assert_eq!(g.shown, vec![0, 1, 2, 3]);
    }

    #[test]
    fn new_album_command_opens_the_dialog() {
        let mut g = meta_gallery(Arc::new(MemMeta::default()));
        let (_, on, _) = g.command(commands::Cmd::NewAlbum);
        let _ = g.update(on.expect("New Album is on"));
        assert!(g.album_dialog.as_ref().is_some_and(|d| d.token.is_none()));
    }

    #[test]
    fn add_to_album_needs_an_album_and_then_adds() {
        let store = Arc::new(MemMeta::default());
        store
            .albums
            .lock()
            .unwrap()
            .push((album("t0", "Trip"), Vec::new()));
        let mut g = meta_gallery(store.clone());
        assert_eq!(g.album, None);
        assert_eq!(shell::NO_ALBUM, "Select an album in the Albums list first");
        let _ = g.update(Message::AlbumMembership(true));
        assert!(store.albums.lock().unwrap()[0].1.is_empty());
        let _ = g.update(Message::PickAlbum(Some("t0".into())));
        let _ = g.update(Message::ShowAll);
        g.album = Some("t0".into());
        g.select(1);
        let _ = g.update(Message::AlbumMembership(true));
        assert_eq!(store.albums.lock().unwrap()[0].1, paths(&["/lib/A/a2.jpg"]));
    }

    #[test]
    fn escape_closes_the_album_dialog_with_no_writes() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.select(0);
        let _ = g.update(Message::NewAlbum);
        let _ = g.update(Message::AlbumTitle("Trip".into()));
        let _ = g.update(press(Key::Named(Named::Delete), false));
        assert!(g.album_dialog.is_some(), "no library key acts behind it");
        assert!(g.confirm_trash.is_none());
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(g.album_dialog.is_none());
        assert!(store.albums.lock().unwrap().is_empty());
        assert!(store.saves.lock().unwrap().is_empty());
    }

    // ---- WI-22: rename a photo in place ----------------------------------

    #[test]
    fn rename_f2_opens_the_field_and_enter_renames_through_the_store() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let (_, on, _) = g.command(commands::Cmd::Rename);
        assert!(matches!(on, Some(Message::RenameOpen)));
        let _ = g.update(press(Key::Named(Named::F2), false));
        let f = g.rename.as_ref().expect("F2 opens the field");
        assert_eq!((f.base.as_str(), f.ext.as_str()), ("a1", ".jpg"));
        let _ = g.update(Message::RenameInput("beach".into()));
        let _ = g.update(Message::RenameCommit);
        assert!(g.rename.is_none());
        let at = PathBuf::from("/lib/A/beach.jpg");
        assert_eq!(g.config.entries[0].path, at);
        assert_eq!(g.config.entries[0].caption, "beach.jpg");
        assert_eq!(g.pipeline.path(0), Some(at.clone()));
        assert_eq!(section_of(&g, 0), vec![0, 1], "it stays in its folder");
        assert_eq!(g.status, "Renamed a1.jpg to beach.jpg");
        let t = store.transfers.lock().unwrap().clone();
        assert_eq!(t, vec![("rename", PathBuf::from("/lib/A/a1.jpg"), at)]);
        // No undo for a rename: Undo says so rather than staying silent.
        let (_, on, why) = g.command(commands::Cmd::Undo);
        assert!(on.is_none());
        assert_eq!(why, rename::RENAME_NO_UNDO);
    }

    #[test]
    fn rename_invalid_name_keeps_the_field_and_writes_nothing() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(Message::RenameOpen);
        for bad in ["", "a/b", ".x", "CON"] {
            let _ = g.update(Message::RenameInput(bad.into()));
            let _ = g.update(Message::RenameCommit);
            let f = g.rename.as_ref().expect("the field stays open");
            assert!(f.error.is_some(), "{bad:?}");
        }
        assert!(store.transfers.lock().unwrap().is_empty());
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/A/a1.jpg"));
        // The name as it was: the field closes and nothing is written.
        let _ = g.update(Message::RenameInput("a1".into()));
        let _ = g.update(Message::RenameCommit);
        assert!(g.rename.is_none());
        assert!(store.transfers.lock().unwrap().is_empty());
    }

    #[test]
    fn rename_rekeys_the_path_keyed_holds() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store);
        let old = PathBuf::from("/lib/A/a1.jpg");
        let at = PathBuf::from("/lib/A/beach.jpg");
        g.sizes.insert(old.clone(), Some((4, 3)));
        g.dupes = Some([old.clone()].into_iter().collect());
        g.found = Some([old.clone()].into_iter().collect());
        g.focus(0);
        let _ = g.update(Message::RenameOpen);
        let _ = g.update(Message::RenameInput("beach".into()));
        let _ = g.update(Message::RenameCommit);
        assert_eq!(g.config.entries[0].path, at);
        assert_eq!(g.sizes.get(&at), Some(&Some((4, 3))));
        assert!(!g.sizes.contains_key(&old));
        assert!(g
            .dupes
            .as_ref()
            .is_some_and(|d| d.contains(&at) && !d.contains(&old)));
        assert!(g
            .found
            .as_ref()
            .is_some_and(|f| f.contains(&at) && !f.contains(&old)));
    }

    #[test]
    fn rename_field_is_modal_and_escape_cancels() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(Message::RenameOpen);
        let _ = g.update(Message::RenameInput("other".into()));
        let _ = g.update(press(Key::Named(Named::Delete), false));
        assert!(g.confirm_trash.is_none(), "no library key acts behind it");
        assert!(g.rename.is_some());
        let _ = g.update(press(Key::Named(Named::Escape), false));
        assert!(g.rename.is_none());
        assert!(store.transfers.lock().unwrap().is_empty());
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/A/a1.jpg"));
    }

    #[test]
    fn rename_store_refusal_stays_in_the_field() {
        let store = Arc::new(MemMeta::default());
        *store.refuse.lock().unwrap() = Some("a1.jpg".into());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(Message::RenameOpen);
        let _ = g.update(Message::RenameInput("b".into()));
        let _ = g.update(Message::RenameCommit);
        let f = g.rename.as_ref().expect("the field stays open");
        assert_eq!(
            f.error.as_deref(),
            Some("a file of that name is already there")
        );
        assert_eq!(g.config.entries[0].path, PathBuf::from("/lib/A/a1.jpg"));
    }

    #[test]
    fn rename_is_off_for_several_photos_and_in_the_edit_screen() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store);
        g.focus(0);
        g.selection = vec![0, 1];
        let (_, on, why) = g.command(commands::Cmd::Rename);
        assert!(on.is_none());
        assert_eq!(why, "Rename one photo at a time");
        let _ = g.update(Message::RenameOpen);
        assert!(g.rename.is_none());
    }

    // ---- P6A-I3: output jobs --------------------------------------------

    use crate::print_view::{
        template_spec, DuplicateRiskAccepted, OutputContent, OutputProgress, OutputRequest,
        OutputTarget,
    };
    use std::sync::Mutex;

    /// An output surface that records every call and answers from fields a
    /// test sets.
    struct FakeOutput {
        requests: Mutex<Vec<OutputRequest>>,
        cancels: Mutex<Vec<OutputJobId>>,
        checks: Mutex<Vec<OutputJobId>>,
        retries: Mutex<Vec<OutputJobId>>,
        discovers: std::sync::atomic::AtomicUsize,
        availability: Mutex<SpoolAvailability>,
        views: Mutex<Vec<OutputJobView>>,
        gate: Mutex<()>,
        fail: Mutex<Option<String>>,
    }

    impl FakeOutput {
        fn new() -> Arc<FakeOutput> {
            Arc::new(FakeOutput {
                requests: Mutex::default(),
                cancels: Mutex::default(),
                checks: Mutex::default(),
                retries: Mutex::default(),
                discovers: Default::default(),
                availability: Mutex::new(SpoolAvailability::NotReachable {
                    state: "no_queue".into(),
                    reason: "No print queue answers".into(),
                }),
                views: Mutex::default(),
                gate: Mutex::default(),
                fail: Mutex::default(),
            })
        }

        /// While this guard lives, `enqueue` blocks.
        fn hold_enqueue(&self) -> std::sync::MutexGuard<'_, ()> {
            self.gate.lock().unwrap()
        }

        fn fail_next(&self, why: &str) {
            *self.fail.lock().unwrap() = Some(why.to_owned());
        }

        fn set_jobs(&self, v: Vec<OutputJobView>) {
            *self.views.lock().unwrap() = v;
        }

        fn requests(&self) -> Vec<OutputRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl OutputSurface for FakeOutput {
        fn discover(&self) -> SpoolAvailability {
            self.discovers
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.availability.lock().unwrap().clone()
        }
        fn enqueue(&self, request: OutputRequest) -> Result<OutputJobId, String> {
            let _gate = self.gate.lock().unwrap();
            let mut r = self.requests.lock().unwrap();
            r.push(request);
            if let Some(why) = self.fail.lock().unwrap().take() {
                return Err(why);
            }
            Ok(OutputJobId(r.len() as u64))
        }
        fn cancel(&self, id: OutputJobId) {
            self.cancels.lock().unwrap().push(id);
        }
        fn jobs(&self) -> Vec<OutputJobView> {
            self.views.lock().unwrap().clone()
        }
        fn check_unknown(&self, id: OutputJobId) -> Result<(), String> {
            self.checks.lock().unwrap().push(id);
            Ok(())
        }
        fn retry_unknown(
            &self,
            id: OutputJobId,
            _accepted: DuplicateRiskAccepted,
        ) -> Result<OutputJobId, String> {
            self.retries.lock().unwrap().push(id);
            Ok(OutputJobId(99))
        }
    }

    fn output_gallery(n: usize) -> (Gallery, Arc<FakeOutput>) {
        let mut g = menu_gallery(n);
        let fake = FakeOutput::new();
        g.config.output = Some(fake.clone());
        (g, fake)
    }

    fn job(
        id: u64,
        state: &'static str,
        outcome: Option<OutputOutcome>,
        cancellable: bool,
    ) -> OutputJobView {
        OutputJobView {
            id: OutputJobId(id),
            label: format!("job {id}"),
            state,
            progress: None,
            outcome,
            cancellable,
        }
    }

    fn unknown_outcome() -> OutputOutcome {
        OutputOutcome::Unknown {
            queue: "q".into(),
            nonce: "n".into(),
            reason: "lookup said nothing".into(),
        }
    }

    /// Wait for a worker thread's effect on the fake.
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {what}");
    }

    fn select_range(g: &mut Gallery, a: usize, b: usize) {
        let _ = g.update(Message::Press(Press::Select(a)));
        let _ = g.update(modifiers(keyboard::Modifiers::SHIFT));
        let _ = g.update(Message::Press(Press::Select(b)));
        let _ = g.update(modifiers(keyboard::Modifiers::empty()));
    }

    fn reachable(queues: &[&str], default: Option<&str>) -> SpoolAvailability {
        SpoolAvailability::Reachable {
            destinations: queues.iter().map(|q| q.to_string()).collect(),
            default: default.map(str::to_owned),
        }
    }

    /// E11: File > E-mail is off with nothing selected, live with one or
    /// more (the count in the label), and live in the Edit screen. Running it
    /// hands exactly the prepared paths to the desk, and the status line
    /// gives the count and the size. The settings panel changes and persists
    /// the size.
    #[test]
    fn email_is_disabled_without_a_photo_and_hands_the_prepared_files_to_the_desk() {
        use crate::edit::EditStore;
        let (mut g, fake) = desk_gallery(3, None);
        let (_, on, why) = g.command(commands::Cmd::Email);
        assert!(on.is_none(), "disabled with nothing selected");
        assert_eq!(why, "Select a photo first");
        let _ = g.update(Message::Press(Press::Select(1)));
        assert!(
            matches!(g.command(commands::Cmd::Email).1, Some(Message::Email(ref v)) if v == &[1])
        );

        // The job: a store that "prepares" two named files, then the fake desk.
        struct Prep(Vec<PathBuf>);
        impl EditStore for Prep {
            fn load(&self, _: &std::path::Path) -> Result<fotella_edit::EditStack, String> {
                Ok(fotella_edit::EditStack::new())
            }
            fn save(&self, _: &std::path::Path, _: &fotella_edit::EditStack) -> Result<(), String> {
                Ok(())
            }
            fn export(
                &self,
                _: &std::path::Path,
                _: &fotella_edit::EditStack,
                _: crate::edit::MetadataChoice,
            ) -> Result<PathBuf, String> {
                Err("unused".into())
            }
            fn prepare_email(
                &self,
                _: &[PathBuf],
                edge: Option<u32>,
                _: u8,
            ) -> Result<Vec<PathBuf>, String> {
                assert_eq!(edge, Some(480));
                Ok(self.0.clone())
            }
        }
        let prepared = vec![
            PathBuf::from("/tmp/fotella-email-1/a.jpg"),
            PathBuf::from("/tmp/fotella-email-1/b.jpg"),
        ];
        let done = email::email_job(
            &Prep(prepared.clone()),
            fake.as_ref(),
            &[PathBuf::from("a"), PathBuf::from("b")],
            Some(480),
        )
        .unwrap();
        assert_eq!(done, (2, Some(480), desk::MailHandoff::Composed));
        assert_eq!(
            calls(&fake),
            vec!["email /tmp/fotella-email-1/a.jpg /tmp/fotella-email-1/b.jpg".to_string()]
        );
        g.email_done(Ok(done));
        assert_eq!(g.status, "E-mail: 2 photos attached at 480 px long edge");

        // The settings panel: Original, persisted.
        let _ = g.update(Message::EmailSize(0));
        assert_eq!(g.email_prefs.long_edge(), None);
        assert_eq!(
            g.session().email,
            g.email_prefs,
            "the exit save carries them"
        );
        g.email_done(Ok((1, None, desk::MailHandoff::Composed)));
        assert_eq!(g.status, "E-mail: 1 photo attached at original size");
        let _ = g.update(Message::Panel(true));
        let _ = g.view();
    }

    /// E16: Set as Desktop is off with nothing selected and with several
    /// selected, live with one photo, and its result lands in the status line.
    #[test]
    fn set_as_desktop_is_offered_for_one_photo_only() {
        let (mut g, _fake) = desk_gallery(3, None);
        let (on, why) = g.desktop_offer();
        assert!(on.is_none());
        assert_eq!(why, "Select one photo first");
        let _ = g.update(Message::Press(Press::Select(1)));
        assert!(matches!(g.desktop_offer().0, Some(Message::SetDesktop(1))));
        g.desktop_done(Ok(PathBuf::from("/data/desktop/fotella-desktop-5.jpg")));
        assert_eq!(g.status, "Desktop set to fotella-desktop-5.jpg");
        g.desktop_done(Err("no permission".into()));
        assert_eq!(g.status, "Could not set the desktop: no permission");
        let _ = g.view();
    }

    /// E18: every tile of tabs 4 and 5 and Warmify applies the same op the
    /// `.picasa.ini` import produces for that tile's Picasa filter id, so the
    /// two cannot drift apart.
    #[test]
    fn the_effects_tiles_and_the_legacy_filter_import_agree() {
        let pairs = [
            ("Warmify", "warm"),
            ("Invert", "Invert"),
            ("Posterize", "QuantizePalette"),
            ("Infrared Film", "IR"),
            ("Heat Map", "HeatMap"),
            ("Duo-Tone", "TwoTone"),
            ("Lomo-ish", "Lomo"),
            ("Holga-ish", "Holga"),
            ("HDR-ish", "HDR"),
            ("Orton-ish", "Orton"),
            ("1960's", "Sixties"),
            ("Cross Process", "CrossProcess"),
            ("Vignette", "Vignette"),
            ("Pixelate", "Pixelate"),
            ("Border", "Border"),
            ("Polaroid", "Polaroid"),
            ("Drop Shadow", "DropShadow"),
            ("Museum Matte", "MuseumMatte"),
            ("Cinemascope", "Cinemascope"),
            ("Pencil Sketch", "PencilSketch"),
            ("Neon", "Neon"),
            ("Comic Book", "Comicize"),
            ("Boost", "Boost"),
            ("Soften", "Soften"),
            ("Focal Zoom", "FocalZoom"),
        ];
        for (tile, id) in pairs {
            let Some((_, Effect::Apply(op))) = EFFECTS.iter().find(|(n, _)| *n == tile) else {
                panic!("no applying tile named {tile}");
            };
            let read = fotella_edit::read_filters(&format!("{id}=1;"));
            let imported = read
                .imported
                .first()
                .unwrap_or_else(|| panic!("{id} not read"));
            assert_eq!(&imported.op, op, "{tile} vs {id}");
        }
    }

    /// E17: a File Types toggle from the settings panel reaches the running
    /// process, the library rescan and the session save; duplicate detection
    /// does the same without a rescan; the panel draws with its rows and the
    /// keyboard reaches every one of them.
    #[test]
    fn the_file_types_and_duplicate_choices_reach_the_process_and_the_session() {
        use fotella_core::{FileKind, FileTypes};
        use std::sync::atomic::Ordering;
        let library = Arc::new(FakeLibrary::default());
        let mut g = library_gallery(&library);
        assert_eq!(g.file_types, FileTypes::default());
        assert!(g.import_prefs.detect_duplicates);

        let before = FAKE_RESCANS.load(Ordering::SeqCst);
        let _ = g.update(Message::FileType(FileKind::Png, false));
        assert!(!g.file_types.png && g.file_types.gif);
        assert!(!g.session().file_types.png, "the exit save carries it");
        assert!(
            !fotella_core::active_file_types().png,
            "the scanner sees it"
        );
        assert_eq!(FAKE_RESCANS.load(Ordering::SeqCst), before + 1);
        let _ = g.update(Message::FileType(FileKind::Png, true));
        assert!(fotella_core::active_file_types().png);
        assert_eq!(FAKE_RESCANS.load(Ordering::SeqCst), before + 2);

        let _ = g.update(Message::DetectDuplicates(false));
        assert!(!g.session().import.detect_duplicates);
        assert!(!fotella_core::detect_duplicates_active());
        assert_eq!(FAKE_RESCANS.load(Ordering::SeqCst), before + 2, "no rescan");
        let _ = g.update(Message::DetectDuplicates(true));
        assert!(fotella_core::detect_duplicates_active());

        // Every File Types row is on the keyboard path, and Enter flips it.
        for kind in FileKind::ALL {
            assert!(PanelRow::ALL.contains(&PanelRow::FileType(kind)));
            assert!(matches!(
                g.nudge(PanelRow::FileType(kind), true),
                Some(Message::FileType(k, false)) if k == kind
            ));
        }
        assert!(matches!(
            g.nudge(PanelRow::DetectDuplicates, true),
            Some(Message::DetectDuplicates(false))
        ));
        let _ = g.update(Message::Panel(true));
        let _ = g.view();
    }

    /// File > File Types... is on the toolbar File menu, is enabled, and opens
    /// the settings panel with the keyboard on the first File Types checkbox.
    #[test]
    fn the_file_menu_opens_the_file_types_settings() {
        use fotella_core::FileKind;
        let mut g = menu_gallery(3);
        assert!(g.panel.is_none());
        let msg = g
            .menu_entries(MenuId::File)
            .into_iter()
            .find_map(|e| match e {
                shell::MenuEntry::Item(l, on, _, _) if l == "File Types..." => Some(on),
                _ => None,
            })
            .expect("no File menu item File Types...")
            .expect("File Types... is disabled");
        let _ = g.update(msg);
        assert_eq!(g.panel, Some(PanelRow::FileType(FileKind::Bmp)));
        let _ = g.view();
    }

    /// A fresh settings file shows every File Types row on; a choice made in
    /// the panel is written to the settings file and a new launch reads it
    /// back (the deselected type stays off, the others stay on).
    #[test]
    fn a_file_types_choice_made_in_the_panel_survives_a_relaunch() {
        use fotella_core::{FileKind, FileTypes};
        let dir = std::env::temp_dir().join(format!("gf-ftpersist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        let mut g = prefs_gallery(&path);
        assert_eq!(g.file_types, FileTypes::default(), "fresh launch: all on");
        assert!(FileKind::ALL.iter().all(|k| g.file_types.get(*k)));

        let _ = g.update(Message::FileType(FileKind::Tga, false));
        assert!(!g.file_types.tga);
        let (saved, _) = crate::prefs::load_file_type_prefs(&path);
        assert!(!saved.tga, "written to the settings file");
        assert!(saved.png && saved.gif && saved.bmp && saved.raw);

        let g2 = prefs_gallery(&path);
        assert!(!g2.file_types.tga, "a new launch reads it back");
        assert_eq!(g2.file_types, saved);

        let _ = g.update(Message::FileType(FileKind::Tga, true));
        assert_eq!(
            crate::prefs::load_file_type_prefs(&path).0,
            FileTypes::default()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// E16: the Loop choice from the settings panel reaches the session save
    /// and a running show, and the panel draws with its new row.
    #[test]
    fn the_slideshow_loop_choice_reaches_the_session() {
        let (mut g, _fake) = desk_gallery(3, None);
        assert!(g.slideshow_prefs.loop_show);
        let _ = g.update(Message::SlideshowLoop(false));
        assert!(!g.slideshow_prefs.loop_show);
        assert!(!g.session().slideshow.loop_show, "the exit save carries it");
        let _ = g.update(Message::Panel(true));
        let _ = g.view();
    }

    #[test]
    fn print_and_collage_are_disabled_with_a_reason_until_an_output_surface_exists() {
        let g = menu_gallery(3);
        let (_, on, why) = g.command(commands::Cmd::Print);
        assert!(on.is_none());
        assert_eq!(why, "No output engine is configured");
        let (on, why) = g.collage_offer();
        assert!(on.is_none());
        assert_eq!(why, "No output engine is configured");
        let _ = g.view();

        let (mut g, _fake) = output_gallery(3);
        let (_, on, why) = g.command(commands::Cmd::Print);
        assert!(on.is_none() && why == "Select a photo first");
        assert!(g.collage_offer().0.is_none());
        let _ = g.update(Message::Press(Press::Select(1)));
        assert!(matches!(
            g.command(commands::Cmd::Print).1,
            Some(Message::PrintOpen)
        ));
        assert!(matches!(g.collage_offer().0, Some(Message::CollageOpen)));
    }

    /// E12: File > Print Contact Sheet is off with no selection and on with
    /// one; it opens the print modal on the 4-column by 5-row contact sheet,
    /// and Save as PDF sends one contact sheet request carrying the chosen
    /// grid, paper, title and captions on.
    #[test]
    fn print_contact_sheet_menu_item_opens_the_layout_and_sends_a_contact_sheet_request() {
        use fotella_print::layout::{PaperSize, PrintTemplate};
        let entry = |g: &Gallery| {
            g.menu_entries(MenuId::File)
                .into_iter()
                .find_map(|e| match e {
                    crate::gallery::shell::MenuEntry::Item(label, message, _, _)
                        if label.contains("Print Contact Sheet") =>
                    {
                        Some(message)
                    }
                    _ => None,
                })
                .expect("the entry exists")
        };
        let (mut g, fake) = output_gallery(5);
        assert!(entry(&g).is_none(), "off with no selection");
        select_range(&mut g, 0, 2);
        assert!(matches!(entry(&g), Some(Message::PrintContactSheetOpen)));

        let _ = g.update(Message::PrintContactSheetOpen);
        let d = g.print.as_ref().expect("the modal is open");
        assert_eq!(
            d.form.template,
            PrintTemplate::ContactSheet {
                rows: 5,
                cols: 4,
                show_captions: true
            }
        );
        let serial = d.serial;
        wait_until("discovery", || {
            fake.discovers.load(std::sync::atomic::Ordering::SeqCst) == 1
        });
        let _ = g.update(Message::PrintDiscovered(
            serial,
            SpoolAvailability::NotReachable {
                state: "no_queue".into(),
                reason: "none".into(),
            },
        ));
        let _ = g.update(Message::PrintField(PrintField::Paper(PaperSize::A4)));
        let _ = g.update(Message::PrintField(PrintField::ContactCols(3)));
        let _ = g.update(Message::PrintField(PrintField::ContactRows(6)));
        let _ = g.update(Message::PrintField(PrintField::Title("Summer".into())));
        let _ = g.update(Message::PrintField(PrintField::SavePath(
            "/tmp/c.pdf".into(),
        )));
        let _ = g.view();
        let _ = g.update(Message::PrintSavePdf);
        settle_enqueue(&mut g);
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        let OutputContent::ContactSheet(spec) = &requests[0].content else {
            panic!("a contact sheet request, got {:?}", requests[0].content);
        };
        assert_eq!(spec.title.as_deref(), Some("Summer"));
        assert_eq!(spec.base.paper, PaperSize::A4);
        assert_eq!(spec.base.input_count, 3);
        assert_eq!(
            spec.base.template,
            PrintTemplate::ContactSheet {
                rows: 6,
                cols: 3,
                show_captions: true
            }
        );
        assert_eq!(
            requests[0].target,
            OutputTarget::PdfFile {
                path: "/tmp/c.pdf".into()
            }
        );
    }

    #[test]
    fn selection_to_print_to_pdf_dispatches_the_right_request() {
        let (mut g, fake) = output_gallery(5);
        select_range(&mut g, 1, 2);
        run_cmd(&mut g, commands::Cmd::Print);
        let serial = g.print.as_ref().expect("the modal is open").serial;
        wait_until("discovery", || {
            fake.discovers.load(std::sync::atomic::Ordering::SeqCst) == 1
        });
        // Whatever discovery says, Save as PDF stays live.
        let _ = g.update(Message::PrintDiscovered(
            serial,
            SpoolAvailability::NotReachable {
                state: "no_queue".into(),
                reason: "No print queue answers".into(),
            },
        ));
        let _ = g.update(Message::PrintField(PrintField::Template(
            fotella_print::layout::PrintTemplate::MultiUp { rows: 2, cols: 2 },
        )));
        let _ = g.update(Message::PrintField(PrintField::Paper(
            fotella_print::layout::PaperSize::A4,
        )));
        let _ = g.update(Message::PrintField(PrintField::Dpi(150)));
        let _ = g.update(Message::PrintField(PrintField::SavePath(
            "/tmp/o.pdf".into(),
        )));
        let _ = g.view();
        {
            let _ = g.update(Message::PrintSavePdf);
            settle_enqueue(&mut g);
        }
        assert_eq!(
            fake.requests(),
            vec![OutputRequest {
                sources: vec!["1.png".into(), "2.png".into()],
                content: OutputContent::Print(template_spec(
                    fotella_print::layout::PrintTemplate::MultiUp { rows: 2, cols: 2 },
                    fotella_print::layout::PaperSize::A4,
                    150,
                    2
                )),
                target: OutputTarget::PdfFile {
                    path: "/tmp/o.pdf".into()
                },
            }]
        );
        assert!(g.print.is_none() && g.output_panel);
        assert_eq!(g.status, "Queued output job 1");
    }

    #[test]
    fn print_is_off_with_its_reason_for_every_unreachable_state_and_save_stays_on() {
        for (state, reason) in [
            ("no_cups", "CUPS is not installed"),
            ("no_queue", "No print queue answers"),
            ("timeout", "Discovery timed out"),
        ] {
            let (mut g, fake) = output_gallery(3);
            let _ = g.update(Message::Press(Press::Select(0)));
            let _ = g.update(Message::PrintOpen);
            let d = g.print.as_ref().unwrap();
            // Before discovery answers: off, and Save is on.
            let a = d.actions();
            assert!(a.save && !a.print && a.print_reason == "Looking for printers");
            let serial = d.serial;
            let _ = g.update(Message::PrintDiscovered(
                serial,
                SpoolAvailability::NotReachable {
                    state: state.into(),
                    reason: reason.into(),
                },
            ));
            let a = g.print.as_ref().unwrap().actions();
            assert!(a.save && !a.print, "{state}");
            assert_eq!(a.print_reason, reason);
            let _ = g.view();
            // A forced Print does nothing and says why.
            {
                let _ = g.update(Message::PrintSend);
                settle_enqueue(&mut g);
            }
            assert!(fake.requests().is_empty());
            assert_eq!(
                g.print.as_ref().unwrap().notice,
                format!("Print is off: {reason}")
            );
            // A stale answer for another modal is dropped.
            let _ = g.update(Message::PrintDiscovered(
                serial + 7,
                reachable(&["q"], None),
            ));
            assert!(!g.print.as_ref().unwrap().actions().print);
            // Save still queues.
            {
                let _ = g.update(Message::PrintSavePdf);
                settle_enqueue(&mut g);
            }
            assert_eq!(fake.requests().len(), 1, "{state}");
        }
    }

    #[test]
    fn print_goes_to_the_chosen_queue_when_reachable() {
        let (mut g, fake) = output_gallery(3);
        let _ = g.update(Message::Press(Press::Select(0)));
        let _ = g.update(Message::PrintOpen);
        let serial = g.print.as_ref().unwrap().serial;
        let _ = g.update(Message::PrintDiscovered(
            serial,
            reachable(&["office", "photo"], Some("photo")),
        ));
        let d = g.print.as_ref().unwrap();
        assert_eq!(d.form.queue.as_deref(), Some("photo"));
        assert!(d.actions().print && d.actions().print_reason.is_empty());
        let _ = g.update(Message::PrintField(PrintField::Queue("office".into())));
        {
            let _ = g.update(Message::PrintSend);
            settle_enqueue(&mut g);
        }
        let r = fake.requests();
        assert_eq!(r.len(), 1);
        assert!(matches!(
            &r[0].target,
            OutputTarget::PrintSpool { queue, copies, .. } if queue == "office" && copies.get() == 1
        ));
    }

    #[test]
    fn tray_to_collage_to_export_dispatches_the_right_request() {
        let (mut g, fake) = output_gallery(6);
        let _ = g.update(Message::Press(Press::Select(4)));
        g.hold();
        let _ = g.update(Message::Press(Press::Select(1)));
        let open = g.collage_offer().0.expect("the tray has photos");
        run_cmd_msg(&mut g, open);
        let d = g.collage.as_ref().expect("the workspace is open");
        assert_eq!(
            d.sources,
            vec![PathBuf::from("4.png"), PathBuf::from("1.png")]
        );
        let _ = g.update(Message::CollageField(CollageField::Mode("mosaic")));
        let _ = g.update(Message::CollageField(CollageField::Paper(
            fotella_print::layout::PaperSize::A3,
        )));
        let _ = g.update(Message::CollageField(CollageField::Dpi(600)));
        let _ = g.update(Message::CollageField(CollageField::Spacing(12.0)));
        let _ = g.update(Message::CollageField(CollageField::Path(
            "/tmp/c.pdf".into(),
        )));
        let _ = g.view();
        {
            let _ = g.update(Message::CollageExport);
            settle_enqueue(&mut g);
        }
        let mut spec = crate::collage_view::collage_spec(
            fotella_print::collage::CollageMode::Mosaic { seed: 1 },
            fotella_print::layout::PaperSize::A3,
            600,
            2,
        );
        spec.spacing_pt = 12.0;
        assert_eq!(
            fake.requests(),
            vec![OutputRequest {
                sources: vec!["4.png".into(), "1.png".into()],
                content: OutputContent::Collage(spec),
                target: OutputTarget::PdfFile {
                    path: "/tmp/c.pdf".into()
                },
            }]
        );
        assert!(g.collage.is_none() && g.output_panel);
    }

    #[test]
    fn enqueue_runs_off_the_ui_thread_and_a_double_click_queues_once() {
        let (mut g, fake) = output_gallery(3);
        let _ = g.update(Message::Press(Press::Select(0)));
        let _ = g.update(Message::PrintOpen);
        let _ = g.update(Message::PrintField(PrintField::SavePath(
            "/tmp/once.pdf".into(),
        )));
        let hold = fake.hold_enqueue();
        let _ = g.update(Message::PrintSavePdf);
        // The update returned while capture is still blocked.
        let d = g.print.as_ref().expect("the modal stays open");
        assert!(d.enqueuing && !d.actions().save && !d.actions().print);
        let _ = g.view();
        let _ = g.update(Message::PrintSavePdf);
        let _ = g.update(Message::PrintSavePdf);
        drop(hold);
        settle_enqueue(&mut g);
        assert_eq!(fake.requests().len(), 1);
        assert!(g.print.is_none() && g.output_panel);
    }

    #[test]
    fn a_collage_double_click_queues_once_and_a_failure_stays_visible() {
        let (mut g, fake) = output_gallery(3);
        let _ = g.update(Message::Press(Press::Select(0)));
        let _ = g.update(Message::CollageOpen);
        let _ = g.update(Message::CollageField(CollageField::Path(
            "/tmp/once-c.pdf".into(),
        )));
        fake.fail_next("the source vanished");
        let hold = fake.hold_enqueue();
        let _ = g.update(Message::CollageExport);
        assert!(!g.collage.as_ref().unwrap().can_export());
        let _ = g.update(Message::CollageExport);
        drop(hold);
        settle_enqueue(&mut g);
        assert_eq!(fake.requests().len(), 1);
        let d = g.collage.as_ref().expect("a failure keeps the workspace");
        assert_eq!(d.notice, "the source vanished");
        assert!(d.can_export(), "the user can try again");
    }

    fn run_cmd_msg(g: &mut Gallery, m: Message) {
        let _ = g.update(Message::Pick(Box::new(m)));
    }

    #[test]
    fn a_collage_over_the_input_limit_is_refused_in_plain_view() {
        let (mut g, fake) = output_gallery(65);
        let _ = g.update(Message::SelectAll);
        let _ = g.update(Message::CollageOpen);
        let d = g.collage.as_ref().unwrap();
        assert_eq!(d.sources.len(), 65);
        assert!(!d.can_export());
        assert!(d.notice.contains("65 photos") && d.notice.contains("64 at most"));
        let _ = g.view();
        {
            let _ = g.update(Message::CollageExport);
            settle_enqueue(&mut g);
        }
        assert!(fake.requests().is_empty());
        assert!(g.collage.as_ref().unwrap().notice.contains("64 at most"));
    }

    #[test]
    fn progress_renders_and_cancel_calls_cancel_in_every_cancellable_state() {
        let (mut g, fake) = output_gallery(1);
        let mut v = job(1, "rendering", None, true);
        v.progress = Some(OutputProgress {
            completed_units: 5,
            total_units: 20,
        });
        fake.set_jobs(vec![v]);
        let _ = g.update(Message::OutputPoll);
        assert_eq!(
            crate::print_view::state_text(&g.output_jobs[0]),
            "rendering: 5 of 20"
        );
        assert_eq!(
            crate::print_view::progress_fraction(&g.output_jobs[0]),
            Some(0.25)
        );
        assert!(g.output_polling(), "a running job keeps the window polling");
        g.output_panel = true;
        let _ = g.view();

        for (i, state) in ["reserving", "rendering", "validating", "submitting"]
            .into_iter()
            .enumerate()
        {
            fake.set_jobs(vec![job(7, state, None, true)]);
            let _ = g.update(Message::OutputPoll);
            let _ = g.view();
            let _ = g.update(Message::OutputCancel(OutputJobId(7)));
            assert_eq!(fake.cancels.lock().unwrap().len(), i + 1, "{state}");
        }
        // A job that can no longer promise its result offers no Cancel, and a
        // stale click does nothing.
        fake.set_jobs(vec![job(7, "publishing", None, false)]);
        let _ = g.update(Message::OutputPoll);
        let _ = g.update(Message::OutputCancel(OutputJobId(7)));
        assert_eq!(fake.cancels.lock().unwrap().len(), 4);
    }

    #[test]
    fn each_outcome_shows_as_itself() {
        let (mut g, fake) = output_gallery(1);
        let outcomes = [
            (
                "succeeded",
                OutputOutcome::Published {
                    path: "/o.pdf".into(),
                    pages: 3,
                },
            ),
            (
                "succeeded",
                OutputOutcome::Unconfirmed {
                    path: "/o.pdf".into(),
                    pages: 3,
                    reason: "fsync on the folder failed".into(),
                },
            ),
            (
                "succeeded",
                OutputOutcome::Spooled {
                    queue: "photo".into(),
                    job_id: "photo-4".into(),
                    nonce: "n".into(),
                },
            ),
            ("unknown", unknown_outcome()),
            ("cancelled", OutputOutcome::Cancelled),
            (
                "failed",
                OutputError_like("source_changed", "a.png changed while it printed"),
            ),
        ];
        fake.set_jobs(
            outcomes
                .iter()
                .enumerate()
                .map(|(i, (state, o))| job(i as u64, state, Some(o.clone()), false))
                .collect(),
        );
        let _ = g.update(Message::OutputPoll);
        g.output_panel = true;
        let _ = g.view();
        let texts: Vec<String> = g
            .output_jobs
            .iter()
            .map(|v| crate::print_view::outcome_text(v.outcome.as_ref().unwrap()))
            .collect();
        assert!(texts[0].starts_with("Published"));
        assert!(texts[1]
            .starts_with("Unconfirmed: the file exists but the folder write was not confirmed"));
        assert!(texts[1].contains("fsync on the folder failed"));
        assert_eq!(texts[2], "Sent to photo (job photo-4)");
        assert!(texts[3].starts_with("Unknown: this may or may not have printed"));
        assert!(texts[3].contains("lookup said nothing"));
        assert_eq!(texts[4], "Cancelled");
        assert!(texts[5].starts_with("Failed [source_changed]"));
        for i in 0..texts.len() {
            for j in i + 1..texts.len() {
                assert_ne!(texts[i], texts[j]);
            }
        }
        assert!(!texts[1].starts_with("Published") && !texts[3].starts_with("Failed"));
        // Terminal jobs need no more frames.
        assert!(!g.output_polling());
    }

    #[allow(non_snake_case)]
    fn OutputError_like(token: &str, message: &str) -> OutputOutcome {
        OutputOutcome::Failed {
            token: token.into(),
            message: message.into(),
        }
    }

    #[test]
    fn an_unknown_job_retries_only_after_the_confirm_dialog() {
        let (mut g, fake) = output_gallery(1);
        fake.set_jobs(vec![
            job(3, "unknown", Some(unknown_outcome()), false),
            job(
                4,
                "failed",
                Some(OutputError_like("io", "disk full")),
                false,
            ),
        ]);
        // Restored jobs appear at launch: the first poll opens the panel.
        assert!(!g.output_panel);
        let _ = g.update(Message::OutputPoll);
        assert!(g.output_panel, "a restored unknown job is shown at launch");
        let _ = g.view();
        // Polling, viewing and checking never retry.
        for _ in 0..5 {
            let _ = g.update(Message::OutputPoll);
        }
        let _ = g.update(Message::OutputCheck(OutputJobId(3)));
        wait_until("the check", || fake.checks.lock().unwrap().len() == 1);
        let _ = g.update(Message::OutputChecked(OutputJobId(3), Ok(())));
        assert!(g.output_checking.is_empty());
        assert_eq!(fake.retries.lock().unwrap().len(), 0);
        // A confirm with no dialog open does nothing.
        let _ = g.update(Message::OutputRetryConfirm(OutputJobId(3)));
        assert_eq!(fake.retries.lock().unwrap().len(), 0);
        // Print again... only opens the dialog, which states the risk.
        let _ = g.update(Message::OutputRetryAsk(OutputJobId(3)));
        assert_eq!(g.output_retry, Some(OutputJobId(3)));
        assert!(crate::print_view::retry_question(g.output_jobs.first()).contains("second copy"));
        let _ = g.view();
        assert_eq!(fake.retries.lock().unwrap().len(), 0);
        // Cancel leaves it unsent.
        let _ = g.update(Message::OutputRetryCancel);
        assert!(g.output_retry.is_none());
        assert_eq!(fake.retries.lock().unwrap().len(), 0);
        // A failed job offers no retry.
        let _ = g.update(Message::OutputRetryAsk(OutputJobId(4)));
        assert!(g.output_retry.is_none());
        // Confirm for another job than the dialog stated sends nothing.
        let _ = g.update(Message::OutputRetryAsk(OutputJobId(3)));
        let _ = g.update(Message::OutputRetryConfirm(OutputJobId(4)));
        assert_eq!(fake.retries.lock().unwrap().len(), 0);
        // The dialog's confirm sends exactly one retry.
        let _ = g.update(Message::OutputRetryAsk(OutputJobId(3)));
        let _ = g.update(Message::OutputRetryConfirm(OutputJobId(3)));
        assert_eq!(*fake.retries.lock().unwrap(), vec![OutputJobId(3)]);
        assert_eq!(g.output_notice, "Printing again as job 99");
        assert!(g.output_retry.is_none());
        let _ = g.update(Message::OutputRetryConfirm(OutputJobId(3)));
        assert_eq!(fake.retries.lock().unwrap().len(), 1);
    }

    #[test]
    fn scripted_output_steps_enqueue_cancel_and_wait() {
        let (mut g, fake) = output_gallery(3);
        g.script = Some(
            EditStep::parse_script(
                "print-pdf=/tmp/s.pdf:single:letter:300,collage=grid:a4:150:/tmp/c.pdf,\
                 cancel-output,output-wait",
            )
            .unwrap()
            .into(),
        );
        fake.set_jobs(vec![job(
            2,
            "cancelled",
            Some(OutputOutcome::Cancelled),
            false,
        )]);
        let _ = g.script_idle();
        let r = fake.requests();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].sources.len(), 3);
        assert!(matches!(
            &r[0].target,
            OutputTarget::PdfFile { path } if path == std::path::Path::new("/tmp/s.pdf")
        ));
        assert!(matches!(&r[1].content, OutputContent::Collage(_)));
        assert_eq!(*fake.cancels.lock().unwrap(), vec![OutputJobId(2)]);
        assert!(g.output_wait.is_none() && !g.script_wait);
        assert!(g.script.as_ref().is_none_or(|s| s.is_empty()));
    }

    #[test]
    fn inspector_drawer_stays_live_across_arrow_stepping_and_jumps_to_folder() {
        let store = Arc::new(MemMeta::default());
        let mut g = meta_gallery(store.clone());
        g.focus(0);
        let _ = g.update(chord("i", false));
        assert_eq!(g.props.as_ref().map(|p| p.index), Some(0));
        let _ = g.view();

        let _ = g.update(press(Key::Named(Named::ArrowRight), false));
        assert_eq!(g.selected, Some(1));
        assert_eq!(
            g.props.as_ref().map(|p| p.index),
            Some(1),
            "ArrowRight steps focus and updates open Inspector drawer"
        );
        let _ = g.update(press(Key::Named(Named::ArrowLeft), false));
        assert_eq!(g.selected, Some(0));
        assert_eq!(g.props.as_ref().map(|p| p.index), Some(0));

        // Edit mode renders Inspector beside stage and syncs across stepping.
        let _ = g.open(1);
        assert_eq!(g.props.as_ref().map(|p| p.index), Some(1));
        let _ = g.view();

        // Clicking folder jump in Inspector returns to Library and selects that folder.
        let _ = g.update(Message::JumpToFolder(1));
        assert!(g.lightbox.is_none());
        if g.tree.on {
            assert_eq!(g.tree.node.as_ref(), Some(&g.folders[1].path));
        } else {
            assert_eq!(g.folder, Some(1));
        }
        assert!(g.props.is_some());

        let _ = g.update(chord("i", false));
        assert!(g.props.is_none(), "second Cmd+I toggles Inspector closed");
    }

    #[test]
    fn close_window_shortcut_and_menu_renames() {
        let mut g = menu_gallery(2);
        let (settings_label, settings_on, _) = g.command(commands::Cmd::Performance);
        assert_eq!(settings_label, "Settings...");
        assert!(settings_on.is_some());

        let (quit_label, _, _) = g.command(commands::Cmd::Quit);
        assert_eq!(quit_label, "Quit");

        let _ = g.update(chord("w", false));
        assert!(
            g.exit_issued,
            "Cmd+W in Library mode closes the window cleanly"
        );
    }

    #[test]
    fn dialogs_have_human_labels_and_render_cleanly() {
        assert_eq!(crate::collage_view::mode_label("grid"), "Grid");
        assert_eq!(crate::collage_view::mode_label("mosaic"), "Mosaic");
        assert_eq!(
            crate::collage_view::mode_label("frame_mosaic"),
            "Frame Mosaic"
        );
        assert_eq!(
            crate::collage_view::mode_label("contact_sheet"),
            "Contact Sheet"
        );

        let mut g = menu_gallery(2);
        g.focus(0);
        let _ = g.update(Message::ExportDialog(ExportDialogMsg::Open));
        let _ = g.view();
        let _ = g.update(Message::ExportDialog(ExportDialogMsg::Cancel));

        let _ = g.update(Message::HtmlDialog(HtmlDialogMsg::Open));
        let _ = g.view();
        let _ = g.update(Message::HtmlDialog(HtmlDialogMsg::Cancel));

        let _ = g.update(Message::PrintOpen);
        let _ = g.view();
        let _ = g.update(Message::PrintClose);

        let _ = g.update(Message::CollageOpen);
        let _ = g.view();
        let _ = g.update(Message::CollageClose);
    }

    #[test]
    fn settings_reorganized_tabs_and_diagnostics_disclosure() {
        assert_eq!(
            SettingsTab::ALL.map(SettingsTab::label),
            [
                "General & Appearance",
                "Library & Import",
                "Screenshots & Output",
                "Advanced",
            ]
        );
        let mut g = menu_gallery(1);
        assert!(!g.diagnostics_open, "Diagnostics collapsed by default");
        let _ = g.update(Message::Panel(true));
        for tab in SettingsTab::ALL {
            let _ = g.update(Message::SettingsTab(tab));
            let _ = g.view();
        }
        let _ = g.update(Message::ToggleDiagnostics);
        assert!(g.diagnostics_open);
        let _ = g.view();
    }

    #[test]
    fn library_workflow_sort_add_to_album_and_hold_tray_controls() {
        let store = Arc::new(MemMeta::default());
        store.albums.lock().unwrap().push((
            crate::metadata::AlbumInfo {
                token: "trip".into(),
                title: "Summer Trip".into(),
                description: String::new(),
                members: 0,
            },
            Vec::new(),
        ));
        *store.order.lock().unwrap() = Some(paths(&[
            "/lib/A/a2.jpg",
            "/lib/A/a1.jpg",
            "/lib/B/b2.jpg",
            "/lib/B/b1.jpg",
        ]));
        let mut g = meta_gallery(store.clone());
        g.resort();
        assert_eq!(g.shown, vec![1, 0, 3, 2], "initial CaptureDate order");

        let _ = g.update(Message::PhotoSort(PhotoSort::FileName));
        assert_eq!(g.shown, vec![0, 1, 2, 3], "FileName sorts within folders");

        let _ = g.update(Message::PhotoSort(PhotoSort::CaptureDate));
        assert_eq!(
            g.shown,
            vec![1, 0, 3, 2],
            "CaptureDate restores capture order"
        );

        // Add to Album picker works from any selected photo without selecting album first.
        g.focus(0);
        let _ = g.update(chord("i", false));
        let _ = g.update(Message::OpenAlbumPicker);
        assert_eq!(g.album_picker, Some(vec![0]));
        let _ = g.view();
        let _ = g.update(Message::AddToAlbumPick("trip".into()));
        assert!(g.album_picker.is_none());
        assert_eq!(
            g.props.as_ref().map(|p| p.albums.clone()),
            Some(vec!["Summer Trip".to_owned()])
        );

        // Hold Tray thumbnail selection & single un-hold.
        g.focus(0);
        let _ = g.update(Message::Hold);
        g.focus(2);
        let _ = g.update(Message::Hold);
        assert_eq!(g.held, vec![0, 2]);
        let _ = g.update(Message::SelectTrayPhoto(0));
        assert_eq!(g.selected, Some(0));
        let _ = g.update(Message::Unhold(0));
        assert_eq!(g.held, vec![2]);
    }

    #[test]
    fn slots_budget_clamps_to_32_128_mib_and_updates_on_perf_budget() {
        let make = |budget_mib: u64| {
            let gov = fotella_core::MemoryGovernor::new(budget_mib * fotella_core::MIB).unwrap();
            let (g, _) = Gallery::new(Config {
                title: String::new(),
                entries: Vec::new(),
                folders: Vec::new(),
                loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
                edits: Arc::new(Memory(Default::default())),
                workers: 1,
                smoke: false,
                root: None,
                edit_script: Vec::new(),
                prefs_path: None,
                performance: Performance::default(),
                window: None,
                snapshot: None,
                display: Some(crate::display::DisplayConfig {
                    governor: gov,
                    source: Arc::new(TwoDisplays),
                    gpu: Err(NO_TEST_GPU.into()),
                }),
                metadata: Arc::new(crate::metadata::NoMetadata),
                library: None,
                output: None,
                viewer: None,
            });
            g.slot_budget_bytes
        };

        assert_eq!(make(64), 32 * fotella_core::MIB);
        assert_eq!(make(512), 64 * fotella_core::MIB);
        assert_eq!(make(2048), 128 * fotella_core::MIB);

        let mut g = two_ready(Arc::new(Memory(Default::default())), 1);
        assert_eq!(g.slot_budget_bytes, 128 * fotella_core::MIB);
        let _ = g.update(Message::Perf(PerfSet::Budget(Some(512))));
        assert_eq!(g.slot_budget_bytes, 64 * fotella_core::MIB);
    }

    #[test]
    fn slots_lru_evicts_to_ninety_percent_and_protects_pending_failed_keep_and_strip() {
        let entries: Vec<Entry> = (0..60)
            .map(|i| Entry {
                path: format!("p{i:02}.jpg").into(),
                caption: format!("p{i:02}.jpg"),
            })
            .collect();
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries,
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(Memory(Default::default())),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: None,
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        g.window = Size::new(900.0, 200.0);
        g.visible = Visible {
            width: 900.0,
            top: 0.0,
            height: 200.0,
        };
        g.refilter();

        let keep = g.covering(g.wanted());
        assert!(!keep.is_empty());
        let first_offscreen = keep.end;
        assert!(first_offscreen + 10 < 50);

        // 50x50 RGBA = 10_000 + 16_384 = 26_384 bytes per Ready slot.
        let thumb_cost = 50u64 * 50 * 4 + SLOT_NOMINAL_BYTES;
        let mk_thumb = || Decoded {
            width: 50,
            height: 50,
            rgba: vec![0; 50 * 50 * 4],
            source: None,
        };

        // Mark one Pending and one Failed offscreen: each counts 16_384 bytes and is never evicted.
        g.set_slot(first_offscreen, Slot::Pending);
        g.set_slot(first_offscreen + 1, Slot::Pending);
        let _ = g.on_loaded(vec![Loaded::Done(
            first_offscreen + 1,
            Err("decode failed".into()),
        )]);
        assert_eq!(g.slot_bytes, 2 * SLOT_NOMINAL_BYTES);

        // Open lightbox on index 58 so its filmstrip range is protected too.
        let _ = g.open(58);
        let strip_keep = g.strip_keep();
        assert!(strip_keep.contains(&58));
        assert!(!strip_keep.contains(&(first_offscreen + 6)));

        // Load 6 Ready slots: 1 in keep (0), 1 in strip_keep (58), and 4 offscreen unprotected.
        let ready_indices = [
            0,
            first_offscreen + 2,
            first_offscreen + 3,
            first_offscreen + 4,
            first_offscreen + 5,
            58,
        ];
        for &idx in &ready_indices {
            if !matches!(g.slots[idx], Slot::Pending) {
                g.set_slot(idx, Slot::Pending);
            }
            let _ = g.on_loaded(vec![Loaded::Done(idx, Ok(mk_thumb()))]);
        }
        let expected_before: u64 = g.slots.iter().map(slot_byte_cost).sum();
        assert_eq!(g.slot_bytes, expected_before);
        // Set budget just above current usage so hysteresis holds, and one more Ready slot overflows it.
        g.slot_budget_bytes = expected_before + 1_000;
        assert!(g.slot_bytes <= g.slot_budget_bytes);
        // Under budget: nothing evicted.
        g.evict();
        assert_eq!(g.slot_bytes, expected_before);
        let _ = thumb_cost;

        // Touch `first_offscreen + 2` so it is newer than `first_offscreen + 3` and `+ 4`.
        g.touch_slot(first_offscreen + 2);

        // Load one more Ready slot (`first_offscreen + 6`) pushing slot_bytes > 200_000.
        let extra = first_offscreen + 6;
        g.set_slot(extra, Slot::Pending);
        let _ = g.on_loaded(vec![Loaded::Done(extra, Ok(mk_thumb()))]);

        // One-batch eviction drops down to <= 90% (180_000).
        assert!(
            g.slot_bytes <= g.slot_budget_bytes * 9 / 10,
            "slot_bytes={}",
            g.slot_bytes
        );
        assert!(
            matches!(g.slots[first_offscreen], Slot::Pending),
            "Pending never evicted"
        );
        assert!(
            matches!(g.slots[first_offscreen + 1], Slot::Failed),
            "Failed never evicted"
        );
        assert!(matches!(g.slots[0], Slot::Ready(_)), "keep protected");
        assert!(matches!(g.slots[58], Slot::Ready(_)), "filmstrip protected");
        assert!(
            !matches!(g.slots[first_offscreen + 3], Slot::Ready(_)),
            "oldest unprotected Ready slot must be evicted first"
        );
        assert!(
            matches!(g.slots[first_offscreen + 2], Slot::Ready(_)),
            "recently touched slot survives over older slots"
        );
        // Recomputed sum matches incremental `slot_bytes`.
        let recomputed: u64 = g.slots.iter().map(slot_byte_cost).sum();
        assert_eq!(g.slot_bytes, recomputed);
    }

    #[test]
    fn minimized_check_relieves_pressure_only_when_minimized() {
        struct MockRelief(std::sync::atomic::AtomicUsize);
        impl fotella_core::PressureRelief for MockRelief {
            fn relieve(&self) -> u64 {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                1024
            }
        }

        let gov = fotella_core::MemoryGovernor::new(256 * fotella_core::MIB).unwrap();
        let relief = Arc::new(MockRelief(std::sync::atomic::AtomicUsize::new(0)));
        let relief_trait: Arc<dyn fotella_core::PressureRelief> = relief.clone();
        gov.register_relief(&relief_trait);

        let entries: Vec<Entry> = (0..60)
            .map(|i| Entry {
                path: format!("m{i:02}.jpg").into(),
                caption: format!("m{i:02}.jpg"),
            })
            .collect();
        let (mut g, _) = Gallery::new(Config {
            title: String::new(),
            entries,
            folders: Vec::new(),
            loader: Arc::new(Budgeted(std::sync::Mutex::new(64))),
            edits: Arc::new(Memory(Default::default())),
            workers: 1,
            smoke: false,
            root: None,
            edit_script: Vec::new(),
            prefs_path: None,
            performance: Performance::default(),
            window: None,
            snapshot: None,
            display: Some(crate::display::DisplayConfig {
                governor: gov,
                source: Arc::new(TwoDisplays),
                gpu: Err(NO_TEST_GPU.into()),
            }),
            metadata: Arc::new(crate::metadata::NoMetadata),
            library: None,
            output: None,
            viewer: None,
        });
        g.window = Size::new(900.0, 200.0);
        g.visible = Visible {
            width: 900.0,
            top: 0.0,
            height: 200.0,
        };
        g.refilter();

        let keep = g.covering(g.wanted());
        let offscreen = keep.end + 1;
        assert!(offscreen + 2 < 60);

        let mk_thumb = || Decoded {
            width: 64,
            height: 64,
            rgba: vec![0; 64 * 64 * 4],
            source: None,
        };
        for idx in [0, offscreen] {
            g.set_slot(idx, Slot::Pending);
            let _ = g.on_loaded(vec![Loaded::Done(idx, Ok(mk_thumb()))]);
        }
        g.set_slot(offscreen + 1, Slot::Pending);
        g.set_slot(offscreen + 2, Slot::Failed);

        // Bare unfocus (not minimized) must NOT evict or relieve pressure.
        let _ = g.update(Message::MinimizedCheck(Some(false)));
        let _ = g.update(Message::MinimizedCheck(None));
        assert_eq!(relief.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(matches!(g.slots[offscreen], Slot::Ready(_)));

        // Minimized == true evicts offscreen Ready slots, keeps keep/Pending/Failed, relieves governor.
        let _ = g.update(Message::MinimizedCheck(Some(true)));
        assert_eq!(relief.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(matches!(g.slots[0], Slot::Ready(_)), "keep stays ready");
        assert!(
            matches!(g.slots[offscreen], Slot::Empty),
            "offscreen Ready evicted"
        );
        assert!(
            matches!(g.slots[offscreen + 1], Slot::Pending),
            "Pending preserved"
        );
        assert!(
            matches!(g.slots[offscreen + 2], Slot::Failed),
            "Failed preserved"
        );
        assert_eq!(
            g.slot_bytes,
            g.slots.iter().map(slot_byte_cost).sum::<u64>()
        );
    }

    // Lane G acceptance tests, one module per item so each plan gate's
    // filter selects them by module path.
    mod batch;
    mod captions;
    mod date_filter;
    mod delete_album;
    mod export_dialog;
    mod folder_tree;
    mod html_dialog;
    mod import;
    mod poster_dialog;
    mod screenshot_hotkey;
    mod script_verbs;
    mod ux_improvements;
}
